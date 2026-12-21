//! Application API DTO types: principals/scopes, call options, editing
//! contexts, artifacts, tasks and transaction states.

use std::collections::BTreeSet;

use pixora_core::color::ColorValue;
use pixora_core::util::{
    ArtifactId, ContextId, CoreError, DocumentId, FrameId, JsonValue, LayerId, TaskId, TransactionId,
};

/// Principal kinds matching history origin kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrincipalKind {
    /// Interactive user / desktop UI.
    Ui,
    /// MCP agent / automation client.
    Mcp,
    /// Internal system operation.
    System,
}

impl PrincipalKind {
    /// Canonical wire name (`ui`, `mcp`, `system`).
    pub const fn as_str(self) -> &'static str {
        match self {
            PrincipalKind::Ui => "ui",
            PrincipalKind::Mcp => "mcp",
            PrincipalKind::System => "system",
        }
    }
}

/// Scope name constants (unified permission registry vocabulary).
pub mod scope {
    /// Read documents, queries and previews.
    pub const DOCUMENTS_READ: &str = "documents:read";
    /// Create documents.
    pub const DOCUMENTS_CREATE: &str = "documents:create";
    /// Mutate documents (layers, pixels, frames, palettes, transactions).
    pub const DOCUMENTS_WRITE: &str = "documents:write";
    /// Export / preview artifact access.
    pub const EXPORT: &str = "export";
    /// Privileged write-lease takeover (`revoke_write_lease`).
    pub const LEASE_REVOKE: &str = "lease:revoke";
    /// Read the security/API audit trail (`get_audit_log`); never granted to MCP profiles.
    pub const AUDIT_READ: &str = "audit:read";

    /// Every scope known to the unified permission registry.
    pub const ALL: &[&str] = &[
        DOCUMENTS_READ,
        DOCUMENTS_CREATE,
        DOCUMENTS_WRITE,
        EXPORT,
        LEASE_REVOKE,
        AUDIT_READ,
    ];
}

/// Authenticated caller identity plus granted scopes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    /// Stable principal identifier.
    pub id: String,
    /// Principal kind (origin kind of commits).
    pub kind: PrincipalKind,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Granted scopes.
    pub scopes: BTreeSet<String>,
}

impl Principal {
    /// UI user with full permissions (including lease takeover).
    pub fn ui(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Ui,
            display_name: None,
            scopes: all_scopes(),
        }
    }

    /// MCP agent with read/create/write/export scopes (never `lease:revoke`).
    pub fn mcp(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Mcp,
            display_name: None,
            scopes: [
                scope::DOCUMENTS_READ,
                scope::DOCUMENTS_CREATE,
                scope::DOCUMENTS_WRITE,
                scope::EXPORT,
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
        }
    }

    /// Read-only MCP agent (queries/previews only).
    pub fn read_only_mcp(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Mcp,
            display_name: None,
            scopes: [scope::DOCUMENTS_READ, scope::EXPORT]
                .into_iter()
                .map(str::to_string)
                .collect(),
        }
    }

    /// Internal system principal with full permissions.
    pub fn system() -> Self {
        Self {
            id: "system".to_string(),
            kind: PrincipalKind::System,
            display_name: Some("System".to_string()),
            scopes: all_scopes(),
        }
    }

    /// Replaces the granted scopes.
    pub fn with_scopes(mut self, scopes: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.scopes = scopes.into_iter().map(Into::into).collect();
        self
    }

    /// Sets a display name.
    pub fn with_display_name(mut self, name: impl Into<String>) -> Self {
        self.display_name = Some(name.into());
        self
    }

    /// Returns `true` when the scope is granted.
    pub fn has_scope(&self, name: &str) -> bool {
        self.scopes.contains(name)
    }
}

/// Complete scope set.
pub fn all_scopes() -> BTreeSet<String> {
    scope::ALL.iter().map(|name| (*name).to_string()).collect()
}

/// Adapter-supplied origin metadata (never taken from client params).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OriginMeta {
    /// Agent name (for MCP calls).
    pub agent: Option<String>,
    /// Background task identifier.
    pub task_id: Option<String>,
    /// Correlation identifier.
    pub correlation_id: Option<String>,
}

impl OriginMeta {
    /// Creates empty origin metadata.
    pub fn new() -> Self {
        Self::default()
    }
}

/// Per-call options (principal is supplied by the transport/host).
#[derive(Clone, Debug)]
pub struct CallOptions {
    /// Authenticated principal.
    pub principal: Principal,
    /// Explicit transaction to join (same as `params.transaction_id`).
    pub transaction_id: Option<TransactionId>,
    /// Optimistic concurrency check.
    pub expected_revision: Option<u64>,
    /// Idempotency key (`1..=128` characters).
    pub idempotency_key: Option<String>,
    /// Editing context selector.
    pub context_id: Option<ContextId>,
    /// Adapter-supplied origin metadata.
    pub origin: OriginMeta,
    /// Optional timeout hint (milliseconds).
    pub timeout_ms: Option<u64>,
}

impl CallOptions {
    /// Creates options for `principal`.
    pub fn new(principal: Principal) -> Self {
        Self {
            principal,
            transaction_id: None,
            expected_revision: None,
            idempotency_key: None,
            context_id: None,
            origin: OriginMeta::default(),
            timeout_ms: None,
        }
    }

    /// Sets the transaction id.
    pub fn with_transaction(mut self, transaction_id: TransactionId) -> Self {
        self.transaction_id = Some(transaction_id);
        self
    }

    /// Sets the optimistic revision check.
    pub fn with_expected_revision(mut self, revision: u64) -> Self {
        self.expected_revision = Some(revision);
        self
    }

    /// Sets the idempotency key.
    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Sets the editing context selector.
    pub fn with_context(mut self, context_id: ContextId) -> Self {
        self.context_id = Some(context_id);
        self
    }
}

/// Transaction lifecycle states visible through the API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxState {
    /// Opened, no staged changes yet.
    Open,
    /// Staged changes exist in the overlay.
    Staging,
    /// A staged operation failed; rollback is required.
    Failed,
    /// Committed to mainline.
    Committed,
    /// Rolled back by the caller.
    RolledBack,
    /// Expired by TTL.
    Expired,
    /// Lease revoked by a privileged principal.
    Revoked,
}

impl TxState {
    /// Canonical wire name (`open`, `staging`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            TxState::Open => "open",
            TxState::Staging => "staging",
            TxState::Failed => "failed",
            TxState::Committed => "committed",
            TxState::RolledBack => "rolled_back",
            TxState::Expired => "expired",
            TxState::Revoked => "revoked",
        }
    }

    /// Returns `true` for terminal states.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            TxState::Committed | TxState::RolledBack | TxState::Expired | TxState::Revoked
        )
    }
}

/// Editing context: active layer/frame and FG/BG colours of one principal.
#[derive(Clone, Debug, PartialEq)]
pub struct EditingContext {
    /// Context identifier (`ctx_...`).
    pub id: ContextId,
    /// Owning principal.
    pub principal_id: String,
    /// Document the context belongs to.
    pub document_id: DocumentId,
    /// Foreground colour.
    pub foreground: ColorValue,
    /// Background colour.
    pub background: ColorValue,
    /// Active layer (defaults to the top-most non-group layer).
    pub active_layer_id: Option<LayerId>,
    /// Active frame (defaults to the first frame).
    pub active_frame_id: Option<FrameId>,
    /// Creation timestamp (ms).
    pub created_at_ms: u64,
    /// Expiry timestamp (ms).
    pub expires_at_ms: u64,
}

/// Stored artifact metadata plus payload.
#[derive(Clone, Debug)]
pub struct Artifact {
    /// Artifact identifier (`art_...`).
    pub id: ArtifactId,
    /// Owning principal.
    pub owner_id: String,
    /// Related document, if any.
    pub document_id: Option<DocumentId>,
    /// Optional label.
    pub label: Option<String>,
    /// Media type (`image/png`, ...).
    pub media_type: String,
    /// Raw bytes.
    pub bytes: Vec<u8>,
    /// Optional image width.
    pub width: Option<u32>,
    /// Optional image height.
    pub height: Option<u32>,
    /// Creation timestamp (ms).
    pub created_at_ms: u64,
    /// Expiry timestamp (ms).
    pub expires_at_ms: u64,
}

/// Task lifecycle status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    /// Accepted, waiting to run.
    Queued,
    /// Currently running.
    Running,
    /// Waiting for external input/confirmation.
    InputRequired,
    /// Completed successfully.
    Completed,
    /// Failed with an error.
    Failed,
    /// Cancelled cooperatively.
    Cancelled,
}

impl TaskStatus {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Queued => "queued",
            TaskStatus::Running => "running",
            TaskStatus::InputRequired => "input_required",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    /// Returns `true` for terminal statuses.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }
}

/// In-memory task record (`TaskManager`/`TaskJournal` baseline).
#[derive(Clone, Debug)]
pub struct TaskRecord {
    /// Task identifier (`task_...`).
    pub id: TaskId,
    /// Owning principal.
    pub principal_id: String,
    /// Task kind (`apply_operations`, `tool_session`, ...).
    pub kind: String,
    /// Optional human-readable label.
    pub label: Option<String>,
    /// Current status.
    pub status: TaskStatus,
    /// Creation timestamp (ms).
    pub created_at_ms: u64,
    /// Start timestamp (ms).
    pub started_at_ms: Option<u64>,
    /// Finish timestamp (ms).
    pub finished_at_ms: Option<u64>,
    /// Progress snapshot (`{current, total, message?}`).
    pub progress: Option<JsonValue>,
    /// Affected documents.
    pub document_ids: Vec<DocumentId>,
    /// History entries created by the task.
    pub history_entry_ids: Vec<String>,
    /// Artifacts produced by the task.
    pub artifact_ids: Vec<String>,
    /// Result payload for completed tasks.
    pub result: Option<JsonValue>,
    /// Failure error.
    pub error: Option<CoreError>,
    /// Whether `cancel_task` may still cancel the task.
    pub cancellable: bool,
}

/// Audit record for one API call or adapter security event.
#[derive(Clone, Debug)]
pub struct AuditRecord {
    /// Monotonic audit sequence number.
    pub seq: u64,
    /// Timestamp (ms).
    pub timestamp_ms: u64,
    /// Principal id.
    pub principal_id: String,
    /// Principal kind (`ui`, `mcp`, `system`).
    pub principal_kind: PrincipalKind,
    /// Optional principal display name/profile label.
    pub principal_display_name: Option<String>,
    /// Audit category (`api_call`, `authorization`, `confirmation`, `policy`).
    pub category: String,
    /// Operation or tool name.
    pub operation: String,
    /// Request correlation id (MCP adapter or Application API request id).
    pub request_id: String,
    /// Adapter-supplied origin metadata (never taken from params).
    pub origin: OriginMeta,
    /// SHA-256 digest of canonical arguments (never raw arguments/secrets).
    pub args_digest: Option<String>,
    /// `ok`, `error`, or `denied`.
    pub outcome: String,
    /// Error code wire name on failure.
    pub error_code: Option<String>,
    /// Optional security decision (`accept`, `decline`, `replayed_state`, ...).
    pub decision: Option<String>,
    /// Monotonic execution duration in milliseconds.
    pub duration_ms: u64,
    /// Related document id, if resolved.
    pub document_id: Option<DocumentId>,
    /// Related transaction id, if any.
    pub transaction_id: Option<TransactionId>,
    /// Related task id, if any.
    pub task_id: Option<TaskId>,
    /// Resulting document revision, if returned.
    pub revision: Option<u64>,
    /// Number of warnings returned by the operation, if any.
    pub warnings_count: Option<u64>,
}

impl AuditRecord {
    /// Serializes the audit record to JSON.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("seq", self.seq.into()),
            ("timestamp_ms", self.timestamp_ms.into()),
            ("principal_id", self.principal_id.clone().into()),
            ("principal_kind", self.principal_kind.as_str().into()),
            ("category", self.category.clone().into()),
            ("operation", self.operation.clone().into()),
            ("request_id", self.request_id.clone().into()),
            ("outcome", self.outcome.clone().into()),
            ("duration_ms", self.duration_ms.into()),
        ]);
        if let Some(name) = &self.principal_display_name {
            obj.insert("principal_display_name", name.clone());
        }
        if let Some(digest) = &self.args_digest {
            obj.insert("args_digest", digest.clone());
        }
        let mut origin = JsonValue::empty_object();
        if let Some(agent) = &self.origin.agent {
            origin.insert("agent", agent.clone());
        }
        if let Some(task_id) = &self.origin.task_id {
            origin.insert("task_id", task_id.clone());
        }
        if let Some(correlation_id) = &self.origin.correlation_id {
            origin.insert("correlation_id", correlation_id.clone());
        }
        if origin.as_object().is_some_and(|map| !map.is_empty()) {
            obj.insert("origin", origin);
        }
        if let Some(document_id) = &self.document_id {
            obj.insert("document_id", document_id.as_str().to_string());
        }
        if let Some(transaction_id) = &self.transaction_id {
            obj.insert("transaction_id", transaction_id.as_str().to_string());
        }
        if let Some(task_id) = &self.task_id {
            obj.insert("task_id", task_id.as_str().to_string());
        }
        if let Some(code) = &self.error_code {
            obj.insert("error_code", code.clone());
        }
        if let Some(decision) = &self.decision {
            obj.insert("decision", decision.clone());
        }
        if let Some(revision) = self.revision {
            obj.insert("revision", revision);
        }
        if let Some(warnings_count) = self.warnings_count {
            obj.insert("warnings_count", warnings_count);
        }
        obj
    }
}

/// Security/adapter event recorded through the Application API audit trail.
#[derive(Clone, Debug, Default)]
pub struct AuditEvent {
    /// Audit category (`authorization`, `confirmation`, `policy`).
    pub category: String,
    /// Operation or tool name.
    pub operation: String,
    /// Request correlation id.
    pub request_id: String,
    /// Adapter-supplied origin metadata.
    pub origin: OriginMeta,
    /// SHA-256 digest of canonical arguments, if available.
    pub args_digest: Option<String>,
    /// `ok`, `error`, or `denied`.
    pub outcome: String,
    /// Error code wire name, if any.
    pub error_code: Option<String>,
    /// Security decision (`accept`, `decline`, `replayed_state`, ...), if any.
    pub decision: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    /// Related document id, if any.
    pub document_id: Option<String>,
    /// Related transaction id, if any.
    pub transaction_id: Option<String>,
    /// Related task id, if any.
    pub task_id: Option<String>,
}
