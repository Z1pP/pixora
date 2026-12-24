//! Local loopback web shell for the Desktop UI.
//!
//! The shell is a self-contained HTML/CSS/JS application split into embedded
//! assets (HTML shell, stylesheet and ordered classic scripts) and served from
//! `127.0.0.1` (or `[::1]`) only. Every UI action is forwarded to the
//! in-process [`DesktopApp`] controller; the browser never talks to the
//! Application API directly and receives no filesystem access.
//!
//! Security:
//! * loopback bind only;
//! * `Host` must be loopback; optional `Origin` must be loopback;
//! * every `/api/*` call requires the per-run `X-Pixora-Token` header;
//! * response headers forbid caching/sniffing and never enable CORS;
//! * request body/header limits and socket timeouts bound resource usage.
//!
//! `document/export_preview` and `ai/staged_preview` use the two-phase
//! Application API split: the controller lock is released while Phase B
//! renders/encodes PNG, and a newer preview of the same kind/document
//! supersedes older requests. `/api/canvas_raw` and `/api/canvas` use the same
//! split for Canvas View composition/PNG encoding (latest render per
//! target/document wins).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pixora_app::JsonValue;

use crate::attached_rpc::{start_attached_host, AttachedHost, AttachedInfo};
use crate::controller::DesktopApp;
use crate::state::UiError;

/// Embedded single-page UI application shell (HTML markup and asset links).
pub const INDEX_HTML: &str = include_str!("app.html");

/// Embedded UI stylesheet (`/app.css`).
pub const APP_CSS: &str = include_str!("app.css");

/// Embedded UI scripts served in load order as `/app-*.js`.
///
/// The SPA is split by responsibility (i18n catalog, core state/API, layout &
/// canvas, panels/UI, dialogs, event wiring/bootstrap) instead of one inline
/// multi-thousand-line `<script>` block. Scripts are classic same-origin
/// scripts loaded in order so they share the global lexical environment.
pub const APP_SCRIPTS: &[(&str, &str)] = &[
    ("/app-i18n.js", include_str!("app-i18n.js")),
    ("/app-core.js", include_str!("app-core.js")),
    ("/app-canvas.js", include_str!("app-canvas.js")),
    ("/app-actions.js", include_str!("app-actions.js")),
    ("/app-menus.js", include_str!("app-menus.js")),
    ("/app-panels.js", include_str!("app-panels.js")),
    ("/app-dialogs.js", include_str!("app-dialogs.js")),
    ("/app-main.js", include_str!("app-main.js")),
];

/// Concatenated embedded UI script source (audit/test helper; never served as
/// one file at runtime).
pub const APP_JS: &str = concat!(
    include_str!("app-i18n.js"),
    "\n",
    include_str!("app-core.js"),
    "\n",
    include_str!("app-canvas.js"),
    "\n",
    include_str!("app-actions.js"),
    "\n",
    include_str!("app-menus.js"),
    "\n",
    include_str!("app-panels.js"),
    "\n",
    include_str!("app-dialogs.js"),
    "\n",
    include_str!("app-main.js"),
);

/// Embedded Pixora favicon (SVG, no external requests).
pub const FAVICON_SVG: &str = include_str!("../assets/icon.svg");

/// Default maximum API request body (1 MiB).
pub const DEFAULT_UI_MAX_BODY_BYTES: usize = 1024 * 1024;
/// Default maximum HTTP header block (16 KiB).
pub const DEFAULT_UI_MAX_HEADER_BYTES: usize = 16 * 1024;

/// Server configuration (token and transport limits).
#[derive(Clone, Debug)]
pub struct WebConfig {
    pub token: String,
    pub max_body_bytes: usize,
    pub max_header_bytes: usize,
}

impl WebConfig {
    /// Creates a configuration with a specific token.
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            max_body_bytes: DEFAULT_UI_MAX_BODY_BYTES,
            max_header_bytes: DEFAULT_UI_MAX_HEADER_BYTES,
        }
    }

    /// Sets the maximum accepted API body size.
    #[must_use]
    pub fn with_max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes.max(1);
        self
    }
}

/// Transport-independent HTTP request.
#[derive(Clone, Debug)]
pub struct WebRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl WebRequest {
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

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Transport-independent HTTP response.
#[derive(Clone, Debug)]
pub struct WebResponse {
    pub status: u16,
    pub reason: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl WebResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn body_json(&self) -> JsonValue {
        JsonValue::parse(&self.body_text()).expect("response body is JSON")
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn header_values<'a>(request: &'a WebRequest, name: &str) -> Vec<&'a str> {
    request
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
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
        (parts.next().unwrap_or(""), parts.next())
    };
    if let Some(port) = port {
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u32>().map_or(true, |p| p == 0 || p > 65_535)
        {
            return false;
        }
    }
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "0:0:0:0:0:0:0:1"
    )
}

fn is_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let host_port = rest.trim_end_matches('/');
    !host_port.contains('/') && is_loopback_host(host_port)
}

/// Content Security Policy for the loopback SPA: scripts are served only from
/// embedded same-origin `/app-*.js` files (no inline scripts), API calls stay
/// same-origin, and images may use inline `data:` previews. Inline style
/// attributes remain allowed because panel/dialog templates use them.
pub const UI_CONTENT_SECURITY_POLICY: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self'; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data:; ",
    "connect-src 'self'; ",
    "font-src 'self'; ",
    "object-src 'none'; ",
    "base-uri 'none'; ",
    "form-action 'self'; ",
    "frame-ancestors 'none'"
);

fn base_response(
    status: u16,
    reason: &'static str,
    content_type: &str,
    body: Vec<u8>,
    extra: Vec<(String, String)>,
) -> WebResponse {
    let mut headers = vec![
        ("Content-Type".to_string(), content_type.to_string()),
        ("Cache-Control".to_string(), "no-store".to_string()),
        ("X-Content-Type-Options".to_string(), "nosniff".to_string()),
        ("X-Frame-Options".to_string(), "DENY".to_string()),
        ("Referrer-Policy".to_string(), "no-referrer".to_string()),
        (
            "Cross-Origin-Opener-Policy".to_string(),
            "same-origin".to_string(),
        ),
        (
            "Cross-Origin-Resource-Policy".to_string(),
            "same-origin".to_string(),
        ),
        (
            "Permissions-Policy".to_string(),
            "camera=(), microphone=(), geolocation=()".to_string(),
        ),
        (
            "Content-Security-Policy".to_string(),
            UI_CONTENT_SECURITY_POLICY.to_string(),
        ),
    ];
    headers.extend(extra);
    headers.push(("Content-Length".to_string(), body.len().to_string()));
    WebResponse {
        status,
        reason,
        headers,
        body,
    }
}

fn embedded_asset(request: &WebRequest, content_type: &str, body: &str) -> WebResponse {
    let bytes = if request.method == "HEAD" {
        Vec::new()
    } else {
        body.as_bytes().to_vec()
    };
    base_response(200, "OK", content_type, bytes, Vec::new())
}

fn json_status(status: u16, reason: &'static str, value: JsonValue) -> WebResponse {
    base_response(
        status,
        reason,
        "application/json",
        value.to_json_string().into_bytes(),
        Vec::new(),
    )
}

fn simple_error(status: u16, reason: &'static str, code: &str, message: &str) -> WebResponse {
    json_status(
        status,
        reason,
        JsonValue::object([
            ("ok", false.into()),
            (
                "error",
                JsonValue::object([
                    ("code", code.to_string().into()),
                    ("message", message.to_string().into()),
                ]),
            ),
        ]),
    )
}

fn preview_api_response(result: Result<JsonValue, UiError>, language: &str) -> WebResponse {
    match result {
        Ok(data) => json_status(
            200,
            "OK",
            JsonValue::object([("ok", true.into()), ("data", data)]),
        ),
        Err(error) => json_status(
            200,
            "OK",
            JsonValue::object([("ok", false.into()), ("error", error.to_json(language))]),
        ),
    }
}

/// Runs a UI preview endpoint through the two-phase `get_document_preview`
/// split: Phase A captures under the controller lock, Phase B renders/encodes
/// PNG with the lock released, Phase C finalizes under a short lock.
fn handle_preview_request(desktop: &Mutex<DesktopApp>, endpoint: &str, params: &JsonValue) -> WebResponse {
    let prepared = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if endpoint == "document/export_preview" {
            app.prepare_export_preview(params)
        } else {
            app.prepare_staged_preview(params)
        }
    };
    let pending = match prepared {
        Ok(pending) => pending,
        Err(error) => {
            let language = desktop
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .state()
                .language()
                .to_string();
            return preview_api_response(Err(error), &language);
        }
    };
    let outcome = pending.run_if_current();
    let (result, language) = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let result = app.finish_ui_preview(pending, outcome);
        let language = app.state().language().to_string();
        (result, language)
    };
    preview_api_response(result, &language)
}

/// Runs `canvas_raw` through the two-phase Canvas View split: Phase A captures
/// view/tiles under the controller lock, Phase B composes RGBA without the
/// lock, Phase C finalizes metadata under a short lock.
fn handle_canvas_raw_request(desktop: &Mutex<DesktopApp>, params: &JsonValue) -> WebResponse {
    let (prepared, language) = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let language = app.state().language().to_string();
        (app.prepare_canvas_raw(params), language)
    };
    let pending = match prepared {
        Ok(pending) => pending,
        Err(error) => return preview_api_response(Err(error), &language),
    };
    let rendered = pending.render_if_current();
    let (finished, language) = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let finished = app.finish_canvas_render(pending, rendered);
        let language = app.state().language().to_string();
        (finished, language)
    };
    let Some(rgba) = finished.rgba else {
        // Superseded before Phase B: valid JSON envelope ignored by the SPA.
        return preview_api_response(Ok(finished.meta), &language);
    };
    let meta = finished.meta.to_json_string();
    let meta_bytes = meta.as_bytes();
    let Ok(meta_len) = u32::try_from(meta_bytes.len()) else {
        let error = UiError::new("INTERNAL_ERROR", "Canvas metadata exceeds the frame header limit");
        return preview_api_response(Err(error), &language);
    };
    let mut body = Vec::with_capacity(4 + meta_bytes.len() + rgba.len());
    body.extend_from_slice(&meta_len.to_be_bytes());
    body.extend_from_slice(meta_bytes);
    body.extend_from_slice(&rgba);
    base_response(200, "OK", "application/octet-stream", body, Vec::new())
}

/// Runs the PNG Canvas View endpoint (`canvas`) through the same two-phase
/// split as `canvas_raw` (Phase B additionally encodes PNG).
fn handle_canvas_json_request(desktop: &Mutex<DesktopApp>, params: &JsonValue) -> WebResponse {
    let (prepared, language) = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let language = app.state().language().to_string();
        (app.prepare_canvas(params), language)
    };
    let pending = match prepared {
        Ok(pending) => pending,
        Err(error) => return preview_api_response(Err(error), &language),
    };
    let rendered = pending.render_if_current();
    let (finished, language) = {
        let mut app = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let finished = app.finish_canvas_render(pending, rendered);
        let language = app.state().language().to_string();
        (finished, language)
    };
    preview_api_response(Ok(finished.meta), &language)
}

/// Handles one web-shell request against the shared controller.
pub fn handle_web_request(
    desktop: &Mutex<DesktopApp>,
    config: &WebConfig,
    request: &WebRequest,
) -> WebResponse {
    let path = request.path.split('?').next().unwrap_or("");
    let hosts = header_values(request, "host");
    if hosts.is_empty() || !hosts.iter().all(|host| is_loopback_host(host)) {
        return simple_error(403, "Forbidden", "FORBIDDEN", "Host must be a loopback address");
    }
    for origin in header_values(request, "origin") {
        if !is_loopback_origin(origin) {
            return simple_error(403, "Forbidden", "FORBIDDEN", "Origin is not allowed");
        }
    }
    if path.starts_with("/api/") && request.method != "POST" {
        return simple_error(
            405,
            "Method Not Allowed",
            "METHOD_NOT_ALLOWED",
            "Only POST /api/* is supported",
        );
    }
    if request.method == "GET" || request.method == "HEAD" {
        if let Some((_, script)) = APP_SCRIPTS.iter().find(|(route, _)| *route == path) {
            return embedded_asset(request, "text/javascript; charset=utf-8", script);
        }
        return match path {
            "/" | "/index.html" => embedded_asset(request, "text/html; charset=utf-8", INDEX_HTML),
            "/app.css" => embedded_asset(request, "text/css; charset=utf-8", APP_CSS),
            "/favicon.svg" => embedded_asset(request, "image/svg+xml", FAVICON_SVG),
            "/favicon.ico" => base_response(204, "No Content", "image/x-icon", Vec::new(), Vec::new()),
            _ => simple_error(404, "Not Found", "NOT_FOUND", "Unknown resource"),
        };
    }
    if request.method != "POST" || !path.starts_with("/api/") {
        return simple_error(
            405,
            "Method Not Allowed",
            "METHOD_NOT_ALLOWED",
            "Only POST /api/* is supported",
        );
    }
    let tokens = header_values(request, "x-pixora-token");
    if tokens.len() != 1 || !constant_time_eq(tokens[0].as_bytes(), config.token.as_bytes()) {
        return simple_error(
            401,
            "Unauthorized",
            "UNAUTHORIZED",
            "X-Pixora-Token header is required",
        );
    }
    if let Some(content_type) = request.header("content-type") {
        if !content_type
            .trim()
            .to_ascii_lowercase()
            .starts_with("application/json")
        {
            return simple_error(
                415,
                "Unsupported Media Type",
                "UNSUPPORTED_MEDIA_TYPE",
                "Content-Type must be application/json",
            );
        }
    }
    if request.body.len() > config.max_body_bytes {
        return simple_error(
            413,
            "Payload Too Large",
            "PAYLOAD_TOO_LARGE",
            "Request body exceeds the configured limit",
        );
    }
    let params = if request.body.iter().all(|b| b.is_ascii_whitespace()) {
        JsonValue::empty_object()
    } else {
        match std::str::from_utf8(&request.body)
            .ok()
            .and_then(|text| JsonValue::parse(text).ok())
        {
            Some(value @ JsonValue::Object(_)) => value,
            _ => {
                return simple_error(
                    400,
                    "Bad Request",
                    "INVALID_JSON",
                    "Request body must be a JSON object",
                )
            }
        }
    };
    let endpoint = &path["/api/".len()..];
    if endpoint == "document/export_preview" || endpoint == "ai/staged_preview" {
        return handle_preview_request(desktop, endpoint, &params);
    }
    if endpoint == "canvas_raw" {
        return handle_canvas_raw_request(desktop, &params);
    }
    if endpoint == "canvas" {
        return handle_canvas_json_request(desktop, &params);
    }
    let mut app = match desktop.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let language = app.state().language().to_string();
    match app.web_command(endpoint, &params) {
        Ok(data) => json_status(
            200,
            "OK",
            JsonValue::object([("ok", true.into()), ("data", data)]),
        ),
        Err(error) => json_status(
            200,
            "OK",
            JsonValue::object([("ok", false.into()), ("error", error.to_json(&language))]),
        ),
    }
}

fn read_http_line(
    reader: &mut BufReader<TcpStream>,
    max_total: usize,
    used: &mut usize,
) -> Result<Option<String>, WebResponse> {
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
                    "BAD_REQUEST",
                    "Incomplete HTTP request",
                ));
            }
            Ok(_) => {
                *used = used.saturating_add(1);
                if *used > max_total {
                    return Err(simple_error(
                        431,
                        "Request Header Fields Too Large",
                        "HEADERS_TOO_LARGE",
                        "HTTP headers exceed the configured limit",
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
                    "BAD_REQUEST",
                    "Failed to read request",
                ));
            }
        }
    }
    while line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|_| simple_error(400, "Bad Request", "BAD_REQUEST", "HTTP headers must be UTF-8"))
}

fn read_request(
    reader: &mut BufReader<TcpStream>,
    config: &WebConfig,
) -> Result<Option<WebRequest>, WebResponse> {
    let mut used = 0usize;
    let Some(request_line) = read_http_line(reader, config.max_header_bytes, &mut used)? else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(simple_error(
            400,
            "Bad Request",
            "BAD_REQUEST",
            "Malformed request line",
        ));
    };
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err(simple_error(
            400,
            "Bad Request",
            "BAD_REQUEST",
            "Unsupported HTTP request",
        ));
    }
    let mut headers = Vec::new();
    loop {
        let Some(line) = read_http_line(reader, config.max_header_bytes, &mut used)? else {
            return Err(simple_error(
                400,
                "Bad Request",
                "BAD_REQUEST",
                "Incomplete HTTP headers",
            ));
        };
        if line.is_empty() {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') || headers.len() >= 128 {
            return Err(simple_error(
                400,
                "Bad Request",
                "BAD_REQUEST",
                "Malformed HTTP headers",
            ));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(simple_error(
                400,
                "Bad Request",
                "BAD_REQUEST",
                "Malformed HTTP header",
            ));
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    if header_values_raw(&headers, "transfer-encoding")
        .iter()
        .any(|value| !value.trim().is_empty())
    {
        return Err(simple_error(
            400,
            "Bad Request",
            "BAD_REQUEST",
            "Transfer-Encoding is not supported",
        ));
    }
    let content_lengths = header_values_raw(&headers, "content-length");
    let body_len = if content_lengths.is_empty() {
        0usize
    } else if content_lengths.len() > 1 {
        return Err(simple_error(
            400,
            "Bad Request",
            "BAD_REQUEST",
            "Duplicate Content-Length",
        ));
    } else {
        content_lengths[0]
            .trim()
            .parse::<usize>()
            .map_err(|_| simple_error(400, "Bad Request", "BAD_REQUEST", "Invalid Content-Length"))?
    };
    if body_len > config.max_body_bytes {
        return Err(simple_error(
            413,
            "Payload Too Large",
            "PAYLOAD_TOO_LARGE",
            "Request body exceeds the configured limit",
        ));
    }
    let mut body = vec![0u8; body_len];
    if body_len > 0 && reader.read_exact(&mut body).is_err() {
        return Err(simple_error(
            400,
            "Bad Request",
            "BAD_REQUEST",
            "Incomplete request body",
        ));
    }
    Ok(Some(WebRequest::new(method, target, headers, body)))
}

fn header_values_raw<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

fn write_response(stream: &mut TcpStream, response: &WebResponse) -> io::Result<()> {
    let mut out = Vec::new();
    out.extend_from_slice(format!("HTTP/1.1 {} {}\r\n", response.status, response.reason).as_bytes());
    for (name, value) in &response.headers {
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(&response.body);
    stream.write_all(&out)?;
    stream.flush()
}

fn serve_connection(
    desktop: Arc<Mutex<DesktopApp>>,
    config: Arc<WebConfig>,
    mut stream: TcpStream,
) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let read_stream = stream.try_clone()?;
    let result = {
        let mut reader = BufReader::new(read_stream);
        read_request(&mut reader, &config)
    };
    let response = match result {
        Ok(Some(request)) => handle_web_request(&desktop, &config, &request),
        Ok(None) => return Ok(()),
        Err(response) => response,
    };
    write_response(&mut stream, &response)?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

/// Loopback HTTP server hosting the embedded UI shell.
pub struct WebServer {
    listener: TcpListener,
    desktop: Arc<Mutex<DesktopApp>>,
    config: WebConfig,
    attached: Option<AttachedHost>,
}

impl WebServer {
    /// Generates a random per-run token (hex, 32+ characters).
    pub fn generate_token() -> String {
        let mut out = String::new();
        for round in 0..4u64 {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let pid = u64::from(std::process::id());
            let stack = &round as *const u64 as usize as u64;
            let state = RandomState::new();
            let mut hasher = state.build_hasher();
            hasher.write_u64(now ^ round.wrapping_mul(0x9E37_79B9));
            hasher.write_u64(pid);
            hasher.write_u64(stack);
            out.push_str(&format!("{:016x}", hasher.finish()));
        }
        out
    }

    /// Binds a loopback web shell server. Non-loopback binds are rejected.
    pub fn bind(addr: SocketAddr, desktop: DesktopApp, token: Option<String>) -> io::Result<Self> {
        Self::bind_with_options(addr, desktop, token, false, None)
    }

    /// Binds a loopback web shell server and optionally publishes the attached
    /// AppHost RPC endpoint (`pixora-mcp --attach <instance_id>`).
    pub fn bind_with_options(
        addr: SocketAddr,
        desktop: DesktopApp,
        token: Option<String>,
        enable_attach: bool,
        instance_dir: Option<PathBuf>,
    ) -> io::Result<Self> {
        let loopback = match addr.ip() {
            IpAddr::V4(ip) => ip == Ipv4Addr::LOCALHOST,
            IpAddr::V6(ip) => ip == Ipv6Addr::LOCALHOST,
        };
        if !loopback {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Desktop UI HTTP shell must bind to a loopback address",
            ));
        }
        let listener = TcpListener::bind(addr)?;
        let config = WebConfig::new(token.unwrap_or_else(Self::generate_token));
        let desktop = Arc::new(Mutex::new(desktop));
        let attached = if enable_attach {
            Some(start_attached_host(Arc::clone(&desktop), instance_dir)?)
        } else {
            None
        };
        Ok(Self {
            listener,
            desktop,
            config,
            attached,
        })
    }

    /// Binds on `127.0.0.1:<port>` (use port 0 for ephemeral).
    pub fn bind_loopback(
        bind: &str,
        port: u16,
        desktop: DesktopApp,
        token: Option<String>,
    ) -> io::Result<Self> {
        Self::bind_loopback_with_attached(bind, port, desktop, token, false, None)
    }

    /// Binds on a loopback address and optionally enables the attached AppHost RPC.
    pub fn bind_loopback_with_attached(
        bind: &str,
        port: u16,
        desktop: DesktopApp,
        token: Option<String>,
        enable_attach: bool,
        instance_dir: Option<PathBuf>,
    ) -> io::Result<Self> {
        let ip: IpAddr = bind.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid bind address {bind:?}"),
            )
        })?;
        Self::bind_with_options(
            SocketAddr::new(ip, port),
            desktop,
            token,
            enable_attach,
            instance_dir,
        )
    }

    /// Metadata of the published attached AppHost endpoint, if enabled.
    pub fn attached_info(&self) -> Option<&AttachedInfo> {
        self.attached.as_ref().map(AttachedHost::info)
    }

    /// Local address of the server.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Access to the shared desktop controller (tests).
    pub fn desktop(&self) -> Arc<Mutex<DesktopApp>> {
        Arc::clone(&self.desktop)
    }

    /// Per-run shell token.
    pub fn token(&self) -> &str {
        &self.config.token
    }

    /// Browser URL (token is in the fragment, never sent to the server in URLs).
    pub fn url(&self) -> String {
        let addr = self
            .listener
            .local_addr()
            .map(|addr| addr.to_string())
            .unwrap_or_else(|_| "127.0.0.1:0".to_string());
        format!("http://{addr}/#token={}", self.config.token)
    }

    /// Handles one accepted connection synchronously.
    pub fn serve_one(&self) -> io::Result<()> {
        let (stream, _) = self.listener.accept()?;
        let desktop = Arc::clone(&self.desktop);
        let config = Arc::new(self.config.clone());
        serve_connection(desktop, config, stream)
    }

    /// Serves connections in per-connection threads until the listener fails.
    pub fn serve(&self) -> io::Result<()> {
        loop {
            let (stream, _) = self.listener.accept()?;
            let desktop = Arc::clone(&self.desktop);
            let config = Arc::new(self.config.clone());
            std::thread::spawn(move || {
                let _ = serve_connection(desktop, config, stream);
            });
        }
    }

    /// Serves connections until `stop` is set (poll-based accept loop for
    /// embedded hosts such as the native window shell; P10).
    pub fn serve_until(&self, stop: Arc<AtomicBool>) -> io::Result<()> {
        self.listener.set_nonblocking(true)?;
        loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let desktop = Arc::clone(&self.desktop);
                    let config = Arc::new(self.config.clone());
                    std::thread::spawn(move || {
                        let _ = serve_connection(desktop, config, stream);
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    if stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    return Err(error);
                }
            }
        }
    }
}

/// Convenience helper converting an endpoint error into a `UiError` wrapper.
pub fn error_response_for_test(error: UiError) -> JsonValue {
    error.to_json("en")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_hosts_and_origins_are_validated() {
        assert!(is_loopback_host("127.0.0.1:1234"));
        assert!(is_loopback_host("localhost:80"));
        assert!(is_loopback_host("[::1]:1234"));
        assert!(!is_loopback_host("example.com"));
        assert!(!is_loopback_host("127.0.0.1.evil"));
        assert!(is_loopback_origin("http://127.0.0.1:1234"));
        assert!(is_loopback_origin("http://localhost:8080/"));
        assert!(!is_loopback_origin("https://evil.example"));
        assert!(!is_loopback_origin("null"));
    }

    #[test]
    fn generated_tokens_are_long_and_unique() {
        let a = WebServer::generate_token();
        let b = WebServer::generate_token();
        assert!(a.len() >= 32);
        assert_ne!(a, b);
    }
}
