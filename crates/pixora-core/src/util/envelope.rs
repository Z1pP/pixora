//! Common API response envelopes (`ResultEnvelope` / `ErrorEnvelope`).

use std::collections::BTreeMap;

use super::error::CoreError;
use super::json::{JsonValue, ToJson};

/// Version of the public Pixora Application API contract.
pub const API_VERSION: &str = "1.0";

/// Non-fatal warning attached to an API response.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// Stable warning code (e.g. `COLORS_REDUCED`).
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
    /// Optional structured context.
    pub details: Option<JsonValue>,
}

impl Warning {
    /// Creates a warning without details.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    /// Attaches structured details.
    #[must_use]
    pub fn with_details(mut self, details: impl Into<JsonValue>) -> Self {
        self.details = Some(details.into());
        self
    }
}

impl ToJson for Warning {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("code", self.code.clone().into()),
            ("message", self.message.clone().into()),
        ]);
        if let Some(details) = &self.details {
            obj.insert("details", details.clone());
        }
        obj
    }
}

/// Metadata attached to every API/MCP response.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiMeta {
    /// API contract version.
    pub api_version: String,
    /// Request correlation id (when assigned by the host/adapter).
    pub request_id: Option<String>,
    /// Ordered warnings produced by the operation.
    pub warnings: Vec<Warning>,
    /// Additional tool-specific metadata (e.g. `revision`, `undo_entry_id`).
    pub extra: BTreeMap<String, JsonValue>,
}

impl Default for ApiMeta {
    fn default() -> Self {
        Self::new()
    }
}

impl ApiMeta {
    /// Creates metadata with the current API version and no warnings.
    pub fn new() -> Self {
        Self {
            api_version: API_VERSION.to_string(),
            request_id: None,
            warnings: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    /// Sets the request correlation id.
    #[must_use]
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    /// Appends a warning.
    #[must_use]
    pub fn with_warning(mut self, warning: Warning) -> Self {
        self.warnings.push(warning);
        self
    }

    /// Inserts an additional metadata field.
    #[must_use]
    pub fn with_extra(mut self, key: impl Into<String>, value: impl Into<JsonValue>) -> Self {
        self.extra.insert(key.into(), value.into());
        self
    }

    /// Converts metadata into a JSON object.
    ///
    /// `extra` fields are written first; the standard fields (`api_version`,
    /// `request_id`, `warnings`) always win on key conflicts.
    pub fn to_json_value(&self) -> JsonValue {
        let mut obj = JsonValue::Object(self.extra.clone());
        obj.insert("api_version", self.api_version.clone());
        if let Some(request_id) = &self.request_id {
            obj.insert("request_id", request_id.clone());
        }
        obj.insert(
            "warnings",
            JsonValue::Array(self.warnings.iter().map(ToJson::to_json).collect()),
        );
        obj
    }
}

impl ToJson for ApiMeta {
    fn to_json(&self) -> JsonValue {
        self.to_json_value()
    }
}

/// Successful response envelope: `{ "ok": true, "data": ..., "meta": {...} }`.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultEnvelope<T> {
    /// Operation-specific payload.
    pub data: T,
    /// Response metadata.
    pub meta: ApiMeta,
}

impl<T> ResultEnvelope<T> {
    /// Creates a success envelope with default metadata.
    pub fn new(data: T) -> Self {
        Self {
            data,
            meta: ApiMeta::new(),
        }
    }

    /// Sets the response metadata.
    #[must_use]
    pub fn with_meta(mut self, meta: ApiMeta) -> Self {
        self.meta = meta;
        self
    }
}

impl<T: ToJson> ToJson for ResultEnvelope<T> {
    fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("ok", true.into()),
            ("data", self.data.to_json()),
            ("meta", self.meta.to_json()),
        ])
    }
}

/// Error response envelope: `{ "ok": false, "error": {...}, "meta": {...} }`.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorEnvelope {
    /// Structured error.
    pub error: CoreError,
    /// Response metadata (warnings are usually empty on errors).
    pub meta: ApiMeta,
}

impl ErrorEnvelope {
    /// Creates an error envelope from a [`CoreError`].
    pub fn new(error: CoreError) -> Self {
        Self {
            error,
            meta: ApiMeta::new(),
        }
    }

    /// Sets the response metadata.
    #[must_use]
    pub fn with_meta(mut self, meta: ApiMeta) -> Self {
        self.meta = meta;
        self
    }
}

impl ToJson for ErrorEnvelope {
    fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("ok", false.into()),
            ("error", self.error.to_json()),
            ("meta", self.meta.to_json()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::error::ErrorCode;

    #[test]
    fn result_envelope_shape() {
        let env = ResultEnvelope::new(JsonValue::object([("document_id", "doc_1".into())])).with_meta(
            ApiMeta::new()
                .with_request_id("req_1")
                .with_warning(Warning::new("W", "warn")),
        );
        let json = env.to_json();
        assert_eq!(json.get("ok").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            json.get("data")
                .unwrap()
                .get("document_id")
                .and_then(JsonValue::as_str),
            Some("doc_1")
        );
        let meta = json.get("meta").unwrap();
        assert_eq!(
            meta.get("api_version").and_then(JsonValue::as_str),
            Some(API_VERSION)
        );
        assert_eq!(meta.get("request_id").and_then(JsonValue::as_str), Some("req_1"));
        assert_eq!(meta.get("warnings").unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn error_envelope_shape_and_meta_override() {
        let meta = ApiMeta::new()
            .with_extra("api_version", "bogus")
            .with_extra("revision", 7i64);
        let env = ErrorEnvelope::new(CoreError::new(ErrorCode::WriteLeaseHeld, "busy").retryable(true))
            .with_meta(meta);
        let json = env.to_json();
        assert_eq!(json.get("ok").and_then(JsonValue::as_bool), Some(false));
        let error = json.get("error").unwrap();
        assert_eq!(
            error.get("code").and_then(JsonValue::as_str),
            Some("WRITE_LEASE_HELD")
        );
        assert_eq!(error.get("retryable").and_then(JsonValue::as_bool), Some(true));
        let meta = json.get("meta").unwrap();
        assert_eq!(
            meta.get("api_version").and_then(JsonValue::as_str),
            Some(API_VERSION)
        );
        assert_eq!(meta.get("revision").and_then(JsonValue::as_i64), Some(7));
    }

    #[test]
    fn warning_details_are_optional() {
        let w = Warning::new("CODE", "message");
        assert!(w.to_json().get("details").is_none());
        let w = w.with_details(JsonValue::object([("k", 1i64.into())]));
        assert_eq!(
            w.to_json()
                .get("details")
                .unwrap()
                .get("k")
                .and_then(JsonValue::as_i64),
            Some(1)
        );
    }
}
