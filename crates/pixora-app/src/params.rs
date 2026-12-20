//! Parameter parsing and JSON conversion helpers for Application API DTOs.

use pixora_core::color::ColorValue;
use pixora_core::geometry::{Point, Rect};
use pixora_core::util::{
    ArtifactId, ContextId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, HistoryEntryId, JsonValue,
    LayerId, PaletteId, SessionId, SubscriptionId, TagId, TaskId, TransactionId,
};

/// Creates an error with `INVALID_ARGUMENT` and a `field` detail.
pub fn field_error(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::invalid_argument(message).with_details(JsonValue::object([("field", field.into())]))
}

/// Missing required parameter error.
pub fn missing(field: &str) -> CoreError {
    field_error(field, format!("Missing required parameter '{field}'"))
}

// ----------------------------------------------------------------------
// Typed identifier parsing
// ----------------------------------------------------------------------

pub fn parse_document_id(value: &str) -> CoreResult<DocumentId> {
    DocumentId::parse(value).map_err(|e| field_error("document_id", format!("Invalid document_id: {e}")))
}
pub fn parse_layer_id(value: &str) -> CoreResult<LayerId> {
    LayerId::parse(value).map_err(|e| field_error("layer_id", format!("Invalid layer_id: {e}")))
}
pub fn parse_frame_id(value: &str) -> CoreResult<FrameId> {
    FrameId::parse(value).map_err(|e| field_error("frame_id", format!("Invalid frame_id: {e}")))
}
pub fn parse_tag_id(value: &str) -> CoreResult<TagId> {
    TagId::parse(value).map_err(|e| field_error("tag_id", format!("Invalid tag_id: {e}")))
}
pub fn parse_palette_id(value: &str) -> CoreResult<PaletteId> {
    PaletteId::parse(value).map_err(|e| field_error("palette_id", format!("Invalid palette_id: {e}")))
}
pub fn parse_context_id(value: &str) -> CoreResult<ContextId> {
    ContextId::parse(value).map_err(|e| field_error("context_id", format!("Invalid context_id: {e}")))
}
pub fn parse_transaction_id(value: &str) -> CoreResult<TransactionId> {
    TransactionId::parse(value)
        .map_err(|e| field_error("transaction_id", format!("Invalid transaction_id: {e}")))
}
pub fn parse_task_id(value: &str) -> CoreResult<TaskId> {
    TaskId::parse(value).map_err(|e| field_error("task_id", format!("Invalid task_id: {e}")))
}
pub fn parse_artifact_id(value: &str) -> CoreResult<ArtifactId> {
    ArtifactId::parse(value).map_err(|e| field_error("artifact_id", format!("Invalid artifact_id: {e}")))
}
pub fn parse_session_id(value: &str) -> CoreResult<SessionId> {
    SessionId::parse(value).map_err(|e| field_error("session_id", format!("Invalid session_id: {e}")))
}
pub fn parse_subscription_id(value: &str) -> CoreResult<SubscriptionId> {
    SubscriptionId::parse(value)
        .map_err(|e| field_error("subscription_id", format!("Invalid subscription_id: {e}")))
}
pub fn parse_history_entry_id(value: &str) -> CoreResult<HistoryEntryId> {
    HistoryEntryId::parse(value).map_err(|e| field_error("entry_id", format!("Invalid entry_id: {e}")))
}

/// Parses `subscription_id` from params.
pub fn parse_subscription_ref(params: &JsonValue) -> CoreResult<SubscriptionId> {
    let raw = opt_str(params, "subscription_id")?.ok_or_else(|| missing("subscription_id"))?;
    parse_subscription_id(raw)
}

/// Parses `transaction_id` from params.
pub fn parse_transaction_ref(params: &JsonValue) -> CoreResult<TransactionId> {
    let raw = opt_str(params, "transaction_id")?.ok_or_else(|| missing("transaction_id"))?;
    parse_transaction_id(raw)
}

// ----------------------------------------------------------------------
// JSON field extraction
// ----------------------------------------------------------------------

/// Requires `params` to be a JSON object.
pub fn require_object(params: &JsonValue) -> CoreResult<&JsonValue> {
    if params.as_object().is_some() {
        Ok(params)
    } else {
        Err(CoreError::invalid_argument("Parameters must be a JSON object"))
    }
}

/// Optional string parameter (`null` counts as absent).
pub fn opt_str<'a>(params: &'a JsonValue, key: &str) -> CoreResult<Option<&'a str>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be a string"))),
    }
}

/// Required string parameter.
pub fn req_str<'a>(params: &'a JsonValue, key: &str) -> CoreResult<&'a str> {
    opt_str(params, key)?.ok_or_else(|| missing(key))
}

/// Optional integer parameter.
pub fn opt_i64(params: &JsonValue, key: &str) -> CoreResult<Option<i64>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Int(value)) => Ok(Some(*value)),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be an integer"))),
    }
}

/// Required integer parameter.
pub fn req_i64(params: &JsonValue, key: &str) -> CoreResult<i64> {
    opt_i64(params, key)?.ok_or_else(|| missing(key))
}

/// Optional boolean parameter (`null` counts as absent).
pub fn opt_bool(params: &JsonValue, key: &str) -> CoreResult<Option<bool>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be a boolean"))),
    }
}

/// Alias of [`opt_bool`] used by filter/event parsing.
pub fn opt_bool_key(params: &JsonValue, key: &str) -> CoreResult<Option<bool>> {
    opt_bool(params, key)
}

/// Boolean parameter with a default.
pub fn bool_or(params: &JsonValue, key: &str, default: bool) -> CoreResult<bool> {
    Ok(opt_bool(params, key)?.unwrap_or(default))
}

/// Optional finite float parameter.
pub fn opt_f64(params: &JsonValue, key: &str) -> CoreResult<Option<f64>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Float(value)) if value.is_finite() => Ok(Some(*value)),
        Some(JsonValue::Int(value)) => Ok(Some(*value as f64)),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be a number"))),
    }
}

/// Optional object parameter.
pub fn opt_object<'a>(params: &'a JsonValue, key: &str) -> CoreResult<Option<&'a JsonValue>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value @ JsonValue::Object(_)) => Ok(Some(value)),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be an object"))),
    }
}

/// Required object parameter.
pub fn req_object<'a>(params: &'a JsonValue, key: &str) -> CoreResult<&'a JsonValue> {
    opt_object(params, key)?.ok_or_else(|| missing(key))
}

/// Optional array parameter.
pub fn opt_array<'a>(params: &'a JsonValue, key: &str) -> CoreResult<Option<&'a [JsonValue]>> {
    match params.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Array(items)) => Ok(Some(items.as_slice())),
        Some(_) => Err(field_error(key, format!("Parameter '{key}' must be an array"))),
    }
}

/// Validates that `value` fits `i32`.
pub fn as_i32(value: i64, field: &str) -> CoreResult<i32> {
    i32::try_from(value).map_err(|_| {
        CoreError::new(
            ErrorCode::InvalidCoordinates,
            format!("Parameter '{field}' is outside the 32-bit integer range"),
        )
        .with_details(JsonValue::object([
            ("field", field.into()),
            ("value", value.into()),
        ]))
    })
}

/// Parses a `{x, y}` integer point.
pub fn parse_point(value: &JsonValue, field: &str) -> CoreResult<Point> {
    if value.as_object().is_none() {
        return Err(field_error(field, "Point must be an object with integer x and y"));
    }
    let x = as_i32(
        req_i64(value, "x").map_err(|_| field_error(field, "Point x must be an integer"))?,
        "x",
    )?;
    let y = as_i32(
        req_i64(value, "y").map_err(|_| field_error(field, "Point y must be an integer"))?,
        "y",
    )?;
    Ok(Point::new(x, y))
}

/// Parses a `{x, y, width, height}` rectangle (`width/height >= 1`).
pub fn parse_rect(value: &JsonValue, field: &str) -> CoreResult<Rect> {
    if value.as_object().is_none() {
        return Err(field_error(
            field,
            "Rectangle must be an object with x, y, width and height",
        ));
    }
    let parse_int = |key: &str| -> CoreResult<i64> {
        req_i64(value, key).map_err(|_| field_error(field, format!("Rectangle {key} must be an integer")))
    };
    let x = as_i32(parse_int("x")?, "x")?;
    let y = as_i32(parse_int("y")?, "y")?;
    let width = parse_int("width")?;
    let height = parse_int("height")?;
    if !(1..=i64::from(i32::MAX)).contains(&width) || !(1..=i64::from(i32::MAX)).contains(&height) {
        return Err(field_error(
            field,
            "Rectangle width and height must be integers >= 1",
        ));
    }
    Ok(Rect::new(x, y, width as u32, height as u32))
}

/// Parses a `ColorValue` object.
pub fn parse_color(value: &JsonValue, field: &str) -> CoreResult<ColorValue> {
    match ColorValue::from_json(value) {
        Ok(color) => Ok(color),
        Err(mut error) => {
            if let Some(JsonValue::Object(map)) = &mut error.details {
                map.insert("field".into(), JsonValue::String(field.into()));
            } else {
                error.details = Some(JsonValue::object([("field", field.into())]));
            }
            Err(error)
        }
    }
}

/// Builds a `warnings` array element `{code, message, details?}`.
pub fn warning_json(code: &str, message: &str, details: Option<JsonValue>) -> JsonValue {
    let mut obj = JsonValue::object([("code", code.into()), ("message", message.into())]);
    if let Some(details) = details {
        obj.insert("details", details);
    }
    obj
}

/// Small deterministic FNV-1a 64-bit digest (hex) for idempotency digests.
pub fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}
