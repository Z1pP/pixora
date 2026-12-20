//! Error codes and the common core error type.

use std::fmt;
use std::str::FromStr;

use super::json::{JsonValue, ToJson};

/// Stable machine-readable error codes shared by Core, Application API and MCP.
///
/// The catalog follows `Documentation/Architecture/12_APPLICATION_API.md` §4.3
/// and the MCP additions listed in `13_MCP_ARCHITECTURE.md` §9.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ErrorCode {
    // Validation / arguments
    InvalidArgument,
    InvalidCoordinates,
    OutOfBounds,
    ValueOutOfRange,
    UnsupportedParameter,
    UnsupportedColorMode,
    UnsupportedOperation,
    // Entities
    NotFound,
    DocumentNotFound,
    LayerNotFound,
    FrameNotFound,
    TagNotFound,
    PaletteNotFound,
    TaskNotFound,
    ArtifactNotFound,
    TransactionNotFound,
    ContextNotFound,
    // Permissions / access
    PermissionDenied,
    PathNotAllowed,
    NeedsConfirmation,
    ReadOnlyPrincipal,
    // Transactions / concurrency
    WriteLeaseHeld,
    TransactionNotOwner,
    TransactionExpired,
    TransactionActive,
    LeaseRevoked,
    RevisionConflict,
    IdempotencyConflict,
    TaskNotCancellable,
    // Domain conflicts
    Conflict,
    LayerLocked,
    BackgroundLayerProtected,
    LastLayer,
    LastFrame,
    GraphCycle,
    NoSelection,
    NoChanges,
    NothingToUndo,
    NothingToRedo,
    TagRangeInvalid,
    HistoryStateMismatch,
    UnsavedChanges,
    SavePathRequired,
    Immutable,
    // Color / palette
    InvalidColor,
    ColorMismatch,
    InvalidPalette,
    InvalidPaletteIndex,
    PaletteIndexRemapRequired,
    // Files / formats
    FileNotFound,
    FileExists,
    FileChangedOnDisk,
    FormatUnsupported,
    FormatCorrupt,
    InvalidImportResult,
    ExportFailed,
    UnsupportedLayer,
    // Resources / system
    LimitExceeded,
    Cancelled,
    CorruptState,
    InternalError,
    // MCP additions
    ConfirmationDeclined,
    ConfirmationStateInvalid,
    NoActiveDocument,
    RateLimited,
    SessionNotFound,
}

impl ErrorCode {
    /// All codes in catalog order.
    pub const ALL: [ErrorCode; 66] = [
        ErrorCode::InvalidArgument,
        ErrorCode::InvalidCoordinates,
        ErrorCode::OutOfBounds,
        ErrorCode::ValueOutOfRange,
        ErrorCode::UnsupportedParameter,
        ErrorCode::UnsupportedColorMode,
        ErrorCode::UnsupportedOperation,
        ErrorCode::NotFound,
        ErrorCode::DocumentNotFound,
        ErrorCode::LayerNotFound,
        ErrorCode::FrameNotFound,
        ErrorCode::TagNotFound,
        ErrorCode::PaletteNotFound,
        ErrorCode::TaskNotFound,
        ErrorCode::ArtifactNotFound,
        ErrorCode::TransactionNotFound,
        ErrorCode::ContextNotFound,
        ErrorCode::PermissionDenied,
        ErrorCode::PathNotAllowed,
        ErrorCode::NeedsConfirmation,
        ErrorCode::ReadOnlyPrincipal,
        ErrorCode::WriteLeaseHeld,
        ErrorCode::TransactionNotOwner,
        ErrorCode::TransactionExpired,
        ErrorCode::TransactionActive,
        ErrorCode::LeaseRevoked,
        ErrorCode::RevisionConflict,
        ErrorCode::IdempotencyConflict,
        ErrorCode::TaskNotCancellable,
        ErrorCode::Conflict,
        ErrorCode::LayerLocked,
        ErrorCode::BackgroundLayerProtected,
        ErrorCode::LastLayer,
        ErrorCode::LastFrame,
        ErrorCode::GraphCycle,
        ErrorCode::NoSelection,
        ErrorCode::NoChanges,
        ErrorCode::NothingToUndo,
        ErrorCode::NothingToRedo,
        ErrorCode::TagRangeInvalid,
        ErrorCode::HistoryStateMismatch,
        ErrorCode::UnsavedChanges,
        ErrorCode::SavePathRequired,
        ErrorCode::Immutable,
        ErrorCode::InvalidColor,
        ErrorCode::ColorMismatch,
        ErrorCode::InvalidPalette,
        ErrorCode::InvalidPaletteIndex,
        ErrorCode::PaletteIndexRemapRequired,
        ErrorCode::FileNotFound,
        ErrorCode::FileExists,
        ErrorCode::FileChangedOnDisk,
        ErrorCode::FormatUnsupported,
        ErrorCode::FormatCorrupt,
        ErrorCode::InvalidImportResult,
        ErrorCode::ExportFailed,
        ErrorCode::UnsupportedLayer,
        ErrorCode::LimitExceeded,
        ErrorCode::Cancelled,
        ErrorCode::CorruptState,
        ErrorCode::InternalError,
        ErrorCode::ConfirmationDeclined,
        ErrorCode::ConfirmationStateInvalid,
        ErrorCode::NoActiveDocument,
        ErrorCode::RateLimited,
        ErrorCode::SessionNotFound,
    ];

    /// Canonical `SCREAMING_SNAKE_CASE` wire representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidArgument => "INVALID_ARGUMENT",
            ErrorCode::InvalidCoordinates => "INVALID_COORDINATES",
            ErrorCode::OutOfBounds => "OUT_OF_BOUNDS",
            ErrorCode::ValueOutOfRange => "VALUE_OUT_OF_RANGE",
            ErrorCode::UnsupportedParameter => "UNSUPPORTED_PARAMETER",
            ErrorCode::UnsupportedColorMode => "UNSUPPORTED_COLOR_MODE",
            ErrorCode::UnsupportedOperation => "UNSUPPORTED_OPERATION",
            ErrorCode::NotFound => "NOT_FOUND",
            ErrorCode::DocumentNotFound => "DOCUMENT_NOT_FOUND",
            ErrorCode::LayerNotFound => "LAYER_NOT_FOUND",
            ErrorCode::FrameNotFound => "FRAME_NOT_FOUND",
            ErrorCode::TagNotFound => "TAG_NOT_FOUND",
            ErrorCode::PaletteNotFound => "PALETTE_NOT_FOUND",
            ErrorCode::TaskNotFound => "TASK_NOT_FOUND",
            ErrorCode::ArtifactNotFound => "ARTIFACT_NOT_FOUND",
            ErrorCode::TransactionNotFound => "TRANSACTION_NOT_FOUND",
            ErrorCode::ContextNotFound => "CONTEXT_NOT_FOUND",
            ErrorCode::PermissionDenied => "PERMISSION_DENIED",
            ErrorCode::PathNotAllowed => "PATH_NOT_ALLOWED",
            ErrorCode::NeedsConfirmation => "NEEDS_CONFIRMATION",
            ErrorCode::ReadOnlyPrincipal => "READ_ONLY_PRINCIPAL",
            ErrorCode::WriteLeaseHeld => "WRITE_LEASE_HELD",
            ErrorCode::TransactionNotOwner => "TRANSACTION_NOT_OWNER",
            ErrorCode::TransactionExpired => "TRANSACTION_EXPIRED",
            ErrorCode::TransactionActive => "TRANSACTION_ACTIVE",
            ErrorCode::LeaseRevoked => "LEASE_REVOKED",
            ErrorCode::RevisionConflict => "REVISION_CONFLICT",
            ErrorCode::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
            ErrorCode::TaskNotCancellable => "TASK_NOT_CANCELLABLE",
            ErrorCode::Conflict => "CONFLICT",
            ErrorCode::LayerLocked => "LAYER_LOCKED",
            ErrorCode::BackgroundLayerProtected => "BACKGROUND_LAYER_PROTECTED",
            ErrorCode::LastLayer => "LAST_LAYER",
            ErrorCode::LastFrame => "LAST_FRAME",
            ErrorCode::GraphCycle => "GRAPH_CYCLE",
            ErrorCode::NoSelection => "NO_SELECTION",
            ErrorCode::NoChanges => "NO_CHANGES",
            ErrorCode::NothingToUndo => "NOTHING_TO_UNDO",
            ErrorCode::NothingToRedo => "NOTHING_TO_REDO",
            ErrorCode::TagRangeInvalid => "TAG_RANGE_INVALID",
            ErrorCode::HistoryStateMismatch => "HISTORY_STATE_MISMATCH",
            ErrorCode::UnsavedChanges => "UNSAVED_CHANGES",
            ErrorCode::SavePathRequired => "SAVE_PATH_REQUIRED",
            ErrorCode::Immutable => "IMMUTABLE",
            ErrorCode::InvalidColor => "INVALID_COLOR",
            ErrorCode::ColorMismatch => "COLOR_MISMATCH",
            ErrorCode::InvalidPalette => "INVALID_PALETTE",
            ErrorCode::InvalidPaletteIndex => "INVALID_PALETTE_INDEX",
            ErrorCode::PaletteIndexRemapRequired => "PALETTE_INDEX_REMAP_REQUIRED",
            ErrorCode::FileNotFound => "FILE_NOT_FOUND",
            ErrorCode::FileExists => "FILE_EXISTS",
            ErrorCode::FileChangedOnDisk => "FILE_CHANGED_ON_DISK",
            ErrorCode::FormatUnsupported => "FORMAT_UNSUPPORTED",
            ErrorCode::FormatCorrupt => "FORMAT_CORRUPT",
            ErrorCode::InvalidImportResult => "INVALID_IMPORT_RESULT",
            ErrorCode::ExportFailed => "EXPORT_FAILED",
            ErrorCode::UnsupportedLayer => "UNSUPPORTED_LAYER",
            ErrorCode::LimitExceeded => "LIMIT_EXCEEDED",
            ErrorCode::Cancelled => "CANCELLED",
            ErrorCode::CorruptState => "CORRUPT_STATE",
            ErrorCode::InternalError => "INTERNAL_ERROR",
            ErrorCode::ConfirmationDeclined => "CONFIRMATION_DECLINED",
            ErrorCode::ConfirmationStateInvalid => "CONFIRMATION_STATE_INVALID",
            ErrorCode::NoActiveDocument => "NO_ACTIVE_DOCUMENT",
            ErrorCode::RateLimited => "RATE_LIMITED",
            ErrorCode::SessionNotFound => "SESSION_NOT_FOUND",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown error code string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseErrorCodeError {
    /// The unknown wire value.
    pub value: String,
}

impl fmt::Display for ParseErrorCodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown error code: {}", self.value)
    }
}

impl std::error::Error for ParseErrorCodeError {}

impl FromStr for ErrorCode {
    type Err = ParseErrorCodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ErrorCode::ALL
            .iter()
            .copied()
            .find(|code| code.as_str() == s)
            .ok_or_else(|| ParseErrorCodeError { value: s.to_string() })
    }
}

/// The common error type used inside Pixora Core and the Application layer.
#[derive(Clone, Debug, PartialEq)]
pub struct CoreError {
    /// Machine-readable code.
    pub code: ErrorCode,
    /// Human-readable explanation (English; stable enough for logs/agents).
    pub message: String,
    /// Structured context (ids, coordinates, limits, revision numbers, ...).
    pub details: Option<JsonValue>,
    /// Whether the caller may safely retry the operation.
    pub retryable: bool,
}

impl CoreError {
    /// Creates a non-retryable error with no details.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
            retryable: false,
        }
    }

    /// Sets the `retryable` flag.
    #[must_use]
    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    /// Attaches structured details.
    #[must_use]
    pub fn with_details(mut self, details: impl Into<JsonValue>) -> Self {
        self.details = Some(details.into());
        self
    }

    /// Convenience constructor for `INVALID_ARGUMENT`.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message)
    }

    /// Convenience constructor for `LIMIT_EXCEEDED`.
    pub fn limit_exceeded(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::LimitExceeded, message)
    }

    /// Convenience constructor for `CANCELLED`.
    pub fn cancelled() -> Self {
        Self::new(ErrorCode::Cancelled, "The operation was cancelled.")
    }

    /// Convenience constructor for `NOT_FOUND`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for CoreError {}

impl ToJson for CoreError {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("code", self.code.as_str().into()),
            ("message", self.message.clone().into()),
            ("retryable", self.retryable.into()),
        ]);
        if let Some(details) = &self.details {
            obj.insert("details", details.clone());
        }
        obj
    }
}

/// `Result` alias used throughout Core and Application contracts.
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_codes_have_unique_round_trip_wire_names() {
        assert_eq!(ErrorCode::ALL.len(), 66);
        let mut seen = std::collections::BTreeSet::new();
        for code in ErrorCode::ALL {
            let s = code.as_str();
            assert!(seen.insert(s), "duplicate code {s}");
            assert_eq!(s.parse::<ErrorCode>().unwrap(), code);
            assert_eq!(code.to_string(), s);
            assert!(s.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
        }
        assert!("NOT_A_CODE".parse::<ErrorCode>().is_err());
    }

    #[test]
    fn error_serialization_omits_absent_details() {
        let err = CoreError::new(ErrorCode::OutOfBounds, "Pixel is outside the canvas.")
            .with_details(JsonValue::object([("x", 64.into()), ("y", 0.into())]));
        let json = err.to_json();
        assert_eq!(
            json.get("code").and_then(JsonValue::as_str),
            Some("OUT_OF_BOUNDS")
        );
        assert_eq!(json.get("retryable").and_then(JsonValue::as_bool), Some(false));
        assert!(json.get("details").is_some());

        let plain = CoreError::invalid_argument("bad").retryable(true).to_json();
        assert!(plain.get("details").is_none());
        assert_eq!(plain.get("retryable").and_then(JsonValue::as_bool), Some(true));
    }

    #[test]
    fn helpers_set_expected_codes() {
        assert_eq!(CoreError::invalid_argument("x").code, ErrorCode::InvalidArgument);
        assert_eq!(CoreError::limit_exceeded("x").code, ErrorCode::LimitExceeded);
        assert_eq!(CoreError::cancelled().code, ErrorCode::Cancelled);
        assert_eq!(CoreError::not_found("x").code, ErrorCode::NotFound);
        assert_eq!(CoreError::not_found("x").to_string(), "NOT_FOUND: x");
    }
}
