//! JSON-RPC 2.0 / MCP `2026-07-28` envelope helpers and error codes.

use pixora_app::JsonValue;

/// JSON-RPC version string.
pub const JSONRPC_VERSION: &str = "2.0";
/// Supported MCP protocol revision.
pub const PROTOCOL_VERSION: &str = "2026-07-28";
/// All protocol revisions accepted by this adapter.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 1] = [PROTOCOL_VERSION];
/// MCP catalog version exported in `tools/list` responses and cursors.
pub const CATALOG_VERSION: &str = "p7-full-1";
/// Adapter server name.
pub const SERVER_NAME: &str = "pixora-mcp";
/// Adapter version reported in `serverInfo`.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const SERVER_ERROR: i64 = -32000;

/// JSON-RPC result response.
pub fn success_response(id: JsonValue, result: JsonValue) -> JsonValue {
    JsonValue::object([
        ("jsonrpc", JSONRPC_VERSION.into()),
        ("id", id),
        ("result", result),
    ])
}

/// JSON-RPC error response.
pub fn error_response(
    id: JsonValue,
    code: i64,
    message: impl Into<String>,
    data: Option<JsonValue>,
) -> JsonValue {
    let mut error = JsonValue::object([
        ("code", code.into()),
        ("message", JsonValue::String(message.into())),
    ]);
    if let Some(data) = data {
        error.insert("data", data);
    }
    JsonValue::object([("jsonrpc", JSONRPC_VERSION.into()), ("id", id), ("error", error)])
}

/// JSON-RPC notification (no `id`).
pub fn notification(method: &str, params: JsonValue) -> JsonValue {
    JsonValue::object([
        ("jsonrpc", JSONRPC_VERSION.into()),
        ("method", method.into()),
        ("params", params),
    ])
}

/// Stable key for a JSON-RPC request id (used for subscriptions).
pub fn id_key(id: &JsonValue) -> String {
    match id {
        JsonValue::String(value) => format!("s:{value}"),
        JsonValue::Int(value) => format!("i:{value}"),
        JsonValue::Float(value) => format!("f:{value}"),
        JsonValue::Null => "null".to_string(),
        other => format!("j:{}", other.to_json_string()),
    }
}

/// Extracts the domain error fields from an `error` object.
pub fn envelope_error(error: &JsonValue) -> (String, String, Option<JsonValue>, bool) {
    let code = error
        .get("code")
        .and_then(JsonValue::as_str)
        .unwrap_or("INTERNAL_ERROR")
        .to_string();
    let message = error
        .get("message")
        .and_then(JsonValue::as_str)
        .unwrap_or("MCP adapter error")
        .to_string();
    let details = error.get("details").cloned();
    let retryable = error
        .get("retryable")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    (code, message, details, retryable)
}

/// Builds a canonical `ErrorEnvelope` JSON object used by adapter-local tool errors.
pub fn error_envelope(
    code: &str,
    message: impl Into<String>,
    details: Option<JsonValue>,
    retryable: bool,
    tool: &str,
    request_id: &str,
) -> JsonValue {
    let mut error = JsonValue::object([
        ("code", code.into()),
        ("message", JsonValue::String(message.into())),
        ("retryable", retryable.into()),
    ]);
    if let Some(details) = details {
        error.insert("details", details);
    }
    JsonValue::object([
        ("ok", false.into()),
        ("error", error),
        (
            "meta",
            JsonValue::object([
                ("api_version", api_version().into()),
                ("request_id", request_id.into()),
                ("tool", tool.into()),
                ("warnings", JsonValue::Array(Vec::new())),
            ]),
        ),
    ])
}

/// Application API version string.
pub fn api_version() -> &'static str {
    pixora_app::API_VERSION
}
