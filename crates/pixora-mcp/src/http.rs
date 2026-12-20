//! Loopback Streamable HTTP transport for modern MCP `2026-07-28`.
//!
//! Design invariants (13_MCP_ARCHITECTURE §8.2, 16_MCP_SECURITY §9.2):
//! * bind only to loopback addresses;
//! * single stateless `POST /mcp` endpoint (no GET SSE, no `Mcp-Session-Id`,
//!   no `Last-Event-ID`);
//! * bearer token authentication for every request except the optional
//!   `server/discover` bootstrap probe;
//! * strict `Host`/loopback and `Origin` validation (DNS-rebinding defence);
//! * `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name` header consistency;
//! * JSON or request-scoped SSE responses; `429` with `Retry-After` for
//!   transport-level rate limiting.

use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use pixora_app::JsonValue;

use crate::crypto::constant_time_eq;
use crate::jsonrpc::{error_response, INVALID_REQUEST, PARSE_ERROR, SUPPORTED_PROTOCOL_VERSIONS};
use crate::server::McpServer;

/// Default maximum accepted HTTP request body (1 MiB).
pub const DEFAULT_HTTP_MAX_BODY_BYTES: usize = 1024 * 1024;
/// Default maximum accepted HTTP request header block (16 KiB).
pub const DEFAULT_HTTP_MAX_HEADER_BYTES: usize = 16 * 1024;
/// Canonical MCP endpoint path.
pub const HTTP_ENDPOINT_PATH: &str = "/mcp";

/// HTTP transport configuration.
#[derive(Clone, Debug)]
pub struct HttpConfig {
    /// Expected bearer token (`Authorization: Bearer <token>`). When `None`
    /// every authenticated request is rejected (discover may still be allowed).
    pub token: Option<String>,
    /// Whether `server/discover` is reachable without a bearer token.
    pub allow_unauthenticated_discover: bool,
    /// Maximum request body size in bytes (`413` above this limit).
    pub max_body_bytes: usize,
    /// Maximum request header block size in bytes.
    pub max_header_bytes: usize,
    /// Optional explicit origin allowlist; when empty, loopback origins are allowed.
    pub allowed_origins: Vec<String>,
}

impl HttpConfig {
    /// Creates a configuration for a required bearer token.
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: Some(token.into()),
            allow_unauthenticated_discover: true,
            max_body_bytes: DEFAULT_HTTP_MAX_BODY_BYTES,
            max_header_bytes: DEFAULT_HTTP_MAX_HEADER_BYTES,
            allowed_origins: Vec::new(),
        }
    }

    /// Creates a configuration without a token (only `server/discover` succeeds).
    pub fn without_token() -> Self {
        Self {
            token: None,
            allow_unauthenticated_discover: true,
            max_body_bytes: DEFAULT_HTTP_MAX_BODY_BYTES,
            max_header_bytes: DEFAULT_HTTP_MAX_HEADER_BYTES,
            allowed_origins: Vec::new(),
        }
    }

    /// Sets the maximum request body size.
    #[must_use]
    pub fn with_max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes.max(1);
        self
    }

    /// Sets the maximum header block size.
    #[must_use]
    pub fn with_max_header_bytes(mut self, bytes: usize) -> Self {
        self.max_header_bytes = bytes.max(1);
        self
    }

    /// Adds an explicit allowed `Origin` value.
    #[must_use]
    pub fn with_allowed_origin(mut self, origin: impl Into<String>) -> Self {
        self.allowed_origins.push(origin.into());
        self
    }
}

/// Parsed HTTP request (transport-independent, used by unit/integration tests
/// and by the loopback TCP server).
#[derive(Clone, Debug)]
pub struct HttpRequest {
    /// HTTP method (uppercase).
    pub method: String,
    /// Request target (path, optionally with query string).
    pub path: String,
    /// Request headers as received (names are compared case-insensitively).
    pub headers: Vec<(String, String)>,
    /// Raw request body bytes.
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// Builds a request from raw parts.
    pub fn new(
        method: impl Into<String>,
        path: impl Into<String>,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            headers,
            body,
        }
    }

    /// Returns the first header value with the given name (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// HTTP response produced by the handler or the TCP transport.
#[derive(Clone, Debug)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Canonical reason phrase.
    pub reason: &'static str,
    /// Response headers (in deterministic order).
    pub headers: Vec<(String, String)>,
    /// Response body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Returns the first response header with the given name (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Returns the body decoded as UTF-8.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Parses the response body as JSON.
    pub fn body_json(&self) -> JsonValue {
        JsonValue::parse(&self.body_text()).expect("response body is valid JSON")
    }
}

fn header_values<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn json_response(
    status: u16,
    reason: &'static str,
    content_type: &str,
    body: Vec<u8>,
    extra_headers: Vec<(String, String)>,
) -> HttpResponse {
    let mut headers: Vec<(String, String)> = Vec::new();
    headers.push(("Content-Type".to_string(), content_type.to_string()));
    headers.push(("Cache-Control".to_string(), "no-store".to_string()));
    headers.push(("X-Content-Type-Options".to_string(), "nosniff".to_string()));
    for (name, value) in extra_headers {
        headers.push((name, value));
    }
    headers.push(("Content-Length".to_string(), body.len().to_string()));
    HttpResponse {
        status,
        reason,
        headers,
        body,
    }
}

fn simple_error(
    status: u16,
    reason: &'static str,
    code: &str,
    message: &str,
    extra_headers: Vec<(String, String)>,
) -> HttpResponse {
    let body = JsonValue::object([
        ("error", code.to_string().into()),
        ("message", message.to_string().into()),
    ])
    .to_json_string()
    .into_bytes();
    json_response(status, reason, "application/json", body, extra_headers)
}

fn rpc_error_response(
    status: u16,
    reason: &'static str,
    message: JsonValue,
    extra_headers: Vec<(String, String)>,
) -> HttpResponse {
    json_response(
        status,
        reason,
        "application/json",
        message.to_json_string().into_bytes(),
        extra_headers,
    )
}

fn unsupported_rpc(message: &str) -> HttpResponse {
    rpc_error_response(
        400,
        "Bad Request",
        error_response(JsonValue::Null, INVALID_REQUEST, message, None),
        Vec::new(),
    )
}

fn parse_error_rpc() -> HttpResponse {
    rpc_error_response(
        400,
        "Bad Request",
        error_response(JsonValue::Null, PARSE_ERROR, "Parse error", None),
        Vec::new(),
    )
}

fn is_loopback_host(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        let Some((host, after)) = rest.split_once(']') else {
            return false;
        };
        let port = if after.is_empty() {
            None
        } else if let Some(port) = after.strip_prefix(':') {
            Some(port)
        } else {
            return false;
        };
        (host, port)
    } else {
        let mut parts = value.splitn(2, ':');
        let host = parts.next().unwrap_or("");
        let port = parts.next();
        (host, port)
    };
    if let Some(port) = port {
        if port.is_empty()
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || port
                .parse::<u32>()
                .map_or(true, |parsed| parsed == 0 || parsed > 65_535)
        {
            return false;
        }
    }
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "0:0:0:0:0:0:0:1"
    )
}

fn origin_allowed(config: &HttpConfig, origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }
    if config
        .allowed_origins
        .iter()
        .any(|allowed| allowed.trim().eq_ignore_ascii_case(trimmed))
    {
        return true;
    }
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .or_else(|| trimmed.strip_prefix("HTTPS://"))
    else {
        return false;
    };
    let host_port = rest.trim_end_matches('/');
    if host_port.contains('/') {
        return false;
    }
    is_loopback_host(host_port)
}

fn bearer_token(request: &HttpRequest) -> Option<&str> {
    let values = header_values(&request.headers, "authorization");
    if values.len() != 1 {
        return None;
    }
    let value = values[0].trim();
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn rate_limit_error(outputs: &[JsonValue]) -> Option<(JsonValue, u64)> {
    for message in outputs {
        let Some(data) = message
            .get("error")
            .and_then(|error| error.get("data"))
            .filter(|data| data.as_object().is_some())
        else {
            continue;
        };
        if data.get("code").and_then(JsonValue::as_str) != Some("RATE_LIMITED") {
            continue;
        }
        let retry_after_ms = data
            .get("retry_after_ms")
            .and_then(JsonValue::as_i64)
            .or_else(|| {
                data.get("details")
                    .and_then(|details| details.get("retry_after_ms"))
                    .and_then(JsonValue::as_i64)
            })
            .unwrap_or(1_000)
            .max(0) as u64;
        return Some((message.clone(), retry_after_ms));
    }
    None
}

/// Handles one HTTP request against the embedded MCP server.
///
/// This function is transport-independent and fully deterministic: the TCP
/// server calls it for every accepted connection, and tests can call it
/// directly for fast protocol/security coverage.
pub fn handle_http_request(
    server: &mut McpServer,
    config: &HttpConfig,
    request: &HttpRequest,
) -> HttpResponse {
    let path = request.path.split('?').next().unwrap_or("");
    if path != HTTP_ENDPOINT_PATH {
        return simple_error(404, "Not Found", "not_found", "Unknown MCP endpoint", Vec::new());
    }
    if request.method != "POST" {
        return simple_error(
            405,
            "Method Not Allowed",
            "method_not_allowed",
            "Only POST /mcp is supported",
            vec![("Allow".to_string(), "POST".to_string())],
        );
    }
    let hosts = header_values(&request.headers, "host");
    if hosts.is_empty() || !hosts.iter().all(|host| is_loopback_host(host)) {
        return simple_error(
            403,
            "Forbidden",
            "forbidden",
            "Host must be a loopback address",
            Vec::new(),
        );
    }
    for origin in header_values(&request.headers, "origin") {
        if !origin_allowed(config, origin) {
            return simple_error(403, "Forbidden", "forbidden", "Origin is not allowed", Vec::new());
        }
    }
    if request.header("mcp-session-id").is_some() || request.header("last-event-id").is_some() {
        return unsupported_rpc(
            "Mcp-Session-Id and Last-Event-ID are not supported in modern stateless mode",
        );
    }
    let protocol_versions = header_values(&request.headers, "mcp-protocol-version");
    if protocol_versions.len() > 1 {
        return unsupported_rpc("Duplicate MCP-Protocol-Version header");
    }
    if let Some(version) = protocol_versions.first() {
        let version = version.trim();
        if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version) {
            return rpc_error_response(
                400,
                "Bad Request",
                error_response(
                    JsonValue::Null,
                    INVALID_REQUEST,
                    format!("Unsupported MCP-Protocol-Version: {version}"),
                    Some(JsonValue::object([
                        ("reason", "unsupported_protocol_version".into()),
                        ("requestedVersion", version.into()),
                        (
                            "supportedVersions",
                            JsonValue::array(
                                SUPPORTED_PROTOCOL_VERSIONS
                                    .iter()
                                    .map(|v| JsonValue::String((*v).to_string())),
                            ),
                        ),
                    ])),
                ),
                Vec::new(),
            );
        }
    }
    let content_types = header_values(&request.headers, "content-type");
    if content_types.is_empty()
        || !content_types
            .iter()
            .all(|value| value.trim().to_ascii_lowercase().starts_with("application/json"))
    {
        return simple_error(
            415,
            "Unsupported Media Type",
            "unsupported_media_type",
            "Content-Type must be application/json",
            Vec::new(),
        );
    }
    if request.body.len() > config.max_body_bytes {
        return simple_error(
            413,
            "Payload Too Large",
            "payload_too_large",
            "Request body exceeds the configured limit",
            Vec::new(),
        );
    }
    let body_text = match std::str::from_utf8(&request.body) {
        Ok(text) => text,
        Err(_) => return parse_error_rpc(),
    };
    let message = match JsonValue::parse(body_text) {
        Ok(value) => value,
        Err(_) => return parse_error_rpc(),
    };
    let Some(obj) = message.as_object() else {
        return rpc_error_response(
            400,
            "Bad Request",
            error_response(
                JsonValue::Null,
                INVALID_REQUEST,
                "JSON-RPC message must be an object",
                None,
            ),
            Vec::new(),
        );
    };
    let Some(method_name) = obj.get("method").and_then(JsonValue::as_str) else {
        return unsupported_rpc("Missing method");
    };
    let method_name = method_name.to_string();
    let request_id = obj.get("id").cloned();
    let is_discover = method_name == "server/discover";
    let meta_protocol_version = obj
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    if let Some(header_version) = protocol_versions.first() {
        if let Some(meta_version) = &meta_protocol_version {
            if meta_version != header_version.trim() {
                return unsupported_rpc("MCP-Protocol-Version header does not match _meta protocolVersion");
            }
        }
    }
    let mcp_methods = header_values(&request.headers, "mcp-method");
    if mcp_methods.len() > 1
        || mcp_methods
            .first()
            .is_some_and(|value| value.trim() != method_name)
    {
        return unsupported_rpc("Mcp-Method header does not match the JSON-RPC method");
    }
    let mcp_names = header_values(&request.headers, "mcp-name");
    if !mcp_names.is_empty() {
        let param_name = obj
            .get("params")
            .and_then(|params| params.get("name"))
            .and_then(JsonValue::as_str);
        if mcp_names.len() > 1
            || method_name != "tools/call"
            || mcp_names
                .first()
                .zip(param_name)
                .is_none_or(|(header, name)| header.trim() != name)
        {
            return unsupported_rpc("Mcp-Name header does not match params.name");
        }
    }
    let discover_without_token = is_discover && config.allow_unauthenticated_discover;
    if !discover_without_token {
        let valid = match (bearer_token(request), config.token.as_deref()) {
            (Some(candidate), Some(expected)) if !expected.is_empty() => {
                constant_time_eq(candidate.as_bytes(), expected.as_bytes())
            }
            _ => false,
        };
        if !valid {
            return simple_error(
                401,
                "Unauthorized",
                "unauthorized",
                "Bearer token required",
                vec![("WWW-Authenticate".to_string(), "Bearer".to_string())],
            );
        }
    }
    let outputs = server.handle_value(message);
    if method_name == "subscriptions/listen" {
        // Request-scoped HTTP SSE streams close after the response body; release
        // the server-side subscription to avoid leaking stream state.
        if let Some(id) = request_id {
            let cancel = JsonValue::object([
                ("jsonrpc", "2.0".into()),
                ("method", "notifications/cancelled".into()),
                (
                    "params",
                    JsonValue::object([("requestId", id), ("reason", "stream_closed".into())]),
                ),
            ]);
            let _ = server.handle_value(cancel);
        }
    }
    if outputs.is_empty() {
        return HttpResponse {
            status: 202,
            reason: "Accepted",
            headers: vec![
                ("Cache-Control".to_string(), "no-store".to_string()),
                ("X-Content-Type-Options".to_string(), "nosniff".to_string()),
                ("Content-Length".to_string(), "0".to_string()),
            ],
            body: Vec::new(),
        };
    }
    if let Some((error_message, retry_after_ms)) = rate_limit_error(&outputs) {
        let retry_after_secs = retry_after_ms.saturating_add(999) / 1_000;
        let retry_after_secs = retry_after_secs.max(1);
        return rpc_error_response(
            429,
            "Too Many Requests",
            error_message,
            vec![("Retry-After".to_string(), retry_after_secs.to_string())],
        );
    }
    let accept = header_values(&request.headers, "accept");
    let accept_has_sse = accept
        .iter()
        .any(|value| value.to_ascii_lowercase().contains("text/event-stream"));
    let accept_has_json = accept
        .iter()
        .any(|value| value.to_ascii_lowercase().contains("application/json"));
    let wants_sse =
        method_name == "subscriptions/listen" || outputs.len() > 1 || (accept_has_sse && !accept_has_json);
    if wants_sse {
        let mut body = String::new();
        for output in &outputs {
            body.push_str("event: message\ndata: ");
            body.push_str(&output.to_json_string());
            body.push_str("\n\n");
        }
        return json_response(200, "OK", "text/event-stream", body.into_bytes(), Vec::new());
    }
    let last = outputs.last().cloned().unwrap_or(JsonValue::Null);
    rpc_error_response(200, "OK", last, Vec::new())
}

fn read_http_line(
    reader: &mut BufReader<TcpStream>,
    max_total: usize,
    used: &mut usize,
) -> Result<Option<String>, HttpResponse> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        match reader.read(&mut byte) {
            Ok(0) => {
                if line.is_empty() {
                    return Ok(None);
                }
                return Err(simple_error(
                    400,
                    "Bad Request",
                    "bad_request",
                    "Incomplete HTTP request",
                    Vec::new(),
                ));
            }
            Ok(_) => {
                *used = used.saturating_add(1);
                if *used > max_total {
                    return Err(simple_error(
                        431,
                        "Request Header Fields Too Large",
                        "headers_too_large",
                        "HTTP headers exceed the configured limit",
                        Vec::new(),
                    ));
                }
                if byte[0] == b'\n' {
                    break;
                }
                line.push(byte[0]);
            }
            Err(_) => {
                return Err(simple_error(
                    400,
                    "Bad Request",
                    "bad_request",
                    "Failed to read HTTP request",
                    Vec::new(),
                ));
            }
        }
    }
    while line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map(Some).map_err(|_| {
        simple_error(
            400,
            "Bad Request",
            "bad_request",
            "HTTP headers must be UTF-8",
            Vec::new(),
        )
    })
}

fn read_http_request(
    reader: &mut BufReader<TcpStream>,
    config: &HttpConfig,
) -> Result<Option<HttpRequest>, HttpResponse> {
    let mut used = 0usize;
    let Some(request_line) = read_http_line(reader, config.max_header_bytes, &mut used)? else {
        return Ok(None);
    };
    if request_line.is_empty() {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Empty HTTP request line",
            Vec::new(),
        ));
    }
    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Malformed HTTP request line",
            Vec::new(),
        ));
    };
    let Some(target) = parts.next() else {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Malformed HTTP request line",
            Vec::new(),
        ));
    };
    let Some(version) = parts.next() else {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Malformed HTTP request line",
            Vec::new(),
        ));
    };
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Unsupported HTTP request line",
            Vec::new(),
        ));
    }
    let mut headers = Vec::new();
    loop {
        let Some(line) = read_http_line(reader, config.max_header_bytes, &mut used)? else {
            return Err(simple_error(
                400,
                "Bad Request",
                "bad_request",
                "Incomplete HTTP headers",
                Vec::new(),
            ));
        };
        if line.is_empty() {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') || headers.len() >= 128 {
            return Err(simple_error(
                400,
                "Bad Request",
                "bad_request",
                "Malformed HTTP headers",
                Vec::new(),
            ));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(simple_error(
                400,
                "Bad Request",
                "bad_request",
                "Malformed HTTP header",
                Vec::new(),
            ));
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(simple_error(
                400,
                "Bad Request",
                "bad_request",
                "Malformed HTTP header",
                Vec::new(),
            ));
        }
        headers.push((name.to_string(), value.trim().to_string()));
    }
    if header_values(&headers, "transfer-encoding")
        .iter()
        .any(|value| !value.trim().is_empty())
    {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Transfer-Encoding is not supported",
            Vec::new(),
        ));
    }
    let content_lengths = header_values(&headers, "content-length");
    let body_len = if content_lengths.is_empty() {
        0usize
    } else if content_lengths.len() > 1 {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Duplicate Content-Length header",
            Vec::new(),
        ));
    } else {
        content_lengths[0].trim().parse::<usize>().map_err(|_| {
            simple_error(
                400,
                "Bad Request",
                "bad_request",
                "Invalid Content-Length header",
                Vec::new(),
            )
        })?
    };
    if body_len > config.max_body_bytes {
        return Err(simple_error(
            413,
            "Payload Too Large",
            "payload_too_large",
            "Request body exceeds the configured limit",
            Vec::new(),
        ));
    }
    let mut body = vec![0u8; body_len];
    if body_len > 0 && reader.read_exact(&mut body).is_err() {
        return Err(simple_error(
            400,
            "Bad Request",
            "bad_request",
            "Incomplete HTTP request body",
            Vec::new(),
        ));
    }
    Ok(Some(HttpRequest {
        method: method.to_string(),
        path: target.to_string(),
        headers,
        body,
    }))
}

fn write_http_response(stream: &mut TcpStream, response: &HttpResponse) -> io::Result<()> {
    let mut out = Vec::new();
    out.extend_from_slice(format!("HTTP/1.1 {} {}\r\n", response.status, response.reason).as_bytes());
    let mut has_length = false;
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("content-length") {
            has_length = true;
        }
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    if !has_length {
        out.extend_from_slice(format!("Content-Length: {}\r\n", response.body.len()).as_bytes());
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(&response.body);
    stream.write_all(&out)?;
    stream.flush()
}

fn handle_connection(server: &mut McpServer, config: &HttpConfig, mut stream: TcpStream) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let read_stream = stream.try_clone()?;
    let request_result = {
        let mut reader = BufReader::new(read_stream);
        read_http_request(&mut reader, config)
    };
    let response = match request_result {
        Ok(Some(request)) => handle_http_request(server, config, &request),
        Ok(None) => return Ok(()),
        Err(response) => response,
    };
    write_http_response(&mut stream, &response)?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

/// Validates a CLI `--bind` value: only `127.0.0.1` and `[::1]` are accepted.
pub fn validate_loopback_bind(value: &str) -> Result<(), String> {
    let parsed = value
        .parse::<IpAddr>()
        .map_err(|_| format!("Invalid --bind address {value:?}"))?;
    if !is_loopback_socket(SocketAddr::new(parsed, 1)) {
        return Err(format!(
            "--bind {value:?} is not a loopback address; use 127.0.0.1 or [::1]"
        ));
    }
    Ok(())
}

fn is_loopback_socket(addr: SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(ip) => ip == Ipv4Addr::LOCALHOST,
        IpAddr::V6(ip) => ip == Ipv6Addr::LOCALHOST,
    }
}

/// Loopback HTTP server that accepts connections and serves each one
/// sequentially (single-threaded, no shared state beyond the `McpServer`).
pub struct HttpServer {
    listener: TcpListener,
    config: HttpConfig,
}

impl HttpServer {
    /// Validates a textual bind address and binds a loopback listener.
    pub fn bind_loopback(bind: &str, port: u16, config: HttpConfig) -> io::Result<Self> {
        let ip = bind.parse::<IpAddr>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid bind address {bind:?}"),
            )
        })?;
        Self::bind(SocketAddr::new(ip, port), config)
    }

    /// Binds a loopback listener. Non-loopback bind addresses are rejected.
    pub fn bind(addr: SocketAddr, config: HttpConfig) -> io::Result<Self> {
        if !is_loopback_socket(addr) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HTTP transport must bind to a loopback address (127.0.0.1 or [::1])",
            ));
        }
        let listener = TcpListener::bind(addr)?;
        Ok(Self { listener, config })
    }

    /// Wraps an existing loopback listener (useful for tests with port 0).
    pub fn from_listener(listener: TcpListener, config: HttpConfig) -> io::Result<Self> {
        let addr = listener.local_addr()?;
        if !is_loopback_socket(addr) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HTTP transport must listen on a loopback address",
            ));
        }
        Ok(Self { listener, config })
    }

    /// Local address the server is listening on.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Transport configuration.
    pub fn config(&self) -> &HttpConfig {
        &self.config
    }

    /// Accepts and serves exactly one connection.
    pub fn serve_one(&self, server: &mut McpServer) -> io::Result<()> {
        let (stream, _) = self.listener.accept()?;
        handle_connection(server, &self.config, stream)
    }

    /// Runs the sequential accept loop until the listener fails.
    pub fn serve(&self, server: &mut McpServer) -> io::Result<()> {
        loop {
            self.serve_one(server)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_and_origin_parsing() {
        assert!(is_loopback_host("127.0.0.1:8080"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("localhost:80"));
        assert!(is_loopback_host("[::1]:443"));
        assert!(!is_loopback_host("example.com"));
        assert!(!is_loopback_host("127.0.0.1.evil.com"));
        assert!(!is_loopback_host("localhost:0"));
        assert!(!is_loopback_host("localhost:99999"));
        let config = HttpConfig::new("token");
        assert!(origin_allowed(&config, "http://localhost:3000"));
        assert!(origin_allowed(&config, "http://127.0.0.1"));
        assert!(origin_allowed(&config, "https://[::1]:8443"));
        assert!(!origin_allowed(&config, "https://evil.example"));
        assert!(!origin_allowed(&config, "null"));
    }
}
