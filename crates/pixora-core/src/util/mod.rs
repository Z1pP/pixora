//! Core utility types: errors, response envelopes, identifiers and JSON.

pub mod envelope;
pub mod error;
pub mod id;
pub mod json;

pub use envelope::{ApiMeta, ErrorEnvelope, ResultEnvelope, Warning, API_VERSION};
pub use error::{CoreError, CoreResult, ErrorCode, ParseErrorCodeError};
pub use id::{
    ArtifactId, CheckpointId, ContentId, ContextId, DocumentId, DocumentSelector, FrameId, HistoryEntryId,
    HistoryEpochId, IdKind, IdParseError, LayerId, PaletteId, RequestId, SessionId, SubscriptionId, TagId,
    TaskId, TransactionId,
};
pub use json::{JsonError, JsonValue, ToJson};
