//! UI state: settings, per-tab view state/query cache, toasts, dialogs and
//! AI Activity summaries. State is presentation/cache only; document truth is
//! always in `PixoraApp`.

use std::collections::BTreeMap;

use pixora_app::JsonValue;

use crate::i18n;

pub const THEMES: [&str; 3] = ["dark", "light", "system"];
pub const TOOL_IDS: [&str; 12] = [
    "pencil",
    "eraser",
    "eyedropper",
    "paint_bucket",
    "line",
    "rectangle",
    "filled_rectangle",
    "ellipse",
    "filled_ellipse",
    "selection",
    "move",
    "zoom",
];
pub const BLEND_MODES: [&str; 19] = [
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "color_dodge",
    "color_burn",
    "hard_light",
    "soft_light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
    "addition",
    "subtract",
    "divide",
];
pub const SHEET_TYPES: [&str; 5] = ["horizontal", "vertical", "rows", "columns", "packed"];
pub const DIRECTIONS: [&str; 4] = ["forward", "reverse", "ping_pong", "ping_pong_reverse"];

/// Structured UI error (mirrors the Application API error envelope).
#[derive(Clone, Debug, PartialEq)]
pub struct UiError {
    /// Stable machine-readable error code.
    pub code: String,
    /// Diagnostic English server/UI message.
    pub message: String,
    /// Optional structured details.
    pub details: Option<JsonValue>,
    /// Whether the operation may be retried later.
    pub retryable: bool,
}

impl UiError {
    /// Creates a simple UI error.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            details: None,
            retryable: false,
        }
    }

    /// Adds structured details.
    #[must_use]
    pub fn with_details(mut self, details: JsonValue) -> Self {
        self.details = Some(details);
        self
    }

    /// Marks the error retryable.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    /// Parses an Application API `ErrorEnvelope` error object.
    pub fn from_api_error(error: &JsonValue) -> Self {
        let code = error
            .get("code")
            .and_then(JsonValue::as_str)
            .unwrap_or("INTERNAL_ERROR")
            .to_string();
        let message = error
            .get("message")
            .and_then(JsonValue::as_str)
            .unwrap_or("Application API error")
            .to_string();
        let retryable = error
            .get("retryable")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let details = error.get("details").filter(|value| !value.is_null()).cloned();
        Self {
            code,
            message,
            details,
            retryable,
        }
    }

    /// Localized message for UI display.
    pub fn localized(&self, language: &str) -> String {
        i18n::localize_error(language, &self.code, &self.message)
    }

    /// JSON representation for the web shell.
    pub fn to_json(&self, language: &str) -> JsonValue {
        let mut obj = JsonValue::object([
            ("code", self.code.clone().into()),
            ("message", self.message.clone().into()),
            ("localized_message", self.localized(language).into()),
            ("retryable", self.retryable.into()),
        ]);
        if let Some(details) = &self.details {
            obj.insert("details", details.clone());
        }
        obj
    }
}

/// One workspace root known to the desktop shell (path is kept UI-side for
/// the file browser; Application API still enforces its own root-jail).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSetting {
    pub root_id: String,
    pub display_name: String,
    pub path: String,
    pub writable: bool,
}

impl RootSetting {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("root_id", self.root_id.clone().into()),
            ("display_name", self.display_name.clone().into()),
            ("path", self.path.clone().into()),
            ("writable", self.writable.into()),
        ])
    }
}

/// User/UI preferences (persistable JSON; never part of document/Undo).
#[derive(Clone, Debug)]
pub struct UiSettings {
    pub theme: String,
    pub language: String,
    pub ui_scale: f64,
    pub reduce_motion: bool,
    pub high_contrast: bool,
    pub large_targets: bool,
    pub autosave_enabled: bool,
    pub autosave_interval_secs: i64,
    pub show_grid: bool,
    pub onion_enabled: bool,
    pub onion_type: String,
    pub onion_position: String,
    pub onion_prev_frames: i64,
    pub onion_next_frames: i64,
    pub onion_opacity_base: i64,
    pub onion_opacity_step: i64,
    pub onion_loop_tag: bool,
    pub confirmation_dialogs: bool,
    pub workspace_roots: Vec<RootSetting>,
    pub next_root_serial: u64,
    pub mcp_profile: String,
    pub mcp_confirmation_policy: String,
    pub mcp_http_enabled: bool,
    pub mcp_http_port: u16,
    pub recovery_dismissed: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            language: "ru".into(),
            ui_scale: 1.0,
            reduce_motion: false,
            high_contrast: false,
            large_targets: false,
            autosave_enabled: true,
            autosave_interval_secs: 60,
            show_grid: false,
            onion_enabled: false,
            onion_type: "merge".into(),
            onion_position: "behind".into(),
            onion_prev_frames: 1,
            onion_next_frames: 1,
            onion_opacity_base: 68,
            onion_opacity_step: 28,
            onion_loop_tag: true,
            confirmation_dialogs: true,
            workspace_roots: Vec::new(),
            next_root_serial: 1,
            mcp_profile: "artist".into(),
            mcp_confirmation_policy: "elicitation".into(),
            mcp_http_enabled: false,
            mcp_http_port: 0,
            recovery_dismissed: true,
        }
    }
}

impl UiSettings {
    /// Applies a JSON patch, validating enumerations/ranges.
    pub fn apply_patch(&mut self, patch: &JsonValue) -> Result<(), UiError> {
        let Some(obj) = patch.as_object() else {
            return Err(UiError::new(
                "INVALID_ARGUMENT",
                "settings patch must be an object",
            ));
        };
        if let Some(value) = obj.get("theme").and_then(JsonValue::as_str) {
            if !THEMES.contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "theme must be dark, light or system",
                ));
            }
            self.theme = value.to_string();
        }
        if let Some(value) = obj.get("language").and_then(JsonValue::as_str) {
            if !i18n::LANGUAGES.contains(&value) {
                return Err(UiError::new("INVALID_ARGUMENT", "language must be ru or en"));
            }
            self.language = value.to_string();
        }
        if let Some(value) = obj.get("ui_scale").and_then(JsonValue::as_f64) {
            if !(0.75..=2.0).contains(&value) {
                return Err(UiError::new("INVALID_ARGUMENT", "ui_scale must be in 0.75..=2.0"));
            }
            self.ui_scale = value;
        }
        if let Some(value) = obj.get("reduce_motion").and_then(JsonValue::as_bool) {
            self.reduce_motion = value;
        }
        if let Some(value) = obj.get("high_contrast").and_then(JsonValue::as_bool) {
            self.high_contrast = value;
        }
        if let Some(value) = obj.get("large_targets").and_then(JsonValue::as_bool) {
            self.large_targets = value;
        }
        if let Some(value) = obj.get("autosave_enabled").and_then(JsonValue::as_bool) {
            self.autosave_enabled = value;
        }
        if let Some(value) = obj.get("autosave_interval_secs").and_then(JsonValue::as_i64) {
            if !(5..=3600).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "autosave_interval_secs must be in 5..=3600",
                ));
            }
            self.autosave_interval_secs = value;
        }
        if let Some(value) = obj.get("show_grid").and_then(JsonValue::as_bool) {
            self.show_grid = value;
        }
        if let Some(value) = obj.get("onion_enabled").and_then(JsonValue::as_bool) {
            self.onion_enabled = value;
        }
        if let Some(value) = obj.get("onion_type").and_then(JsonValue::as_str) {
            if !matches!(value, "merge" | "red_blue_tint") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_type must be merge or red_blue_tint",
                ));
            }
            self.onion_type = value.to_string();
        }
        if let Some(value) = obj.get("onion_position").and_then(JsonValue::as_str) {
            if !matches!(value, "behind" | "in_front") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_position must be behind or in_front",
                ));
            }
            self.onion_position = value.to_string();
        }
        if let Some(value) = obj.get("onion_prev_frames").and_then(JsonValue::as_i64) {
            if !(0..=8).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_prev_frames must be in 0..=8",
                ));
            }
            self.onion_prev_frames = value;
        }
        if let Some(value) = obj.get("onion_next_frames").and_then(JsonValue::as_i64) {
            if !(0..=8).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_next_frames must be in 0..=8",
                ));
            }
            self.onion_next_frames = value;
        }
        if let Some(value) = obj.get("onion_opacity_base").and_then(JsonValue::as_i64) {
            if !(0..=255).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_opacity_base must be in 0..=255",
                ));
            }
            self.onion_opacity_base = value;
        }
        if let Some(value) = obj.get("onion_opacity_step").and_then(JsonValue::as_i64) {
            if !(0..=255).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "onion_opacity_step must be in 0..=255",
                ));
            }
            self.onion_opacity_step = value;
        }
        if let Some(value) = obj.get("onion_loop_tag").and_then(JsonValue::as_bool) {
            self.onion_loop_tag = value;
        }
        if let Some(value) = obj.get("confirmation_dialogs").and_then(JsonValue::as_bool) {
            self.confirmation_dialogs = value;
        }
        if let Some(value) = obj.get("mcp_profile").and_then(JsonValue::as_str) {
            if !matches!(value, "viewer" | "artist" | "editor" | "exporter" | "admin") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "mcp_profile must be viewer, editor, exporter or admin (artist is a legacy alias)",
                ));
            }
            self.mcp_profile = value.to_string();
        }
        if let Some(value) = obj.get("mcp_confirmation_policy").and_then(JsonValue::as_str) {
            if !matches!(value, "elicitation" | "explicit_arg" | "disabled" | "deny") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "mcp_confirmation_policy must be elicitation, explicit_arg, disabled or deny",
                ));
            }
            self.mcp_confirmation_policy = value.to_string();
        }
        if let Some(value) = obj.get("mcp_http_enabled").and_then(JsonValue::as_bool) {
            self.mcp_http_enabled = value;
        }
        if let Some(value) = obj.get("mcp_http_port").and_then(JsonValue::as_i64) {
            if !(0..=65535).contains(&value) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "mcp_http_port must be in 0..=65535",
                ));
            }
            self.mcp_http_port = value as u16;
        }
        Ok(())
    }

    /// Serializes settings for the web shell.
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("theme", self.theme.clone().into()),
            ("language", self.language.clone().into()),
            ("ui_scale", JsonValue::Float(self.ui_scale)),
            ("reduce_motion", self.reduce_motion.into()),
            ("high_contrast", self.high_contrast.into()),
            ("large_targets", self.large_targets.into()),
            ("autosave_enabled", self.autosave_enabled.into()),
            ("autosave_interval_secs", self.autosave_interval_secs.into()),
            ("show_grid", self.show_grid.into()),
            ("onion_enabled", self.onion_enabled.into()),
            ("onion_type", self.onion_type.clone().into()),
            ("onion_position", self.onion_position.clone().into()),
            ("onion_prev_frames", self.onion_prev_frames.into()),
            ("onion_next_frames", self.onion_next_frames.into()),
            ("onion_opacity_base", self.onion_opacity_base.into()),
            ("onion_opacity_step", self.onion_opacity_step.into()),
            ("onion_loop_tag", self.onion_loop_tag.into()),
            ("confirmation_dialogs", self.confirmation_dialogs.into()),
            (
                "workspace_roots",
                JsonValue::array(self.workspace_roots.iter().map(RootSetting::to_json)),
            ),
            ("mcp_profile", self.mcp_profile.clone().into()),
            (
                "mcp_confirmation_policy",
                self.mcp_confirmation_policy.clone().into(),
            ),
            ("mcp_http_enabled", self.mcp_http_enabled.into()),
            ("mcp_http_port", i64::from(self.mcp_http_port).into()),
        ])
    }
}

/// Per-tool UI options (validated/mapped to API tool parameters by controller).
#[derive(Clone, Debug)]
pub struct ToolOptions {
    pub size: u32,
    pub opacity: u32,
    pub ink: String,
    pub brush_shape: String,
    pub selection_operation: String,
    pub move_mode: String,
    pub tolerance: u32,
    pub contiguous: bool,
    pub sample_merged: bool,
}

impl Default for ToolOptions {
    fn default() -> Self {
        Self {
            size: 1,
            opacity: 255,
            ink: "normal".into(),
            brush_shape: "square".into(),
            selection_operation: "replace".into(),
            move_mode: "auto".into(),
            tolerance: 0,
            contiguous: true,
            sample_merged: false,
        }
    }
}

impl ToolOptions {
    pub fn apply_patch(&mut self, patch: &JsonValue) -> Result<(), UiError> {
        let Some(obj) = patch.as_object() else {
            return Err(UiError::new("INVALID_ARGUMENT", "tool options must be an object"));
        };
        if let Some(value) = obj.get("size").and_then(JsonValue::as_i64) {
            if !(1..=64).contains(&value) {
                return Err(UiError::new("INVALID_ARGUMENT", "brush size must be in 1..=64"));
            }
            self.size = value as u32;
        }
        if let Some(value) = obj.get("opacity").and_then(JsonValue::as_i64) {
            if !(0..=255).contains(&value) {
                return Err(UiError::new("INVALID_ARGUMENT", "opacity must be in 0..=255"));
            }
            self.opacity = value as u32;
        }
        if let Some(value) = obj.get("ink").and_then(JsonValue::as_str) {
            if !matches!(value, "normal" | "copy") {
                return Err(UiError::new("INVALID_ARGUMENT", "ink must be normal or copy"));
            }
            self.ink = value.to_string();
        }
        if let Some(value) = obj.get("brush_shape").and_then(JsonValue::as_str) {
            if !matches!(value, "square" | "circle" | "pixel") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "brush_shape must be square, circle or pixel",
                ));
            }
            self.brush_shape = value.to_string();
        }
        if let Some(value) = obj.get("selection_operation").and_then(JsonValue::as_str) {
            if !matches!(value, "replace" | "add" | "subtract" | "intersect") {
                return Err(UiError::new("INVALID_ARGUMENT", "invalid selection operation"));
            }
            self.selection_operation = value.to_string();
        }
        if let Some(value) = obj.get("move_mode").and_then(JsonValue::as_str) {
            if !matches!(value, "auto" | "cel" | "pixels") {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "move_mode must be auto, cel or pixels",
                ));
            }
            self.move_mode = value.to_string();
        }
        if let Some(value) = obj.get("tolerance").and_then(JsonValue::as_i64) {
            if !(0..=255).contains(&value) {
                return Err(UiError::new("INVALID_ARGUMENT", "tolerance must be in 0..=255"));
            }
            self.tolerance = value as u32;
        }
        if let Some(value) = obj.get("contiguous").and_then(JsonValue::as_bool) {
            self.contiguous = value;
        }
        if let Some(value) = obj.get("sample_merged").and_then(JsonValue::as_bool) {
            self.sample_merged = value;
        }
        Ok(())
    }

    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("size", i64::from(self.size).into()),
            ("opacity", i64::from(self.opacity).into()),
            ("ink", self.ink.clone().into()),
            ("brush_shape", self.brush_shape.clone().into()),
            ("selection_operation", self.selection_operation.clone().into()),
            ("move_mode", self.move_mode.clone().into()),
            ("tolerance", i64::from(self.tolerance).into()),
            ("contiguous", self.contiguous.into()),
            ("sample_merged", self.sample_merged.into()),
        ])
    }
}

/// Per-tab presentation state (ViewState / Editor session).
#[derive(Clone, Debug)]
pub struct ViewState {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub current_tool: String,
    pub tool_options: ToolOptions,
    pub grid_visible: bool,
    pub onion_enabled: bool,
    pub staged_preview: bool,
    pub cursor_canvas: Option<(i32, i32)>,
    pub playback_speed: f64,
    pub playback_mode: String,
    pub playback_tag: Option<String>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 4.0,
            pan_x: 32.0,
            pan_y: 32.0,
            viewport_width: 640,
            viewport_height: 480,
            current_tool: "pencil".into(),
            tool_options: ToolOptions::default(),
            grid_visible: false,
            onion_enabled: false,
            staged_preview: true,
            cursor_canvas: None,
            playback_speed: 1.0,
            playback_mode: "loop".into(),
            playback_tag: None,
        }
    }
}

impl ViewState {
    /// Screen pixel -> canvas pixel (nearest, floor).
    pub fn screen_to_canvas(&self, screen_x: f64, screen_y: f64) -> (i32, i32) {
        let cx = ((screen_x - self.pan_x) / self.zoom).floor() as i32;
        let cy = ((screen_y - self.pan_y) / self.zoom).floor() as i32;
        (cx, cy)
    }

    /// Canvas pixel top-left -> screen coordinates.
    pub fn canvas_to_screen(&self, canvas_x: f64, canvas_y: f64) -> (f64, f64) {
        (
            canvas_x * self.zoom + self.pan_x,
            canvas_y * self.zoom + self.pan_y,
        )
    }

    /// Applies zoom keeping the canvas point under `anchor` fixed.
    pub fn set_zoom_around(&mut self, zoom: f64, anchor_x: f64, anchor_y: f64) {
        let new_zoom = zoom.clamp(0.125, 64.0);
        let canvas_x = (anchor_x - self.pan_x) / self.zoom;
        let canvas_y = (anchor_y - self.pan_y) / self.zoom;
        self.zoom = new_zoom;
        self.pan_x = anchor_x - canvas_x * new_zoom;
        self.pan_y = anchor_y - canvas_y * new_zoom;
    }

    /// Pan the viewport.
    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        self.pan_x += dx;
        self.pan_y += dy;
    }

    /// Updates zoom/pan/viewport from an API/HTTP request.
    pub fn apply_view_patch(&mut self, patch: &JsonValue) -> Result<(), UiError> {
        if let Some(zoom) = patch.get("zoom").and_then(JsonValue::as_f64) {
            if !(0.125..=64.0).contains(&zoom) {
                return Err(UiError::new("INVALID_ARGUMENT", "zoom must be in 0.125..=64"));
            }
            self.zoom = zoom;
        }
        if let Some(pan_x) = patch.get("pan_x").and_then(JsonValue::as_f64) {
            self.pan_x = pan_x.clamp(-100_000.0, 100_000.0);
        }
        if let Some(pan_y) = patch.get("pan_y").and_then(JsonValue::as_f64) {
            self.pan_y = pan_y.clamp(-100_000.0, 100_000.0);
        }
        if let Some(width) = patch.get("viewport_width").and_then(JsonValue::as_i64) {
            if !(64..=4096).contains(&width) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "viewport_width must be in 64..=4096",
                ));
            }
            self.viewport_width = width as u32;
        }
        if let Some(height) = patch.get("viewport_height").and_then(JsonValue::as_i64) {
            if !(64..=4096).contains(&height) {
                return Err(UiError::new(
                    "INVALID_ARGUMENT",
                    "viewport_height must be in 64..=4096",
                ));
            }
            self.viewport_height = height as u32;
        }
        if let Some(value) = patch.get("grid_visible").and_then(JsonValue::as_bool) {
            self.grid_visible = value;
        }
        if let Some(value) = patch.get("onion_enabled").and_then(JsonValue::as_bool) {
            self.onion_enabled = value;
        }
        if let Some(value) = patch.get("staged_preview").and_then(JsonValue::as_bool) {
            self.staged_preview = value;
        }
        if let Some(value) = patch.get("cursor_x").and_then(JsonValue::as_i64) {
            if let Some(y) = patch.get("cursor_y").and_then(JsonValue::as_i64) {
                self.cursor_canvas = Some((value as i32, y as i32));
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("zoom", JsonValue::Float(self.zoom)),
            ("pan_x", JsonValue::Float(self.pan_x)),
            ("pan_y", JsonValue::Float(self.pan_y)),
            ("viewport_width", i64::from(self.viewport_width).into()),
            ("viewport_height", i64::from(self.viewport_height).into()),
            ("current_tool", self.current_tool.clone().into()),
            ("tool_options", self.tool_options.to_json()),
            ("grid_visible", self.grid_visible.into()),
            ("onion_enabled", self.onion_enabled.into()),
            ("staged_preview", self.staged_preview.into()),
            ("playback_speed", JsonValue::Float(self.playback_speed)),
            ("playback_mode", self.playback_mode.clone().into()),
        ]);
        if let Some((x, y)) = self.cursor_canvas {
            obj.insert(
                "cursor",
                JsonValue::object([("x", i64::from(x).into()), ("y", i64::from(y).into())]),
            );
        }
        if let Some(tag) = &self.playback_tag {
            obj.insert("playback_tag", JsonValue::from(tag.clone()));
        }
        obj
    }
}

/// Active interactive gesture on a document tab.
#[derive(Clone, Debug)]
pub struct GestureState {
    pub session_id: String,
    pub tool_id: String,
    pub mutates_document: bool,
    pub transaction_id: Option<String>,
    pub start_canvas: (i32, i32),
    pub last_canvas: (i32, i32),
}

/// Cached data for one document tab.
#[derive(Clone, Debug)]
pub struct DocumentTab {
    pub id: String,
    pub info: JsonValue,
    pub context: JsonValue,
    pub context_id: Option<String>,
    pub source_root_id: Option<String>,
    pub layers: JsonValue,
    pub timeline: JsonValue,
    pub palette: Option<JsonValue>,
    pub selection: JsonValue,
    pub history: JsonValue,
    pub playback: JsonValue,
    pub view: ViewState,
    pub gesture: Option<GestureState>,
    pub tool_preview: Option<JsonValue>,
    pub staged_preview: Option<JsonValue>,
    pub last_scene_token: Option<String>,
    pub last_render_token: Option<String>,
    pub tiles_valid: bool,
    pub last_staged: bool,
    pub refreshed_at_ms: u64,
    pub resync_count: u64,
}

impl DocumentTab {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            info: JsonValue::empty_object(),
            context: JsonValue::empty_object(),
            context_id: None,
            source_root_id: None,
            layers: JsonValue::empty_object(),
            timeline: JsonValue::empty_object(),
            palette: None,
            selection: JsonValue::empty_object(),
            history: JsonValue::empty_object(),
            playback: JsonValue::empty_object(),
            view: ViewState::default(),
            gesture: None,
            tool_preview: None,
            staged_preview: None,
            last_scene_token: None,
            last_render_token: None,
            tiles_valid: false,
            last_staged: false,
            refreshed_at_ms: 0,
            resync_count: 0,
        }
    }

    pub fn revision(&self) -> i64 {
        self.info.get("revision").and_then(JsonValue::as_i64).unwrap_or(0)
    }

    pub fn title(&self) -> String {
        self.info
            .get("title")
            .and_then(JsonValue::as_str)
            .filter(|title| !title.is_empty())
            .unwrap_or("Untitled")
            .to_string()
    }

    pub fn is_modified(&self) -> bool {
        self.info
            .get("saved")
            .and_then(|saved| saved.get("is_modified"))
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
    }

    pub fn saved_revision(&self) -> Option<i64> {
        self.info
            .get("saved")
            .and_then(|saved| saved.get("saved_revision"))
            .and_then(JsonValue::as_i64)
    }

    pub fn lease(&self) -> Option<&JsonValue> {
        self.info.get("lease").filter(|lease| !lease.is_null())
    }

    pub fn lease_holder_kind(&self) -> Option<&str> {
        self.lease()
            .and_then(|lease| {
                lease
                    .get("holder")
                    .and_then(|holder| holder.get("kind"))
                    .or_else(|| lease.get("holder_kind"))
            })
            .and_then(JsonValue::as_str)
    }

    pub fn lease_transaction_id(&self) -> Option<&str> {
        self.lease()
            .and_then(|lease| {
                lease
                    .get("holder")
                    .and_then(|holder| holder.get("transaction_id"))
                    .or_else(|| lease.get("transaction_id"))
            })
            .and_then(JsonValue::as_str)
    }

    pub fn has_ai_lease(&self) -> bool {
        matches!(self.lease_holder_kind(), Some("mcp") | Some("system"))
    }

    pub fn has_active_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn active_layer_id(&self) -> Option<&str> {
        self.context
            .get("context")
            .and_then(|ctx| ctx.get("active_layer_id"))
            .or_else(|| self.context.get("active_layer_id"))
            .and_then(JsonValue::as_str)
    }

    pub fn active_frame_id(&self) -> Option<&str> {
        self.context
            .get("context")
            .and_then(|ctx| ctx.get("active_frame_id"))
            .or_else(|| self.context.get("active_frame_id"))
            .and_then(JsonValue::as_str)
    }

    pub fn active_frame_index(&self) -> i64 {
        let Some(frame_id) = self.active_frame_id() else {
            return 0;
        };
        self.timeline
            .get("frames")
            .and_then(JsonValue::as_array)
            .and_then(|frames| {
                frames
                    .iter()
                    .find(|frame| frame.get("frame_id").and_then(JsonValue::as_str) == Some(frame_id))
                    .and_then(|frame| frame.get("index").and_then(JsonValue::as_i64))
            })
            .unwrap_or(0)
    }
}

/// Toast/notification in the UI.
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub code: Option<String>,
    pub message: String,
    pub tone: String,
}

impl Toast {
    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("id", self.id.into()),
            ("message", self.message.clone().into()),
            ("tone", self.tone.clone().into()),
        ]);
        if let Some(code) = &self.code {
            obj.insert("code", JsonValue::from(code.clone()));
        }
        obj
    }
}

/// Open modal/dialog state (mirrors UI dialog flows for tests/inspection).
#[derive(Clone, Debug)]
pub struct DialogState {
    pub kind: String,
    pub title_key: String,
    pub data: JsonValue,
}

impl DialogState {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("kind", self.kind.clone().into()),
            ("title_key", self.title_key.clone().into()),
            ("data", self.data.clone()),
        ])
    }
}

/// AI Activity / tasks summary.
#[derive(Clone, Debug, Default)]
pub struct AiState {
    pub tasks: Vec<JsonValue>,
    pub recent_actions: Vec<JsonValue>,
    pub errors: Vec<JsonValue>,
    pub last_staged_operation: Option<String>,
    pub staged_operation_count: u64,
}

/// Query/call counters (used by incremental-update and performance tests).
#[derive(Clone, Debug, Default)]
pub struct QueryCounters {
    pub by_operation: BTreeMap<String, u64>,
    pub full_reloads: u64,
    pub incremental_refreshes: u64,
    pub tile_requests: u64,
    pub canvas_renders: u64,
    pub events_processed: u64,
}

impl QueryCounters {
    pub fn record(&mut self, operation: &str) {
        *self.by_operation.entry(operation.to_string()).or_insert(0) += 1;
    }

    pub fn get(&self, operation: &str) -> u64 {
        self.by_operation.get(operation).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u64 {
        self.by_operation.values().sum()
    }

    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            (
                "by_operation",
                JsonValue::object(
                    self.by_operation
                        .iter()
                        .map(|(key, value)| (key.clone(), (*value).into())),
                ),
            ),
            ("full_reloads", self.full_reloads.into()),
            ("incremental_refreshes", self.incremental_refreshes.into()),
            ("tile_requests", self.tile_requests.into()),
            ("canvas_renders", self.canvas_renders.into()),
            ("events_processed", self.events_processed.into()),
        ])
    }
}

/// Complete UI store state.
#[derive(Clone, Debug)]
pub struct UiState {
    pub settings: UiSettings,
    pub tabs: Vec<DocumentTab>,
    pub active_document_id: Option<String>,
    pub toasts: Vec<Toast>,
    pub dialog: Option<DialogState>,
    pub ai: AiState,
    pub counters: QueryCounters,
    pub next_toast_id: u64,
    pub active_tag_id: Option<String>,
    pub active_palette_entry: Option<usize>,
    pub last_gesture_error: Option<String>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            settings: UiSettings::default(),
            tabs: Vec::new(),
            active_document_id: None,
            toasts: Vec::new(),
            dialog: None,
            ai: AiState::default(),
            counters: QueryCounters::default(),
            next_toast_id: 1,
            active_tag_id: None,
            active_palette_entry: None,
            last_gesture_error: None,
        }
    }
}

impl UiState {
    pub fn find_tab(&self, id: &str) -> Option<&DocumentTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn find_tab_mut(&mut self, id: &str) -> Option<&mut DocumentTab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn active_tab(&self) -> Option<&DocumentTab> {
        self.active_document_id
            .as_deref()
            .and_then(|id| self.find_tab(id))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        let id = self.active_document_id.clone()?;
        self.find_tab_mut(&id)
    }

    pub fn push_toast(&mut self, code: Option<&str>, message: impl Into<String>, tone: &str) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            code: code.map(str::to_string),
            message: message.into(),
            tone: tone.to_string(),
        });
        // Keep a short toast history for the UI.
        let overflow = self.toasts.len().saturating_sub(12);
        if overflow > 0 {
            self.toasts.drain(0..overflow);
        }
    }

    pub fn push_error(&mut self, error: &UiError) {
        let language = self.settings.language.clone();
        self.push_toast(Some(&error.code), error.localized(&language), "error");
    }

    pub fn remove_tab(&mut self, id: &str) {
        self.tabs.retain(|tab| tab.id != id);
        if self.active_document_id.as_deref() == Some(id) {
            self.active_document_id = self.tabs.first().map(|tab| tab.id.clone());
        }
    }

    pub fn language(&self) -> &str {
        &self.settings.language
    }
}
