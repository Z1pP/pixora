//! # Pixora Application API (`pixora-app`)
//!
//! Implements the single public Application API facade [`PixoraApp`] used by
//! UI, MCP adapters, tests and future CLI tools:
//!
//! * **Command/Write** — [`PixoraApp::execute`] dispatches document, layer,
//!   drawing, selection, animation, palette, transaction, history and tool
//!   operations through one envelope (`ResultEnvelope` / `ErrorEnvelope`).
//! * **Query/Read** — document/sprite/layer/pixel/selection/timeline/palette
//!   and artifact queries, with staged read-your-writes for transaction
//!   owners.
//! * **Preview** — deterministic RGBA8 PNG previews for document/frame/layer/
//!   region/spritesheet targets with limits, downscale and staged previews.
//! * **Transactions** — explicit write transactions with lease, TTL,
//!   takeover (`revoke_write_lease`), idempotency and optimistic revision
//!   checks.
//! * **Subscriptions & Tasks** — polling event batches (`subscribe` /
//!   `poll_events`, `resync_required`) and in-memory `TaskJournal` records.
//! * **Interactive tools** — API-level tool sessions driving the same
//!   primitives as programmatic calls (parity by construction).
//! * **Permissions & audit** — a declarative operation registry
//!   ([`operations`]) enforced fail-closed in [`PixoraApp::execute`], plus a
//!   bounded structured audit trail ([`AuditRecord`]/[`AuditEvent`]) with
//!   SHA-256 argument digests and `audit:read` access control.
//!
//! The crate depends only on `pixora-core` (zero external dependencies).

#![forbid(unsafe_code)]

mod app;
pub mod base64;
mod context;
mod events;
mod files;
mod mutations;
pub mod operations;
mod ops_document;
mod ops_events;
mod ops_export;
mod ops_files;
mod ops_playback;
mod ops_preview;
mod ops_query;
mod ops_render;
mod ops_tools;
mod ops_transactions;
mod params;
mod planner;
mod preview;
mod recovery;
mod support;
mod two_phase;
mod types;

pub use app::{PixoraApp, AUDIT_LOG_CAPACITY};
pub use base64::{base64_decode, base64_encode};
pub use events::{EventBatch, EventBus, EventCategory, EventRecord, SubscriptionFilter};
pub use operations::{
    all_operations, is_statically_destructive, operation_spec, requires_confirmation, ConfirmationKind,
    OperationSpec, OPERATIONS,
};
pub use pixora_core::policy::{ConfirmationPolicy, Policy};
pub use pixora_core::util::{
    ArtifactId, ContextId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId,
    PaletteId, TagId, TaskId, ToJson, TransactionId,
};
pub use support::{base64_decode as decode_base64, base64_encode as encode_base64, encode_png_rgba};
pub use two_phase::{
    is_two_phase_operation, PendingImage, PendingImageTarget, PreparedData, PreparedOperation,
    PreparedOutcome, TWO_PHASE_OPERATIONS,
};
pub use types::{
    all_scopes, scope, Artifact, AuditEvent, AuditRecord, CallOptions, EditingContext, OriginMeta, Principal,
    PrincipalKind, TaskRecord, TaskStatus, TxState,
};

/// Version of the public Application API contract exposed by this crate.
pub const API_VERSION: &str = pixora_core::util::API_VERSION;
