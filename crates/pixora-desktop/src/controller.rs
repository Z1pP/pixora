//! Desktop UI controller: owns the in-process `PixoraApp`, keeps the UI store
//! and query cache synchronized via events, drives interactive tool sessions,
//! canvas rendering, AI Activity/takeover, dialogs/settings and exposes a
//! command facade for the local web shell and tests.
//!
//! Desktop previews (`document/export_preview`, `ai/staged_preview`) use the
//! two-phase Application API split: `prepare_*` captures under the controller
//! lock (Phase A), `PreparedUiPreview::run_if_current` renders and encodes PNG
//! without the lock (Phase B), and `finish_ui_preview` stores the artifact and
//! builds the UI payload under a short lock (Phase C). A newer preview of the
//! same kind/document supersedes older requests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use pixora_app::{
    CallOptions, CoreError, JsonValue, OriginMeta, PixoraApp, Policy, PreparedOperation, PreparedOutcome,
    Principal,
};
use pixora_observability::{LogLevel, Logger, StderrLogSink};

use crate::canvas::{
    compose_viewport, encode_viewport_png, preview_bounds, CanvasOverlays, CanvasRect, TileCache, TileData,
    TileKey, TILE_SIZE,
};
use crate::i18n;
use crate::state::{
    DialogState, DocumentTab, GestureState, RootSetting, UiError, UiSettings, UiState, BLEND_MODES,
    DIRECTIONS, SHEET_TYPES, THEMES, TOOL_IDS,
};

const UI_PRINCIPAL_ID: &str = "ui_desktop";
const ORIGIN_AGENT: &str = "pixora-desktop/0.1";
const CANVAS_CACHE_BYTES: usize = 24 * 1024 * 1024;

fn json_obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn at<'a>(value: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn s_at<'a>(value: &'a JsonValue, path: &str) -> Option<&'a str> {
    at(value, path).and_then(JsonValue::as_str)
}

fn i_at(value: &JsonValue, path: &str) -> Option<i64> {
    at(value, path).and_then(JsonValue::as_i64)
}

fn b_at(value: &JsonValue, path: &str) -> Option<bool> {
    at(value, path).and_then(JsonValue::as_bool)
}

fn param_str<'a>(params: &'a JsonValue, key: &str) -> Option<&'a str> {
    params.get(key).and_then(JsonValue::as_str)
}

fn req_str<'a>(params: &'a JsonValue, key: &str) -> Result<&'a str, UiError> {
    param_str(params, key).ok_or_else(|| {
        UiError::new("INVALID_ARGUMENT", format!("Missing required parameter '{key}'"))
            .with_details(JsonValue::object([("field", key.to_string().into())]))
    })
}

fn param_i64(params: &JsonValue, key: &str) -> Option<i64> {
    params.get(key).and_then(JsonValue::as_i64)
}

fn param_f64(params: &JsonValue, key: &str) -> Option<f64> {
    params.get(key).and_then(JsonValue::as_f64)
}

fn param_bool(params: &JsonValue, key: &str) -> Option<bool> {
    params.get(key).and_then(JsonValue::as_bool)
}

fn hex_color(hex: &str) -> JsonValue {
    json_obj(vec![("hex", JsonValue::String(hex.to_string()))])
}

fn normalize_hex(hex: &str) -> Result<String, UiError> {
    let value = hex.trim();
    let value = if value.starts_with('#') {
        value.to_string()
    } else {
        format!("#{value}")
    };
    let digits = &value[1..];
    if !(digits.len() == 6 || digits.len() == 8) || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(UiError::new(
            "INVALID_ARGUMENT",
            "color must be #RRGGBB or #RRGGBBAA",
        ));
    }
    Ok(value.to_ascii_uppercase())
}

fn now_log_fields(fields: Vec<(&str, JsonValue)>) -> std::collections::BTreeMap<String, JsonValue> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// One workspace file discovered for the Welcome screen recent list.
struct RecentFile {
    root_id: String,
    root_name: String,
    path: String,
    file_name: String,
    title: String,
    size: i64,
    modified_ms: i64,
}

fn scan_recent_files(
    canonical_root: &Path,
    dir: &Path,
    root_id: &str,
    root_name: &str,
    depth: u32,
    out: &mut Vec<RecentFile>,
) {
    if depth > 3 || out.len() >= 200 {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        if out.len() >= 200 {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name.starts_with('.')
                || matches!(name.as_str(), "node_modules" | "target" | "dist" | "exports")
            {
                continue;
            }
            scan_recent_files(canonical_root, &path, root_id, root_name, depth + 1, out);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "pixora" | "png" | "ase" | "aseprite") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let relative = path
            .strip_prefix(canonical_root)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| name.clone());
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&name)
            .to_string();
        out.push(RecentFile {
            root_id: root_id.to_string(),
            root_name: root_name.to_string(),
            path: relative,
            file_name: name,
            title,
            size: meta.len() as i64,
            modified_ms: modified_ms(&meta),
        });
    }
}

/// Kind of Desktop UI preview executed through the two-phase path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPreviewKind {
    /// Export-dialog live preview (`document/export_preview`).
    Export,
    /// AI staged transaction preview (`ai/staged_preview`).
    Staged,
}

impl UiPreviewKind {
    const fn tag(self) -> u8 {
        match self {
            UiPreviewKind::Export => 0,
            UiPreviewKind::Staged => 1,
        }
    }

    /// Web endpoint name backing this preview kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            UiPreviewKind::Export => "document/export_preview",
            UiPreviewKind::Staged => "ai/staged_preview",
        }
    }
}

fn cancelled_preview_outcome() -> PreparedOutcome {
    PreparedOutcome {
        result: Err(
            CoreError::cancelled().with_details(JsonValue::object([("reason", "preview_superseded".into())]))
        ),
    }
}

fn superseded_preview_response(kind: UiPreviewKind, transaction_id: Option<&str>) -> JsonValue {
    match kind {
        UiPreviewKind::Export => json_obj(vec![
            ("superseded", true.into()),
            ("preview_png_base64", JsonValue::Null),
            ("data", JsonValue::Null),
        ]),
        UiPreviewKind::Staged => json_obj(vec![
            ("superseded", true.into()),
            ("preview_png_base64", JsonValue::Null),
            (
                "transaction_id",
                transaction_id
                    .map(|tx| JsonValue::String(tx.to_string()))
                    .unwrap_or(JsonValue::Null),
            ),
        ]),
    }
}

/// Phase-A capture of a Desktop UI preview request.
///
/// Phase B ([`PreparedUiPreview::run_if_current`] / [`PreparedUiPreview::run`])
/// is pure and performs no controller access, so the shared
/// `Mutex<DesktopApp>` can be released while rendering. Finish the request with
/// [`DesktopApp::finish_ui_preview`].
pub struct PreparedUiPreview {
    kind: UiPreviewKind,
    document_id: String,
    transaction_id: Option<String>,
    generation: u64,
    generation_counter: Arc<AtomicU64>,
    prepared: PreparedOperation,
}

impl std::fmt::Debug for PreparedUiPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedUiPreview")
            .field("kind", &self.kind)
            .field("document_id", &self.document_id)
            .field("current", &self.is_current())
            .finish()
    }
}

impl PreparedUiPreview {
    /// Preview kind captured in Phase A.
    pub fn kind(&self) -> UiPreviewKind {
        self.kind
    }

    /// Document id captured in Phase A.
    pub fn document_id(&self) -> &str {
        &self.document_id
    }

    /// Transaction id for staged previews (`None` for export previews).
    pub fn transaction_id(&self) -> Option<&str> {
        self.transaction_id.as_deref()
    }

    /// Whether no newer preview of the same kind/document has been prepared.
    pub fn is_current(&self) -> bool {
        self.generation_counter.load(Ordering::SeqCst) == self.generation
    }

    /// Phase B: pure render + PNG encoding; must run without the controller lock.
    pub fn run(&self) -> PreparedOutcome {
        self.prepared.run()
    }

    /// Phase B with stale-request suppression.
    ///
    /// If a newer preview of the same kind for the same document was prepared
    /// after this capture, returns a `CANCELLED` outcome without rendering.
    pub fn run_if_current(&self) -> PreparedOutcome {
        if self.is_current() {
            self.prepared.run()
        } else {
            cancelled_preview_outcome()
        }
    }
}

/// Target wire payload for a Desktop Canvas View render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasRenderTarget {
    /// Raw RGBA frame for `canvas_raw` (metadata-prefixed, no PNG encoding).
    Raw,
    /// JSON metadata with `frame_png_base64` for `canvas`.
    Png,
}

impl CanvasRenderTarget {
    const fn tag(self) -> u8 {
        match self {
            CanvasRenderTarget::Raw => 0,
            CanvasRenderTarget::Png => 1,
        }
    }

    /// Web endpoint name backing this target.
    pub const fn as_str(self) -> &'static str {
        match self {
            CanvasRenderTarget::Raw => "canvas_raw",
            CanvasRenderTarget::Png => "canvas",
        }
    }
}

/// Phase-B result of pure Canvas View composition.
#[derive(Clone, Debug)]
pub struct RenderedCanvas {
    /// Row-major RGBA viewport pixels.
    pub rgba: Vec<u8>,
    /// Base64 PNG for `Png` targets (`None` for raw frames).
    pub frame_png_base64: Option<String>,
}

/// Phase-C result of a Canvas View render.
#[derive(Clone, Debug)]
pub struct FinishedCanvas {
    /// Response metadata; contains `frame_png_base64` for composed PNG
    /// renders or `superseded: true` when Phase B was skipped.
    pub meta: JsonValue,
    /// Raw RGBA viewport pixels (`None` when superseded).
    pub rgba: Option<Vec<u8>>,
}

/// Phase-A capture of a Desktop Canvas View render.
///
/// Phase B ([`PreparedCanvasRender::render_if_current`] /
/// [`PreparedCanvasRender::render`]) composes the viewport (and encodes PNG
/// for `Png` targets) without touching the controller, so the shared
/// `Mutex<DesktopApp>` can be released. Finish with
/// [`DesktopApp::finish_canvas_render`].
pub struct PreparedCanvasRender {
    document_id: String,
    target: CanvasRenderTarget,
    width: u32,
    height: u32,
    canvas_width: u32,
    canvas_height: u32,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
    tiles: Vec<TileData>,
    overlays: CanvasOverlays,
    meta: JsonValue,
    generation: u64,
    generation_counter: Arc<AtomicU64>,
}

impl std::fmt::Debug for PreparedCanvasRender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedCanvasRender")
            .field("document_id", &self.document_id)
            .field("target", &self.target)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("current", &self.is_current())
            .finish()
    }
}

impl PreparedCanvasRender {
    /// Document id captured in Phase A.
    pub fn document_id(&self) -> &str {
        &self.document_id
    }

    /// Wire target captured in Phase A.
    pub fn target(&self) -> CanvasRenderTarget {
        self.target
    }

    /// Viewport width in screen pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Viewport height in screen pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Base metadata captured in Phase A (without `frame_png_base64`).
    pub fn metadata(&self) -> &JsonValue {
        &self.meta
    }

    /// Whether no newer Canvas View render of the same target/document has
    /// been prepared.
    pub fn is_current(&self) -> bool {
        self.generation_counter.load(Ordering::SeqCst) == self.generation
    }

    /// Phase B: pure viewport composition (+ PNG encoding for `Png` targets).
    /// Performs no controller access and no staleness check.
    pub fn render(&self) -> RenderedCanvas {
        let tile_refs: Vec<&TileData> = self.tiles.iter().collect();
        let rgba = compose_viewport(
            self.width,
            self.height,
            self.canvas_width,
            self.canvas_height,
            self.zoom,
            self.pan_x,
            self.pan_y,
            &tile_refs,
            &self.overlays,
        );
        let frame_png_base64 = (self.target == CanvasRenderTarget::Png).then(|| {
            let png = encode_viewport_png(self.width, self.height, &rgba);
            pixora_app::base64_encode(&png)
        });
        RenderedCanvas {
            rgba,
            frame_png_base64,
        }
    }

    /// Phase B with stale-request suppression: returns `None` without
    /// composing when a newer render of the same target/document was prepared.
    pub fn render_if_current(&self) -> Option<RenderedCanvas> {
        if self.is_current() {
            Some(self.render())
        } else {
            None
        }
    }
}

/// In-process Desktop UI controller over one `PixoraApp`.
pub struct DesktopApp {
    app: PixoraApp,
    principal: Principal,
    logger: Logger,
    state: UiState,
    cache: TileCache,
    capabilities: JsonValue,
    subscription_id: Option<String>,
    poll_sequence: u64,
    mcp_attach: Option<JsonValue>,
    recovery_entries: Vec<JsonValue>,
    preview_generations: BTreeMap<(u8, String), Arc<AtomicU64>>,
    canvas_generations: BTreeMap<(u8, String), Arc<AtomicU64>>,
    last_autosave_ms: u64,
    autosave_in_progress: bool,
}

impl DesktopApp {
    /// Creates a controller with a fresh in-memory `PixoraApp`.
    pub fn new(policy: Policy) -> Self {
        let app = PixoraApp::new(policy);
        Self::from_app(app)
    }

    /// Wraps an existing `PixoraApp` (tests/embedded hosts with injected ports).
    pub fn from_app(app: PixoraApp) -> Self {
        let principal = Principal::ui(UI_PRINCIPAL_ID).with_display_name("Pixora Desktop");
        let last_autosave_ms = app.now_ms();
        let mut desktop = Self {
            app,
            principal,
            logger: Logger::new(StderrLogSink, LogLevel::Warn),
            state: UiState::default(),
            cache: TileCache::new(CANVAS_CACHE_BYTES),
            capabilities: JsonValue::empty_object(),
            subscription_id: None,
            poll_sequence: 1,
            mcp_attach: None,
            recovery_entries: Vec::new(),
            preview_generations: BTreeMap::new(),
            canvas_generations: BTreeMap::new(),
            last_autosave_ms,
            autosave_in_progress: false,
        };
        desktop.refresh_capabilities();
        desktop.ensure_subscription();
        desktop
    }

    /// Access to the embedded Application API (tests/diagnostics).
    pub fn app(&self) -> &PixoraApp {
        &self.app
    }

    /// Mutable access to the embedded Application API (tests/embedded MCP bridge).
    pub fn app_mut(&mut self) -> &mut PixoraApp {
        &mut self.app
    }

    /// UI principal (user principal with `lease:revoke`).
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// UI store snapshot.
    pub fn state(&self) -> &UiState {
        &self.state
    }

    /// Client tile cache (tests/benchmarks).
    pub fn cache(&self) -> &TileCache {
        &self.cache
    }

    /// Replaces the log level (tests).
    pub fn with_log_level(mut self, level: LogLevel) -> Self {
        self.logger = Logger::new(StderrLogSink, level);
        self
    }

    /// Records the published attached AppHost endpoint metadata shown in Settings.
    pub fn set_mcp_attach_info(&mut self, info: Option<JsonValue>) {
        self.mcp_attach = info;
    }

    /// Enables the AppHost crash-recovery journal in `dir` and loads existing entries.
    pub fn enable_recovery_journal(&mut self, dir: impl Into<PathBuf>) -> Result<(), UiError> {
        if let Err(error) = self.app.enable_recovery_journal(dir) {
            let mut ui = UiError::new(error.code.as_str(), error.message.clone());
            if let Some(details) = error.details.clone() {
                ui = ui.with_details(details);
            }
            if error.retryable {
                ui = ui.retryable();
            }
            return Err(self.fail(ui));
        }
        self.refresh_recovery_entries();
        Ok(())
    }

    /// Whether the crash-recovery journal is enabled on the embedded AppHost.
    pub fn recovery_enabled(&self) -> bool {
        self.app.recovery_journal_dir().is_some()
    }

    fn refresh_recovery_entries(&mut self) {
        if !self.recovery_enabled() {
            self.recovery_entries.clear();
            return;
        }
        if let Ok(data) = self.api("recovery_list", JsonValue::empty_object()) {
            if let Some(entries) = data.get("entries").and_then(JsonValue::as_array) {
                self.recovery_entries = entries.to_vec();
            }
        }
    }

    /// Lists crash-recovery journal entries from the AppHost.
    pub fn recovery_list(&mut self) -> Result<JsonValue, UiError> {
        let data = self
            .api(
                "recovery_list",
                json_obj(vec![("limit", self.page_limit().min(50).into())]),
            )
            .map_err(|error| self.fail(error))?;
        if let Some(entries) = data.get("entries").and_then(JsonValue::as_array) {
            self.recovery_entries = entries.to_vec();
        }
        Ok(data)
    }

    /// Restores a recovery journal entry (latest or an archived historical
    /// revision) into a fresh unsaved document tab.
    pub fn recovery_restore(&mut self, entry_id: &str, revision: Option<i64>) -> Result<String, UiError> {
        let mut params = vec![("entry_id", entry_id.to_string().into())];
        if let Some(revision) = revision {
            params.push(("revision", revision.into()));
        }
        let data = self
            .api("recovery_restore", json_obj(params))
            .map_err(|error| self.fail(error))?;
        let doc_id = s_at(&data, "document_id")
            .ok_or_else(|| {
                self.fail(UiError::new(
                    "INTERNAL_ERROR",
                    "recovery_restore returned no document_id",
                ))
            })?
            .to_string();
        let _ = self.api(
            "set_active_document",
            json_obj(vec![("document_id", doc_id.clone().into())]),
        );
        self.state.active_document_id = Some(doc_id.clone());
        self.load_document(&doc_id).map_err(|error| self.fail(error))?;
        let _ = self.poll();
        Ok(doc_id)
    }

    /// Discards a recovery journal entry (or a single archived revision)
    /// without restoring it.
    pub fn recovery_discard(&mut self, entry_id: &str, revision: Option<i64>) -> Result<(), UiError> {
        let mut params = vec![("entry_id", entry_id.to_string().into())];
        if let Some(revision) = revision {
            params.push(("revision", revision.into()));
        }
        self.api("recovery_discard", json_obj(params))
            .map_err(|error| self.fail(error))?;
        self.refresh_recovery_entries();
        Ok(())
    }

    fn log(&self, level: LogLevel, message: &str, fields: Vec<(&str, JsonValue)>) {
        self.logger
            .log(level, "pixora-desktop", message, now_log_fields(fields));
    }

    fn options(&self) -> CallOptions {
        let mut options = CallOptions::new(self.principal.clone());
        options.origin = OriginMeta {
            agent: Some(ORIGIN_AGENT.into()),
            task_id: None,
            correlation_id: Some(format!("ui:{}", self.poll_sequence)),
        };
        options
    }

    fn refresh_capabilities(&mut self) {
        if let Ok(data) = self.api("get_capabilities", JsonValue::empty_object()) {
            self.capabilities = data;
            if let Some(policy) = s_at(&self.capabilities, "confirmation_policy") {
                self.state.settings.mcp_confirmation_policy = policy.to_string();
            }
        }
    }

    fn ensure_subscription(&mut self) {
        if self.subscription_id.is_some() {
            return;
        }
        let params = json_obj(vec![(
            "filter",
            json_obj(vec![
                ("include_tasks", true.into()),
                ("include_workspace", true.into()),
            ]),
        )]);
        if let Ok(data) = self.api("subscribe", params) {
            if let Some(id) = data.get("subscription_id").and_then(JsonValue::as_str) {
                self.subscription_id = Some(id.to_string());
            }
        }
    }

    /// Executes one Application API operation and returns its `data` or a
    /// structured `UiError`. Increments UI query counters.
    pub fn api(&mut self, operation: &str, params: JsonValue) -> Result<JsonValue, UiError> {
        self.state.counters.record(operation);
        let options = self.options();
        let envelope = self.app.execute(operation, params, &options);
        let ok = envelope.get("ok").and_then(JsonValue::as_bool) == Some(true);
        if ok {
            Ok(envelope.get("data").cloned().unwrap_or(JsonValue::Null))
        } else {
            let error = envelope
                .get("error")
                .map(UiError::from_api_error)
                .unwrap_or_else(|| UiError::new("INTERNAL_ERROR", "Malformed API error envelope"));
            Err(error)
        }
    }

    fn finish_api_envelope(&mut self, envelope: &JsonValue) -> Result<JsonValue, UiError> {
        let ok = envelope.get("ok").and_then(JsonValue::as_bool) == Some(true);
        if ok {
            Ok(envelope.get("data").cloned().unwrap_or(JsonValue::Null))
        } else {
            let error = envelope
                .get("error")
                .map(UiError::from_api_error)
                .unwrap_or_else(|| UiError::new("INTERNAL_ERROR", "Malformed API error envelope"));
            Err(self.fail(error))
        }
    }

    fn next_preview_generation(&mut self, kind: UiPreviewKind, document_id: &str) -> (u64, Arc<AtomicU64>) {
        let counter = Arc::clone(
            self.preview_generations
                .entry((kind.tag(), document_id.to_string()))
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        );
        let generation = counter.fetch_add(1, Ordering::SeqCst) + 1;
        (generation, counter)
    }

    fn next_canvas_generation(
        &mut self,
        target: CanvasRenderTarget,
        document_id: &str,
    ) -> (u64, Arc<AtomicU64>) {
        let counter = Arc::clone(
            self.canvas_generations
                .entry((target.tag(), document_id.to_string()))
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        );
        let generation = counter.fetch_add(1, Ordering::SeqCst) + 1;
        (generation, counter)
    }

    fn prepare_ui_preview(
        &mut self,
        kind: UiPreviewKind,
        document_id: &str,
        api_params: JsonValue,
        transaction_id: Option<String>,
    ) -> PreparedUiPreview {
        self.state.counters.record("get_document_preview");
        let options = self.options();
        let (generation, generation_counter) = self.next_preview_generation(kind, document_id);
        let prepared = self
            .app
            .prepare_operation("get_document_preview", api_params, &options);
        PreparedUiPreview {
            kind,
            document_id: document_id.to_string(),
            transaction_id,
            generation,
            generation_counter,
            prepared,
        }
    }

    fn prepare_export_preview_for(&mut self, doc_id: &str, params: &JsonValue) -> PreparedUiPreview {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        self.prepare_ui_preview(UiPreviewKind::Export, doc_id, api_params, None)
    }

    /// Phase A for the export preview web endpoint (`document/export_preview`):
    /// resolves the document and captures an immutable preview snapshot under
    /// the controller lock.
    pub fn prepare_export_preview(
        &mut self,
        command_params: &JsonValue,
    ) -> Result<PreparedUiPreview, UiError> {
        let doc_id = self.require_doc_from_params(command_params)?;
        let preview_params = command_params
            .get("params")
            .cloned()
            .unwrap_or_else(JsonValue::empty_object);
        Ok(self.prepare_export_preview_for(&doc_id, &preview_params))
    }

    fn prepare_staged_preview_for(&mut self, doc_id: &str) -> Result<PreparedUiPreview, UiError> {
        if self.state.find_tab(doc_id).is_none() {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        }
        let lease = self.state.find_tab(doc_id).map(|tab| {
            (
                tab.lease_transaction_id().map(str::to_string),
                tab.context_id.clone(),
            )
        });
        let Some((Some(tx_id), context_id)) = lease else {
            return Err(self.fail(UiError::new("CONFLICT", "No active AI transaction")));
        };
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("transaction_id", tx_id.clone().into()),
            ("include_staged", true.into()),
            ("target", "document".into()),
            ("scale", 1.into()),
            ("max_width", 256.into()),
            ("max_height", 256.into()),
        ]);
        if let Some(context_id) = context_id {
            params.insert("context_id", JsonValue::from(context_id));
        }
        Ok(self.prepare_ui_preview(UiPreviewKind::Staged, doc_id, params, Some(tx_id)))
    }

    /// Phase A for the AI staged preview web endpoint (`ai/staged_preview`):
    /// resolves the active AI transaction and captures its staged overlay
    /// snapshot under the controller lock.
    pub fn prepare_staged_preview(
        &mut self,
        command_params: &JsonValue,
    ) -> Result<PreparedUiPreview, UiError> {
        let doc_id = self.require_doc_from_params(command_params)?;
        self.prepare_staged_preview_for(&doc_id)
    }

    /// Phase C for a Desktop UI preview: stores the preview artifact, updates
    /// the AI staged summary and builds the web endpoint payload.
    ///
    /// Superseded requests (a newer preview for the same kind/document was
    /// prepared) or staged previews whose AI lease no longer matches discard
    /// their Phase B outcome, finish as `CANCELLED` (no artifact/event) and
    /// return `{superseded: true, preview_png_base64: null, ...}`.
    pub fn finish_ui_preview(
        &mut self,
        pending: PreparedUiPreview,
        outcome: PreparedOutcome,
    ) -> Result<JsonValue, UiError> {
        let PreparedUiPreview {
            kind,
            document_id,
            transaction_id,
            generation,
            generation_counter,
            prepared,
        } = pending;
        let current = generation_counter.load(Ordering::SeqCst) == generation;
        let staged_lease_matches = kind != UiPreviewKind::Staged
            || transaction_id.as_deref().is_some_and(|tx| {
                self.state
                    .find_tab(&document_id)
                    .and_then(|tab| tab.lease_transaction_id())
                    == Some(tx)
            });
        if !current || !staged_lease_matches {
            let _ = self.app.finish_operation(prepared, cancelled_preview_outcome());
            return Ok(superseded_preview_response(kind, transaction_id.as_deref()));
        }
        let envelope = self.app.finish_operation(prepared, outcome);
        let data = self.finish_api_envelope(&envelope)?;
        match kind {
            UiPreviewKind::Export => {
                let png = at(&data, "preview.bytes_base64")
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
                let mut summary = data;
                if let Some(preview) = summary
                    .as_object_mut()
                    .and_then(|map| map.get_mut("preview"))
                    .and_then(JsonValue::as_object_mut)
                {
                    preview.remove("bytes_base64");
                }
                Ok(json_obj(vec![
                    (
                        "preview_png_base64",
                        png.map(JsonValue::String).unwrap_or(JsonValue::Null),
                    ),
                    ("data", summary),
                ]))
            }
            UiPreviewKind::Staged => {
                let png = at(&data, "preview.bytes_base64")
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
                if let Some(tab) = self.state.find_tab_mut(&document_id) {
                    let mut summary = data;
                    if let Some(preview) = summary
                        .as_object_mut()
                        .and_then(|map| map.get_mut("preview"))
                        .and_then(JsonValue::as_object_mut)
                    {
                        preview.remove("bytes_base64");
                    }
                    tab.staged_preview = Some(summary);
                }
                Ok(json_obj(vec![
                    (
                        "preview_png_base64",
                        png.map(JsonValue::String).unwrap_or(JsonValue::Null),
                    ),
                    (
                        "transaction_id",
                        transaction_id.map(JsonValue::String).unwrap_or(JsonValue::Null),
                    ),
                ]))
            }
        }
    }

    fn fail(&mut self, error: UiError) -> UiError {
        self.state.push_error(&error);
        error
    }

    fn page_limit(&self) -> i64 {
        i64::from(self.app.policy().limits.max_page_size.max(1))
    }

    fn doc_params(&self, doc_id: &str) -> JsonValue {
        json_obj(vec![("document_id", doc_id.to_string().into())])
    }

    fn context_params(&self, doc_id: &str) -> JsonValue {
        let mut params = self.doc_params(doc_id);
        if let Some(context_id) = self.state.find_tab(doc_id).and_then(|tab| tab.context_id.clone()) {
            params.insert("context_id", JsonValue::from(context_id));
        }
        params
    }

    // ------------------------------------------------------------------
    // Document lifecycle and cache synchronization
    // ------------------------------------------------------------------

    fn capture_context(&mut self, doc_id: &str, context: JsonValue) {
        let context_id = context
            .get("context_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let Some(tab) = self.state.find_tab_mut(doc_id) else {
            return;
        };
        tab.context = context;
        if let Some(context_id) = context_id {
            tab.context_id = Some(context_id);
        }
    }

    /// Loads (or reloads) all UI caches of one document from the API.
    pub fn load_document(&mut self, doc_id: &str) -> Result<(), UiError> {
        let base = self.doc_params(doc_id);
        let info = self.api("get_document_info", base.clone())?;
        let context = self
            .api("get_context", base.clone())
            .unwrap_or(JsonValue::empty_object());
        let context_id = context
            .get("context_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let page = self.page_limit();
        let mut layer_params = base.clone();
        layer_params.insert("include_hidden", JsonValue::from(true));
        layer_params.insert("limit", JsonValue::from(page));
        layer_params.insert("depth", JsonValue::Int(-1));
        let layers = self.api("get_layers", layer_params)?;
        let mut timeline_params = base.clone();
        timeline_params.insert("frame_from", JsonValue::from(0));
        timeline_params.insert("frame_limit", JsonValue::from(page));
        timeline_params.insert("include_cels", JsonValue::from(true));
        timeline_params.insert("layer_limit", JsonValue::from(page));
        let timeline = self.api("get_timeline", timeline_params)?;
        let selection = self.api("get_selection", base.clone())?;
        let mut history_params = base.clone();
        history_params.insert("limit", JsonValue::from(page.min(30)));
        let history = self
            .api("get_history", history_params)
            .unwrap_or(JsonValue::empty_object());
        let mut palette_params = base.clone();
        if let Some(context_id) = &context_id {
            palette_params.insert("context_id", JsonValue::from(context_id.clone()));
        }
        let palette = match self.api("get_palette", palette_params) {
            Ok(data) => Some(data),
            Err(error) if error.code == "PALETTE_NOT_FOUND" => None,
            Err(error) => return Err(error),
        };
        let playback = if let Some(context_id) = &context_id {
            self.api(
                "get_playback_state",
                json_obj(vec![
                    ("document_id", doc_id.to_string().into()),
                    ("context_id", context_id.clone().into()),
                ]),
            )
            .unwrap_or(JsonValue::empty_object())
        } else {
            JsonValue::empty_object()
        };
        if self.state.find_tab(doc_id).is_none() {
            let mut tab = DocumentTab::new(doc_id);
            tab.view.grid_visible = self.state.settings.show_grid;
            tab.view.onion_enabled = self.state.settings.onion_enabled;
            self.state.tabs.push(tab);
        }
        let refreshed_at = self.app.now_ms();
        let tab = self.state.find_tab_mut(doc_id).expect("tab inserted above");
        tab.info = info;
        tab.context = context;
        if let Some(context_id) = context_id {
            tab.context_id = Some(context_id);
        }
        tab.layers = layers;
        tab.timeline = timeline;
        tab.palette = palette;
        tab.selection = selection;
        tab.history = history;
        tab.playback = playback;
        tab.tiles_valid = false;
        tab.refreshed_at_ms = refreshed_at;
        self.state.counters.full_reloads += 1;
        Ok(())
    }

    fn refresh_info(&mut self, doc_id: &str) -> Result<bool, UiError> {
        let info = match self.api("get_document_info", self.doc_params(doc_id)) {
            Ok(info) => info,
            Err(error) if matches!(error.code.as_str(), "DOCUMENT_NOT_FOUND") => {
                self.state.remove_tab(doc_id);
                self.cache.invalidate_document(doc_id);
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let context = self
            .api("get_context", self.doc_params(doc_id))
            .unwrap_or(JsonValue::empty_object());
        let Some(tab) = self.state.find_tab_mut(doc_id) else {
            return Ok(false);
        };
        tab.info = info;
        if let Some(context_id) = context.get("context_id").and_then(JsonValue::as_str) {
            tab.context_id = Some(context_id.to_string());
        }
        if context.as_object().is_some_and(|map| !map.is_empty()) {
            tab.context = context;
        }
        tab.refreshed_at_ms = self.app.now_ms();
        Ok(true)
    }

    fn refresh_palette(&mut self, doc_id: &str) {
        let params = self.context_params(doc_id);
        let palette = match self.api("get_palette", params) {
            Ok(data) => Some(data),
            Err(error) if error.code == "PALETTE_NOT_FOUND" => None,
            Err(_) => return,
        };
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.palette = palette;
        }
    }

    fn refresh_tasks(&mut self) {
        let limit = self.page_limit().min(50);
        if let Ok(data) = self.api("list_tasks", json_obj(vec![("limit", limit.into())])) {
            if let Some(tasks) = data.get("tasks").and_then(JsonValue::as_array) {
                self.state.ai.tasks = tasks.to_vec();
            }
        }
    }

    fn refresh_playback(&mut self, doc_id: &str) {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return;
        };
        let Some(context_id) = tab.context_id.clone() else {
            return;
        };
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("context_id", context_id.into()),
        ]);
        if let Ok(playback) = self.api("get_playback_state", params) {
            let frame_changed = playback
                .get("events")
                .and_then(JsonValue::as_array)
                .is_some_and(|events| {
                    events
                        .iter()
                        .any(|e| e.get("type").and_then(JsonValue::as_str) == Some("frame_changed"))
                });
            let mut new_frame_id = None;
            if frame_changed {
                new_frame_id = playback
                    .get("playback")
                    .and_then(|p| p.get("current_frame_id"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
            }
            if let Some(tab) = self.state.find_tab_mut(doc_id) {
                tab.playback = playback;
                if let Some(frame_id) = new_frame_id {
                    if let Some(context_obj) = tab
                        .context
                        .as_object_mut()
                        .and_then(|map| map.get_mut("context"))
                        .and_then(JsonValue::as_object_mut)
                    {
                        context_obj.insert(
                            "active_frame_id".to_string(),
                            JsonValue::String(frame_id.to_string()),
                        );
                    }
                }
            }
        }
    }

    fn update_ai_recent_actions(&mut self, doc_id: &str) {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return;
        };
        let entries = tab
            .history
            .get("entries")
            .and_then(JsonValue::as_array)
            .map(|items| items.to_vec())
            .unwrap_or_default();
        let actions: Vec<JsonValue> = entries
            .into_iter()
            .filter(|entry| s_at(entry, "origin.kind") == Some("mcp"))
            .collect();
        self.state.ai.recent_actions = actions;
    }

    /// Polls the AppHost event subscription and tasks/playback state.
    pub fn poll(&mut self) -> Result<JsonValue, UiError> {
        self.ensure_subscription();
        let mut processed = 0usize;
        let mut resync = false;
        if let Some(subscription_id) = self.subscription_id.clone() {
            let limit = self.page_limit().min(100);
            let params = json_obj(vec![
                ("subscription_id", subscription_id.into()),
                ("limit", limit.into()),
            ]);
            match self.api("poll_events", params) {
                Ok(batch) => {
                    resync = batch
                        .get("resync_required")
                        .and_then(JsonValue::as_bool)
                        .unwrap_or(false);
                    let events = batch
                        .get("events")
                        .and_then(JsonValue::as_array)
                        .map(|items| items.to_vec())
                        .unwrap_or_default();
                    if resync {
                        let ids: Vec<String> = self.state.tabs.iter().map(|tab| tab.id.clone()).collect();
                        for doc_id in ids {
                            let _ = self.load_document(&doc_id);
                        }
                        self.state.counters.full_reloads += 1;
                    } else {
                        for event in events {
                            processed += 1;
                            self.state.counters.events_processed += 1;
                            self.apply_event(&event);
                        }
                    }
                }
                Err(error) if error.code == "SUBSCRIPTION_NOT_FOUND" => {
                    self.subscription_id = None;
                    self.ensure_subscription();
                }
                Err(_) => {}
            }
        }
        self.refresh_tasks();
        let active_ids: Vec<String> = self
            .state
            .tabs
            .iter()
            .filter(|tab| b_at(&tab.playback, "playback.status") == Some(true))
            .map(|tab| tab.id.clone())
            .collect();
        // Refresh the active tab playback always (one get_playback_state call)
        // and any tab currently playing.
        let mut to_refresh: Vec<String> = Vec::new();
        if let Some(active) = self.state.active_document_id.clone() {
            to_refresh.push(active);
        }
        for id in active_ids {
            if !to_refresh.contains(&id) {
                to_refresh.push(id);
            }
        }
        for doc_id in to_refresh {
            self.refresh_playback(&doc_id);
        }
        if self.recovery_enabled() {
            self.refresh_recovery_entries();
        }
        self.maybe_autosave();
        self.poll_sequence += 1;
        Ok(json_obj(vec![
            ("processed", (processed as i64).into()),
            ("resync", resync.into()),
        ]))
    }

    fn apply_event(&mut self, event: &JsonValue) {
        let event_type = event.get("type").and_then(JsonValue::as_str).unwrap_or("");
        let doc_id = event
            .get("document_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        match event_type {
            "DocumentCommitted" | "UndoRedoApplied" => {
                if let Some(doc_id) = doc_id {
                    let dirty = event.get("data").and_then(|data| data.get("dirty")).cloned();
                    let _ = self.refresh_after_commit(&doc_id, dirty.as_ref(), true);
                }
            }
            "DocumentSaved" => {
                if let Some(doc_id) = doc_id {
                    let _ = self.refresh_info(&doc_id);
                }
            }
            "DocumentCreated" | "DocumentOpened" => {
                if let Some(doc_id) = doc_id {
                    if self.state.find_tab(&doc_id).is_none() {
                        if self.load_document(&doc_id).is_ok() && self.state.active_document_id.is_none() {
                            self.state.active_document_id = Some(doc_id.clone());
                        }
                    } else {
                        let _ = self.refresh_info(&doc_id);
                    }
                } else {
                    let _ = self.poll_workspace_tabs();
                }
            }
            "DocumentClosed" => {
                if let Some(doc_id) = doc_id {
                    self.state.remove_tab(&doc_id);
                    self.cache.invalidate_document(&doc_id);
                } else if let Ok(ws) = self.api("get_workspace_state", JsonValue::empty_object()) {
                    self.sync_workspace_tabs(&ws);
                }
            }
            "TransactionCommitted" => {
                if let Some(doc_id) = doc_id {
                    let revision = event.get("revision").and_then(JsonValue::as_i64);
                    let already = self
                        .state
                        .find_tab(&doc_id)
                        .is_some_and(|tab| revision.is_some_and(|rev| tab.revision() >= rev));
                    if !already {
                        let dirty = event.get("data").and_then(|data| data.get("dirty")).cloned();
                        if dirty.is_some() {
                            let _ = self.refresh_after_commit(&doc_id, dirty.as_ref(), false);
                        } else {
                            // `TransactionCommitted` carries no dirty summary; the
                            // following `DocumentCommitted` event performs the
                            // incremental panel refresh. Refresh document info only.
                            let _ = self.refresh_info(&doc_id);
                            if let Some(tab) = self.state.find_tab_mut(&doc_id) {
                                tab.tiles_valid = false;
                            }
                        }
                    }
                    self.reset_ai_staged_if_released(&doc_id);
                    self.update_ai_recent_actions(&doc_id);
                }
            }
            "TransactionStaged" => {
                self.state.ai.staged_operation_count += 1;
                self.state.ai.last_staged_operation = event
                    .get("data")
                    .and_then(|data| data.get("operation"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
                if let Some(doc_id) = doc_id {
                    let _ = self.refresh_info(&doc_id);
                    if let Some(tab) = self.state.find_tab_mut(&doc_id) {
                        tab.staged_preview = None;
                        tab.tiles_valid = false;
                    }
                }
            }
            "TransactionStarted" | "DocumentLeaseChanged" => {
                if let Some(doc_id) = doc_id {
                    let _ = self.refresh_info(&doc_id);
                    if let Some(tab) = self.state.find_tab_mut(&doc_id) {
                        tab.tiles_valid = false;
                    }
                    self.reset_ai_staged_if_released(&doc_id);
                }
            }
            "TransactionRolledBack" | "TransactionLeaseRevoked" | "TransactionExpired" => {
                if let Some(doc_id) = doc_id {
                    let _ = self.refresh_info(&doc_id);
                    if let Some(tab) = self.state.find_tab_mut(&doc_id) {
                        tab.staged_preview = None;
                        tab.view.staged_preview = true;
                        tab.tiles_valid = false;
                    }
                    self.state.ai.staged_operation_count = 0;
                    self.state.ai.last_staged_operation = None;
                }
            }
            "TaskStarted" | "TaskProgress" | "TaskCompleted" | "TaskFailed" | "TaskCancelled"
            | "TaskQueued" | "TaskFinished" => {
                if matches!(event_type, "TaskFailed" | "TaskCancelled") {
                    let data = event.get("data").cloned().unwrap_or(JsonValue::Null);
                    self.state.ai.errors.push(json_obj(vec![
                        ("type", event_type.to_string().into()),
                        (
                            "task_id",
                            event.get("task_id").cloned().unwrap_or(JsonValue::Null),
                        ),
                        ("data", data),
                    ]));
                    let overflow = self.state.ai.errors.len().saturating_sub(20);
                    if overflow > 0 {
                        self.state.ai.errors.drain(0..overflow);
                    }
                }
                self.refresh_tasks();
            }
            "WorkspaceChanged" => {
                if let Some(reason) = event
                    .get("data")
                    .and_then(|data| data.get("reason"))
                    .and_then(JsonValue::as_str)
                {
                    if reason == "active_document_changed" {
                        if let Some(doc_id) = doc_id {
                            if self.state.find_tab(&doc_id).is_some() {
                                self.state.active_document_id = Some(doc_id);
                            }
                        }
                    }
                }
                let active = self
                    .state
                    .active_tab()
                    .map(|tab| tab.id.clone())
                    .unwrap_or_default();
                if let Ok(ws) = self.api("get_workspace_state", JsonValue::empty_object()) {
                    self.sync_workspace_tabs(&ws);
                    if !active.is_empty() && self.state.find_tab(&active).is_some() {
                        self.state.active_document_id = Some(active);
                    }
                }
            }
            _ => {}
        }
    }

    fn reset_ai_staged_if_released(&mut self, doc_id: &str) {
        let released = self.state.find_tab(doc_id).is_some_and(|tab| !tab.has_ai_lease());
        if released {
            if let Some(tab) = self.state.find_tab_mut(doc_id) {
                tab.staged_preview = None;
            }
            self.state.ai.staged_operation_count = 0;
            self.state.ai.last_staged_operation = None;
        }
    }

    fn sync_workspace_tabs(&mut self, workspace: &JsonValue) {
        let Some(documents) = workspace.get("documents").and_then(JsonValue::as_array) else {
            return;
        };
        let opened: Vec<String> = documents
            .iter()
            .filter_map(|doc| {
                doc.get("document_id")
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
            })
            .collect();
        let stale: Vec<String> = self
            .state
            .tabs
            .iter()
            .filter(|tab| !opened.contains(&tab.id))
            .map(|tab| tab.id.clone())
            .collect();
        for id in stale {
            self.state.remove_tab(&id);
            self.cache.invalidate_document(&id);
        }
        for doc_id in opened {
            if self.state.find_tab(&doc_id).is_none() {
                let _ = self.load_document(&doc_id);
            }
        }
        if let Some(active) = workspace
            .get("active_document_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string)
        {
            if self.state.find_tab(&active).is_some() {
                self.state.active_document_id = Some(active);
            } else {
                self.state.active_document_id = self.state.tabs.first().map(|tab| tab.id.clone());
            }
        }
    }

    fn poll_workspace_tabs(&mut self) -> Result<(), UiError> {
        let ws = self.api("get_workspace_state", JsonValue::empty_object())?;
        self.sync_workspace_tabs(&ws);
        Ok(())
    }

    fn invalidate_after_dirty(&mut self, doc_id: &str, dirty: Option<&JsonValue>) {
        let Some(dirty) = dirty else {
            self.cache.invalidate_document(doc_id);
            return;
        };
        let structure = b_at(dirty, "structure_changed").unwrap_or(false);
        let palette_changed = b_at(dirty, "palette_changed").unwrap_or(false);
        if structure || palette_changed {
            self.cache.invalidate_document(doc_id);
            return;
        }
        let frames: Vec<String> = dirty
            .get("frames")
            .and_then(JsonValue::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(region_value) = dirty.get("dirty_region") {
            if let Some(region) = CanvasRect::from_json(region_value) {
                self.cache.invalidate_region(doc_id, &frames, region);
                return;
            }
        }
        if !frames.is_empty() {
            for frame in &frames {
                self.cache.invalidate_frame(doc_id, Some(frame));
            }
        }
    }

    fn refresh_after_commit(
        &mut self,
        doc_id: &str,
        dirty: Option<&JsonValue>,
        full_history: bool,
    ) -> Result<(), UiError> {
        self.state.counters.incremental_refreshes += 1;
        self.invalidate_after_dirty(doc_id, dirty);
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.tiles_valid = false;
        }
        let info = self.api("get_document_info", self.doc_params(doc_id))?;
        let structure = dirty.and_then(|d| b_at(d, "structure_changed")).unwrap_or(true);
        let palette_changed = dirty.and_then(|d| b_at(d, "palette_changed")).unwrap_or(false);
        let selection_changed = dirty.and_then(|d| b_at(d, "selection_changed")).unwrap_or(false);
        // Layer metadata/tag commits are not flagged as structure changes in
        // the API dirty summary (e.g. RenameLayer carries no ids). They have no
        // pixel region and no frame/layer ids, so refresh both panels then.
        let dirty_ids = |key: &str| {
            dirty
                .and_then(|d| d.get(key))
                .and_then(JsonValue::as_array)
                .is_some_and(|items| !items.is_empty())
        };
        let has_region = dirty
            .and_then(|d| d.get("dirty_region"))
            .is_some_and(|v| !v.is_null());
        let metadata_only = !structure
            && !palette_changed
            && !selection_changed
            && dirty.is_some_and(|_| !has_region && !dirty_ids("frames") && !dirty_ids("layers"));
        let layers_changed = structure || metadata_only || (!has_region && dirty_ids("layers"));
        let timeline_changed =
            structure || metadata_only || (!has_region && (dirty_ids("layers") || dirty_ids("frames")));
        let context = if structure {
            self.api("get_context", self.doc_params(doc_id))
                .unwrap_or(JsonValue::empty_object())
        } else {
            JsonValue::empty_object()
        };
        let page = self.page_limit();
        let layers = if layers_changed {
            Some(self.api("get_layers", {
                let mut p = self.context_params(doc_id);
                p.insert("include_hidden", JsonValue::from(true));
                p.insert("limit", JsonValue::from(page));
                p.insert("depth", JsonValue::Int(-1));
                p
            })?)
        } else {
            None
        };
        let timeline = if timeline_changed {
            Some(self.api("get_timeline", {
                let mut p = self.context_params(doc_id);
                p.insert("frame_from", JsonValue::from(0));
                p.insert("frame_limit", JsonValue::from(page));
                p.insert("include_cels", JsonValue::from(true));
                p.insert("layer_limit", JsonValue::from(page));
                p
            })?)
        } else {
            None
        };
        let selection = if selection_changed {
            Some(self.api("get_selection", self.context_params(doc_id))?)
        } else {
            None
        };
        let palette = if palette_changed {
            match self.api("get_palette", self.context_params(doc_id)) {
                Ok(data) => Some(Some(data)),
                Err(error) if error.code == "PALETTE_NOT_FOUND" => Some(None),
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let history = if full_history {
            let mut params = self.doc_params(doc_id);
            params.insert("limit", JsonValue::from(page.min(30)));
            self.api("get_history", params).ok()
        } else {
            None
        };
        let Some(tab) = self.state.find_tab_mut(doc_id) else {
            return Ok(());
        };
        tab.info = info;
        if context.as_object().is_some_and(|map| !map.is_empty()) {
            if let Some(context_id) = context.get("context_id").and_then(JsonValue::as_str) {
                tab.context_id = Some(context_id.to_string());
            }
            tab.context = context;
        }
        if let Some(layers) = layers {
            tab.layers = layers;
        }
        if let Some(timeline) = timeline {
            tab.timeline = timeline;
        }
        if let Some(selection) = selection {
            tab.selection = selection;
        }
        if let Some(palette) = palette {
            tab.palette = palette;
        }
        if let Some(history) = history {
            tab.history = history;
        }
        tab.refreshed_at_ms = self.app.now_ms();
        self.update_ai_recent_actions(doc_id);
        Ok(())
    }

    /// Creates a document from UI parameters and activates it.
    pub fn create_document(&mut self, params: &JsonValue) -> Result<String, UiError> {
        let width = param_i64(params, "width").unwrap_or(64);
        let height = param_i64(params, "height").unwrap_or(64);
        let color_mode = param_str(params, "color_mode").unwrap_or("rgba");
        if !matches!(color_mode, "rgba" | "indexed" | "grayscale") {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Invalid color_mode")));
        }
        let mut api_params = json_obj(vec![
            ("width", width.into()),
            ("height", height.into()),
            ("color_mode", color_mode.to_string().into()),
        ]);
        if let Some(name) = param_str(params, "name").filter(|name| !name.trim().is_empty()) {
            api_params.insert("name", JsonValue::from(name.to_string()));
        }
        if let Some(background) = params.get("background").filter(|value| !value.is_null()) {
            api_params.insert("background", background.clone());
        }
        if let Some(duration) = param_i64(params, "duration_ms") {
            api_params.insert("duration_ms", JsonValue::from(duration));
        }
        if let Some(entries) = params.get("palette_entries").filter(|value| !value.is_null()) {
            let mut palette = json_obj(vec![("entries", entries.clone())]);
            if let Some(transparent) = param_i64(params, "transparent_index") {
                palette.insert("transparent_index", JsonValue::from(transparent));
            }
            if let Some(name) = param_str(params, "palette_name") {
                palette.insert("name", JsonValue::from(name.to_string()));
            }
            api_params.insert("initial_palette", palette);
        }
        let data = self
            .api("create_document", api_params)
            .map_err(|e| self.fail(e))?;
        let doc_id = s_at(&data, "document_id")
            .ok_or_else(|| self.fail(UiError::new("INTERNAL_ERROR", "create_document returned no id")))?
            .to_string();
        let activate = json_obj(vec![("document_id", doc_id.clone().into())]);
        let _ = self.api("set_active_document", activate);
        self.load_document(&doc_id).map_err(|e| self.fail(e))?;
        self.state.active_document_id = Some(doc_id.clone());
        let _ = self.poll();
        Ok(doc_id)
    }

    /// Opens a workspace file as a new document and activates it.
    pub fn open_document(&mut self, params: &JsonValue) -> Result<String, UiError> {
        let path = req_str(params, "path")?.to_string();
        let mut api_params = json_obj(vec![("path", path.into())]);
        if let Some(root_id) = param_str(params, "root_id") {
            api_params.insert("root_id", JsonValue::from(root_id.to_string()));
        }
        if let Some(format) = param_str(params, "format") {
            api_params.insert("format", JsonValue::from(format.to_string()));
        }
        if let Some(options) = params.get("options").filter(|value| !value.is_null()) {
            api_params.insert("options", options.clone());
        }
        let data = self.api("open_document", api_params).map_err(|e| self.fail(e))?;
        let doc_id = s_at(&data, "document_id")
            .ok_or_else(|| self.fail(UiError::new("INTERNAL_ERROR", "open_document returned no id")))?
            .to_string();
        let _ = self.api(
            "set_active_document",
            json_obj(vec![("document_id", doc_id.clone().into())]),
        );
        self.state.active_document_id = Some(doc_id.clone());
        if self.state.find_tab(&doc_id).is_none() {
            self.load_document(&doc_id).map_err(|e| self.fail(e))?;
        } else {
            let _ = self.load_document(&doc_id);
        }
        let opened_root = param_str(params, "root_id").map(str::to_string).or_else(|| {
            self.state
                .settings
                .workspace_roots
                .first()
                .map(|root| root.root_id.clone())
        });
        if let Some(tab) = self.state.find_tab_mut(&doc_id) {
            tab.source_root_id = opened_root;
        }
        let _ = self.poll();
        Ok(doc_id)
    }

    /// Saves every modified document that already has a disk path, best-effort.
    /// Returns the number of documents written. Documents without a save path
    /// are skipped; failures are left to the normal error/recovery paths.
    pub fn autosave_now(&mut self) -> usize {
        if self.autosave_in_progress {
            return 0;
        }
        let targets: Vec<(String, Option<String>)> = self
            .state
            .tabs
            .iter()
            .filter(|tab| tab.is_modified())
            .filter_map(|tab| {
                let source_path = s_at(&tab.info, "source_path")?;
                if source_path.is_empty() {
                    return None;
                }
                Some((tab.id.clone(), tab.source_root_id.clone()))
            })
            .collect();
        if targets.is_empty() {
            return 0;
        }
        self.autosave_in_progress = true;
        let mut written = 0usize;
        for (doc_id, root_id) in targets {
            if self
                .save_document_in_root(&doc_id, None, true, root_id.as_deref())
                .is_ok()
            {
                written += 1;
            }
        }
        self.autosave_in_progress = false;
        written
    }

    fn maybe_autosave(&mut self) {
        if !self.state.settings.autosave_enabled || self.autosave_in_progress {
            return;
        }
        let interval_ms = (self.state.settings.autosave_interval_secs.max(5) as u64) * 1000;
        let now = self.app.now_ms();
        if now.saturating_sub(self.last_autosave_ms) < interval_ms {
            return;
        }
        self.last_autosave_ms = now;
        let _ = self.autosave_now();
    }

    /// Saves a document to its current or a new relative path.
    pub fn save_document(
        &mut self,
        doc_id: &str,
        path: Option<&str>,
        overwrite: bool,
    ) -> Result<JsonValue, UiError> {
        self.save_document_in_root(doc_id, path, overwrite, None)
    }

    /// Saves a document into an explicit workspace root (or the remembered
    /// root of the document). Used by the Save As file browser.
    pub fn save_document_in_root(
        &mut self,
        doc_id: &str,
        path: Option<&str>,
        overwrite: bool,
        root_id: Option<&str>,
    ) -> Result<JsonValue, UiError> {
        let remembered_root = self
            .state
            .find_tab(doc_id)
            .and_then(|tab| tab.source_root_id.clone());
        let effective_root = root_id
            .filter(|root| !root.is_empty())
            .map(str::to_string)
            .or(remembered_root)
            .or_else(|| {
                self.state
                    .settings
                    .workspace_roots
                    .first()
                    .map(|root| root.root_id.clone())
            });
        let mut params = json_obj(vec![("document_id", doc_id.to_string().into())]);
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            params.insert("path", JsonValue::from(path.to_string()));
        }
        if overwrite {
            params.insert("overwrite", JsonValue::from(true));
        }
        if let Some(root_id) = effective_root.as_deref() {
            params.insert("root_id", JsonValue::from(root_id.to_string()));
        }
        let data = self.api("save_document", params).map_err(|e| self.fail(e))?;
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.source_root_id = effective_root;
        }
        let _ = self.refresh_info(doc_id);
        let _ = self.poll();
        Ok(data)
    }

    /// Closes a document; `save`/`discard` map to the API flags.
    pub fn close_document(&mut self, doc_id: &str, save: bool, discard: bool) -> Result<JsonValue, UiError> {
        let mut params = self.doc_params(doc_id);
        if save {
            params.insert("save", JsonValue::from(true));
        }
        if discard {
            params.insert("discard", JsonValue::from(true));
        }
        let result = self.api("close_document", params);
        match result {
            Ok(data) => {
                self.state.remove_tab(doc_id);
                self.cache.invalidate_document(doc_id);
                self.preview_generations.retain(|(_, id), _| id != doc_id);
                self.canvas_generations.retain(|(_, id), _| id != doc_id);
                let _ = self.poll();
                Ok(data)
            }
            Err(error) => Err(self.fail(error)),
        }
    }

    /// Calls an export operation (`export_png`, `export_gif`, ...).
    pub fn export_document(
        &mut self,
        doc_id: &str,
        operation: &str,
        params: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        if !matches!(
            operation,
            "export_png" | "export_gif" | "export_spritesheet" | "export_json_metadata" | "export_ase"
        ) {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Unknown export operation")));
        }
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self.api(operation, api_params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        self.log(
            LogLevel::Info,
            "export_completed",
            vec![
                ("operation", operation.to_string().into()),
                ("document_id", doc_id.to_string().into()),
            ],
        );
        Ok(data)
    }

    /// Live preview for export dialogs (`get_document_preview`), synchronous
    /// wrapper over the two-phase helpers (the web shell releases the
    /// controller lock around Phase B; see [`DesktopApp::prepare_export_preview`]).
    pub fn export_preview(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let pending = self.prepare_export_preview_for(doc_id, params);
        let outcome = pending.run_if_current();
        self.finish_ui_preview(pending, outcome)
    }

    /// Activates a document tab in the API and UI state.
    pub fn set_active_document(&mut self, doc_id: &str) -> Result<(), UiError> {
        if self.state.find_tab(doc_id).is_none() {
            return Err(self.fail(UiError::new("DOCUMENT_NOT_FOUND", "Document tab not found")));
        }
        self.api(
            "set_active_document",
            json_obj(vec![("document_id", doc_id.to_string().into())]),
        )
        .map_err(|e| self.fail(e))?;
        self.state.active_document_id = Some(doc_id.to_string());
        let _ = self.poll();
        Ok(())
    }

    // ------------------------------------------------------------------
    // Workspace roots and file browser
    // ------------------------------------------------------------------

    /// Adds a workspace root visible to the AppHost and the UI file browser.
    pub fn add_workspace_root(
        &mut self,
        path: &str,
        display_name: Option<&str>,
        writable: bool,
    ) -> Result<JsonValue, UiError> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "workspace root path is empty")));
        }
        let path_buf = PathBuf::from(trimmed);
        let canonical = std::fs::canonicalize(&path_buf).map_err(|_| {
            self.fail(UiError::new(
                "PATH_NOT_ALLOWED",
                "Workspace root must be an existing directory",
            ))
        })?;
        if !canonical.is_dir() {
            return Err(self.fail(UiError::new(
                "PATH_NOT_ALLOWED",
                "Workspace root must be a directory",
            )));
        }
        let serial = self.state.settings.next_root_serial;
        let root_id = format!("root_{serial}");
        let name = display_name
            .filter(|name| !name.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Workspace")
                    .to_string()
            });
        self.app
            .add_workspace_root(root_id.clone(), name.clone(), canonical.clone(), writable)
            .map_err(|error| {
                self.fail(UiError::new(
                    "INVALID_ARGUMENT",
                    format!("Cannot add workspace root: {}", error.message),
                ))
            })?;
        self.state.settings.next_root_serial += 1;
        let setting = RootSetting {
            root_id: root_id.clone(),
            display_name: name,
            path: canonical.to_string_lossy().into_owned(),
            writable,
        };
        let value = setting.to_json();
        self.state.settings.workspace_roots.push(setting);
        Ok(value)
    }

    /// Removes a UI workspace root (re-registers the remaining roots).
    pub fn remove_workspace_root(&mut self, root_id: &str) -> Result<(), UiError> {
        let Some(index) = self
            .state
            .settings
            .workspace_roots
            .iter()
            .position(|root| root.root_id == root_id)
        else {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Unknown workspace root")));
        };
        self.state.settings.workspace_roots.remove(index);
        self.app.clear_workspace_roots();
        let roots = self.state.settings.workspace_roots.clone();
        for root in roots {
            if let Err(error) =
                self.app
                    .add_workspace_root(root.root_id.clone(), root.display_name, root.path, root.writable)
            {
                return Err(self.fail(UiError::new(
                    "PATH_NOT_ALLOWED",
                    format!("Cannot re-register workspace root: {}", error.message),
                )));
            }
        }
        Ok(())
    }

    /// Lists files/directories inside a configured workspace root (root-jailed).
    pub fn list_workspace_entries(
        &mut self,
        root_id: Option<&str>,
        subdir: &str,
    ) -> Result<JsonValue, UiError> {
        let Some(root) = self
            .state
            .settings
            .workspace_roots
            .iter()
            .find(|root| root_id.is_none_or(|id| root.root_id == id))
            .cloned()
        else {
            return Ok(json_obj(vec![("entries", JsonValue::Array(Vec::new()))]));
        };
        let root_path = PathBuf::from(&root.path);
        let canonical_root = std::fs::canonicalize(&root_path)
            .map_err(|_| self.fail(UiError::new("PATH_NOT_ALLOWED", "Workspace root is unavailable")))?;
        let sub = subdir.trim().replace('\\', "/");
        let target = if sub.is_empty() || sub == "." {
            canonical_root.clone()
        } else {
            if sub.starts_with('/') || sub.contains(':') || sub.split('/').any(|part| part == "..") {
                return Err(self.fail(UiError::new(
                    "PATH_NOT_ALLOWED",
                    "File browser path must be relative inside the root",
                )));
            }
            let candidate = canonical_root.join(&sub);
            let canonical = std::fs::canonicalize(&candidate)
                .map_err(|_| self.fail(UiError::new("FILE_NOT_FOUND", "Directory not found")))?;
            if !canonical.starts_with(&canonical_root) {
                return Err(self.fail(UiError::new(
                    "PATH_NOT_ALLOWED",
                    "Path escapes the workspace root",
                )));
            }
            canonical
        };
        let read_dir = std::fs::read_dir(&target)
            .map_err(|_| self.fail(UiError::new("PATH_NOT_ALLOWED", "Cannot read workspace root")))?;
        let mut entries = Vec::new();
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            let is_dir = meta.is_dir();
            if !is_dir {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !matches!(
                    ext.as_str(),
                    "pixora" | "png" | "ase" | "aseprite" | "gpl" | "act" | "pal" | "col" | "hex" | "json"
                ) {
                    continue;
                }
            }
            let relative = path
                .strip_prefix(&canonical_root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| name.clone());
            entries.push(json_obj(vec![
                ("name", name.into()),
                ("path", relative.into()),
                ("is_dir", is_dir.into()),
                ("size", (meta.len() as i64).into()),
                ("modified_ms", modified_ms(&meta).into()),
            ]));
        }
        entries.sort_by(|a, b| {
            let ad = b_at(a, "is_dir").unwrap_or(false);
            let bd = b_at(b, "is_dir").unwrap_or(false);
            bd.cmp(&ad).then_with(|| {
                s_at(a, "name")
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&s_at(b, "name").unwrap_or("").to_ascii_lowercase())
            })
        });
        Ok(json_obj(vec![
            ("root_id", root.root_id.into()),
            ("display_name", root.display_name.into()),
            ("subdir", sub.into()),
            ("entries", JsonValue::Array(entries)),
        ]))
    }

    /// Lists recent workspace documents (`.pixora`/`.png`/`.ase`) sorted by
    /// file modification time and annotates entries that are currently open.
    /// Read-only and bounded (depth 3, at most 200 scanned files per call).
    pub fn list_recent_documents(&mut self) -> Result<JsonValue, UiError> {
        let roots = self.state.settings.workspace_roots.clone();
        let mut files: Vec<RecentFile> = Vec::new();
        for root in &roots {
            let root_path = PathBuf::from(&root.path);
            let Ok(canonical_root) = std::fs::canonicalize(&root_path) else {
                continue;
            };
            scan_recent_files(
                &canonical_root,
                &canonical_root,
                &root.root_id,
                &root.display_name,
                0,
                &mut files,
            );
        }
        files.sort_by(|a, b| {
            b.modified_ms
                .cmp(&a.modified_ms)
                .then_with(|| a.path.cmp(&b.path))
        });
        files.dedup_by(|a, b| a.root_id == b.root_id && a.path.eq_ignore_ascii_case(&b.path));
        files.truncate(24);

        let open_tabs: Vec<(String, String, Option<String>, JsonValue)> = self
            .state
            .tabs
            .iter()
            .filter_map(|tab| {
                let source = s_at(&tab.info, "source_path")?.replace('\\', "/");
                Some((
                    tab.id.clone(),
                    source,
                    tab.source_root_id.clone(),
                    tab.info.clone(),
                ))
            })
            .collect();

        let mut entries = Vec::with_capacity(files.len());
        for file in files {
            let open = open_tabs.iter().find(|(_, source, root_id, _)| {
                source.eq_ignore_ascii_case(&file.path)
                    && root_id
                        .as_deref()
                        .is_none_or(|candidate| candidate == file.root_id)
            });
            let mut obj = json_obj(vec![
                ("root_id", file.root_id.clone().into()),
                ("root_name", file.root_name.clone().into()),
                ("path", file.path.clone().into()),
                ("file_name", file.file_name.clone().into()),
                ("title", file.title.clone().into()),
                ("size", file.size.into()),
                ("modified_ms", file.modified_ms.into()),
            ]);
            if let Some((document_id, _, _, info)) = open {
                obj.insert("open_document_id", document_id.clone());
                if let Some(width) = i_at(info, "canvas.width") {
                    obj.insert("width", JsonValue::from(width));
                }
                if let Some(height) = i_at(info, "canvas.height") {
                    obj.insert("height", JsonValue::from(height));
                }
                if let Some(mode) = s_at(info, "color_mode") {
                    obj.insert("color_mode", mode.to_string());
                }
                if let Some(revision) = i_at(info, "revision") {
                    obj.insert("revision", JsonValue::from(revision));
                }
            }
            entries.push(obj);
        }
        Ok(json_obj(vec![("entries", JsonValue::Array(entries))]))
    }

    // ------------------------------------------------------------------
    // Layer, frame, tag, palette, selection and history commands
    // ------------------------------------------------------------------

    /// Selects the active layer in the UI EditingContext.
    pub fn select_layer(&mut self, doc_id: &str, layer_id: &str) -> Result<(), UiError> {
        let params = self.context_params(doc_id);
        let mut params = params;
        params.insert("active_layer_id", JsonValue::from(layer_id.to_string()));
        let data = self.api("update_context", params).map_err(|e| self.fail(e))?;
        self.capture_context(doc_id, data);
        Ok(())
    }

    /// Selects the active frame in the UI EditingContext.
    pub fn select_frame(
        &mut self,
        doc_id: &str,
        frame_id: Option<&str>,
        index: Option<i64>,
    ) -> Result<(), UiError> {
        let mut params = self.context_params(doc_id);
        if let Some(frame_id) = frame_id {
            params.insert("active_frame_id", JsonValue::from(frame_id.to_string()));
        } else if let Some(index) = index {
            params.insert("active_frame_index", JsonValue::from(index));
        }
        let data = self.api("update_context", params).map_err(|e| self.fail(e))?;
        self.capture_context(doc_id, data);
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.view.staged_preview = true;
            tab.tiles_valid = false;
        }
        self.refresh_palette(doc_id);
        Ok(())
    }

    /// Creates an image/group layer via the API.
    pub fn create_layer(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self.api("create_layer", api_params).map_err(|e| self.fail(e))?;
        if let Some(layer_id) = s_at(&data, "layer_id") {
            let _ = self.select_layer(doc_id, layer_id);
        }
        let _ = self.poll();
        Ok(data)
    }

    /// Deletes a layer after explicit UI confirmation.
    pub fn delete_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        confirm: bool,
    ) -> Result<JsonValue, UiError> {
        if !confirm {
            return Err(self.fail(UiError::new(
                "NEEDS_CONFIRMATION",
                "Layer deletion requires confirmation",
            )));
        }
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("confirm", true.into()),
        ]);
        let data = self.api("delete_layer", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Renames a layer.
    pub fn rename_layer(&mut self, doc_id: &str, layer_id: &str, name: &str) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("name", name.to_string().into()),
        ]);
        let data = self.api("rename_layer", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Duplicates a non-group layer via the Application API and selects the copy.
    pub fn duplicate_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        name: Option<&str>,
    ) -> Result<JsonValue, UiError> {
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
        ]);
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            params.insert("name", name.to_string());
        }
        let data = self.api("duplicate_layer", params).map_err(|e| self.fail(e))?;
        if let Some(new_layer_id) = s_at(&data, "layer_id").map(str::to_string) {
            let _ = self.select_layer(doc_id, &new_layer_id);
        }
        let _ = self.poll();
        Ok(data)
    }

    /// Moves a layer within/into a parent at an optional index.
    pub fn move_layer(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        parent_id: Option<&str>,
        index: Option<i64>,
    ) -> Result<JsonValue, UiError> {
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
        ]);
        params.insert(
            "parent_id",
            parent_id
                .map(|id| id.to_string().into())
                .unwrap_or(JsonValue::Null),
        );
        if let Some(index) = index {
            params.insert("index", JsonValue::from(index));
        }
        let data = self.api("move_layer", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Sets layer visibility.
    pub fn set_layer_visibility(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        visible: bool,
    ) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("visible", visible.into()),
        ]);
        let data = self
            .api("set_layer_visibility", params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Sets layer opacity (0..255).
    pub fn set_layer_opacity(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        opacity: i64,
    ) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("opacity", opacity.into()),
        ]);
        let data = self.api("set_layer_opacity", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Sets layer blend mode.
    pub fn set_layer_blend_mode(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        mode: &str,
    ) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("blend_mode", mode.to_string().into()),
        ]);
        let data = self
            .api("set_layer_blend_mode", params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Sets additional layer properties (locked/continuous/clipping/collapsed).
    pub fn set_layer_properties(
        &mut self,
        doc_id: &str,
        layer_id: &str,
        patch: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("layer_id", layer_id.to_string().into()),
            ("patch", patch.clone()),
        ]);
        let data = self
            .api("set_layer_properties", params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Creates a frame (optionally copying/linking).
    pub fn create_frame(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self.api("create_frame", api_params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Duplicates a frame (copy/link/auto).
    pub fn duplicate_frame(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self
            .api("duplicate_frame", api_params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Deletes a frame after explicit UI confirmation.
    pub fn delete_frame(
        &mut self,
        doc_id: &str,
        frame_id: Option<&str>,
        frame_index: Option<i64>,
        confirm: bool,
    ) -> Result<JsonValue, UiError> {
        if !confirm {
            return Err(self.fail(UiError::new(
                "NEEDS_CONFIRMATION",
                "Frame deletion requires confirmation",
            )));
        }
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("confirm", true.into()),
        ]);
        if let Some(frame_id) = frame_id {
            params.insert("frame_id", JsonValue::from(frame_id.to_string()));
        } else if let Some(index) = frame_index {
            params.insert("frame_index", JsonValue::from(index));
        }
        let data = self.api("delete_frame", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Changes frame duration.
    pub fn set_frame_duration(
        &mut self,
        doc_id: &str,
        frame_id: Option<&str>,
        frame_index: Option<i64>,
        duration_ms: i64,
    ) -> Result<JsonValue, UiError> {
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("duration_ms", duration_ms.into()),
        ]);
        if let Some(frame_id) = frame_id {
            params.insert("frame_id", JsonValue::from(frame_id.to_string()));
        } else if let Some(index) = frame_index {
            params.insert("frame_index", JsonValue::from(index));
        }
        let data = self.api("set_frame_duration", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Creates an animation tag.
    pub fn create_tag(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self
            .api("create_animation_tag", api_params)
            .map_err(|e| self.fail(e))?;
        if let Some(tag_id) = s_at(&data, "tag_id") {
            self.state.active_tag_id = Some(tag_id.to_string());
        }
        let _ = self.poll();
        Ok(data)
    }

    /// Updates an animation tag.
    pub fn update_tag(
        &mut self,
        doc_id: &str,
        tag_id: &str,
        params: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        let patch = match params.get("patch").filter(|value| !value.is_null()) {
            Some(patch) => patch.clone(),
            None => {
                let mut fields = params.clone();
                if let Some(obj) = fields.as_object_mut() {
                    obj.remove("document_id");
                    obj.remove("tag_id");
                }
                fields
            }
        };
        let api_params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("tag_id", tag_id.to_string().into()),
            ("patch", patch),
        ]);
        let data = self
            .api("update_animation_tag", api_params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Deletes an animation tag.
    pub fn delete_tag(&mut self, doc_id: &str, tag_id: &str) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("tag_id", tag_id.to_string().into()),
        ]);
        let data = self
            .api("delete_animation_tag", params)
            .map_err(|e| self.fail(e))?;
        if self.state.active_tag_id.as_deref() == Some(tag_id) {
            self.state.active_tag_id = None;
        }
        let _ = self.poll();
        Ok(data)
    }

    /// Selects a palette entry as FG (or BG) in the UI editing context.
    pub fn select_palette_color(
        &mut self,
        doc_id: &str,
        index: usize,
        foreground: bool,
    ) -> Result<(), UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let color_mode = s_at(&tab.info, "color_mode").unwrap_or("rgba").to_string();
        let entry = tab
            .palette
            .as_ref()
            .and_then(|p| p.get("palette_id"))
            .and_then(|_| {
                tab.palette
                    .as_ref()
                    .and_then(|p| p.get("entries"))
                    .and_then(JsonValue::as_array)
                    .and_then(|entries| {
                        entries
                            .iter()
                            .find(|entry| i_at(entry, "index") == Some(index as i64))
                    })
            })
            .cloned();
        let color = if color_mode == "indexed" {
            json_obj(vec![("palette_index", (index as i64).into())])
        } else {
            entry
                .as_ref()
                .and_then(|entry| s_at(entry, "color.hex"))
                .map(hex_color)
                .ok_or_else(|| {
                    self.fail(UiError::new("INVALID_ARGUMENT", "Palette entry has no hex color"))
                })?
        };
        let mut params = self.context_params(doc_id);
        if foreground {
            params.insert("foreground", color);
        } else {
            params.insert("background", color);
        }
        let data = self.api("update_context", params).map_err(|e| self.fail(e))?;
        self.capture_context(doc_id, data);
        Ok(())
    }

    /// Sets FG/BG colors from hex strings.
    pub fn set_color(&mut self, doc_id: &str, foreground: bool, hex: &str) -> Result<(), UiError> {
        let color = hex_color(&normalize_hex(hex)?);
        let mut params = self.context_params(doc_id);
        if foreground {
            params.insert("foreground", color);
        } else {
            params.insert("background", color);
        }
        let data = self.api("update_context", params).map_err(|e| self.fail(e))?;
        self.capture_context(doc_id, data);
        Ok(())
    }

    /// Swaps FG and BG in the UI editing context.
    pub fn swap_colors(&mut self, doc_id: &str) -> Result<(), UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let fg = at(&tab.context, "context.foreground").cloned();
        let bg = at(&tab.context, "context.background").cloned();
        let (Some(fg), Some(bg)) = (fg, bg) else {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Context colors are unavailable")));
        };
        let params = json_obj(vec![
            ("context_id", tab.context_id.clone().unwrap_or_default().into()),
            ("foreground", bg),
            ("background", fg),
        ]);
        let data = self.api("update_context", params).map_err(|e| self.fail(e))?;
        self.capture_context(doc_id, data);
        Ok(())
    }

    /// Adds a palette color (hex or palette object).
    pub fn add_palette_color(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self
            .api("add_palette_color", api_params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Removes a palette entry after explicit UI confirmation.
    pub fn remove_palette_color(
        &mut self,
        doc_id: &str,
        index: i64,
        confirm: bool,
    ) -> Result<JsonValue, UiError> {
        if !confirm {
            return Err(self.fail(UiError::new(
                "NEEDS_CONFIRMATION",
                "Removing a palette color requires confirmation",
            )));
        }
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("index", index.into()),
            ("confirm", true.into()),
        ]);
        let data = self
            .api("remove_palette_color", params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Adds/updates a palette entry color.
    pub fn set_palette_color(&mut self, doc_id: &str, index: i64, hex: &str) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("index", index.into()),
            ("color", hex_color(&normalize_hex(hex)?)),
        ]);
        let data = self.api("set_palette_color", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Creates a reference/indexed palette for a frame.
    pub fn create_palette(&mut self, doc_id: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        let mut api_params = params.clone();
        if let Some(obj) = api_params.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.to_string().into());
        }
        let data = self.api("create_palette", api_params).map_err(|e| self.fail(e))?;
        self.refresh_palette(doc_id);
        let _ = self.poll();
        Ok(data)
    }

    /// Clears the selection.
    pub fn clear_selection(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let data = self
            .api("clear_selection", self.context_params(doc_id))
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Inverts the selection.
    pub fn invert_selection(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let data = self
            .api("invert_selection", self.context_params(doc_id))
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Deletes selection content after explicit UI confirmation.
    pub fn delete_selection_content(&mut self, doc_id: &str, confirm: bool) -> Result<JsonValue, UiError> {
        if !confirm {
            return Err(self.fail(UiError::new(
                "NEEDS_CONFIRMATION",
                "Deleting selection content requires confirmation",
            )));
        }
        let mut params = self.context_params(doc_id);
        params.insert("confirm", JsonValue::from(true));
        let data = self
            .api("delete_selection_content", params)
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Moves selected pixels by (dx, dy).
    pub fn move_selection(&mut self, doc_id: &str, dx: i64, dy: i64) -> Result<JsonValue, UiError> {
        let mut params = self.context_params(doc_id);
        params.insert("dx", JsonValue::from(dx));
        params.insert("dy", JsonValue::from(dy));
        let data = self.api("move_selection", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Undo.
    pub fn undo(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let data = self
            .api("undo", self.context_params(doc_id))
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Redo.
    pub fn redo(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let data = self
            .api("redo", self.context_params(doc_id))
            .map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    // ------------------------------------------------------------------
    // Playback
    // ------------------------------------------------------------------

    fn playback_call(
        &mut self,
        operation: &str,
        doc_id: &str,
        extra: Vec<(&str, JsonValue)>,
    ) -> Result<JsonValue, UiError> {
        let mut params = self.context_params(doc_id);
        for (key, value) in extra {
            params.insert(key, value);
        }
        let data = self.api(operation, params).map_err(|e| self.fail(e))?;
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.playback = data.clone();
        }
        Ok(data)
    }

    /// Starts or resumes playback.
    pub fn playback_play(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let mode = tab.view.playback_mode.clone();
        let speed = tab.view.playback_speed;
        let mut extra = vec![
            ("mode", JsonValue::String(mode)),
            ("speed", JsonValue::Float(speed)),
        ];
        if let Some(tag) = tab.view.playback_tag.clone() {
            extra.push(("tag_id", JsonValue::String(tag)));
        }
        self.playback_call("playback_play", doc_id, extra)
    }

    /// Pauses playback.
    pub fn playback_pause(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        self.playback_call("playback_pause", doc_id, Vec::new())
    }

    /// Stops playback.
    pub fn playback_stop(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        self.playback_call("playback_stop", doc_id, Vec::new())
    }

    /// Steps playback (+1 or -1).
    pub fn playback_step(&mut self, doc_id: &str, delta: i64) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let speed = tab.view.playback_speed;
        let mode = tab.view.playback_mode.clone();
        self.playback_call(
            "playback_step",
            doc_id,
            vec![
                ("delta", delta.into()),
                ("mode", JsonValue::String(mode)),
                ("speed", JsonValue::Float(speed)),
            ],
        )
    }

    /// Sets playback speed.
    pub fn playback_set_speed(&mut self, doc_id: &str, speed: f64) -> Result<JsonValue, UiError> {
        if !(0.05..=16.0).contains(&speed) {
            return Err(self.fail(UiError::new(
                "INVALID_ARGUMENT",
                "playback speed must be 0.05..=16",
            )));
        }
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.view.playback_speed = speed;
        }
        self.playback_call(
            "playback_set_speed",
            doc_id,
            vec![("speed", JsonValue::Float(speed))],
        )
    }

    /// Sets playback mode (`once|loop|loop_tag|all_frames`).
    pub fn playback_set_mode(&mut self, doc_id: &str, mode: &str) -> Result<JsonValue, UiError> {
        if !matches!(mode, "once" | "loop" | "loop_tag" | "all_frames") {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Invalid playback mode")));
        }
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.view.playback_mode = mode.to_string();
        }
        let mut extra = vec![("mode", JsonValue::String(mode.to_string()))];
        if mode == "loop_tag" {
            if let Some(tag) = self
                .state
                .find_tab(doc_id)
                .and_then(|tab| tab.view.playback_tag.clone())
                .or_else(|| self.state.active_tag_id.clone())
            {
                extra.push(("tag_id", JsonValue::String(tag)));
            }
        }
        self.playback_call("playback_set_loop_mode", doc_id, extra)
    }

    // ------------------------------------------------------------------
    // Interactive tools and pointer input
    // ------------------------------------------------------------------

    fn ensure_editable(&self, doc_id: &str) -> Result<(), UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found"));
        };
        if tab.has_ai_lease() {
            let lease = tab.lease().cloned().unwrap_or(JsonValue::Null);
            return Err(UiError::new(
                "WRITE_LEASE_HELD",
                "AI is editing the document; take over or wait",
            )
            .with_details(lease)
            .retryable());
        }
        Ok(())
    }

    fn foreground_color(&self, doc_id: &str) -> JsonValue {
        self.state
            .find_tab(doc_id)
            .and_then(|tab| at(&tab.context, "context.foreground").cloned())
            .unwrap_or_else(|| hex_color("#FF3366FF"))
    }

    /// Selects the active UI tool.
    pub fn select_tool(&mut self, tool_id: &str) -> Result<(), UiError> {
        if !TOOL_IDS.contains(&tool_id) {
            return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Unknown tool")));
        }
        if let Some(tab) = self.state.active_tab_mut() {
            if tab.has_ai_lease() && tool_id != "zoom" {
                return Err(self.fail(UiError::new(
                    "WRITE_LEASE_HELD",
                    "Tools are disabled while AI holds the write lease",
                )));
            }
            tab.view.current_tool = tool_id.to_string();
        } else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")));
        }
        Ok(())
    }

    /// Updates tool options (validated).
    pub fn update_tool_options(&mut self, patch: &JsonValue) -> Result<(), UiError> {
        let Some(tab) = self.state.active_tab_mut() else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")));
        };
        tab.view
            .tool_options
            .apply_patch(patch)
            .map_err(|e| self.fail(e))?;
        Ok(())
    }

    fn brush_json(&self, doc_id: &str) -> JsonValue {
        let options = self
            .state
            .find_tab(doc_id)
            .map(|tab| tab.view.tool_options.clone())
            .unwrap_or_default();
        json_obj(vec![
            ("size", i64::from(options.size).into()),
            ("shape", options.brush_shape.into()),
        ])
    }

    fn tool_begin_params(&self, doc_id: &str, tool: &str, x: i32, y: i32) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found"));
        };
        let options = tab.view.tool_options.clone();
        let fg = self.foreground_color(doc_id);
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("tool_id", tool.to_string().into()),
            (
                "pointer",
                json_obj(vec![("x", i64::from(x).into()), ("y", i64::from(y).into())]),
            ),
        ]);
        if let Some(context_id) = &tab.context_id {
            params.insert("context_id", JsonValue::from(context_id.clone()));
        }
        match tool {
            "pencil" => {
                params.insert("color", fg);
                params.insert("brush", self.brush_json(doc_id));
                params.insert("opacity", JsonValue::from(i64::from(options.opacity)));
                params.insert("ink", JsonValue::from(options.ink));
            }
            "eraser" => {
                params.insert("brush", self.brush_json(doc_id));
                params.insert("opacity", JsonValue::from(i64::from(options.opacity)));
            }
            "paint_bucket" => {
                params.insert("color", fg);
                params.insert("opacity", JsonValue::from(i64::from(options.opacity)));
                params.insert("ink", JsonValue::from(options.ink));
                params.insert("tolerance", JsonValue::from(i64::from(options.tolerance)));
                params.insert("contiguous", JsonValue::from(options.contiguous));
                params.insert(
                    "source",
                    if options.sample_merged {
                        JsonValue::String("visible_composite".into())
                    } else {
                        JsonValue::String("active_layer".into())
                    },
                );
            }
            "line" | "rectangle" | "filled_rectangle" | "ellipse" | "filled_ellipse" => {
                params.insert("color", fg);
                params.insert("brush", self.brush_json(doc_id));
                params.insert("opacity", JsonValue::from(i64::from(options.opacity)));
                params.insert("ink", JsonValue::from(options.ink));
                if matches!(tool, "rectangle" | "ellipse" | "line") {
                    params.insert("width", JsonValue::from(i64::from(options.size.max(1))));
                }
            }
            "selection" => {
                params.insert("operation", JsonValue::from(options.selection_operation.clone()));
            }
            "move" => {
                let has_selection = b_at(&tab.selection, "selection.non_empty").unwrap_or(false);
                let mode = match options.move_mode.as_str() {
                    "cel" => "cel",
                    "pixels" => "pixels",
                    _ => {
                        if has_selection {
                            "pixels"
                        } else {
                            "cel"
                        }
                    }
                };
                params.insert("mode", JsonValue::from(mode));
            }
            "eyedropper" => {
                if let Some(widget_source) = options.brush_shape.strip_prefix("source:") {
                    params.insert("source", JsonValue::from(widget_source.to_string()));
                }
            }
            "zoom" => {
                params.insert("direction", JsonValue::from("in"));
                params.insert("factor", JsonValue::Float(1.25));
            }
            other => {
                return Err(UiError::new("INVALID_ARGUMENT", format!("Unknown tool {other}")));
            }
        }
        Ok(params)
    }

    /// Pointer down: starts an interactive tool session (or zoom gesture).
    pub fn pointer_down(
        &mut self,
        doc_id: &str,
        screen_x: f64,
        screen_y: f64,
        modifiers: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found")));
        };
        if tab.has_active_gesture() {
            return Err(self.fail(UiError::new("SESSION_NOT_FOUND", "A gesture is already active")));
        }
        let tool = tab.view.current_tool.clone();
        if tool != "zoom" {
            if let Err(error) = self.ensure_editable(doc_id) {
                return Err(self.fail(error));
            }
        }
        let (canvas_x, canvas_y) = tab.view.screen_to_canvas(screen_x, screen_y);
        let begin_params = self.tool_begin_params(doc_id, &tool, canvas_x, canvas_y)?;
        let begin = self
            .api("begin_tool_session", begin_params)
            .map_err(|e| self.fail(e))?;
        let session_id = s_at(&begin, "session_id")
            .ok_or_else(|| {
                self.fail(UiError::new(
                    "INTERNAL_ERROR",
                    "begin_tool_session returned no session_id",
                ))
            })?
            .to_string();
        let mutates = b_at(&begin, "mutates_document").unwrap_or(false);
        let transaction_id = s_at(&begin, "transaction_id").map(str::to_string);
        let has_staged_tx = transaction_id.is_some();
        let mut preview = begin.get("preview").cloned();
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.gesture = Some(GestureState {
                session_id: session_id.clone(),
                tool_id: tool.clone(),
                mutates_document: mutates,
                transaction_id,
                start_canvas: (canvas_x, canvas_y),
                last_canvas: (canvas_x, canvas_y),
            });
            tab.tool_preview = begin.get("preview").cloned();
            tab.view.cursor_canvas = Some((canvas_x, canvas_y));
            if has_staged_tx {
                // The gesture transaction now carries a live overlay.
                tab.tiles_valid = false;
            }
            if let Some(obj) = modifiers.as_object() {
                if obj.get("shift").and_then(JsonValue::as_bool) == Some(true) {
                    // Shift modifier is forwarded with pointer moves.
                }
            }
        }
        if let Some(ref mut p) = preview {
            if let Some(obj) = p.as_object_mut() {
                obj.insert(
                    "cursor".to_string(),
                    json_obj(vec![("x", canvas_x.into()), ("y", canvas_y.into())]),
                );
            }
        }
        let mut result = begin;
        if let Some(preview) = preview {
            result.insert("preview", preview);
        }
        Ok(result)
    }

    /// Pointer move: updates the active gesture (move coalescing is done by caller).
    pub fn pointer_move(
        &mut self,
        doc_id: &str,
        screen_x: f64,
        screen_y: f64,
        modifiers: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        let (canvas_x, canvas_y) = match self.state.find_tab(doc_id) {
            Some(tab) => tab.view.screen_to_canvas(screen_x, screen_y),
            None => return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found"))),
        };
        let Some(gesture) = self.state.find_tab(doc_id).and_then(|tab| tab.gesture.clone()) else {
            return Err(self.fail(UiError::new("SESSION_NOT_FOUND", "No active gesture to move")));
        };
        let event = json_obj(vec![
            ("type", "move".into()),
            ("x", canvas_x.into()),
            ("y", canvas_y.into()),
            ("modifiers", modifiers.clone()),
        ]);
        let params = json_obj(vec![
            ("session_id", gesture.session_id.clone().into()),
            ("event", event),
        ]);
        let data = self.api("tool_pointer", params).map_err(|e| self.fail(e))?;
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            if let Some(gesture) = tab.gesture.as_mut() {
                gesture.last_canvas = (canvas_x, canvas_y);
            }
            tab.tool_preview = data.get("preview").cloned();
            if gesture.transaction_id.is_some() {
                // A live preview changed the gesture overlay: refetch tiles.
                tab.tiles_valid = false;
            }
        }
        Ok(data)
    }

    /// Pointer up: finishes the gesture and commits/rolls back via API.
    pub fn pointer_up(
        &mut self,
        doc_id: &str,
        screen_x: f64,
        screen_y: f64,
        modifiers: &JsonValue,
    ) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found")));
        };
        let (canvas_x, canvas_y) = tab.view.screen_to_canvas(screen_x, screen_y);
        let Some(gesture) = tab.gesture.clone() else {
            return Ok(json_obj(vec![("gesture", false.into())]));
        };
        let up_event = json_obj(vec![
            ("type", "up".into()),
            ("x", canvas_x.into()),
            ("y", canvas_y.into()),
            ("modifiers", modifiers.clone()),
        ]);
        let up_params = json_obj(vec![
            ("session_id", gesture.session_id.clone().into()),
            ("event", up_event),
        ]);
        let up_result = self.api("tool_pointer", up_params);
        if let Err(error) = up_result {
            let _ = self.api(
                "tool_cancel",
                json_obj(vec![("session_id", gesture.session_id.clone().into())]),
            );
            if let Some(tab) = self.state.find_tab_mut(doc_id) {
                tab.gesture = None;
                tab.tool_preview = None;
                if gesture.transaction_id.is_some() {
                    tab.tiles_valid = false;
                }
            }
            return Err(self.fail(error));
        }
        let end_params = json_obj(vec![("session_id", gesture.session_id.clone().into())]);
        let end = match self.api("tool_end", end_params) {
            Ok(data) => data,
            Err(error) => {
                if let Some(tab) = self.state.find_tab_mut(doc_id) {
                    tab.gesture = None;
                    tab.tool_preview = None;
                    if gesture.transaction_id.is_some() {
                        tab.tiles_valid = false;
                    }
                }
                return Err(self.fail(error));
            }
        };
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.gesture = None;
            tab.tool_preview = None;
            tab.view.cursor_canvas = Some((canvas_x, canvas_y));
            if gesture.transaction_id.is_some() {
                tab.tiles_valid = false;
            }
            if gesture.tool_id == "zoom" {
                if let Some(intent) = end.get("view_intent") {
                    let direction = s_at(intent, "direction").unwrap_or("in");
                    let factor = at(intent, "factor").and_then(JsonValue::as_f64).unwrap_or(1.25);
                    let new_zoom = match direction {
                        "out" => (tab.view.zoom / factor).clamp(0.125, 64.0),
                        "set" => factor.clamp(0.125, 64.0),
                        _ => (tab.view.zoom * factor).clamp(0.125, 64.0),
                    };
                    tab.view.set_zoom_around(new_zoom, screen_x, screen_y);
                }
            }
            if gesture.tool_id == "eyedropper" {
                if let Some(picked) = end.get("sample").and_then(|sample| sample.get("picked")).cloned() {
                    if let Some(context_id) = tab.context_id.clone() {
                        let color = picked.get("color").cloned().unwrap_or(JsonValue::Null);
                        let params = json_obj(vec![("context_id", context_id.into()), ("foreground", color)]);
                        if let Ok(data) = self.api("update_context", params) {
                            self.capture_context(doc_id, data);
                        }
                    }
                }
            }
        }
        if gesture.tool_id == "zoom" {
            if let Some(tab) = self.state.find_tab(doc_id) {
                if let Some(context_id) = tab.context_id.clone() {
                    let params = json_obj(vec![
                        ("context_id", context_id.into()),
                        ("document_id", doc_id.to_string().into()),
                        (
                            "intent",
                            json_obj(vec![
                                ("type", "zoom".into()),
                                ("set", JsonValue::Float(tab.view.zoom)),
                                (
                                    "anchor",
                                    json_obj(vec![
                                        ("x", (canvas_x as i64).into()),
                                        ("y", (canvas_y as i64).into()),
                                    ]),
                                ),
                            ]),
                        ),
                    ]);
                    let _ = self.api("apply_view_intent", params);
                }
            }
        }
        let _ = self.poll();
        Ok(json_obj(vec![
            ("gesture", true.into()),
            ("tool_id", gesture.tool_id.clone().into()),
            ("result", end.clone()),
            ("committed", gesture.mutates_document.into()),
        ]))
    }

    /// Cancels the active gesture (rollback).
    pub fn pointer_cancel(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found")));
        };
        let Some(gesture) = tab.gesture.clone() else {
            return Ok(json_obj(vec![("cancelled", false.into())]));
        };
        let data = self.api(
            "tool_cancel",
            json_obj(vec![("session_id", gesture.session_id.clone().into())]),
        );
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.gesture = None;
            tab.tool_preview = None;
            if gesture.transaction_id.is_some() {
                tab.tiles_valid = false;
            }
        }
        let data = data.map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    // ------------------------------------------------------------------
    // Canvas rendering
    // ------------------------------------------------------------------

    fn viewport_params(
        &self,
        doc_id: &str,
        params: &JsonValue,
        frame_id: Option<&str>,
    ) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found"));
        };
        let mut api_params = json_obj(vec![("document_id", doc_id.to_string().into())]);
        if let Some(context_id) = &tab.context_id {
            api_params.insert("context_id", JsonValue::from(context_id.clone()));
        }
        if let Some(frame_id) = frame_id {
            api_params.insert("frame_id", JsonValue::from(frame_id.to_string()));
        } else if let Some(frame_index) = param_i64(params, "frame_index") {
            api_params.insert("frame_index", JsonValue::from(frame_index));
        } else if let Some(active) = tab.active_frame_id() {
            api_params.insert("frame_id", JsonValue::from(active.to_string()));
        }
        let staged_tx = param_str(params, "transaction_id")
            .map(str::to_string)
            .or_else(|| {
                tab.gesture
                    .as_ref()
                    .and_then(|gesture| gesture.transaction_id.clone())
            })
            .or_else(|| {
                if tab.view.staged_preview && tab.has_ai_lease() {
                    tab.lease_transaction_id().map(str::to_string)
                } else {
                    None
                }
            });
        if let Some(tx_id) = &staged_tx {
            api_params.insert("transaction_id", JsonValue::from(tx_id.clone()));
            if tab.has_ai_lease() {
                api_params.insert("include_staged", JsonValue::from(true));
            }
        }
        let onion = (tab.view.onion_enabled && staged_tx.is_none()).then(|| {
            let st = &self.state.settings;
            let mut onion = json_obj(vec![
                ("enabled", true.into()),
                ("type", st.onion_type.clone().into()),
                ("position", st.onion_position.clone().into()),
                ("prev_frames", st.onion_prev_frames.into()),
                ("next_frames", st.onion_next_frames.into()),
                ("opacity_base", st.onion_opacity_base.into()),
                ("opacity_step", st.onion_opacity_step.into()),
                ("loop_tag", st.onion_loop_tag.into()),
            ]);
            if let Some(tag) = self.state.active_tag_id.clone() {
                if st.onion_loop_tag {
                    onion.insert("tag_id", JsonValue::String(tag));
                }
            }
            onion
        });
        let options = if let Some(onion) = onion {
            json_obj(vec![("background", "transparent".into()), ("onion_skin", onion)])
        } else {
            json_obj(vec![("background", "transparent".into())])
        };
        api_params.insert("options", options);
        Ok(api_params)
    }

    fn visible_tile_coords(tab: &DocumentTab, canvas_w: u32, canvas_h: u32) -> Vec<(i32, i32)> {
        let view = &tab.view;
        let vw = f64::from(view.viewport_width);
        let vh = f64::from(view.viewport_height);
        let cx0 = ((0.0 - view.pan_x) / view.zoom).floor() as i64;
        let cy0 = ((0.0 - view.pan_y) / view.zoom).floor() as i64;
        let cx1 = ((vw - view.pan_x) / view.zoom).ceil() as i64;
        let cy1 = ((vh - view.pan_y) / view.zoom).ceil() as i64;
        let cx0 = cx0.clamp(0, i64::from(canvas_w));
        let cy0 = cy0.clamp(0, i64::from(canvas_h));
        let cx1 = cx1.clamp(0, i64::from(canvas_w));
        let cy1 = cy1.clamp(0, i64::from(canvas_h));
        let tx0 = (cx0 / TILE_SIZE) as i32;
        let ty0 = (cy0 / TILE_SIZE) as i32;
        let tx1 = ((cx1.saturating_sub(1)) / TILE_SIZE) as i32;
        let ty1 = ((cy1.saturating_sub(1)) / TILE_SIZE) as i32;
        let mut out = Vec::new();
        if cx1 <= cx0 || cy1 <= cy0 {
            return out;
        }
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                out.push((tx, ty));
            }
        }
        out
    }

    /// Renders the active (or selected) document canvas to RGBA/PNG bytes.
    fn fetch_tiles(
        &mut self,
        doc_id: &str,
        params: &JsonValue,
        frame_id: Option<&str>,
        list: &[(i32, i32)],
    ) -> Result<(String, String, bool, Vec<TileData>), UiError> {
        let mut request = self.viewport_params(doc_id, params, frame_id)?;
        request.insert(
            "tiles",
            JsonValue::array(list.iter().map(|(tx, ty)| {
                json_obj(vec![("tx", i64::from(*tx).into()), ("ty", i64::from(*ty).into())])
            })),
        );
        self.state.counters.tile_requests += 1;
        let data = self.api("get_render_tiles", request).map_err(|e| self.fail(e))?;
        let render_token = s_at(&data, "render_token").unwrap_or("").to_string();
        let scene_token = s_at(&data, "scene_token").unwrap_or("").to_string();
        let staged = b_at(&data, "staged").unwrap_or(false);
        let mut tiles = Vec::new();
        if let Some(items) = data.get("tiles").and_then(JsonValue::as_array) {
            for tile_json in items {
                if let Some(tile) = TileData::from_api_json(tile_json) {
                    tiles.push(tile);
                }
            }
        }
        Ok((render_token, scene_token, staged, tiles))
    }

    /// Phase A for a Desktop Canvas View render: applies the view patch,
    /// refreshes the client tile cache and captures visible tiles, overlays
    /// and response metadata under the controller lock.
    ///
    /// Tile acquisition follows the client cache protocol:
    /// * while the cached tile set is valid (`tiles_valid`), panning/zooming
    ///   over cached tiles performs no `get_render_tiles` call at all;
    /// * newly visible or evicted tiles are fetched incrementally;
    /// * after an event invalidates the cached scene, one tile is probed to
    ///   detect a render-token change and only then is the visible set refetched.
    fn prepare_canvas_render(
        &mut self,
        doc_id: &str,
        params: &JsonValue,
        target: CanvasRenderTarget,
    ) -> Result<PreparedCanvasRender, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document tab not found")));
        };
        let prev_onion = tab.view.onion_enabled;
        let prev_staged = tab.view.staged_preview;
        let prev_frame = tab.active_frame_id().map(str::to_string);
        let mut patch_error = None;
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            let patch_result = tab.view.apply_view_patch(params);
            if let Some(tool) = param_str(params, "current_tool") {
                if TOOL_IDS.contains(&tool) {
                    tab.view.current_tool = tool.to_string();
                }
            }
            if let Some(grid) = param_bool(params, "grid_visible") {
                tab.view.grid_visible = grid;
            }
            if let Some(onion) = param_bool(params, "onion_enabled") {
                tab.view.onion_enabled = onion;
            }
            if let Some(staged) = param_bool(params, "staged_preview") {
                tab.view.staged_preview = staged;
            }
            if let Err(error) = patch_result {
                patch_error = Some(error);
            } else if tab.view.onion_enabled != prev_onion || tab.view.staged_preview != prev_staged {
                tab.tiles_valid = false;
            }
        }
        if let Some(error) = patch_error {
            return Err(self.fail(error));
        }
        let (canvas_w, canvas_h, frame_id, view) = {
            let tab = self.state.find_tab(doc_id).expect("checked above");
            let info = &tab.info;
            let canvas_w = info
                .get("canvas")
                .and_then(|c| c.get("width"))
                .and_then(JsonValue::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let canvas_h = info
                .get("canvas")
                .and_then(|c| c.get("height"))
                .and_then(JsonValue::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let frame_id = tab.active_frame_id().map(str::to_string).or_else(|| {
                tab.timeline
                    .get("frames")
                    .and_then(JsonValue::as_array)
                    .and_then(|frames| frames.first())
                    .and_then(|frame| frame.get("frame_id"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
            });
            (canvas_w, canvas_h, frame_id, tab.view.clone())
        };
        if frame_id != prev_frame {
            if let Some(tab) = self.state.find_tab_mut(doc_id) {
                tab.tiles_valid = false;
            }
        }
        let frame_key = frame_id.clone().unwrap_or_default();
        let coords = {
            let tab = self.state.find_tab(doc_id).expect("checked above");
            Self::visible_tile_coords(tab, canvas_w, canvas_h)
        };
        let tile_key = |token: &str, tx: i32, ty: i32| TileKey {
            document_id: doc_id.to_string(),
            frame_id: frame_key.clone(),
            tx,
            ty,
            render_token: token.to_string(),
        };
        let (mut render_token, mut scene_token, mut staged, tiles_valid, cached_token) = {
            let tab = self.state.find_tab(doc_id).expect("checked above");
            (
                tab.last_render_token.clone().unwrap_or_default(),
                tab.last_scene_token.clone().unwrap_or_default(),
                tab.last_staged,
                tab.tiles_valid,
                tab.last_render_token.clone(),
            )
        };
        if !coords.is_empty() {
            let mut token_valid = if tiles_valid {
                cached_token.clone().filter(|token| !token.is_empty())
            } else {
                None
            };
            // After an invalidation, probe a single tile first: if the render
            // token is unchanged the remaining cached tiles stay reusable.
            if !tiles_valid {
                if let Some(previous) = cached_token.clone().filter(|token| !token.is_empty()) {
                    if let Some(first) = coords.first().copied() {
                        let (new_token, new_scene, new_staged, tiles) =
                            self.fetch_tiles(doc_id, params, frame_id.as_deref(), &[first])?;
                        render_token = new_token.clone();
                        scene_token = new_scene;
                        staged = new_staged;
                        for tile in &tiles {
                            let key = tile_key(&new_token, tile.tx, tile.ty);
                            self.cache.insert(key, tile.clone());
                        }
                        if new_token == previous && !new_token.is_empty() {
                            token_valid = Some(new_token);
                        } else {
                            self.cache.invalidate_document(doc_id);
                        }
                    }
                }
            }
            if token_valid.is_none() {
                let (new_token, new_scene, new_staged, tiles) =
                    self.fetch_tiles(doc_id, params, frame_id.as_deref(), &coords)?;
                render_token = new_token.clone();
                scene_token = new_scene;
                staged = new_staged;
                for tile in &tiles {
                    let key = tile_key(&new_token, tile.tx, tile.ty);
                    self.cache.insert(key, tile.clone());
                }
            } else if let Some(token) = token_valid.clone() {
                // Fill in tiles that are visible now but absent from the cache
                // (pan into new area, LRU eviction, first frame access).
                let missing: Vec<(i32, i32)> = coords
                    .iter()
                    .copied()
                    .filter(|(tx, ty)| self.cache.peek(&tile_key(&token, *tx, *ty)).is_none())
                    .collect();
                if !missing.is_empty() {
                    let (new_token, new_scene, new_staged, tiles) =
                        self.fetch_tiles(doc_id, params, frame_id.as_deref(), &missing)?;
                    scene_token = new_scene;
                    staged = new_staged;
                    if new_token != token && !new_token.is_empty() {
                        // The host token changed without a known invalidation:
                        // refetch the full visible set under the new token.
                        self.cache.invalidate_document(doc_id);
                        let (t2, s2, st2, tiles2) =
                            self.fetch_tiles(doc_id, params, frame_id.as_deref(), &coords)?;
                        render_token = t2.clone();
                        scene_token = s2;
                        staged = st2;
                        for tile in &tiles2 {
                            let key = tile_key(&t2, tile.tx, tile.ty);
                            self.cache.insert(key, tile.clone());
                        }
                    } else {
                        render_token = new_token.clone();
                        for tile in &tiles {
                            let key = tile_key(&new_token, tile.tx, tile.ty);
                            self.cache.insert(key, tile.clone());
                        }
                    }
                } else if tiles_valid {
                    // Fully served from the client tile cache.
                }
            }
            if let Some(tab) = self.state.find_tab_mut(doc_id) {
                tab.last_render_token = Some(render_token.clone());
                tab.last_scene_token = Some(scene_token.clone());
                tab.tiles_valid = true;
                tab.last_staged = staged;
            }
        }
        let mut visible_tiles: Vec<TileData> = Vec::with_capacity(coords.len());
        for (tx, ty) in &coords {
            if let Some(tile) = self.cache.get(&tile_key(&render_token, *tx, *ty)) {
                visible_tiles.push(tile.clone());
            }
        }
        let tab = self.state.find_tab(doc_id).expect("checked above");
        let selection_bounds = if b_at(&tab.selection, "selection.non_empty").unwrap_or(false) {
            at(&tab.selection, "selection.bounds").and_then(CanvasRect::from_json)
        } else {
            None
        };
        let tool_bounds = tab.tool_preview.as_ref().and_then(preview_bounds);
        let overlay_staged = staged && !tab.has_active_gesture();
        let mut overlays = CanvasOverlays {
            grid_spacing: if view.grid_visible {
                let grid = tab.info.get("settings").and_then(|s| s.get("grid"));
                Some((
                    grid.and_then(|g| g.get("width"))
                        .and_then(JsonValue::as_i64)
                        .unwrap_or(16),
                    grid.and_then(|g| g.get("height"))
                        .and_then(JsonValue::as_i64)
                        .unwrap_or(16),
                ))
            } else {
                None
            },
            selection_bounds,
            // Bounds remain in response metadata; interactive gestures render
            // their live pixels directly, so no orange outline box is baked in.
            tool_preview_bounds: None,
            cursor: if tab.has_active_gesture() || view.cursor_canvas.is_some() {
                view.cursor_canvas.map(|(x, y)| (x, y, view.tool_options.size))
            } else {
                None
            },
            staged: overlay_staged,
        };
        if !view.grid_visible {
            overlays.grid_spacing = None;
        }
        let meta = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            (
                "frame_id",
                frame_id.map(JsonValue::String).unwrap_or(JsonValue::Null),
            ),
            ("width", i64::from(view.viewport_width).into()),
            ("height", i64::from(view.viewport_height).into()),
            ("canvas_width", i64::from(canvas_w).into()),
            ("canvas_height", i64::from(canvas_h).into()),
            ("zoom", JsonValue::Float(view.zoom)),
            ("pan_x", JsonValue::Float(view.pan_x)),
            ("pan_y", JsonValue::Float(view.pan_y)),
            ("scene_token", scene_token.into()),
            ("render_token", render_token.into()),
            ("staged", staged.into()),
            ("tiles", (visible_tiles.len() as i64).into()),
            ("cache", self.cache.stats()),
            (
                "selection_bounds",
                selection_bounds
                    .map(|r| {
                        json_obj(vec![
                            ("x", r.x.into()),
                            ("y", r.y.into()),
                            ("width", r.width.into()),
                            ("height", r.height.into()),
                        ])
                    })
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "tool_preview_bounds",
                tool_bounds
                    .map(|r| {
                        json_obj(vec![
                            ("x", r.x.into()),
                            ("y", r.y.into()),
                            ("width", r.width.into()),
                            ("height", r.height.into()),
                        ])
                    })
                    .unwrap_or(JsonValue::Null),
            ),
            ("view", view.to_json()),
        ]);
        let (generation, generation_counter) = self.next_canvas_generation(target, doc_id);
        Ok(PreparedCanvasRender {
            document_id: doc_id.to_string(),
            target,
            width: view.viewport_width,
            height: view.viewport_height,
            canvas_width: canvas_w,
            canvas_height: canvas_h,
            zoom: view.zoom,
            pan_x: view.pan_x,
            pan_y: view.pan_y,
            tiles: visible_tiles,
            overlays,
            meta,
            generation,
            generation_counter,
        })
    }
    fn canvas_doc_id(&mut self, params: &JsonValue) -> Result<String, UiError> {
        let doc_id = param_str(params, "document_id")
            .map(str::to_string)
            .or_else(|| self.state.active_document_id.clone());
        match doc_id {
            Some(doc_id) => Ok(doc_id),
            None => Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document"))),
        }
    }

    /// Phase A for the raw Canvas View endpoint (`canvas_raw`).
    pub fn prepare_canvas_raw(&mut self, params: &JsonValue) -> Result<PreparedCanvasRender, UiError> {
        let doc_id = self.canvas_doc_id(params)?;
        self.prepare_canvas_render(&doc_id, params, CanvasRenderTarget::Raw)
    }

    /// Phase A for the PNG Canvas View endpoint (`canvas`).
    pub fn prepare_canvas(&mut self, params: &JsonValue) -> Result<PreparedCanvasRender, UiError> {
        let doc_id = self.canvas_doc_id(params)?;
        self.prepare_canvas_render(&doc_id, params, CanvasRenderTarget::Png)
    }

    /// Phase C for a Canvas View render: increments the completed-render
    /// counter, attaches `frame_png_base64` for PNG targets, or marks a
    /// superseded response (`superseded: true`, no pixels/PNG).
    pub fn finish_canvas_render(
        &mut self,
        pending: PreparedCanvasRender,
        rendered: Option<RenderedCanvas>,
    ) -> FinishedCanvas {
        let PreparedCanvasRender {
            mut meta,
            generation,
            generation_counter,
            ..
        } = pending;
        let current = generation_counter.load(Ordering::SeqCst) == generation;
        match rendered {
            Some(rendered) if current => {
                self.state.counters.canvas_renders += 1;
                if let Some(png) = rendered.frame_png_base64 {
                    if let Some(obj) = meta.as_object_mut() {
                        obj.insert("frame_png_base64".to_string(), JsonValue::String(png));
                    }
                }
                FinishedCanvas {
                    meta,
                    rgba: Some(rendered.rgba),
                }
            }
            _ => {
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert("superseded".to_string(), JsonValue::from(true));
                }
                FinishedCanvas { meta, rgba: None }
            }
        }
    }

    fn finish_sync_canvas(
        &mut self,
        pending: PreparedCanvasRender,
    ) -> Result<(u32, u32, Vec<u8>, JsonValue), UiError> {
        let (width, height) = (pending.width(), pending.height());
        let rendered = pending.render();
        let finished = self.finish_canvas_render(pending, Some(rendered));
        let Some(rgba) = finished.rgba else {
            return Err(self.fail(UiError::new("INTERNAL_ERROR", "Canvas render produced no pixels")));
        };
        Ok((width, height, rgba, finished.meta))
    }

    /// Renders the active (or selected) document canvas to RGBA/PNG bytes.
    pub fn render_canvas_frame(
        &mut self,
        doc_id: &str,
        params: &JsonValue,
    ) -> Result<(u32, u32, Vec<u8>, JsonValue), UiError> {
        let pending = self.prepare_canvas_render(doc_id, params, CanvasRenderTarget::Png)?;
        self.finish_sync_canvas(pending)
    }

    /// Renders the active canvas as a compact metadata-prefixed raw RGBA frame
    /// for the interactive web shell (no PNG/base64 overhead on live previews).
    pub fn render_canvas_raw(&mut self, params: &JsonValue) -> Result<Vec<u8>, UiError> {
        let pending = self.prepare_canvas_raw(params)?;
        let (_, _, rgba, meta) = self.finish_sync_canvas(pending)?;
        let meta = meta.to_json_string();
        let meta_bytes = meta.as_bytes();
        let Ok(meta_len) = u32::try_from(meta_bytes.len()) else {
            return Err(self.fail(UiError::new(
                "INTERNAL_ERROR",
                "Canvas metadata exceeds the frame header limit",
            )));
        };
        let mut out = Vec::with_capacity(4 + meta_bytes.len() + rgba.len());
        out.extend_from_slice(&meta_len.to_be_bytes());
        out.extend_from_slice(meta_bytes);
        out.extend_from_slice(&rgba);
        Ok(out)
    }

    /// Renders the active document canvas (web shell endpoint).
    pub fn render_canvas(&mut self, params: &JsonValue) -> Result<JsonValue, UiError> {
        let pending = self.prepare_canvas(params)?;
        let (_, _, _, meta) = self.finish_sync_canvas(pending)?;
        Ok(meta)
    }

    // ------------------------------------------------------------------
    // AI Activity actions and recovery
    // ------------------------------------------------------------------

    /// Takes over the write lease (UI user principal only).
    pub fn takeover(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let Some(lease) = tab.lease().cloned() else {
            return Err(self.fail(UiError::new(
                "CONFLICT",
                "Document has no active lease to take over",
            )));
        };
        let mut params = json_obj(vec![
            ("document_id", doc_id.to_string().into()),
            ("reason", "user_takeover".into()),
        ]);
        if let Some(tx) = tab.lease_transaction_id() {
            params.insert("transaction_id", JsonValue::from(tx.to_string()));
        }
        let _ = lease;
        let data = self.api("revoke_write_lease", params).map_err(|e| self.fail(e))?;
        if let Some(tab) = self.state.find_tab_mut(doc_id) {
            tab.staged_preview = None;
            tab.tool_preview = None;
            tab.gesture = None;
        }
        self.state.ai.staged_operation_count = 0;
        self.state.ai.last_staged_operation = None;
        let _ = self.poll();
        self.log(
            LogLevel::Info,
            "takeover",
            vec![("document_id", doc_id.to_string().into())],
        );
        Ok(data)
    }

    /// Cancels a running task.
    pub fn cancel_task(&mut self, task_id: &str) -> Result<JsonValue, UiError> {
        let params = json_obj(vec![
            ("task_id", task_id.to_string().into()),
            ("reason", "user_requested".into()),
        ]);
        let data = self.api("cancel_task", params).map_err(|e| self.fail(e))?;
        let _ = self.poll();
        Ok(data)
    }

    /// Undoes the latest AI history entry if it is the current top entry.
    pub fn undo_ai(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "Document not found")));
        };
        let can_undo = b_at(&tab.history, "state.can_undo").unwrap_or(false);
        if !can_undo {
            return Err(self.fail(UiError::new("NOTHING_TO_UNDO", "Nothing to undo")));
        }
        let entries = tab
            .history
            .get("entries")
            .and_then(JsonValue::as_array)
            .map(|items| items.to_vec())
            .unwrap_or_default();
        let Some(top) = entries.first() else {
            return Err(self.fail(UiError::new("NOTHING_TO_UNDO", "History is empty")));
        };
        if s_at(top, "origin.kind") != Some("mcp") {
            return Err(self.fail(UiError::new(
                "INVALID_ARGUMENT",
                "The current top history entry was not created by AI",
            )));
        }
        self.undo(doc_id)
    }

    /// Returns staged preview metadata for the AI lease (for badge/mini-preview),
    /// synchronous wrapper over the two-phase helpers (the web shell releases
    /// the controller lock around Phase B; see [`DesktopApp::prepare_staged_preview`]).
    pub fn staged_preview(&mut self, doc_id: &str) -> Result<JsonValue, UiError> {
        let pending = self.prepare_staged_preview_for(doc_id)?;
        let outcome = pending.run_if_current();
        self.finish_ui_preview(pending, outcome)
    }

    /// Cached crash-recovery journal entries for the recovery dialog.
    pub fn recovery_entries(&self) -> JsonValue {
        JsonValue::Array(self.recovery_entries.clone())
    }

    // ------------------------------------------------------------------
    // Settings, dialogs, commands, shortcuts and snapshots
    // ------------------------------------------------------------------

    /// Applies validated UI settings patches.
    pub fn update_settings(&mut self, patch: &JsonValue) -> Result<(), UiError> {
        let before = self.state.settings.clone();
        self.state.settings.apply_patch(patch).map_err(|e| self.fail(e))?;
        self.state.settings.recovery_dismissed = true;
        let after = self.state.settings.clone();
        let grid_changed = before.show_grid != after.show_grid;
        let onion_toggle = before.onion_enabled != after.onion_enabled;
        let onion_changed = onion_toggle
            || before.onion_type != after.onion_type
            || before.onion_position != after.onion_position
            || before.onion_prev_frames != after.onion_prev_frames
            || before.onion_next_frames != after.onion_next_frames
            || before.onion_opacity_base != after.onion_opacity_base
            || before.onion_opacity_step != after.onion_opacity_step
            || before.onion_loop_tag != after.onion_loop_tag;
        for tab in &mut self.state.tabs {
            if grid_changed {
                tab.view.grid_visible = after.show_grid;
            }
            if onion_toggle {
                tab.view.onion_enabled = after.onion_enabled;
            }
            if onion_changed {
                tab.tiles_valid = false;
            }
        }
        Ok(())
    }

    /// Opens a UI dialog descriptor (used by tests/web shell state).
    pub fn open_dialog(&mut self, kind: &str, data: JsonValue) -> Result<JsonValue, UiError> {
        let title_key = match kind {
            "new_document" => "panel.new_document",
            "open_file" => "panel.open_document",
            "save_as" => "panel.save_as",
            "export" => "panel.export",
            "settings" => "panel.settings",
            "confirm" => "panel.confirm",
            "recovery" => "panel.confirm",
            _ => return Err(self.fail(UiError::new("INVALID_ARGUMENT", "Unknown dialog kind"))),
        };
        let dialog = DialogState {
            kind: kind.to_string(),
            title_key: title_key.to_string(),
            data,
        };
        self.state.dialog = Some(dialog);
        Ok(json_obj(vec![
            ("kind", kind.to_string().into()),
            ("title_key", title_key.to_string().into()),
        ]))
    }

    /// Closes the current dialog.
    pub fn close_dialog(&mut self) {
        self.state.dialog = None;
    }

    fn edit_blocked_reason(&self, doc_id: Option<&str>) -> Option<&'static str> {
        let Some(doc_id) = doc_id else {
            return Some("NO_ACTIVE_DOCUMENT");
        };
        let Some(tab) = self.state.find_tab(doc_id) else {
            return Some("NO_ACTIVE_DOCUMENT");
        };
        if tab.has_ai_lease() {
            return Some("WRITE_LEASE_HELD");
        }
        None
    }

    fn active_doc_id(&self) -> Option<String> {
        self.state.active_document_id.clone()
    }

    fn can_undo(&self) -> bool {
        self.state
            .active_tab()
            .is_some_and(|tab| b_at(&tab.history, "state.can_undo").unwrap_or(false))
            && self
                .edit_blocked_reason(self.state.active_document_id.as_deref())
                .is_none()
    }

    fn can_redo(&self) -> bool {
        self.state
            .active_tab()
            .is_some_and(|tab| b_at(&tab.history, "state.can_redo").unwrap_or(false))
            && self
                .edit_blocked_reason(self.state.active_document_id.as_deref())
                .is_none()
    }

    /// Registry of UI commands with availability and shortcuts.
    pub fn command_catalog(&self) -> JsonValue {
        let active = self.active_doc_id();
        let blocked = self.edit_blocked_reason(active.as_deref());
        let has_doc = active.is_some();
        let has_selection = self
            .state
            .active_tab()
            .is_some_and(|tab| b_at(&tab.selection, "selection.non_empty").unwrap_or(false));
        let can_undo = self.can_undo();
        let can_redo = self.can_redo();
        let can_takeover = self
            .state
            .active_tab()
            .is_some_and(|tab| matches!(tab.lease_holder_kind(), Some("mcp") | Some("system")));
        let has_tasks = self.state.ai.tasks.iter().any(|task| {
            task.get("cancellable")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false)
        });
        let can_undo_ai = can_undo
            && self
                .state
                .active_tab()
                .and_then(|tab| tab.history.get("entries"))
                .and_then(JsonValue::as_array)
                .and_then(|entries| entries.first())
                .is_some_and(|entry| s_at(entry, "origin.kind") == Some("mcp"));
        type CommandDef = (
            &'static str,
            &'static str,
            Option<&'static str>,
            bool,
            Option<&'static str>,
        );
        let defs: Vec<CommandDef> = vec![
            ("file.new", "action.new", Some("Ctrl+N"), true, None),
            ("file.open", "action.open", Some("Ctrl+O"), true, None),
            (
                "file.save",
                "action.save",
                Some("Ctrl+S"),
                has_doc && blocked.is_none(),
                blocked,
            ),
            (
                "file.save_as",
                "action.save_as",
                Some("Ctrl+Shift+S"),
                has_doc && blocked.is_none(),
                blocked,
            ),
            ("file.export", "action.export", Some("Ctrl+E"), has_doc, None),
            ("file.settings", "action.settings", None, true, None),
            (
                "edit.undo",
                "action.undo",
                Some("Ctrl+Z"),
                can_undo,
                blocked.or(Some("NOTHING_TO_UNDO")),
            ),
            (
                "edit.redo",
                "action.redo",
                Some("Ctrl+Y"),
                can_redo,
                blocked.or(Some("NOTHING_TO_UNDO")),
            ),
            (
                "edit.undo_ai",
                "action.undo_ai",
                None,
                can_undo_ai,
                blocked.or(Some("INVALID_ARGUMENT")),
            ),
            (
                "selection.clear",
                "action.clear_selection",
                None,
                has_doc && blocked.is_none(),
                blocked,
            ),
            (
                "selection.invert",
                "action.invert_selection",
                None,
                has_doc && blocked.is_none(),
                blocked,
            ),
            (
                "selection.delete_content",
                "action.delete_selection",
                Some("Delete"),
                has_doc && blocked.is_none() && has_selection,
                blocked.or(Some("NO_SELECTION")),
            ),
            ("ai.takeover", "action.takeover", None, can_takeover, None),
            ("ai.stop_task", "action.stop_task", None, has_tasks, None),
            ("timeline.play", "timeline.play", Some("Space"), has_doc, None),
            ("timeline.pause", "timeline.pause", None, has_doc, None),
            ("timeline.stop", "timeline.stop", None, has_doc, None),
            ("timeline.step_forward", "timeline.step", Some("."), has_doc, None),
            ("timeline.step_back", "timeline.step", Some(","), has_doc, None),
        ];
        let mut commands = Vec::new();
        for (id, label_key, shortcut, enabled, reason) in defs {
            let mut obj = json_obj(vec![
                ("id", id.to_string().into()),
                ("label_key", label_key.to_string().into()),
                ("enabled", enabled.into()),
            ]);
            if let Some(shortcut) = shortcut {
                obj.insert("shortcut", JsonValue::from(shortcut.to_string()));
            }
            if let Some(reason) = reason {
                if !enabled {
                    obj.insert("reason", JsonValue::from(reason.to_string()));
                }
            }
            commands.push(obj);
        }
        for tool in TOOL_IDS {
            let enabled = has_doc && (tool == "zoom" || blocked.is_none());
            let mut obj = json_obj(vec![
                ("id", format!("tool.{tool}").into()),
                ("label_key", format!("tool.{tool}").into()),
                ("enabled", enabled.into()),
            ]);
            if let Some(shortcut) = tool_shortcut(tool) {
                obj.insert("shortcut", JsonValue::from(shortcut.to_string()));
            }
            if !enabled && has_doc {
                obj.insert(
                    "reason",
                    JsonValue::from(blocked.unwrap_or("WRITE_LEASE_HELD").to_string()),
                );
            }
            commands.push(obj);
        }
        JsonValue::Array(commands)
    }

    fn shortcut_to_command(&self, raw: &str) -> Option<String> {
        let normalized = raw.trim().to_ascii_lowercase();
        let mapped = match normalized.as_str() {
            "ctrl+z" => "edit.undo",
            "ctrl+y" | "ctrl+shift+z" => "edit.redo",
            "ctrl+s" => "file.save",
            "ctrl+shift+s" => "file.save_as",
            "ctrl+o" => "file.open",
            "ctrl+n" => "file.new",
            "ctrl+e" => "file.export",
            "delete" | "backspace" => "selection.delete_content",
            "space" => "timeline.play",
            "." => "timeline.step_forward",
            "," => "timeline.step_back",
            "escape" => return None,
            "b" => "tool.pencil",
            "e" => "tool.eraser",
            "i" => "tool.eyedropper",
            "g" => "tool.paint_bucket",
            "l" => "tool.line",
            "u" => "tool.rectangle",
            "shift+u" => "tool.filled_rectangle",
            "o" => "tool.ellipse",
            "shift+o" => "tool.filled_ellipse",
            "m" => "tool.selection",
            "v" => "tool.move",
            "z" => "tool.zoom",
            _ => return None,
        };
        Some(mapped.to_string())
    }

    /// Executes a UI command by id (used by menus, command palette, shortcuts).
    pub fn execute_command(&mut self, command_id: &str, args: &JsonValue) -> Result<JsonValue, UiError> {
        if let Some(tool) = command_id.strip_prefix("tool.") {
            self.select_tool(tool)?;
            return Ok(json_obj(vec![("tool", tool.to_string().into())]));
        }
        match command_id {
            "file.new" => self.open_dialog("new_document", JsonValue::empty_object()),
            "file.open" => self.open_dialog("open_file", JsonValue::empty_object()),
            "file.save" => {
                let Some(doc_id) = self.active_doc_id() else {
                    return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")));
                };
                if let Some(reason) = self.edit_blocked_reason(Some(&doc_id)) {
                    return Err(self.fail(UiError::new(reason, "Editing is blocked")));
                }
                self.save_document_in_root(
                    &doc_id,
                    param_str(args, "path"),
                    param_bool(args, "overwrite").unwrap_or(false),
                    param_str(args, "root_id"),
                )
            }
            "file.save_as" => self.open_dialog("save_as", JsonValue::empty_object()),
            "file.export" => self.open_dialog("export", json_obj(vec![("format", "png".into())])),
            "file.settings" => self.open_dialog("settings", self.state.settings.to_json()),
            "edit.undo" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                if let Some(reason) = self.edit_blocked_reason(Some(&doc_id)) {
                    return Err(self.fail(UiError::new(reason, "Editing is blocked")));
                }
                self.undo(&doc_id)
            }
            "edit.redo" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                if let Some(reason) = self.edit_blocked_reason(Some(&doc_id)) {
                    return Err(self.fail(UiError::new(reason, "Editing is blocked")));
                }
                self.redo(&doc_id)
            }
            "edit.undo_ai" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.undo_ai(&doc_id)
            }
            "selection.clear" => {
                let doc_id = self.require_editable_doc()?;
                self.clear_selection(&doc_id)
            }
            "selection.invert" => {
                let doc_id = self.require_editable_doc()?;
                self.invert_selection(&doc_id)
            }
            "selection.delete_content" => {
                let doc_id = self.require_editable_doc()?;
                let has_selection = self
                    .state
                    .find_tab(&doc_id)
                    .is_some_and(|tab| b_at(&tab.selection, "selection.non_empty").unwrap_or(false));
                if !has_selection {
                    return Ok(json_obj(vec![
                        ("no_change", true.into()),
                        ("handled", false.into()),
                    ]));
                }
                self.delete_selection_content(&doc_id, true)
            }
            "ai.takeover" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.takeover(&doc_id)
            }
            "ai.stop_task" => {
                let task_id = self
                    .state
                    .ai
                    .tasks
                    .iter()
                    .find(|task| task.get("cancellable").and_then(JsonValue::as_bool) == Some(true))
                    .and_then(|task| task.get("task_id"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| self.fail(UiError::new("TASK_NOT_FOUND", "No cancellable task")))?;
                self.cancel_task(&task_id)
            }
            "timeline.play" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                let status = self
                    .state
                    .find_tab(&doc_id)
                    .map(|tab| {
                        s_at(&tab.playback, "playback.status")
                            .unwrap_or("stopped")
                            .to_string()
                    })
                    .unwrap_or_default();
                if status == "playing" {
                    self.playback_pause(&doc_id)
                } else {
                    self.playback_play(&doc_id)
                }
            }
            "timeline.pause" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.playback_pause(&doc_id)
            }
            "timeline.stop" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.playback_stop(&doc_id)
            }
            "timeline.step_forward" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.playback_step(&doc_id, 1)
            }
            "timeline.step_back" => {
                let doc_id = self
                    .active_doc_id()
                    .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))?;
                self.playback_step(&doc_id, -1)
            }
            other => Err(self.fail(UiError::new(
                "INVALID_ARGUMENT",
                format!("Unknown command: {other}"),
            ))),
        }
    }

    fn require_editable_doc(&mut self) -> Result<String, UiError> {
        let Some(doc_id) = self.active_doc_id() else {
            return Err(self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")));
        };
        if let Some(reason) = self.edit_blocked_reason(Some(&doc_id)) {
            return Err(self.fail(UiError::new(reason, "Editing is blocked")));
        }
        Ok(doc_id)
    }

    /// Handles a keyboard shortcut string (e.g. `Ctrl+Z`, `B`, `Space`).
    pub fn handle_shortcut(&mut self, shortcut: &str) -> Result<JsonValue, UiError> {
        if shortcut.trim().eq_ignore_ascii_case("escape") {
            if let Some(doc_id) = self.active_doc_id() {
                if self
                    .state
                    .find_tab(&doc_id)
                    .is_some_and(|tab| tab.has_active_gesture())
                {
                    let result = self.pointer_cancel(&doc_id)?;
                    return Ok(json_obj(vec![
                        ("command", "gesture.cancel".into()),
                        ("result", result),
                    ]));
                }
            }
            self.close_dialog();
            return Ok(json_obj(vec![("command", "dialog.close".into())]));
        }
        let Some(command_id) = self.shortcut_to_command(shortcut) else {
            return Ok(json_obj(vec![("handled", false.into())]));
        };
        let catalog = self.command_catalog();
        let entry = catalog.as_array().and_then(|commands| {
            commands
                .iter()
                .find(|command| command.get("id").and_then(JsonValue::as_str) == Some(command_id.as_str()))
        });
        let enabled = entry
            .and_then(|command| command.get("enabled").and_then(JsonValue::as_bool))
            .unwrap_or(true);
        if !enabled {
            // Keyboard shortcut on disabled command surfaces the localized blocker.
            let reason = entry
                .and_then(|command| command.get("reason"))
                .and_then(JsonValue::as_str)
                .unwrap_or("WRITE_LEASE_HELD");
            if command_id == "selection.delete_content" && reason == "NO_SELECTION" {
                // Delete/Backspace with nothing selected is a quiet no-op, not an error toast.
                return Ok(json_obj(vec![("handled", false.into())]));
            }
            return Err(self.fail(UiError::new(reason, "Command is not available")));
        }
        let result = self.execute_command(&command_id, &JsonValue::empty_object())?;
        Ok(json_obj(vec![
            ("handled", true.into()),
            ("command", command_id.into()),
            ("result", result),
        ]))
    }

    fn tab_summary(tab: &DocumentTab) -> JsonValue {
        json_obj(vec![
            ("document_id", tab.id.clone().into()),
            ("title", tab.title().into()),
            ("revision", tab.revision().into()),
            ("modified", tab.is_modified().into()),
            (
                "saved_revision",
                tab.saved_revision()
                    .map(JsonValue::from)
                    .unwrap_or(JsonValue::Null),
            ),
            ("ai_lease", tab.has_ai_lease().into()),
        ])
    }

    fn tab_detail(tab: &DocumentTab) -> JsonValue {
        json_obj(vec![
            ("document_id", tab.id.clone().into()),
            ("info", tab.info.clone()),
            ("context", tab.context.clone()),
            (
                "context_id",
                tab.context_id
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "source_root_id",
                tab.source_root_id
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
            ("layers", tab.layers.clone()),
            ("timeline", tab.timeline.clone()),
            ("palette", tab.palette.clone().unwrap_or(JsonValue::Null)),
            ("selection", tab.selection.clone()),
            ("history", tab.history.clone()),
            ("playback", tab.playback.clone()),
            ("view", tab.view.to_json()),
            (
                "tool_preview",
                tab.tool_preview.clone().unwrap_or(JsonValue::Null),
            ),
            (
                "staged_preview",
                tab.staged_preview.clone().unwrap_or(JsonValue::Null),
            ),
            ("gesture_active", tab.has_active_gesture().into()),
            ("refreshed_at_ms", tab.refreshed_at_ms.into()),
            ("resync_count", (tab.resync_count as i64).into()),
        ])
    }

    /// Complete UI snapshot for the web shell/tests.
    pub fn snapshot(&self) -> JsonValue {
        let active = self.state.active_tab();
        let tabs: Vec<JsonValue> = self.state.tabs.iter().map(Self::tab_summary).collect();
        let active_id = self.state.active_document_id.clone();
        let document = active.map(Self::tab_detail).unwrap_or(JsonValue::Null);
        let active_lease = active
            .and_then(DocumentTab::lease)
            .cloned()
            .unwrap_or(JsonValue::Null);
        let ai = json_obj(vec![
            ("lease", active_lease),
            ("tasks", JsonValue::Array(self.state.ai.tasks.clone())),
            (
                "recent_actions",
                JsonValue::Array(self.state.ai.recent_actions.clone()),
            ),
            ("errors", JsonValue::Array(self.state.ai.errors.clone())),
            (
                "staged_operation_count",
                self.state.ai.staged_operation_count.into(),
            ),
            (
                "last_staged_operation",
                self.state
                    .ai
                    .last_staged_operation
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
        ]);
        let strings = i18n::strings(self.state.language());
        json_obj(vec![
            ("ok", true.into()),
            ("version", env!("CARGO_PKG_VERSION").into()),
            (
                "active_document_id",
                active_id.map(JsonValue::String).unwrap_or(JsonValue::Null),
            ),
            ("tabs", JsonValue::Array(tabs)),
            ("document", document),
            ("settings", self.state.settings.to_json()),
            ("strings", strings),
            (
                "languages",
                JsonValue::array(
                    i18n::LANGUAGES
                        .iter()
                        .map(|l| JsonValue::String((*l).to_string())),
                ),
            ),
            (
                "themes",
                JsonValue::array(THEMES.iter().map(|t| JsonValue::String((*t).to_string()))),
            ),
            (
                "tools",
                JsonValue::array(TOOL_IDS.iter().map(|t| JsonValue::String((*t).to_string()))),
            ),
            (
                "blend_modes",
                JsonValue::array(BLEND_MODES.iter().map(|b| JsonValue::String((*b).to_string()))),
            ),
            (
                "sheet_types",
                JsonValue::array(SHEET_TYPES.iter().map(|s| JsonValue::String((*s).to_string()))),
            ),
            (
                "directions",
                JsonValue::array(DIRECTIONS.iter().map(|d| JsonValue::String((*d).to_string()))),
            ),
            ("ai", ai),
            (
                "toasts",
                JsonValue::array(self.state.toasts.iter().map(|t| t.to_json())),
            ),
            (
                "dialog",
                self.state
                    .dialog
                    .as_ref()
                    .map(|d| d.to_json())
                    .unwrap_or(JsonValue::Null),
            ),
            ("commands", self.command_catalog()),
            ("capabilities", self.capabilities.clone()),
            ("mcp_attach", self.mcp_attach.clone().unwrap_or(JsonValue::Null)),
            ("recovery", self.recovery_entries()),
            ("counters", self.state.counters.to_json()),
            ("cache", self.cache.stats()),
            (
                "active_tag_id",
                self.state
                    .active_tag_id
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "active_palette_entry",
                self.state
                    .active_palette_entry
                    .map(|i| (i as i64).into())
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "last_gesture_error",
                self.state
                    .last_gesture_error
                    .clone()
                    .map(JsonValue::String)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }

    /// Dispatches a web-shell API command by endpoint name.
    pub fn web_command(&mut self, name: &str, params: &JsonValue) -> Result<JsonValue, UiError> {
        match name {
            "state" | "poll" => {
                self.poll()?;
                Ok(self.snapshot())
            }
            "canvas" => self.render_canvas(params),
            "command" => {
                let command = req_str(params, "command")?;
                let args = params.get("args").cloned().unwrap_or(JsonValue::empty_object());
                self.execute_command(command, &args)
            }
            "key" => {
                let key = req_str(params, "key")?;
                self.handle_shortcut(key)
            }
            "tool/select" => {
                let tool = req_str(params, "tool")?;
                self.select_tool(tool)?;
                Ok(json_obj(vec![("tool", tool.to_string().into())]))
            }
            "tool/options" => {
                self.update_tool_options(params)?;
                Ok(json_obj(vec![("ok", true.into())]))
            }
            "pointer/down" => {
                let doc_id = self.require_doc_from_params(params)?;
                let x = param_f64(params, "screen_x").unwrap_or(0.0);
                let y = param_f64(params, "screen_y").unwrap_or(0.0);
                let modifiers = params
                    .get("modifiers")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.pointer_down(&doc_id, x, y, &modifiers)
            }
            "pointer/move" => {
                let doc_id = self.require_doc_from_params(params)?;
                let x = param_f64(params, "screen_x").unwrap_or(0.0);
                let y = param_f64(params, "screen_y").unwrap_or(0.0);
                let modifiers = params
                    .get("modifiers")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.pointer_move(&doc_id, x, y, &modifiers)
            }
            "pointer/up" => {
                let doc_id = self.require_doc_from_params(params)?;
                let x = param_f64(params, "screen_x").unwrap_or(0.0);
                let y = param_f64(params, "screen_y").unwrap_or(0.0);
                let modifiers = params
                    .get("modifiers")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.pointer_up(&doc_id, x, y, &modifiers)
            }
            "pointer/cancel" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.pointer_cancel(&doc_id)
            }
            "document/new" => {
                let doc_id = self.create_document(params)?;
                Ok(json_obj(vec![("document_id", doc_id.into())]))
            }
            "document/open" => {
                let doc_id = self.open_document(params)?;
                Ok(json_obj(vec![("document_id", doc_id.into())]))
            }
            "document/save" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.save_document_in_root(
                    &doc_id,
                    param_str(params, "path"),
                    param_bool(params, "overwrite").unwrap_or(false),
                    param_str(params, "root_id"),
                )
            }
            "document/close" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.close_document(
                    &doc_id,
                    param_bool(params, "save").unwrap_or(false),
                    param_bool(params, "discard").unwrap_or(false),
                )
            }
            "document/activate" => {
                let doc_id = req_str(params, "document_id")?.to_string();
                self.set_active_document(&doc_id)?;
                Ok(json_obj(vec![("document_id", doc_id.into())]))
            }
            "document/export" => {
                let doc_id = self.require_doc_from_params(params)?;
                let format = req_str(params, "format")?.to_string();
                let operation = match format.as_str() {
                    "png" => "export_png",
                    "gif" => "export_gif",
                    "spritesheet" => "export_spritesheet",
                    "json_metadata" | "json" => "export_json_metadata",
                    "ase" | "aseprite" => "export_ase",
                    other => {
                        return Err(self.fail(UiError::new(
                            "INVALID_ARGUMENT",
                            format!("Unknown export format {other}"),
                        )))
                    }
                };
                let export_params = params
                    .get("params")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.export_document(&doc_id, operation, &export_params)
            }
            "document/export_preview" => {
                let doc_id = self.require_doc_from_params(params)?;
                let preview_params = params
                    .get("params")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.export_preview(&doc_id, &preview_params)
            }
            "view/update" => {
                let doc_id = self.require_doc_from_params(params)?;
                let patch = params.get("patch").unwrap_or(params);
                if let Some(tab) = self.state.find_tab_mut(&doc_id) {
                    let prev_onion = tab.view.onion_enabled;
                    let prev_staged = tab.view.staged_preview;
                    let result = tab.view.apply_view_patch(patch);
                    if result.is_err() {
                        return Err(self.fail(result.expect_err("view patch failed")));
                    }
                    if tab.view.onion_enabled != prev_onion || tab.view.staged_preview != prev_staged {
                        tab.tiles_valid = false;
                    }
                }
                Ok(json_obj(vec![("ok", true.into())]))
            }
            "layer/select" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                self.select_layer(&doc_id, &layer_id)?;
                Ok(json_obj(vec![("layer_id", layer_id.into())]))
            }
            "layer/create" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.create_layer(&doc_id, &strip_doc_id(params))
            }
            "layer/delete" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                self.delete_layer(&doc_id, &layer_id, param_bool(params, "confirm").unwrap_or(false))
            }
            "layer/rename" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                let name = req_str(params, "name")?.to_string();
                self.rename_layer(&doc_id, &layer_id, &name)
            }
            "layer/duplicate" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = param_str(params, "layer_id")
                    .map(str::to_string)
                    .or_else(|| {
                        self.state
                            .find_tab(&doc_id)
                            .and_then(|tab| s_at(&tab.context, "context.active_layer_id"))
                            .map(str::to_string)
                    })
                    .ok_or_else(|| {
                        self.fail(UiError::new(
                            "INVALID_ARGUMENT",
                            "Missing required parameter 'layer_id'",
                        ))
                    })?;
                let name = param_str(params, "name").map(str::to_string);
                self.duplicate_layer(&doc_id, &layer_id, name.as_deref())
            }
            "layer/move" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                self.move_layer(
                    &doc_id,
                    &layer_id,
                    param_str(params, "parent_id"),
                    param_i64(params, "index"),
                )
            }
            "layer/visibility" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                let visible = param_bool(params, "visible").unwrap_or(true);
                self.set_layer_visibility(&doc_id, &layer_id, visible)
            }
            "layer/opacity" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                let opacity = param_i64(params, "opacity").unwrap_or(255);
                self.set_layer_opacity(&doc_id, &layer_id, opacity)
            }
            "layer/blend" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                let mode = req_str(params, "blend_mode")?.to_string();
                self.set_layer_blend_mode(&doc_id, &layer_id, &mode)
            }
            "layer/properties" => {
                let doc_id = self.require_doc_from_params(params)?;
                let layer_id = req_str(params, "layer_id")?.to_string();
                let patch = params
                    .get("patch")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.set_layer_properties(&doc_id, &layer_id, &patch)
            }
            "frame/select" => {
                let doc_id = self.require_doc_from_params(params)?;
                let frame_id = param_str(params, "frame_id");
                let index = param_i64(params, "frame_index");
                self.select_frame(&doc_id, frame_id, index)?;
                Ok(json_obj(vec![("ok", true.into())]))
            }
            "frame/create" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.create_frame(&doc_id, &strip_doc_id(params))
            }
            "frame/duplicate" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.duplicate_frame(&doc_id, &strip_doc_id(params))
            }
            "frame/delete" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.delete_frame(
                    &doc_id,
                    param_str(params, "frame_id"),
                    param_i64(params, "frame_index"),
                    param_bool(params, "confirm").unwrap_or(false),
                )
            }
            "frame/duration" => {
                let doc_id = self.require_doc_from_params(params)?;
                let duration = param_i64(params, "duration_ms").unwrap_or(100);
                self.set_frame_duration(
                    &doc_id,
                    param_str(params, "frame_id"),
                    param_i64(params, "frame_index"),
                    duration,
                )
            }
            "tag/create" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.create_tag(&doc_id, &strip_doc_id(params))
            }
            "tag/update" => {
                let doc_id = self.require_doc_from_params(params)?;
                let tag_id = req_str(params, "tag_id")?.to_string();
                self.update_tag(&doc_id, &tag_id, &strip_doc_id(params))
            }
            "tag/delete" => {
                let doc_id = self.require_doc_from_params(params)?;
                let tag_id = req_str(params, "tag_id")?.to_string();
                self.delete_tag(&doc_id, &tag_id)
            }
            "palette/select" => {
                let doc_id = self.require_doc_from_params(params)?;
                let index = param_i64(params, "index").unwrap_or(0) as usize;
                let foreground = param_bool(params, "foreground").unwrap_or(true);
                self.select_palette_color(&doc_id, index, foreground)?;
                self.state.active_palette_entry = Some(index);
                Ok(json_obj(vec![("index", (index as i64).into())]))
            }
            "palette/color" => {
                let doc_id = self.require_doc_from_params(params)?;
                let hex = req_str(params, "hex")?.to_string();
                let foreground = param_bool(params, "foreground").unwrap_or(true);
                self.set_color(&doc_id, foreground, &hex)?;
                Ok(json_obj(vec![("hex", hex.into())]))
            }
            "palette/swap" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.swap_colors(&doc_id)?;
                Ok(json_obj(vec![("ok", true.into())]))
            }
            "palette/add" => {
                let doc_id = self.require_doc_from_params(params)?;
                let hex = normalize_hex(req_str(params, "hex")?)?;
                let mut api_params = json_obj(vec![("color", hex_color(&hex))]);
                if let Some(name) = param_str(params, "name") {
                    api_params.insert("name", JsonValue::from(name.to_string()));
                }
                self.add_palette_color(&doc_id, &api_params)
            }
            "palette/remove" => {
                let doc_id = self.require_doc_from_params(params)?;
                let index = param_i64(params, "index").unwrap_or(0);
                self.remove_palette_color(&doc_id, index, param_bool(params, "confirm").unwrap_or(false))
            }
            "palette/set_color" => {
                let doc_id = self.require_doc_from_params(params)?;
                let index = param_i64(params, "index").unwrap_or(0);
                let hex = req_str(params, "hex")?.to_string();
                self.set_palette_color(&doc_id, index, &hex)
            }
            "palette/create" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.create_palette(&doc_id, &strip_doc_id(params))
            }
            "selection/clear" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.clear_selection(&doc_id)
            }
            "selection/invert" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.invert_selection(&doc_id)
            }
            "selection/delete_content" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.delete_selection_content(&doc_id, param_bool(params, "confirm").unwrap_or(false))
            }
            "selection/move" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.move_selection(
                    &doc_id,
                    param_i64(params, "dx").unwrap_or(0),
                    param_i64(params, "dy").unwrap_or(0),
                )
            }
            "history/undo" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.undo(&doc_id)
            }
            "history/redo" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.redo(&doc_id)
            }
            "playback/play" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.playback_play(&doc_id)
            }
            "playback/pause" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.playback_pause(&doc_id)
            }
            "playback/stop" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.playback_stop(&doc_id)
            }
            "playback/step" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.playback_step(&doc_id, param_i64(params, "delta").unwrap_or(1))
            }
            "playback/speed" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.playback_set_speed(&doc_id, param_f64(params, "speed").unwrap_or(1.0))
            }
            "playback/mode" => {
                let doc_id = self.require_doc_from_params(params)?;
                let mode = req_str(params, "mode")?.to_string();
                self.playback_set_mode(&doc_id, &mode)
            }
            "settings/update" => {
                self.update_settings(params)?;
                Ok(self.state.settings.to_json())
            }
            "settings/reset" => {
                let roots = self.state.settings.workspace_roots.clone();
                let serial = self.state.settings.next_root_serial;
                self.state.settings = UiSettings::default();
                self.state.settings.workspace_roots = roots;
                self.state.settings.next_root_serial = serial;
                Ok(self.state.settings.to_json())
            }
            "roots/list" => Ok(json_obj(vec![(
                "roots",
                self.state
                    .settings
                    .to_json()
                    .get("workspace_roots")
                    .cloned()
                    .unwrap_or(JsonValue::Array(Vec::new())),
            )])),
            "roots/add" => {
                let path = req_str(params, "path")?.to_string();
                let name = param_str(params, "display_name");
                let writable = param_bool(params, "writable").unwrap_or(true);
                self.add_workspace_root(&path, name, writable)
            }
            "roots/remove" => {
                let root_id = req_str(params, "root_id")?.to_string();
                self.remove_workspace_root(&root_id)?;
                Ok(json_obj(vec![("ok", true.into())]))
            }
            "roots/files" => {
                let root_id = param_str(params, "root_id");
                let subdir = param_str(params, "subdir").unwrap_or("");
                self.list_workspace_entries(root_id, subdir)
            }
            "recent/list" => self.list_recent_documents(),
            "ai/takeover" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.takeover(&doc_id)
            }
            "ai/cancel_task" => {
                let task_id = req_str(params, "task_id")?.to_string();
                self.cancel_task(&task_id)
            }
            "ai/undo" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.undo_ai(&doc_id)
            }
            "ai/staged_preview" => {
                let doc_id = self.require_doc_from_params(params)?;
                self.staged_preview(&doc_id)
            }
            "dialog/open" => {
                let kind = req_str(params, "kind")?.to_string();
                let data = params
                    .get("data")
                    .cloned()
                    .unwrap_or_else(JsonValue::empty_object);
                self.open_dialog(&kind, data)
            }
            "dialog/close" => {
                self.close_dialog();
                Ok(json_obj(vec![("closed", true.into())]))
            }
            "toast/dismiss" => {
                let id = param_i64(params, "id");
                if let Some(id) = id {
                    self.state.toasts.retain(|toast| toast.id != id as u64);
                }
                Ok(json_obj(vec![("dismissed", true.into())]))
            }
            "recovery/list" => self.recovery_list(),
            "recovery/restore" => {
                let entry_id = req_str(params, "entry_id")?.to_string();
                let revision = param_i64(params, "revision");
                let doc_id = self.recovery_restore(&entry_id, revision)?;
                Ok(json_obj(vec![("document_id", doc_id.into())]))
            }
            "recovery/discard" => {
                let entry_id = req_str(params, "entry_id")?.to_string();
                let revision = param_i64(params, "revision");
                self.recovery_discard(&entry_id, revision)?;
                Ok(json_obj(vec![
                    ("discarded", true.into()),
                    ("entry_id", entry_id.into()),
                ]))
            }
            other => Err(self.fail(UiError::new(
                "INVALID_ARGUMENT",
                format!("Unknown UI endpoint: {other}"),
            ))),
        }
    }

    fn require_doc_from_params(&mut self, params: &JsonValue) -> Result<String, UiError> {
        if let Some(doc_id) = param_str(params, "document_id") {
            return Ok(doc_id.to_string());
        }
        self.active_doc_id()
            .ok_or_else(|| self.fail(UiError::new("NO_ACTIVE_DOCUMENT", "No active document")))
    }
}

fn strip_doc_id(params: &JsonValue) -> JsonValue {
    let mut out = params.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.remove("document_id");
    }
    out
}

fn tool_shortcut(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "pencil" => "B",
        "eraser" => "E",
        "eyedropper" => "I",
        "paint_bucket" => "G",
        "line" => "L",
        "rectangle" => "U",
        "filled_rectangle" => "Shift+U",
        "ellipse" => "O",
        "filled_ellipse" => "Shift+O",
        "selection" => "M",
        "move" => "V",
        "zoom" => "Z",
        _ => return None,
    })
}
