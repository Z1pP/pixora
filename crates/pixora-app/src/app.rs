//! `PixoraApp` — the single Application API facade (P3 baseline).
//!
//! Holds open documents (with their history engines), explicit write
//! transactions/leases, idempotency records, editing contexts, artifacts,
//! tasks, tool sessions, the event bus and audit trail. All mutating APIs go
//! through [`PixoraApp::execute`], which enforces scopes, idempotency,
//! transactions and envelope formatting.

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::history::{
    CommitOptions, DocumentMutator, HistoryEngine, HistoryOrigin, HistoryOriginKind, TransactionScope,
};
use pixora_core::model::{Document, LayerKind};
use pixora_core::policy::Policy;
use pixora_core::ports::{Clock, IdGenerator, SystemClock, SystemIdGenerator};
use pixora_core::render::RenderService;
use pixora_core::tools::ToolRegistry;
use pixora_core::util::{
    ApiMeta, CoreError, CoreResult, DocumentId, ErrorCode, JsonValue, LayerId, ToJson, TransactionId, Warning,
};

use crate::events::{EventBus, EventCategory};
use crate::operations::operation_spec;
use crate::params::{
    field_error, fnv1a64_hex, opt_i64, opt_str, parse_context_id, parse_document_id, parse_transaction_id,
    require_object,
};
use crate::support::sha256_hex;
use crate::types::{
    scope, Artifact, AuditEvent, AuditRecord, CallOptions, EditingContext, OriginMeta, Principal,
    PrincipalKind, TxState,
};
use crate::{mutations, ops_document, ops_events, ops_query, ops_tools, ops_transactions};

/// Maximum retained audit records (oldest records are dropped first).
pub const AUDIT_LOG_CAPACITY: usize = 10_000;

/// Operator environment handed to pure mutation operations.
pub(crate) struct OpEnv {
    pub policy: Arc<Policy>,
    pub ids: Arc<dyn IdGenerator>,
    pub principal_kind: PrincipalKind,
    pub context: EditingContext,
    pub workspace_roots: Vec<crate::files::WorkspaceRoot>,
}

/// One open document plus its history engine and optional active transaction.
pub(crate) struct DocumentEntry {
    pub engine: HistoryEngine,
    pub source_path: Option<String>,
    pub source_format: Option<String>,
    pub disk_state: Option<crate::files::FileDiskState>,
    pub saved_revision: Option<u64>,
    pub created_at_ms: u64,
    pub modified_at_ms: u64,
    pub active: Option<ActiveTransaction>,
}

/// Explicit transaction holding the single write-lease of a document.
pub(crate) struct ActiveTransaction {
    pub id: TransactionId,
    pub principal_id: String,
    pub holder_kind: PrincipalKind,
    pub label: String,
    pub base_revision: u64,
    pub created_at_ms: u64,
    pub last_used_ms: u64,
    pub expires_at_ms: u64,
    pub ttl_ms: u64,
    pub renew_on_use: bool,
    pub state: TxState,
    pub scope: TransactionScope,
}

/// Persistent metadata about a transaction (kept after it becomes terminal).
#[derive(Clone, Debug)]
pub(crate) struct TransactionRecord {
    pub document_id: DocumentId,
    pub principal_id: String,
    pub holder_kind: PrincipalKind,
    pub label: String,
    pub base_revision: u64,
    pub expires_at_ms: u64,
    pub state: TxState,
    pub result: Option<JsonValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct IdemKey {
    pub principal_id: String,
    pub operation: String,
    pub document_key: String,
    pub key: String,
}

#[derive(Clone, Debug)]
pub(crate) struct IdemRecord {
    pub digest: String,
    pub envelope: JsonValue,
    pub created_at_ms: u64,
}

/// Runtime state of one interactive tool gesture session.
pub(crate) struct ToolSessionRuntime {
    pub principal_id: String,
    pub document_id: DocumentId,
    pub tool_id: String,
    pub tx_id: Option<TransactionId>,
    pub core: pixora_core::tools::ToolSession,
    pub last_preview: Option<JsonValue>,
    pub stored_params: JsonValue,
}

/// Ephemeral animation playback runtime bound to one editing context.
#[derive(Clone, Debug)]
pub(crate) struct PlaybackRuntime {
    pub document_id: DocumentId,
    pub session: pixora_core::animation::PlaybackSession,
}

/// Ephemeral view state (zoom/pan) bound to one editing context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewState {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

/// The Pixora Application API object.
pub struct PixoraApp {
    pub(crate) policy: Arc<Policy>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdGenerator>,
    pub(crate) render: RenderService,
    pub(crate) documents: BTreeMap<DocumentId, DocumentEntry>,
    pub(crate) transactions: BTreeMap<TransactionId, TransactionRecord>,
    pub(crate) contexts: BTreeMap<pixora_core::util::ContextId, EditingContext>,
    pub(crate) default_contexts: BTreeMap<(String, DocumentId), pixora_core::util::ContextId>,
    pub(crate) idempotency: BTreeMap<IdemKey, IdemRecord>,
    pub(crate) artifacts: BTreeMap<pixora_core::util::ArtifactId, Artifact>,
    pub(crate) tasks: BTreeMap<pixora_core::util::TaskId, crate::types::TaskRecord>,
    pub(crate) tool_sessions: BTreeMap<pixora_core::util::SessionId, ToolSessionRuntime>,
    pub(crate) playbacks: BTreeMap<pixora_core::util::ContextId, PlaybackRuntime>,
    pub(crate) view_states: BTreeMap<pixora_core::util::ContextId, ViewState>,
    pub(crate) tools: ToolRegistry,
    pub(crate) events: EventBus,
    pub(crate) audit: Vec<AuditRecord>,
    pub(crate) active_document_id: Option<DocumentId>,
    pub(crate) context_seq: u64,
    pub(crate) next_audit_seq: u64,
    pub(crate) workspace_roots: Vec<crate::files::WorkspaceRoot>,
    pub(crate) recovery: Option<crate::recovery::RecoveryJournal>,
}

impl std::fmt::Debug for PixoraApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PixoraApp")
            .field("documents", &self.documents.len())
            .field("transactions", &self.transactions.len())
            .field("contexts", &self.contexts.len())
            .field("artifacts", &self.artifacts.len())
            .field("tasks", &self.tasks.len())
            .field("audit_records", &self.audit.len())
            .finish()
    }
}

pub(crate) fn document_not_found(id: &DocumentId) -> CoreError {
    CoreError::new(ErrorCode::DocumentNotFound, format!("Document {id} not found")).with_details(
        JsonValue::object([("entity", "document".into()), ("id", id.as_str().into())]),
    )
}

pub(crate) fn revision_conflict(current: u64, expected: u64) -> CoreError {
    CoreError::new(
        ErrorCode::RevisionConflict,
        format!("Document revision changed: expected {expected}, current {current}"),
    )
    .retryable(true)
    .with_details(JsonValue::object([
        ("current_revision", current.into()),
        ("expected_revision", expected.into()),
        ("currentRevision", current.into()),
        ("expectedRevision", expected.into()),
    ]))
}

pub(crate) fn lease_held_error(active: &ActiveTransaction) -> CoreError {
    let mut holder = JsonValue::object([
        ("kind", active.holder_kind.as_str().into()),
        ("transaction_id", active.id.as_str().into()),
        ("expires_at", active.expires_at_ms.into()),
        ("label", active.label.clone().into()),
    ]);
    if active.holder_kind == PrincipalKind::System {
        holder.insert("display_name", "System");
    }
    CoreError::new(
        ErrorCode::WriteLeaseHeld,
        format!(
            "Document is being edited by another writer (transaction {})",
            active.id
        ),
    )
    .retryable(true)
    .with_details(JsonValue::object([
        ("holder", holder),
        ("conflicting_transaction_id", active.id.as_str().into()),
    ]))
}

impl PixoraApp {
    /// Creates an app with production ports (system clock/id generator).
    pub fn new(policy: Policy) -> Self {
        Self::with_ports(
            policy,
            Arc::new(SystemClock::new()),
            Arc::new(SystemIdGenerator::new()),
        )
    }

    /// Creates an app with explicit clock and id generator ports.
    pub fn with_ports(policy: Policy, clock: Arc<dyn Clock>, ids: Arc<dyn IdGenerator>) -> Self {
        Self::with_event_log_capacity(policy, clock, ids, 4096)
    }

    /// Creates an app with a custom event-log capacity (tests/resync checks).
    pub fn with_event_log_capacity(
        policy: Policy,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGenerator>,
        event_log_capacity: usize,
    ) -> Self {
        policy.validate().expect("PixoraApp requires a valid Policy");
        let render = RenderService::with_clock(policy.clone(), clock.clone());
        let policy = Arc::new(policy);
        Self {
            policy,
            clock,
            ids,
            render,
            documents: BTreeMap::new(),
            transactions: BTreeMap::new(),
            contexts: BTreeMap::new(),
            default_contexts: BTreeMap::new(),
            idempotency: BTreeMap::new(),
            artifacts: BTreeMap::new(),
            tasks: BTreeMap::new(),
            tool_sessions: BTreeMap::new(),
            playbacks: BTreeMap::new(),
            view_states: BTreeMap::new(),
            tools: ToolRegistry::builtin(),
            events: EventBus::new(event_log_capacity),
            audit: Vec::new(),
            active_document_id: None,
            context_seq: 0,
            next_audit_seq: 1,
            workspace_roots: Vec::new(),
            recovery: None,
        }
    }

    /// Enables the crash-recovery journal in `dir` (created if missing).
    ///
    /// Every committed mutation / undo / redo writes an atomic `.pixora`
    /// snapshot + JSON sidecar while the document is modified; saving, closing
    /// or undoing back to the saved baseline clears the entry.
    pub fn enable_recovery_journal(&mut self, dir: impl Into<std::path::PathBuf>) -> CoreResult<()> {
        let dir = dir.into();
        if dir.as_os_str().is_empty() {
            return Err(CoreError::new(
                ErrorCode::InvalidArgument,
                "recovery journal directory must not be empty",
            ));
        }
        std::fs::create_dir_all(&dir).map_err(|error| {
            CoreError::new(
                ErrorCode::PathNotAllowed,
                format!("Cannot create recovery journal directory: {error}"),
            )
        })?;
        crate::recovery::cleanup_temp_files(&dir);
        self.recovery = Some(crate::recovery::RecoveryJournal { dir });
        Ok(())
    }

    /// Returns the configured recovery journal directory, if enabled.
    pub fn recovery_journal_dir(&self) -> Option<&std::path::Path> {
        self.recovery.as_ref().map(|journal| journal.dir.as_path())
    }

    /// Disables the recovery journal for this AppHost instance.
    pub fn disable_recovery_journal(&mut self) {
        self.recovery = None;
    }

    /// Configures a single writable workspace root (replacing existing roots).
    pub fn set_workspace_root(&mut self, path: impl Into<std::path::PathBuf>) -> CoreResult<()> {
        let path = path.into();
        crate::files::prepare_root_directory(&path)?;
        self.workspace_roots.clear();
        self.workspace_roots.push(crate::files::WorkspaceRoot {
            root_id: "root_1".to_string(),
            display_name: "Workspace".to_string(),
            path,
            writable: true,
        });
        Ok(())
    }

    /// Adds a named workspace root.
    pub fn add_workspace_root(
        &mut self,
        root_id: impl Into<String>,
        display_name: impl Into<String>,
        path: impl Into<std::path::PathBuf>,
        writable: bool,
    ) -> CoreResult<()> {
        let path = path.into();
        crate::files::prepare_root_directory(&path)?;
        let root_id = root_id.into();
        if self.workspace_roots.iter().any(|r| r.root_id == root_id) {
            return Err(CoreError::invalid_argument(format!(
                "Workspace root {root_id:?} already exists"
            )));
        }
        self.workspace_roots.push(crate::files::WorkspaceRoot {
            root_id,
            display_name: display_name.into(),
            path,
            writable,
        });
        Ok(())
    }

    /// Removes all configured workspace roots.
    pub fn clear_workspace_roots(&mut self) {
        self.workspace_roots.clear();
    }

    /// Effective policy snapshot.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Registered tool descriptors (v1.0 catalog).
    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    /// Current wall-clock time in milliseconds.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_unix_ms()
    }

    /// Monotonic version of ephemeral AppHost state observed by AI Context API.
    pub fn context_seq(&self) -> u64 {
        self.context_seq
    }

    /// Increments the ephemeral state version.
    pub(crate) fn bump_context_seq(&mut self) {
        self.context_seq = self.context_seq.saturating_add(1);
    }

    /// Emits a safe `EditingContextChanged` event (reason only; no colors,
    /// context/principal/tool ids or other ephemeral values).
    pub(crate) fn emit_context_changed(&mut self, doc_id: &DocumentId, reason: &str) {
        let now = self.now_ms();
        let revision = self
            .documents
            .get(doc_id)
            .map(|entry| entry.engine.snapshot().revision());
        self.events.emit(
            "EditingContextChanged",
            EventCategory::Document,
            now,
            Some(doc_id.clone()),
            revision,
            None,
            None,
            JsonValue::object([("reason", reason.into())]),
        );
    }

    /// Audit trail snapshot (oldest first).
    pub fn audit_records(&self) -> &[AuditRecord] {
        &self.audit
    }

    /// Render cache counters (scene + preview tiles) as JSON.
    pub fn render_cache_stats(&self) -> JsonValue {
        crate::ops_render::render_cache_stats(self)
    }

    /// Render cache budgets/TTLs as JSON.
    pub fn render_cache_limits(&self) -> JsonValue {
        crate::ops_render::render_cache_limits(self)
    }

    // ------------------------------------------------------------------
    // Execution entry point, envelopes, idempotency, audit
    // ------------------------------------------------------------------

    /// Executes one Application API operation and returns a `ResultEnvelope`
    /// or `ErrorEnvelope` as JSON.
    pub fn execute(&mut self, operation: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
        if crate::two_phase::is_two_phase_operation(operation) {
            let prepared = self.prepare_operation(operation, params, options);
            let outcome = prepared.run();
            return self.finish_operation(prepared, outcome);
        }
        self.housekeeping();
        let started_ms = self.now_ms();
        let args_digest = sha256_hex(params.to_json_string().as_bytes());
        let request_id = self.ids.next_request_id().as_str().to_string();
        let mut pending_idem: Option<(IdemKey, String)> = None;
        let mut replay_envelope: Option<JsonValue> = None;
        let mut pre_error: Option<CoreError> = None;
        if params.as_object().is_none() {
            pre_error = Some(CoreError::invalid_argument("Parameters must be a JSON object"));
        } else if let Some(raw_key) = &options.idempotency_key {
            match self.check_idempotency(operation, &params, options, raw_key) {
                Ok(IdemCheck::New(key, digest)) => pending_idem = Some((key, digest)),
                Ok(IdemCheck::Replay(envelope)) => replay_envelope = Some(envelope),
                Err(error) => pre_error = Some(error),
            }
        }
        if let Some(envelope) = replay_envelope {
            self.push_api_audit(
                operation,
                options,
                &request_id,
                None,
                options.transaction_id.as_ref().map(|id| id.as_str()),
                None,
                "ok",
                None,
                Some("idempotent_replay"),
                &args_digest,
                started_ms,
                &envelope,
            );
            return envelope;
        }
        let result = match pre_error {
            Some(error) => Err(error),
            None => self.execute_inner(operation, &params, options),
        };
        let (envelope, audit_doc, audit_tx, audit_task, error_code) = match result {
            Ok(data) => {
                let (envelope, doc, tx, task) = success_envelope(&data, &request_id);
                if let Some((key, digest)) = pending_idem {
                    self.idempotency.insert(
                        key,
                        IdemRecord {
                            digest,
                            envelope: envelope.clone(),
                            created_at_ms: self.now_ms(),
                        },
                    );
                }
                (envelope, doc, tx, task, None)
            }
            Err(error) => {
                let envelope = error_envelope(&error, &request_id);
                let doc = extract_id(&error, "document_id");
                let tx = extract_id(&error, "transaction_id");
                let task = extract_id(&error, "task_id");
                (envelope, doc, tx, task, Some(error.code))
            }
        };
        let document_id = audit_doc.or_else(|| param_id(&params, "document_id"));
        let transaction_id = audit_tx
            .or_else(|| param_id(&params, "transaction_id"))
            .or_else(|| options.transaction_id.as_ref().map(|id| id.as_str().to_string()));
        let task_id = audit_task.or_else(|| param_id(&params, "task_id"));
        self.push_api_audit(
            operation,
            options,
            &request_id,
            document_id.as_deref(),
            transaction_id.as_deref(),
            task_id.as_deref(),
            if error_code.is_some() { "error" } else { "ok" },
            error_code.map(|c| c.as_str()),
            None,
            &args_digest,
            started_ms,
            &envelope,
        );
        envelope
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_api_audit(
        &mut self,
        operation: &str,
        options: &CallOptions,
        request_id: &str,
        document_id: Option<&str>,
        transaction_id: Option<&str>,
        task_id: Option<&str>,
        outcome: &'static str,
        error_code: Option<&'static str>,
        decision: Option<&str>,
        args_digest: &str,
        started_ms: u64,
        envelope: &JsonValue,
    ) {
        let now = self.now_ms();
        let revision = envelope
            .get("data")
            .and_then(|data| data.get("revision"))
            .and_then(JsonValue::as_i64)
            .filter(|revision| *revision >= 0)
            .map(|revision| revision as u64);
        let warnings_count = envelope
            .get("meta")
            .and_then(|meta| meta.get("warnings"))
            .and_then(JsonValue::as_array)
            .map(|warnings| warnings.len() as u64);
        self.push_audit_record(AuditRecord {
            seq: 0,
            timestamp_ms: 0,
            principal_id: options.principal.id.clone(),
            principal_kind: options.principal.kind,
            principal_display_name: options.principal.display_name.clone(),
            category: "api_call".to_string(),
            operation: operation.to_string(),
            request_id: request_id.to_string(),
            origin: options.origin.clone(),
            args_digest: Some(args_digest.to_string()),
            outcome: outcome.to_string(),
            error_code: error_code.map(str::to_string),
            decision: decision.map(str::to_string),
            duration_ms: now.saturating_sub(started_ms),
            document_id: document_id.and_then(|s| DocumentId::parse(s).ok()),
            transaction_id: transaction_id.and_then(|s| TransactionId::parse(s).ok()),
            task_id: task_id.and_then(|s| pixora_core::util::TaskId::parse(s).ok()),
            revision,
            warnings_count,
        });
    }

    fn push_audit_record(&mut self, mut record: AuditRecord) {
        let now = self.now_ms();
        record.seq = self.next_audit_seq;
        self.next_audit_seq = self.next_audit_seq.saturating_add(1);
        record.timestamp_ms = now;
        if self.audit.len() >= AUDIT_LOG_CAPACITY {
            let excess = self.audit.len() + 1 - AUDIT_LOG_CAPACITY;
            self.audit.drain(0..excess);
        }
        self.audit.push(record);
    }

    /// Records an adapter security event (scope denial, confirmation decision,
    /// policy/rate limit) in the AppHost audit trail, attributed to `principal`.
    pub fn record_audit_event(&mut self, principal: &Principal, event: &AuditEvent) {
        fn bounded(value: &str, max_chars: usize) -> String {
            value
                .chars()
                .filter(|ch| !ch.is_control())
                .take(max_chars)
                .collect()
        }
        fn bounded_opt(value: Option<&String>, max_chars: usize) -> Option<String> {
            value.map(|text| bounded(text, max_chars))
        }
        self.push_audit_record(AuditRecord {
            seq: 0,
            timestamp_ms: 0,
            principal_id: bounded(&principal.id, 128),
            principal_kind: principal.kind,
            principal_display_name: principal.display_name.as_deref().map(|name| bounded(name, 128)),
            category: bounded(&event.category, 64),
            operation: bounded(&event.operation, 128),
            request_id: bounded(&event.request_id, 128),
            origin: OriginMeta {
                agent: bounded_opt(event.origin.agent.as_ref(), 256),
                task_id: bounded_opt(event.origin.task_id.as_ref(), 128),
                correlation_id: bounded_opt(event.origin.correlation_id.as_ref(), 256),
            },
            args_digest: bounded_opt(event.args_digest.as_ref(), 128),
            outcome: bounded(&event.outcome, 32),
            error_code: bounded_opt(event.error_code.as_ref(), 64),
            decision: bounded_opt(event.decision.as_ref(), 64),
            duration_ms: event.duration_ms,
            document_id: event
                .document_id
                .as_deref()
                .and_then(|id| DocumentId::parse(id).ok()),
            transaction_id: event
                .transaction_id
                .as_deref()
                .and_then(|id| TransactionId::parse(id).ok()),
            task_id: event
                .task_id
                .as_deref()
                .and_then(|id| pixora_core::util::TaskId::parse(id).ok()),
            revision: None,
            warnings_count: None,
        });
    }

    pub(crate) fn check_idempotency(
        &mut self,
        operation: &str,
        params: &JsonValue,
        options: &CallOptions,
        raw_key: &str,
    ) -> CoreResult<IdemCheck> {
        if raw_key.is_empty() || raw_key.len() > 128 {
            return Err(field_error(
                "idempotency_key",
                "idempotency_key must contain 1..=128 characters",
            ));
        }
        let now = self.now_ms();
        let window = self.policy.idempotency.window_ms;
        self.idempotency
            .retain(|_, record| now.saturating_sub(record.created_at_ms) <= window);
        let document_key = params
            .get("document_id")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let key = IdemKey {
            principal_id: options.principal.id.clone(),
            operation: operation.to_string(),
            document_key,
            key: raw_key.to_string(),
        };
        let digest = fnv1a64_hex(
            format!(
                "{operation}|{}|{}|{:?}|{:?}|{:?}",
                params.to_json_string(),
                options.principal.id,
                options.transaction_id,
                options.expected_revision,
                options.context_id
            )
            .as_bytes(),
        );
        if let Some(existing) = self.idempotency.get(&key) {
            if existing.digest != digest {
                return Err(CoreError::new(
                    ErrorCode::IdempotencyConflict,
                    "Idempotency key was already used with different parameters",
                )
                .with_details(JsonValue::object([
                    ("idempotency_key", raw_key.to_string().into()),
                    ("operation", operation.to_string().into()),
                ])));
            }
            return Ok(IdemCheck::Replay(existing.envelope.clone()));
        }
        Ok(IdemCheck::New(key, digest))
    }

    pub(crate) fn execute_inner(
        &mut self,
        operation: &str,
        params: &JsonValue,
        options: &CallOptions,
    ) -> CoreResult<JsonValue> {
        require_object(params)?;
        self.housekeeping();
        self.repair_contexts();
        // Unified permission registry gate (fail-closed): every reachable
        // operation is declared with all required scopes; handlers keep their
        // contextual checks (ownership, roots, conditional file write).
        let spec = operation_spec(operation).ok_or_else(|| {
            CoreError::new(
                ErrorCode::UnsupportedOperation,
                format!("Unknown or unsupported operation: {operation}"),
            )
            .with_details(JsonValue::object([("operation", operation.into())]))
        })?;
        for required in spec.required_scopes {
            self.require_scope(&options.principal, required)?;
        }
        if operation == "create_document" {
            self.require_scope(&options.principal, scope::DOCUMENTS_CREATE)?;
            return ops_document::create_document(self, params, options);
        }
        if matches!(
            operation,
            "close_document"
                | "set_active_document"
                | "create_context"
                | "get_context"
                | "update_context"
                | "get_workspace_state"
                | "list_roots"
                | "get_capabilities"
                | "get_audit_log"
                | "recovery_list"
                | "recovery_restore"
                | "recovery_discard"
        ) {
            return ops_document::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "begin_transaction"
                | "commit_transaction"
                | "rollback_transaction"
                | "renew_transaction"
                | "get_transaction_status"
                | "revoke_write_lease"
                | "undo"
                | "redo"
                | "apply_operations"
                | "get_history"
                | "get_undo_redo_state"
                | "get_task_status"
                | "cancel_task"
                | "list_tasks"
        ) {
            return ops_transactions::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "get_document_info"
                | "get_document_structure"
                | "get_canvas_info"
                | "get_layers"
                | "get_layer_info"
                | "get_pixel"
                | "get_selection"
                | "get_timeline"
                | "get_animation_info"
                | "get_frame_info"
                | "get_palette"
                | "get_palettes"
                | "get_artifact"
                | "list_artifacts"
        ) {
            return ops_query::dispatch(self, operation, params, options);
        }
        if operation == "get_render_tiles" {
            return crate::ops_render::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "open_document" | "save_document" | "save_document_as" | "import_palette" | "export_palette"
        ) {
            return crate::ops_files::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "export_png" | "export_gif" | "export_spritesheet" | "export_json_metadata" | "export_ase"
        ) {
            return crate::ops_export::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "playback_play"
                | "playback_pause"
                | "playback_stop"
                | "playback_step"
                | "playback_set_speed"
                | "playback_set_loop_mode"
                | "get_playback_state"
                | "apply_view_intent"
        ) {
            return crate::ops_playback::dispatch(self, operation, params, options);
        }
        if matches!(operation, "sample_color") {
            self.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
            return mutations::read_only_ops(self, operation, params, options);
        }
        if matches!(operation, "subscribe" | "unsubscribe" | "poll_events") {
            return ops_events::dispatch(self, operation, params, options);
        }
        if matches!(
            operation,
            "begin_tool_session"
                | "tool_pointer"
                | "tool_end"
                | "tool_cancel"
                | "delete_artifact"
                | "set_foreground_color"
                | "set_background_color"
        ) {
            return ops_tools::dispatch(self, operation, params, options);
        }
        if mutations::is_mutation_op(operation) {
            self.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
            return self.execute_mutation(operation, params, options);
        }
        Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown or unsupported operation: {operation}"),
        )
        .with_details(JsonValue::object([("operation", operation.into())])))
    }

    /// Checks a scope on `principal`.
    pub(crate) fn require_scope(&self, principal: &Principal, required: &str) -> CoreResult<()> {
        if principal.has_scope(required) {
            return Ok(());
        }
        let code = if matches!(required, scope::DOCUMENTS_WRITE | scope::DOCUMENTS_CREATE)
            && principal.has_scope(scope::DOCUMENTS_READ)
        {
            ErrorCode::ReadOnlyPrincipal
        } else {
            ErrorCode::PermissionDenied
        };
        Err(CoreError::new(
            code,
            format!("Principal {} lacks required scope {required}", principal.id),
        )
        .with_details(JsonValue::object([
            ("required_scope", required.into()),
            ("principal_id", principal.id.clone().into()),
        ])))
    }

    // ------------------------------------------------------------------
    // Document & context helpers
    // ------------------------------------------------------------------

    /// Resolves `"active"` or a concrete document id.
    pub(crate) fn resolve_doc_id(&self, raw: &str) -> CoreResult<DocumentId> {
        if raw == "active" {
            self.active_document_id
                .clone()
                .ok_or_else(|| CoreError::new(ErrorCode::NoActiveDocument, "No active document is set"))
        } else {
            parse_document_id(raw)
        }
    }

    /// Resolves `document_id` from params (defaulting to `"active"` when allowed).
    pub(crate) fn doc_id_from_params(
        &self,
        params: &JsonValue,
        default_active: bool,
    ) -> CoreResult<DocumentId> {
        match opt_str(params, "document_id")? {
            Some(raw) => self.resolve_doc_id(raw),
            None if default_active => self.resolve_doc_id("active"),
            None => Err(field_error(
                "document_id",
                "Missing required parameter 'document_id'",
            )),
        }
    }

    pub(crate) fn doc(&self, id: &DocumentId) -> CoreResult<&DocumentEntry> {
        self.documents.get(id).ok_or_else(|| document_not_found(id))
    }

    pub(crate) fn doc_mut(&mut self, id: &DocumentId) -> CoreResult<&mut DocumentEntry> {
        self.documents.get_mut(id).ok_or_else(|| document_not_found(id))
    }

    /// Combines `transaction_id` from params and options (conflict is invalid).
    pub(crate) fn combine_tx_id(
        &self,
        params: &JsonValue,
        options: &CallOptions,
    ) -> CoreResult<Option<TransactionId>> {
        let from_params = match opt_str(params, "transaction_id")? {
            Some(raw) => Some(parse_transaction_id(raw)?),
            None => None,
        };
        match (from_params, &options.transaction_id) {
            (Some(a), Some(b)) if &a != b => Err(field_error(
                "transaction_id",
                "transaction_id differs between params and CallOptions",
            )),
            (Some(a), _) => Ok(Some(a)),
            (None, Some(b)) => Ok(Some(b.clone())),
            (None, None) => Ok(None),
        }
    }

    /// Combines `context_id` from params and options.
    pub(crate) fn combine_context_id(
        &self,
        params: &JsonValue,
        options: &CallOptions,
    ) -> CoreResult<Option<pixora_core::util::ContextId>> {
        let from_params = match opt_str(params, "context_id")? {
            Some(raw) => Some(parse_context_id(raw)?),
            None => None,
        };
        match (from_params, &options.context_id) {
            (Some(a), Some(b)) if &a != b => Err(field_error(
                "context_id",
                "context_id differs between params and CallOptions",
            )),
            (Some(a), _) => Ok(Some(a)),
            (None, Some(b)) => Ok(Some(b.clone())),
            (None, None) => Ok(None),
        }
    }

    /// Combines `expected_revision` from params and options.
    pub(crate) fn combine_expected_revision(
        params: &JsonValue,
        options: &CallOptions,
    ) -> CoreResult<Option<u64>> {
        let from_params = match opt_i64(params, "expected_revision")? {
            Some(value) => Some(u64::try_from(value).map_err(|_| {
                CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "expected_revision must be a non-negative integer",
                )
            })?),
            None => None,
        };
        match (from_params, options.expected_revision) {
            (Some(a), Some(b)) if a != b => Err(field_error(
                "expected_revision",
                "expected_revision differs between params and CallOptions",
            )),
            (Some(a), _) => Ok(Some(a)),
            (None, Some(b)) => Ok(Some(b)),
            (None, None) => Ok(None),
        }
    }

    /// Returns the context identified by `context_id` (or the principal's
    /// default context, created lazily).
    pub(crate) fn context_for(
        &mut self,
        principal: &Principal,
        doc_id: &DocumentId,
        context_id: Option<&pixora_core::util::ContextId>,
    ) -> CoreResult<EditingContext> {
        let now = self.now_ms();
        if let Some(cid) = context_id {
            let Some(ctx) = self.contexts.get(cid) else {
                return Err(
                    CoreError::new(ErrorCode::ContextNotFound, format!("Context {cid} not found"))
                        .with_details(JsonValue::object([
                            ("entity", "context".into()),
                            ("id", cid.as_str().into()),
                        ])),
                );
            };
            if ctx.expires_at_ms <= now {
                self.contexts.remove(cid);
                self.bump_context_seq();
                return Err(
                    CoreError::new(ErrorCode::ContextNotFound, format!("Context {cid} has expired"))
                        .with_details(JsonValue::object([
                            ("entity", "context".into()),
                            ("id", cid.as_str().into()),
                        ])),
                );
            }
            if ctx.principal_id != principal.id {
                return Err(CoreError::new(
                    ErrorCode::PermissionDenied,
                    "Context belongs to another principal",
                ));
            }
            if &ctx.document_id != doc_id {
                return Err(CoreError::new(
                    ErrorCode::ContextNotFound,
                    "Context belongs to another document",
                ));
            }
            return Ok(ctx.clone());
        }
        self.default_context(principal, doc_id)
    }

    pub(crate) fn default_context(
        &mut self,
        principal: &Principal,
        doc_id: &DocumentId,
    ) -> CoreResult<EditingContext> {
        let key = (principal.id.clone(), doc_id.clone());
        let now = self.now_ms();
        let ttl = self.policy.context.ttl_ms;
        if let Some(cid) = self.default_contexts.get(&key).cloned() {
            if let Some(ctx) = self.contexts.get(&cid) {
                if ctx.expires_at_ms > now {
                    return Ok(ctx.clone());
                }
                self.contexts.remove(&cid);
                self.default_contexts.remove(&key);
                self.bump_context_seq();
            } else {
                self.default_contexts.remove(&key);
            }
        }
        let Some(entry) = self.documents.get(doc_id) else {
            return Err(document_not_found(doc_id));
        };
        let snapshot = entry.engine.snapshot();
        let doc = snapshot.document();
        let (foreground, background) = default_colors(doc);
        let active_layer_id = topmost_drawable_layer(doc);
        let active_frame_id = doc.sprite.frames.first().map(|f| f.id.clone());
        let id = self.ids.next_context_id();
        let ctx = EditingContext {
            id: id.clone(),
            principal_id: principal.id.clone(),
            document_id: doc_id.clone(),
            foreground,
            background,
            active_layer_id,
            active_frame_id,
            created_at_ms: now,
            expires_at_ms: now + ttl,
        };
        self.contexts.insert(id.clone(), ctx.clone());
        self.default_contexts.insert(key, id);
        self.bump_context_seq();
        Ok(ctx)
    }

    /// Builds the operator environment for a mutation.
    pub(crate) fn op_env(
        &mut self,
        principal: &Principal,
        doc_id: &DocumentId,
        context_id: Option<&pixora_core::util::ContextId>,
    ) -> CoreResult<OpEnv> {
        let context = self.context_for(principal, doc_id, context_id)?;
        let env = OpEnv {
            policy: Arc::clone(&self.policy),
            ids: Arc::clone(&self.ids),
            principal_kind: principal.kind,
            context,
            workspace_roots: self.workspace_roots.clone(),
        };
        Ok(env)
    }

    pub(crate) fn history_origin(
        &self,
        principal: &Principal,
        options: &CallOptions,
        transaction_id: Option<TransactionId>,
        task_id: Option<String>,
    ) -> HistoryOrigin {
        let kind = match principal.kind {
            PrincipalKind::Ui => HistoryOriginKind::Ui,
            PrincipalKind::Mcp => HistoryOriginKind::Mcp,
            PrincipalKind::System => HistoryOriginKind::System,
        };
        HistoryOrigin {
            kind,
            principal_id: Some(principal.id.clone()),
            agent: options.origin.agent.clone(),
            task_id: options.origin.task_id.clone().or(task_id),
            transaction_id,
            correlation_id: options.origin.correlation_id.clone(),
        }
    }

    // ------------------------------------------------------------------
    // Read views
    // ------------------------------------------------------------------

    /// Returns the document to read for a query: committed snapshot or the
    /// owner's staged overlay. Returns `(document, revision, staged)`.
    pub(crate) fn read_view<'a>(
        &'a self,
        doc_id: &DocumentId,
        tx_id: Option<&TransactionId>,
        principal: &Principal,
    ) -> CoreResult<(&'a Document, u64, bool)> {
        self.read_view_scoped(doc_id, tx_id, principal, false)
    }

    /// Reads the committed view, or a staged transaction overlay when `tx_id`
    /// is supplied. `allow_ui_staged` lets the trusted in-process UI principal
    /// render read-only staged previews of an active AI transaction (the
    /// transaction owner still never changes: staging/writes remain
    /// owner-only). MCP/other principals remain owner-only.
    pub(crate) fn read_view_scoped<'a>(
        &'a self,
        doc_id: &DocumentId,
        tx_id: Option<&TransactionId>,
        principal: &Principal,
        allow_ui_staged: bool,
    ) -> CoreResult<(&'a Document, u64, bool)> {
        let entry = self.doc(doc_id)?;
        if let Some(tx_id) = tx_id {
            let record = self.transactions.get(tx_id).ok_or_else(|| {
                CoreError::new(
                    ErrorCode::TransactionNotFound,
                    format!("Transaction {tx_id} not found"),
                )
                .with_details(JsonValue::object([
                    ("entity", "transaction".into()),
                    ("id", tx_id.as_str().into()),
                ]))
            })?;
            if &record.document_id != doc_id {
                return Err(CoreError::new(
                    ErrorCode::TransactionNotFound,
                    format!("Transaction {tx_id} belongs to another document"),
                ));
            }
            match record.state {
                TxState::Expired => {
                    return Err(CoreError::new(
                        ErrorCode::TransactionExpired,
                        format!("Transaction {tx_id} has expired"),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", "expired".into()),
                    ])));
                }
                TxState::Revoked => {
                    return Err(CoreError::new(
                        ErrorCode::LeaseRevoked,
                        format!("Transaction {tx_id} was revoked"),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", "revoked".into()),
                    ])));
                }
                TxState::Committed | TxState::RolledBack => {
                    return Err(CoreError::new(
                        ErrorCode::Conflict,
                        format!("Transaction {tx_id} is already {}", record.state.as_str()),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", record.state.as_str().into()),
                    ])));
                }
                _ => {}
            }
            let Some(active) = entry.active.as_ref().filter(|a| &a.id == tx_id) else {
                return Err(CoreError::new(
                    ErrorCode::TransactionExpired,
                    format!("Transaction {tx_id} is not active"),
                ));
            };
            if active.principal_id != principal.id
                && !(allow_ui_staged && matches!(principal.kind, PrincipalKind::Ui))
            {
                return Err(CoreError::new(
                    ErrorCode::TransactionNotOwner,
                    "Transaction belongs to another principal",
                )
                .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
            }
            return Ok((active.scope.document(), active.base_revision, true));
        }
        Ok((
            entry.engine.store().document(),
            entry.engine.snapshot().revision(),
            false,
        ))
    }

    // ------------------------------------------------------------------
    // Mutation execution (auto-transaction or explicit staged overlay)
    // ------------------------------------------------------------------

    pub(crate) fn execute_mutation(
        &mut self,
        operation: &str,
        params: &JsonValue,
        options: &CallOptions,
    ) -> CoreResult<JsonValue> {
        self.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
        let doc_id = self.doc_id_from_params(params, true)?;
        if !self.documents.contains_key(&doc_id) {
            return Err(document_not_found(&doc_id));
        }
        let tx_id = self.combine_tx_id(params, options)?;
        let expected = Self::combine_expected_revision(params, options)?;
        if let Some(tx_id) = tx_id {
            self.stage_in_transaction(&doc_id, &tx_id, options, operation, params, expected)
        } else {
            self.run_auto_mutation(&doc_id, options, operation, params, expected)
        }
    }

    fn stage_in_transaction(
        &mut self,
        doc_id: &DocumentId,
        tx_id: &TransactionId,
        options: &CallOptions,
        operation: &str,
        params: &JsonValue,
        expected: Option<u64>,
    ) -> CoreResult<JsonValue> {
        let record = self.transactions.get(tx_id).cloned().ok_or_else(|| {
            CoreError::new(
                ErrorCode::TransactionNotFound,
                format!("Transaction {tx_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "transaction".into()),
                ("id", tx_id.as_str().into()),
                ("transaction_id", tx_id.as_str().into()),
            ]))
        })?;
        if &record.document_id != doc_id {
            return Err(field_error(
                "transaction_id",
                "Transaction belongs to another document",
            ));
        }
        if record.principal_id != options.principal.id {
            return Err(CoreError::new(
                ErrorCode::TransactionNotOwner,
                "Transaction belongs to another principal",
            )
            .with_details(JsonValue::object([
                ("transaction_id", tx_id.as_str().into()),
                ("document_id", doc_id.as_str().into()),
            ])));
        }
        match record.state {
            TxState::Expired => {
                return Err(CoreError::new(
                    ErrorCode::TransactionExpired,
                    format!("Transaction {tx_id} has expired"),
                )
                .retryable(false)
                .with_details(JsonValue::object([
                    ("transaction_id", tx_id.as_str().into()),
                    ("state", "expired".into()),
                ])));
            }
            TxState::Revoked => {
                return Err(CoreError::new(
                    ErrorCode::LeaseRevoked,
                    format!("Transaction {tx_id} was revoked"),
                )
                .with_details(JsonValue::object([
                    ("transaction_id", tx_id.as_str().into()),
                    ("state", "revoked".into()),
                ])));
            }
            TxState::Committed | TxState::RolledBack => {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Transaction {tx_id} is already {}", record.state.as_str()),
                )
                .with_details(JsonValue::object([
                    ("transaction_id", tx_id.as_str().into()),
                    ("state", record.state.as_str().into()),
                ])));
            }
            TxState::Failed => {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "Transaction is in Failed state; rollback is required",
                )
                .with_details(JsonValue::object([
                    ("transaction_id", tx_id.as_str().into()),
                    ("state", "failed".into()),
                ])));
            }
            TxState::Open | TxState::Staging => {}
        }
        let current_revision = self.doc(doc_id)?.engine.snapshot().revision();
        if let Some(expected) = expected {
            if expected != current_revision {
                return Err(
                    revision_conflict(current_revision, expected).with_details(JsonValue::object([
                        ("current_revision", current_revision.into()),
                        ("expected_revision", expected.into()),
                        ("document_id", doc_id.as_str().into()),
                    ])),
                );
            }
        }
        let context_id = self.combine_context_id(params, options)?;
        let env = self.op_env(&options.principal, doc_id, context_id.as_ref())?;
        let now = self.now_ms();
        let max_lifetime = self.policy.transactions.max_lifetime_ms;
        let doc = self.documents.get_mut(doc_id).expect("checked above");
        let Some(active) = doc.active.as_mut().filter(|a| &a.id == tx_id) else {
            return Err(CoreError::new(
                ErrorCode::TransactionExpired,
                format!("Transaction {tx_id} is not active"),
            )
            .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
        };
        if active.renew_on_use {
            active.last_used_ms = now;
            active.expires_at_ms = (now + active.ttl_ms).min(active.created_at_ms + max_lifetime);
        }
        let renewed_expiry = active.expires_at_ms;
        let result = {
            let mutator = active.scope.mutator_mut()?;
            mutations::apply(&env, mutator, operation, params)
        };
        match result {
            Ok(mut data) => {
                let staged = active.scope.mutator().is_some_and(DocumentMutator::has_changes);
                let new_state = if staged { TxState::Staging } else { TxState::Open };
                active.state = new_state;
                let revision = doc.engine.snapshot().revision();
                if let Some(obj) = data.as_object_mut() {
                    obj.insert("revision".to_string(), revision.into());
                    obj.insert("undo_entry_id".to_string(), JsonValue::Null);
                    obj.insert("transaction_id".to_string(), tx_id.as_str().to_string().into());
                }
                if let Some(record) = self.transactions.get_mut(tx_id) {
                    record.state = new_state;
                    record.expires_at_ms = renewed_expiry;
                }
                self.bump_context_seq();
                // Emit a staged event after the document borrow ends.
                let ts = self.now_ms();
                self.events.emit(
                    "TransactionStaged",
                    EventCategory::Transaction,
                    ts,
                    Some(doc_id.clone()),
                    Some(revision),
                    Some(tx_id.clone()),
                    None,
                    JsonValue::object([
                        ("operation", operation.into()),
                        ("state", new_state.as_str().into()),
                    ]),
                );
                Ok(data)
            }
            Err(error) => {
                // Mark the transaction failed; the overlay stays for diagnostics/rollback.
                if let Ok(mutator) = active.scope.mutator_mut() {
                    mutator.mark_failed();
                }
                active.state = TxState::Failed;
                if let Some(record) = self.transactions.get_mut(tx_id) {
                    record.state = TxState::Failed;
                }
                self.bump_context_seq();
                Err(error)
            }
        }
    }

    /// Runs a mutation in an implicit auto-transaction (lease for the call
    /// duration, one revision/undo entry on commit).
    pub(crate) fn run_auto_mutation(
        &mut self,
        doc_id: &DocumentId,
        options: &CallOptions,
        operation: &str,
        params: &JsonValue,
        expected: Option<u64>,
    ) -> CoreResult<JsonValue> {
        let current_revision = self.doc(doc_id)?.engine.snapshot().revision();
        if let Some(active) = self.doc(doc_id)?.active.as_ref() {
            if active.principal_id == options.principal.id {
                return Err(CoreError::new(
                    ErrorCode::TransactionActive,
                    format!(
                        "An explicit transaction {} is active; pass transaction_id or commit/rollback it",
                        active.id
                    ),
                )
                .with_details(JsonValue::object([
                    ("transaction_id", active.id.as_str().into()),
                    ("document_id", doc_id.as_str().into()),
                ])));
            }
            let mut error = lease_held_error(active);
            if let Some(details) = error.details.as_mut() {
                details.insert("document_id", doc_id.as_str().to_string());
            }
            return Err(error);
        }
        if let Some(expected) = expected {
            if expected != current_revision {
                return Err(revision_conflict(current_revision, expected));
            }
        }
        let context_id = self.combine_context_id(params, options)?;
        let env = self.op_env(&options.principal, doc_id, context_id.as_ref())?;
        let now = self.now_ms();
        let origin = self.history_origin(&options.principal, options, None, None);
        let origin_json = history_origin_json(&origin);
        let doc = self.documents.get_mut(doc_id).expect("checked above");
        let mut scope = doc.engine.begin_transaction();
        let result = {
            let mutator = scope.mutator_mut()?;
            mutations::apply(&env, mutator, operation, params)
        };
        let mut data = result?;
        let mut commit_options = CommitOptions::new(operation, origin);
        if let Some(expected) = expected {
            commit_options = commit_options.with_expected_revision(expected);
        }
        let outcome = doc.engine.commit(&mut scope, commit_options)?;
        drop(scope);
        if let Some(obj) = data.as_object_mut() {
            obj.insert("document_id".to_string(), doc_id.as_str().to_string().into());
            obj.insert("revision".to_string(), outcome.revision.into());
            obj.insert(
                "undo_entry_id".to_string(),
                outcome
                    .entry_id
                    .as_ref()
                    .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
            );
            obj.insert("no_change".to_string(), outcome.no_change.into());
        }
        let entry_id = outcome.entry_id.clone();
        if !outcome.no_change {
            doc.modified_at_ms = now;
            self.render.invalidate_dirty(doc_id, &outcome.dirty);
            let dirty_json = dirty_summary_json(&outcome.dirty);
            self.events.emit(
                "DocumentCommitted",
                EventCategory::Document,
                now,
                Some(doc_id.clone()),
                Some(outcome.revision),
                None,
                None,
                JsonValue::object([
                    (
                        "undo_entry_id",
                        entry_id
                            .as_ref()
                            .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
                    ),
                    ("label", operation.into()),
                    ("origin", origin_json),
                    ("dirty", dirty_json),
                ]),
            );
        }
        if !outcome.no_change {
            crate::recovery::after_mutation(self, doc_id);
        }
        Ok(data)
    }

    // ------------------------------------------------------------------
    // Explicit transaction lifecycle helpers
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_transaction_internal(
        &mut self,
        doc_id: &DocumentId,
        principal: &Principal,
        label: Option<String>,
        ttl_ms: Option<u64>,
        expected_revision: Option<u64>,
        renew_on_use: bool,
    ) -> CoreResult<(TransactionId, u64, u64, String)> {
        self.require_scope(principal, scope::DOCUMENTS_WRITE)?;
        let now = self.now_ms();
        let t_policy = self.policy.transactions.clone();
        let ttl = ttl_ms.unwrap_or(t_policy.default_ttl_ms);
        if ttl < t_policy.min_ttl_ms || ttl > t_policy.max_ttl_ms {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!(
                    "ttl_ms must be in {}..={}, got {ttl}",
                    t_policy.min_ttl_ms, t_policy.max_ttl_ms
                ),
            )
            .with_details(JsonValue::object([
                ("field", "ttl_ms".into()),
                ("value", ttl.into()),
                ("min", t_policy.min_ttl_ms.into()),
                ("max", t_policy.max_ttl_ms.into()),
            ])));
        }
        let label = match label {
            Some(label) => {
                if label.is_empty() || label.chars().count() > 120 {
                    return Err(field_error("label", "label must contain 1..=120 characters"));
                }
                label
            }
            None => format!(
                "{}: {}",
                principal.kind.as_str(),
                principal
                    .display_name
                    .clone()
                    .unwrap_or_else(|| principal.id.clone())
            ),
        };
        let tx_id = self.ids.next_transaction_id();
        let entry = self.doc_mut(doc_id)?;
        if let Some(active) = entry.active.as_ref() {
            return Err(lease_held_error(active));
        }
        let current_revision = entry.engine.snapshot().revision();
        if let Some(expected) = expected_revision {
            if expected != current_revision {
                return Err(revision_conflict(current_revision, expected));
            }
        }
        let base_revision = current_revision;
        let expires_at = now + ttl;
        let scope = entry.engine.begin_transaction();
        entry.active = Some(ActiveTransaction {
            id: tx_id.clone(),
            principal_id: principal.id.clone(),
            holder_kind: principal.kind,
            label: label.clone(),
            base_revision,
            created_at_ms: now,
            last_used_ms: now,
            expires_at_ms: expires_at,
            ttl_ms: ttl,
            renew_on_use,
            state: TxState::Open,
            scope,
        });
        self.transactions.insert(
            tx_id.clone(),
            TransactionRecord {
                document_id: doc_id.clone(),
                principal_id: principal.id.clone(),
                holder_kind: principal.kind,
                label: label.clone(),
                base_revision,
                expires_at_ms: expires_at,
                state: TxState::Open,
                result: None,
            },
        );
        self.events.emit(
            "TransactionStarted",
            EventCategory::Transaction,
            now,
            Some(doc_id.clone()),
            Some(base_revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([
                ("label", label.clone().into()),
                ("expires_at", expires_at.into()),
                ("holder_kind", principal.kind.as_str().into()),
            ]),
        );
        self.bump_context_seq();
        self.events.emit(
            "DocumentLeaseChanged",
            EventCategory::Document,
            now,
            Some(doc_id.clone()),
            Some(base_revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([
                ("holder_kind", principal.kind.as_str().into()),
                ("acquired", true.into()),
            ]),
        );
        Ok((tx_id, base_revision, expires_at, label))
    }

    pub(crate) fn commit_transaction_internal(
        &mut self,
        tx_id: &TransactionId,
        principal: &Principal,
        options: &CallOptions,
        label_override: Option<String>,
        expected_revision: Option<u64>,
    ) -> CoreResult<JsonValue> {
        let Some(record) = self.transactions.get(tx_id).cloned() else {
            return Err(CoreError::new(
                ErrorCode::TransactionNotFound,
                format!("Transaction {tx_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "transaction".into()),
                ("id", tx_id.as_str().into()),
                ("transaction_id", tx_id.as_str().into()),
            ])));
        };
        if record.principal_id != principal.id {
            return Err(CoreError::new(
                ErrorCode::TransactionNotOwner,
                "Transaction belongs to another principal",
            )
            .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
        }
        match record.state {
            TxState::Committed => {
                if let Some(result) = &record.result {
                    return Ok(result.clone());
                }
                return Err(
                    CoreError::new(ErrorCode::Conflict, "Transaction is already committed")
                        .with_details(JsonValue::object([("state", "committed".into())])),
                );
            }
            TxState::RolledBack => {
                return Err(
                    CoreError::new(ErrorCode::Conflict, "Transaction was already rolled back").with_details(
                        JsonValue::object([
                            ("state", "rolled_back".into()),
                            ("transaction_id", tx_id.as_str().into()),
                        ]),
                    ),
                );
            }
            TxState::Expired => {
                return Err(CoreError::new(
                    ErrorCode::TransactionExpired,
                    format!("Transaction {tx_id} has expired"),
                )
                .with_details(JsonValue::object([
                    ("state", "expired".into()),
                    ("transaction_id", tx_id.as_str().into()),
                ])));
            }
            TxState::Revoked => {
                return Err(CoreError::new(
                    ErrorCode::LeaseRevoked,
                    format!("Transaction {tx_id} was revoked"),
                )
                .with_details(JsonValue::object([
                    ("state", "revoked".into()),
                    ("transaction_id", tx_id.as_str().into()),
                ])));
            }
            _ => {}
        }
        let doc_id = record.document_id.clone();
        let now = self.now_ms();
        let current_revision = self.doc(&doc_id)?.engine.snapshot().revision();
        if let Some(expected) = expected_revision {
            if expected != record.base_revision || expected != current_revision {
                return Err(revision_conflict(current_revision, expected));
            }
        }
        if current_revision != record.base_revision {
            return Err(revision_conflict(current_revision, record.base_revision));
        }
        let label = match label_override {
            Some(label) => {
                if label.is_empty() || label.chars().count() > 120 {
                    return Err(field_error("label", "label must contain 1..=120 characters"));
                }
                label
            }
            None => record.label.clone(),
        };
        let origin = self.history_origin(principal, options, Some(tx_id.clone()), None);
        let Some(doc) = self.documents.get_mut(&doc_id) else {
            return Err(document_not_found(&doc_id));
        };
        let Some(mut active) = doc.active.take() else {
            return Err(CoreError::new(
                ErrorCode::TransactionExpired,
                format!("Transaction {tx_id} is no longer active"),
            )
            .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
        };
        if &active.id != tx_id {
            doc.active = Some(active);
            return Err(CoreError::new(
                ErrorCode::TransactionNotFound,
                format!("Transaction {tx_id} is not the active transaction"),
            ));
        }
        if active.state == TxState::Failed {
            doc.active = Some(active);
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Transaction is in Failed state; rollback is required",
            )
            .with_details(JsonValue::object([
                ("transaction_id", tx_id.as_str().into()),
                ("state", "failed".into()),
            ])));
        }
        let commit_options = CommitOptions {
            label: label.clone(),
            origin,
            coalesce_key: None,
            coalesce_window_ms: None,
            expected_revision: Some(record.base_revision),
        };
        let outcome = match doc.engine.commit(&mut active.scope, commit_options) {
            Ok(outcome) => outcome,
            Err(error) => {
                // Keep the lease/overlay when the scope is still usable (e.g. a validation
                // failure keeps the overlay for rollback); otherwise keep the failed record.
                if active.scope.mutator().is_some() {
                    active.state = TxState::Failed;
                    doc.active = Some(active);
                }
                if let Some(r) = self.transactions.get_mut(tx_id) {
                    r.state = TxState::Failed;
                }
                return Err(error);
            }
        };
        drop(active);
        if !outcome.no_change {
            doc.modified_at_ms = now;
        }
        let changes_count = outcome
            .entry_id
            .as_ref()
            .and_then(|id| doc.engine.history().entry(id))
            .map(|entry| entry.changes.len())
            .unwrap_or(0);
        self.render.invalidate_dirty(&doc_id, &outcome.dirty);
        let dirty = dirty_summary_json(&outcome.dirty);
        let summary = JsonValue::object([
            ("changes", changes_count.into()),
            (
                "layers",
                JsonValue::array(
                    outcome
                        .dirty
                        .layer_ids
                        .iter()
                        .map(|id| JsonValue::String(id.as_str().to_string())),
                ),
            ),
            (
                "frames",
                JsonValue::array(
                    outcome
                        .dirty
                        .frame_ids
                        .iter()
                        .map(|id| JsonValue::String(id.as_str().to_string())),
                ),
            ),
            ("pixel_changes", (!outcome.dirty.region.is_empty()).into()),
            ("dirty", dirty.clone()),
        ]);
        let data = JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("transaction_id", tx_id.as_str().to_string().into()),
            ("revision", outcome.revision.into()),
            (
                "undo_entry_id",
                outcome
                    .entry_id
                    .as_ref()
                    .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
            ),
            ("committed", true.into()),
            ("no_change", outcome.no_change.into()),
            ("summary", summary),
            ("warnings", JsonValue::Array(Vec::new())),
        ]);
        if let Some(r) = self.transactions.get_mut(tx_id) {
            r.state = TxState::Committed;
            r.result = Some(data.clone());
            r.expires_at_ms = now;
        }
        let origin = self.history_origin(principal, options, Some(tx_id.clone()), None);
        let origin_json = history_origin_json(&origin);
        self.events.emit(
            "TransactionCommitted",
            EventCategory::Transaction,
            now,
            Some(doc_id.clone()),
            Some(outcome.revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([
                ("label", label.clone().into()),
                ("no_change", outcome.no_change.into()),
            ]),
        );
        self.events.emit(
            "DocumentLeaseChanged",
            EventCategory::Document,
            now,
            Some(doc_id.clone()),
            Some(outcome.revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([("holder_kind", JsonValue::Null), ("released", true.into())]),
        );
        if !outcome.no_change {
            self.events.emit(
                "DocumentCommitted",
                EventCategory::Document,
                now,
                Some(doc_id.clone()),
                Some(outcome.revision),
                Some(tx_id.clone()),
                None,
                JsonValue::object([
                    (
                        "undo_entry_id",
                        outcome
                            .entry_id
                            .as_ref()
                            .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
                    ),
                    ("label", label.into()),
                    ("origin", origin_json),
                    ("dirty", dirty),
                    ("transaction_id", tx_id.as_str().to_string().into()),
                ]),
            );
        }
        if !outcome.no_change {
            crate::recovery::after_mutation(self, &doc_id);
        }
        self.bump_context_seq();
        Ok(data)
    }

    pub(crate) fn rollback_transaction_internal(
        &mut self,
        tx_id: &TransactionId,
        principal: &Principal,
    ) -> CoreResult<JsonValue> {
        let Some(record) = self.transactions.get(tx_id).cloned() else {
            return Err(CoreError::new(
                ErrorCode::TransactionNotFound,
                format!("Transaction {tx_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "transaction".into()),
                ("id", tx_id.as_str().into()),
                ("transaction_id", tx_id.as_str().into()),
            ])));
        };
        if record.principal_id != principal.id {
            return Err(CoreError::new(
                ErrorCode::TransactionNotOwner,
                "Transaction belongs to another principal",
            )
            .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
        }
        let now = self.now_ms();
        let doc_id = record.document_id.clone();
        let revision = self.doc(&doc_id)?.engine.snapshot().revision();
        match record.state {
            TxState::Committed => {
                return Err(
                    CoreError::new(ErrorCode::Conflict, "Transaction is already committed").with_details(
                        JsonValue::object([
                            ("state", "committed".into()),
                            ("transaction_id", tx_id.as_str().into()),
                        ]),
                    ),
                );
            }
            TxState::Revoked => {
                return Err(CoreError::new(
                    ErrorCode::LeaseRevoked,
                    format!("Transaction {tx_id} was revoked"),
                )
                .with_details(JsonValue::object([
                    ("state", "revoked".into()),
                    ("transaction_id", tx_id.as_str().into()),
                ])));
            }
            TxState::RolledBack | TxState::Expired => {
                // Idempotent success for already rolled-back/expired records.
                self.bump_context_seq();
                return Ok(JsonValue::object([
                    ("document_id", doc_id.as_str().to_string().into()),
                    ("transaction_id", tx_id.as_str().to_string().into()),
                    ("rolled_back", true.into()),
                    ("revision", revision.into()),
                ]));
            }
            _ => {}
        }
        if let Some(doc) = self.documents.get_mut(&doc_id) {
            if let Some(active) = doc.active.take() {
                if &active.id == tx_id {
                    drop(active);
                } else {
                    doc.active = Some(active);
                    return Err(CoreError::new(
                        ErrorCode::TransactionNotFound,
                        format!("Transaction {tx_id} is not the active transaction"),
                    ));
                }
            }
        }
        if let Some(r) = self.transactions.get_mut(tx_id) {
            r.state = TxState::RolledBack;
            r.expires_at_ms = now;
        }
        self.events.emit(
            "TransactionRolledBack",
            EventCategory::Transaction,
            now,
            Some(doc_id.clone()),
            Some(revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([("reason", "rollback".into())]),
        );
        self.events.emit(
            "DocumentLeaseChanged",
            EventCategory::Document,
            now,
            Some(doc_id.clone()),
            Some(revision),
            Some(tx_id.clone()),
            None,
            JsonValue::object([("holder_kind", JsonValue::Null), ("released", true.into())]),
        );
        self.bump_context_seq();
        Ok(JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("transaction_id", tx_id.as_str().to_string().into()),
            ("rolled_back", true.into()),
            ("revision", revision.into()),
        ]))
    }

    pub(crate) fn revoke_write_lease_internal(
        &mut self,
        doc_id: &DocumentId,
        principal: &Principal,
        tx_id: Option<TransactionId>,
        reason: Option<String>,
    ) -> CoreResult<JsonValue> {
        self.require_scope(principal, scope::LEASE_REVOKE)?;
        let now = self.now_ms();
        let doc = self.doc_mut(doc_id)?;
        let revision = doc.engine.snapshot().revision();
        let Some(active) = doc.active.take() else {
            return Ok(JsonValue::object([
                ("document_id", doc_id.as_str().to_string().into()),
                ("revoked", false.into()),
                ("revision", revision.into()),
            ]));
        };
        if let Some(expected) = &tx_id {
            if &active.id != expected {
                doc.active = Some(active);
                return Err(CoreError::new(
                    ErrorCode::TransactionNotFound,
                    format!("Transaction {expected} is not the active transaction"),
                )
                .with_details(JsonValue::object([("transaction_id", expected.as_str().into())])));
            }
        }
        let revoked_id = active.id.clone();
        let holder_kind = active.holder_kind;
        drop(active);
        if let Some(record) = self.transactions.get_mut(&revoked_id) {
            record.state = TxState::Revoked;
            record.expires_at_ms = now;
        }
        let data = JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("revoked", true.into()),
            ("transaction_id", revoked_id.as_str().to_string().into()),
            ("revision", revision.into()),
        ]);
        let event_data = JsonValue::object([
            ("transaction_id", revoked_id.as_str().to_string().into()),
            ("reason", reason.clone().unwrap_or_default().into()),
            ("holder_kind", holder_kind.as_str().into()),
        ]);
        self.events.emit(
            "TransactionLeaseRevoked",
            EventCategory::Transaction,
            now,
            Some(doc_id.clone()),
            Some(revision),
            Some(revoked_id.clone()),
            None,
            event_data.clone(),
        );
        self.events.emit(
            "TransactionRolledBack",
            EventCategory::Transaction,
            now,
            Some(doc_id.clone()),
            Some(revision),
            Some(revoked_id.clone()),
            None,
            JsonValue::object([("reason", "lease_revoked".into())]),
        );
        self.events.emit(
            "DocumentLeaseChanged",
            EventCategory::Document,
            now,
            Some(doc_id.clone()),
            Some(revision),
            Some(revoked_id.clone()),
            None,
            JsonValue::object([
                ("holder_kind", JsonValue::Null),
                ("released", true.into()),
                ("reason", "lease_revoked".into()),
            ]),
        );
        self.bump_context_seq();
        Ok(data)
    }

    // ------------------------------------------------------------------
    // Housekeeping: TTL expiration of transactions, contexts, artifacts
    // ------------------------------------------------------------------

    /// Re-points editing contexts whose active frame/layer no longer exists
    /// (for example after deleting the active frame or layer) to a valid one.
    pub(crate) fn repair_contexts(&mut self) {
        let mut fixes: Vec<(
            pixora_core::util::ContextId,
            Option<pixora_core::util::FrameId>,
            Option<LayerId>,
        )> = Vec::new();
        for (cid, ctx) in &self.contexts {
            let Some(entry) = self.documents.get(&ctx.document_id) else {
                continue;
            };
            let snapshot = entry.engine.snapshot();
            let doc = snapshot.document();
            let frame_ok = ctx
                .active_frame_id
                .as_ref()
                .is_some_and(|id| doc.sprite.frame_index(id).is_some());
            let layer_ok = ctx
                .active_layer_id
                .as_ref()
                .is_some_and(|id| doc.sprite.layer(id).is_some());
            if frame_ok && layer_ok {
                continue;
            }
            let frame = if frame_ok {
                None
            } else {
                doc.sprite.frames.first().map(|frame| frame.id.clone())
            };
            let layer = if layer_ok {
                None
            } else {
                topmost_drawable_layer(doc)
            };
            if frame.is_some() || layer.is_some() {
                fixes.push((cid.clone(), frame, layer));
            }
        }
        let had_fixes = !fixes.is_empty();
        for (cid, frame, layer) in fixes {
            if let Some(ctx) = self.contexts.get_mut(&cid) {
                if frame.is_some() {
                    ctx.active_frame_id = frame;
                }
                if layer.is_some() {
                    ctx.active_layer_id = layer;
                }
            }
        }
        if had_fixes {
            self.bump_context_seq();
        }
    }

    pub(crate) fn housekeeping(&mut self) {
        let now = self.now_ms();
        // Expire transactions whose lease TTL elapsed.
        let expired: Vec<(DocumentId, TransactionId)> = self
            .documents
            .iter()
            .filter_map(|(doc_id, entry)| {
                entry
                    .active
                    .as_ref()
                    .filter(|active| active.expires_at_ms <= now)
                    .map(|active| (doc_id.clone(), active.id.clone()))
            })
            .collect();
        let mut ephemeral_changed = !expired.is_empty();
        for (doc_id, tx_id) in expired {
            let revision = self
                .documents
                .get(&doc_id)
                .map(|doc| doc.engine.snapshot().revision())
                .unwrap_or(0);
            if let Some(doc) = self.documents.get_mut(&doc_id) {
                if doc.active.as_ref().is_some_and(|a| a.id == tx_id) {
                    doc.active = None;
                }
            }
            if let Some(record) = self.transactions.get_mut(&tx_id) {
                if !record.state.is_terminal() {
                    record.state = TxState::Expired;
                    record.expires_at_ms = now;
                }
            }
            self.events.emit(
                "TransactionExpired",
                EventCategory::Transaction,
                now,
                Some(doc_id.clone()),
                Some(revision),
                Some(tx_id.clone()),
                None,
                JsonValue::object([("reason", "ttl".into())]),
            );
            self.events.emit(
                "TransactionRolledBack",
                EventCategory::Transaction,
                now,
                Some(doc_id.clone()),
                Some(revision),
                Some(tx_id.clone()),
                None,
                JsonValue::object([("reason", "expired".into())]),
            );
            self.events.emit(
                "DocumentLeaseChanged",
                EventCategory::Document,
                now,
                Some(doc_id.clone()),
                Some(revision),
                Some(tx_id.clone()),
                None,
                JsonValue::object([("holder_kind", JsonValue::Null), ("released", true.into())]),
            );
        }
        // Expire contexts.
        let context_ttl = self.policy.context.ttl_ms;
        let expired_contexts: Vec<pixora_core::util::ContextId> = self
            .contexts
            .iter()
            .filter(|(_, ctx)| {
                ctx.expires_at_ms <= now || now.saturating_sub(ctx.created_at_ms) > context_ttl
            })
            .map(|(id, _)| id.clone())
            .collect();
        ephemeral_changed |= !expired_contexts.is_empty();
        for cid in expired_contexts {
            self.contexts.remove(&cid);
        }
        let before_defaults = self.default_contexts.len();
        self.default_contexts
            .retain(|_, cid| self.contexts.contains_key(cid));
        ephemeral_changed |= self.default_contexts.len() != before_defaults;
        let before_playbacks = self.playbacks.len();
        self.playbacks.retain(|cid, _| self.contexts.contains_key(cid));
        ephemeral_changed |= self.playbacks.len() != before_playbacks;
        let before_views = self.view_states.len();
        self.view_states.retain(|cid, _| self.contexts.contains_key(cid));
        ephemeral_changed |= self.view_states.len() != before_views;
        if ephemeral_changed {
            self.bump_context_seq();
        }
        // Expire artifacts.
        let expired_artifacts: Vec<pixora_core::util::ArtifactId> = self
            .artifacts
            .iter()
            .filter(|(_, a)| a.expires_at_ms <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for aid in expired_artifacts {
            self.artifacts.remove(&aid);
        }
        // Expire finished tasks.
        let task_ttl = self.policy.tasks.ttl_ms;
        self.tasks.retain(|_, task| {
            !task
                .finished_at_ms
                .is_some_and(|finished| now.saturating_sub(finished) > task_ttl)
        });
    }
}

// ----------------------------------------------------------------------
// Free helpers
// ----------------------------------------------------------------------

pub(crate) fn param_id(params: &JsonValue, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(JsonValue::as_str)
        .filter(|value| *value != "active")
        .map(str::to_string)
}

pub(crate) fn extract_id(error: &CoreError, key: &str) -> Option<String> {
    let details = error.details.as_ref()?;
    details
        .get(key)
        .or_else(|| details.get("details").and_then(|d| d.get(key)))
        .and_then(JsonValue::as_str)
        .map(str::to_string)
}

pub(crate) fn success_envelope(
    data: &JsonValue,
    request_id: &str,
) -> (JsonValue, Option<String>, Option<String>, Option<String>) {
    let mut meta = ApiMeta::new();
    if !request_id.is_empty() {
        meta = meta.with_request_id(request_id);
    }
    let mut doc = None;
    let mut tx = None;
    let mut task = None;
    if let Some(obj) = data.as_object() {
        for key in [
            "document_id",
            "revision",
            "base_revision",
            "transaction_id",
            "undo_entry_id",
            "task_id",
            "no_change",
            "lease",
            "staged",
        ] {
            if let Some(value) = obj.get(key) {
                meta.extra.insert(key.to_string(), value.clone());
            }
        }
        doc = obj
            .get("document_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        tx = obj
            .get("transaction_id")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        task = obj.get("task_id").and_then(JsonValue::as_str).map(str::to_string);
        if let Some(warnings) = obj.get("warnings").and_then(JsonValue::as_array) {
            for warning in warnings {
                let code = warning
                    .get("code")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("WARNING")
                    .to_string();
                let message = warning
                    .get("message")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut w = Warning::new(code, message);
                if let Some(details) = warning.get("details") {
                    w = w.with_details(details.clone());
                }
                meta.warnings.push(w);
            }
        }
    }
    let envelope = JsonValue::object([
        ("ok", true.into()),
        ("data", data.clone()),
        ("meta", meta.to_json_value()),
    ]);
    (envelope, doc, tx, task)
}

pub(crate) fn error_envelope(error: &CoreError, request_id: &str) -> JsonValue {
    let mut meta = ApiMeta::new().with_request_id(request_id);
    // `ApiMeta` requires the request id only when present.
    meta.request_id = Some(request_id.to_string());
    let mut err_json = error.to_json();
    if let Some(details) = &error.details {
        for key in [
            "operation_index",
            "completed_count",
            "rolled_back",
            "conflicting_transaction_id",
            "document_id",
        ] {
            if let Some(value) = details.get(key) {
                err_json.insert(key, value.clone());
            }
        }
    }
    JsonValue::object([
        ("ok", false.into()),
        ("error", err_json),
        ("meta", meta.to_json_value()),
    ])
}

pub(crate) fn dirty_summary_json(dirty: &pixora_core::history::DirtySummary) -> JsonValue {
    let mut obj = JsonValue::object([
        (
            "layers",
            JsonValue::array(
                dirty
                    .layer_ids
                    .iter()
                    .map(|id| JsonValue::String(id.as_str().to_string())),
            ),
        ),
        (
            "frames",
            JsonValue::array(
                dirty
                    .frame_ids
                    .iter()
                    .map(|id| JsonValue::String(id.as_str().to_string())),
            ),
        ),
        ("structure_changed", dirty.structure_changed.into()),
        ("palette_changed", dirty.palette_changed.into()),
        ("selection_changed", dirty.selection_changed.into()),
    ]);
    if let Some(bounds) = dirty.region_bounds() {
        obj.insert("dirty_region", ToJson::to_json(&bounds));
    }
    obj
}

fn history_origin_json(origin: &HistoryOrigin) -> JsonValue {
    let mut obj = JsonValue::object([("kind", origin.kind.as_str().into())]);
    if let Some(principal_id) = &origin.principal_id {
        obj.insert("principal_id", principal_id.clone());
    }
    if let Some(agent) = &origin.agent {
        obj.insert("agent", agent.clone());
    }
    if let Some(task_id) = &origin.task_id {
        obj.insert("task_id", task_id.clone());
    }
    if let Some(transaction_id) = &origin.transaction_id {
        obj.insert("transaction_id", transaction_id.as_str().to_string());
    }
    if let Some(correlation_id) = &origin.correlation_id {
        obj.insert("correlation_id", correlation_id.clone());
    }
    obj
}

pub(crate) fn history_origin_to_json(origin: &HistoryOrigin) -> JsonValue {
    history_origin_json(origin)
}

/// Default foreground/background colours for a document (palette-aware).
pub(crate) fn default_colors(
    doc: &Document,
) -> (pixora_core::color::ColorValue, pixora_core::color::ColorValue) {
    use pixora_core::color::{ColorValue, Rgba8};
    match doc.sprite.color_mode {
        pixora_core::color::ColorMode::Indexed => {
            let frame_id = doc
                .sprite
                .frames
                .first()
                .map(|f| f.id.clone())
                .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()));
            if let Some(frame_id) = frame_id {
                if let Some(palette) = doc.sprite.active_palette(&frame_id) {
                    let len = palette.entries.len();
                    let fg_index = if len > 1 { 1u8 } else { 0u8 };
                    let fg_entry = palette
                        .entries
                        .get(usize::from(fg_index))
                        .map(|e| e.color)
                        .unwrap_or(Rgba8::opaque(0, 0, 0));
                    let bg_entry = palette
                        .entries
                        .first()
                        .map(|e| e.color)
                        .unwrap_or(Rgba8::TRANSPARENT);
                    let fg = ColorValue {
                        hex: Some(fg_entry.to_hex()),
                        rgba: Some(fg_entry),
                        palette_index: Some(fg_index),
                    };
                    let bg = ColorValue {
                        hex: Some(bg_entry.to_hex()),
                        rgba: Some(bg_entry),
                        palette_index: Some(0),
                    };
                    return (fg, bg);
                }
            }
            (
                ColorValue::from_hex("#000000FF")
                    .unwrap_or_else(|_| ColorValue::from_rgba(Rgba8::opaque(0, 0, 0))),
                ColorValue::from_hex("#FFFFFFFF")
                    .unwrap_or_else(|_| ColorValue::from_rgba(Rgba8::opaque(255, 255, 255))),
            )
        }
        _ => (
            ColorValue::from_rgba(Rgba8::opaque(0, 0, 0)),
            ColorValue::from_rgba(Rgba8::opaque(255, 255, 255)),
        ),
    }
}

/// Ordered layers bottom-up (depth-first, siblings by `order`, then `id`).
pub(crate) fn ordered_layers_bottom_up(doc: &Document) -> Vec<&pixora_core::model::Layer> {
    fn visit<'a>(doc: &'a Document, parent: Option<&LayerId>, out: &mut Vec<&'a pixora_core::model::Layer>) {
        let mut children: Vec<&pixora_core::model::Layer> = doc
            .sprite
            .layers
            .iter()
            .filter(|layer| layer.parent_id.as_ref() == parent)
            .collect();
        children.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
        for child in children {
            out.push(child);
            visit(doc, Some(&child.id), out);
        }
    }
    let mut out = Vec::new();
    visit(doc, None, &mut out);
    out
}

/// Top-most non-group layer (used as the default active layer).
pub(crate) fn topmost_drawable_layer(doc: &Document) -> Option<LayerId> {
    let ordered = ordered_layers_bottom_up(doc);
    ordered
        .iter()
        .rev()
        .find(|layer| layer.kind != LayerKind::Group)
        .map(|layer| layer.id.clone())
}

pub(crate) enum IdemCheck {
    New(IdemKey, String),
    Replay(JsonValue),
}
