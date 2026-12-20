//! Attached AppHost RPC endpoint (loopback-only JSON-lines TCP).
//!
//! `pixora-mcp --attach <instance>` connects here to forward Application API
//! calls to the running Desktop's in-process `PixoraApp`. This keeps attached
//! MCP clients on the same document state, leases, events and AI Activity as
//! the Desktop UI while remaining stateless across MCP process restarts.
//!
//! Security:
//! * loopback bind only (`127.0.0.1`);
//! * per-run 64-hex token required on every request (constant-time compare);
//! * only MCP principals are accepted and `lease:revoke` is always rejected;
//! * bounded request line / connection timeouts.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pixora_app::{CallOptions, ContextId, JsonValue, OriginMeta, Principal, PrincipalKind, TransactionId};

use crate::controller::DesktopApp;
use crate::web::{constant_time_eq, WebServer};

/// Discovery protocol identifier (must match `pixora-mcp::attached::ATTACH_PROTOCOL`).
pub const ATTACH_PROTOCOL: &str = "pixora-attach/1";
/// Environment override for the discovery directory (tests/isolated hosts).
pub const INSTANCE_DIR_ENV: &str = "PIXORA_DESKTOP_INSTANCE_DIR";
/// Maximum accepted request line (16 MiB).
pub const MAX_REQUEST_LINE_BYTES: usize = 16 * 1024 * 1024;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(60);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Public metadata of a published attached AppHost endpoint.
#[derive(Clone, Debug)]
pub struct AttachedInfo {
    /// Instance id used as `pixora-mcp --attach <instance_id>`.
    pub instance_id: String,
    /// Loopback endpoint (`127.0.0.1:<port>`).
    pub endpoint: String,
    /// Per-run access token (also written to the discovery file; never logged).
    pub token: String,
    /// Discovery file path.
    pub discovery_path: PathBuf,
}

impl AttachedInfo {
    /// Safe UI/snapshot view (never includes the token).
    pub fn to_ui_json(&self) -> JsonValue {
        JsonValue::object([
            ("enabled", true.into()),
            ("protocol", ATTACH_PROTOCOL.into()),
            ("instance_id", self.instance_id.clone().into()),
            ("endpoint", self.endpoint.clone().into()),
            (
                "attach_command",
                format!("pixora-mcp --attach {}", self.instance_id).into(),
            ),
        ])
    }
}

/// Discovery directory: env override or the OS temp dir.
pub fn default_instance_dir() -> PathBuf {
    std::env::var_os(INSTANCE_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop").join("instances"))
}

fn system_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Running attached AppHost endpoint (accept loop + discovery file cleanup).
pub struct AttachedHost {
    info: AttachedInfo,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AttachedHost {
    /// Published metadata.
    pub fn info(&self) -> &AttachedInfo {
        &self.info
    }
}

impl Drop for AttachedHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.info.discovery_path);
    }
}

/// Binds `127.0.0.1:0`, publishes the discovery file and starts the accept loop.
pub fn start_attached_host(
    desktop: Arc<Mutex<DesktopApp>>,
    instance_dir: Option<PathBuf>,
) -> std::io::Result<AttachedHost> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let addr = listener.local_addr()?;
    let _ = listener.set_nonblocking(true);
    let token = WebServer::generate_token();
    let suffix: String = token.chars().take(8).collect();
    let instance_id = format!("desktop-{}-{suffix}", std::process::id());
    let dir = instance_dir.unwrap_or_else(default_instance_dir);
    fs::create_dir_all(&dir)?;
    let discovery_path = dir.join(format!("{instance_id}.json"));
    let now = system_time_ms();
    let discovery = JsonValue::object([
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", instance_id.clone().into()),
        ("app", "pixora-desktop".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("pid", i64::from(std::process::id()).into()),
        ("addr", addr.to_string().into()),
        ("token", token.clone().into()),
        ("created_at_ms", (now as i64).into()),
    ]);
    let tmp_path = discovery_path.with_extension("json.tmp");
    fs::write(&tmp_path, discovery.to_json_string().as_bytes())?;
    if let Err(error) = fs::rename(&tmp_path, &discovery_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    let info = AttachedInfo {
        instance_id: instance_id.clone(),
        endpoint: addr.to_string(),
        token: token.clone(),
        discovery_path,
    };
    if let Ok(mut guard) = desktop.lock() {
        guard.set_mcp_attach_info(Some(info.to_ui_json()));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let desktop_thread = Arc::clone(&desktop);
    let token_thread = token;
    let thread = match thread::Builder::new()
        .name("pixora-attach-rpc".into())
        .spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nonblocking(false);
                        let desktop_conn = Arc::clone(&desktop_thread);
                        let token_conn = token_thread.clone();
                        let _ = thread::Builder::new()
                            .name("pixora-attach-conn".into())
                            .spawn(move || {
                                let _ = handle_connection(stream, desktop_conn, token_conn);
                            });
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(ACCEPT_POLL_INTERVAL);
                    }
                    Err(_) => break,
                }
            }
        }) {
        Ok(handle) => handle,
        Err(error) => {
            let _ = fs::remove_file(&info.discovery_path);
            return Err(error);
        }
    };
    Ok(AttachedHost {
        info,
        stop,
        thread: Some(thread),
    })
}

fn transport_ok(id: JsonValue, result: JsonValue, server_time_ms: u64) -> JsonValue {
    JsonValue::object([
        ("id", id),
        ("ok", true.into()),
        ("result", result),
        ("server_time_ms", (server_time_ms as i64).into()),
    ])
}

fn transport_error(id: JsonValue, code: &str, message: &str) -> JsonValue {
    JsonValue::object([
        ("id", id),
        ("ok", false.into()),
        (
            "error",
            JsonValue::object([
                ("code", code.to_string().into()),
                ("message", message.to_string().into()),
            ]),
        ),
    ])
}

fn handle_connection(
    stream: TcpStream,
    desktop: Arc<Mutex<DesktopApp>>,
    token: String,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(CONNECTION_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECTION_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let read_stream = stream.try_clone()?;
    let mut reader = BufReader::new(read_stream);
    let mut writer = stream;
    loop {
        let mut line = Vec::new();
        let n = {
            let mut limited = (&mut reader).take((MAX_REQUEST_LINE_BYTES + 1) as u64);
            limited.read_until(b'\n', &mut line)?
        };
        if n == 0 {
            return Ok(());
        }
        if line.len() > MAX_REQUEST_LINE_BYTES {
            let response = transport_error(
                JsonValue::Null,
                "LINE_TOO_LONG",
                "Attached request exceeds the maximum line size",
            );
            let _ = write_response(&mut writer, &response);
            return Ok(());
        }
        let text = match std::str::from_utf8(&line) {
            Ok(text) => text.trim(),
            Err(_) => {
                let response = transport_error(
                    JsonValue::Null,
                    "INVALID_REQUEST",
                    "Attached request must be UTF-8",
                );
                let _ = write_response(&mut writer, &response);
                return Ok(());
            }
        };
        let request = match JsonValue::parse(text) {
            Ok(value) if value.as_object().is_some() => value,
            _ => {
                let response = transport_error(
                    JsonValue::Null,
                    "INVALID_REQUEST",
                    "Attached request must be a JSON object",
                );
                let _ = write_response(&mut writer, &response);
                return Ok(());
            }
        };
        let (response, close) = handle_request(&desktop, &token, &request);
        write_response(&mut writer, &response)?;
        if close {
            return Ok(());
        }
    }
}

fn write_response(writer: &mut TcpStream, response: &JsonValue) -> std::io::Result<()> {
    let mut line = response.to_json_string();
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

fn parse_principal(value: &JsonValue) -> Result<Principal, (&'static str, String)> {
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options.principal must be an object".into()));
    }
    let id = value
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 128)
        .ok_or((
            "INVALID_ARGUMENT",
            "principal.id must be 1..=128 characters".to_string(),
        ))?
        .to_string();
    let kind = value.get("kind").and_then(JsonValue::as_str).unwrap_or("");
    if kind != "mcp" {
        return Err((
            "PERMISSION_DENIED",
            "Attached AppHost accepts MCP principals only".into(),
        ));
    }
    let display_name = match value.get("display_name") {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::String(name)) if name.len() <= 128 => Some(name.clone()),
        Some(_) => {
            return Err((
                "INVALID_ARGUMENT",
                "principal.display_name must be a string".into(),
            ))
        }
    };
    let mut scopes = BTreeSet::new();
    if let Some(list) = value.get("scopes").filter(|v| !v.is_null()) {
        let Some(items) = list.as_array() else {
            return Err(("INVALID_ARGUMENT", "principal.scopes must be an array".into()));
        };
        for item in items {
            let Some(scope_name) = item.as_str() else {
                return Err((
                    "INVALID_ARGUMENT",
                    "principal.scopes items must be strings".into(),
                ));
            };
            if scope_name == "lease:revoke" {
                return Err((
                    "PERMISSION_DENIED",
                    "Attached MCP principals cannot hold lease:revoke".into(),
                ));
            }
            scopes.insert(scope_name.to_string());
        }
    }
    Ok(Principal {
        id,
        kind: PrincipalKind::Mcp,
        display_name,
        scopes,
    })
}

fn decode_options(value: Option<&JsonValue>) -> Result<CallOptions, (&'static str, String)> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Err(("INVALID_ARGUMENT", "options.principal is required".into()));
    };
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options must be an object".into()));
    }
    let principal_value = value.get("principal").cloned().unwrap_or(JsonValue::Null);
    let principal = parse_principal(&principal_value)?;
    let mut options = CallOptions::new(principal);
    if let Some(raw) = value.get("transaction_id").filter(|v| !v.is_null()) {
        let Some(text) = raw.as_str() else {
            return Err(("INVALID_ARGUMENT", "transaction_id must be a string".into()));
        };
        let tx = TransactionId::parse(text)
            .map_err(|_| ("INVALID_ARGUMENT", "invalid transaction_id".to_string()))?;
        options.transaction_id = Some(tx);
    }
    if let Some(raw) = value.get("expected_revision").filter(|v| !v.is_null()) {
        let Some(revision) = raw.as_i64() else {
            return Err(("INVALID_ARGUMENT", "expected_revision must be an integer".into()));
        };
        if revision < 0 {
            return Err(("INVALID_ARGUMENT", "expected_revision must be >= 0".into()));
        }
        options.expected_revision = Some(revision as u64);
    }
    if let Some(raw) = value.get("idempotency_key").filter(|v| !v.is_null()) {
        let Some(key) = raw.as_str().filter(|key| !key.is_empty() && key.len() <= 128) else {
            return Err((
                "INVALID_ARGUMENT",
                "idempotency_key must be 1..=128 characters".into(),
            ));
        };
        options.idempotency_key = Some(key.to_string());
    }
    if let Some(raw) = value.get("context_id").filter(|v| !v.is_null()) {
        let Some(text) = raw.as_str() else {
            return Err(("INVALID_ARGUMENT", "context_id must be a string".into()));
        };
        let context_id =
            ContextId::parse(text).map_err(|_| ("INVALID_ARGUMENT", "invalid context_id".to_string()))?;
        options.context_id = Some(context_id);
    }
    if let Some(raw) = value.get("timeout_ms").filter(|v| !v.is_null()) {
        let Some(timeout) = raw.as_i64().filter(|timeout| *timeout >= 0) else {
            return Err(("INVALID_ARGUMENT", "timeout_ms must be >= 0".into()));
        };
        options.timeout_ms = Some(timeout as u64);
    }
    if let Some(origin) = value.get("origin").filter(|v| !v.is_null()) {
        if origin.as_object().is_none() {
            return Err(("INVALID_ARGUMENT", "origin must be an object".into()));
        }
        let field = |key: &str| -> Result<Option<String>, (&'static str, String)> {
            match origin.get(key) {
                None | Some(JsonValue::Null) => Ok(None),
                Some(JsonValue::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(("INVALID_ARGUMENT", format!("origin.{key} must be a string"))),
            }
        };
        options.origin = OriginMeta {
            agent: field("agent")?,
            task_id: field("task_id")?,
            correlation_id: field("correlation_id")?,
        };
    }
    Ok(options)
}

fn handle_request(desktop: &Mutex<DesktopApp>, token: &str, request: &JsonValue) -> (JsonValue, bool) {
    let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
    let supplied = request.get("token").and_then(JsonValue::as_str).unwrap_or("");
    if !constant_time_eq(supplied.as_bytes(), token.as_bytes()) {
        return (
            transport_error(id, "UNAUTHORIZED", "Attached AppHost token is required"),
            true,
        );
    }
    let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
    match action {
        "now" => {
            let now = {
                let guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.app().now_ms()
            };
            (transport_ok(id, JsonValue::Null, now), false)
        }
        "execute" => {
            let operation = match request.get("operation").and_then(JsonValue::as_str) {
                Some(operation) if !operation.is_empty() && operation.len() <= 128 => operation.to_string(),
                _ => {
                    return (
                        transport_error(id, "INVALID_ARGUMENT", "execute requires a non-empty 'operation'"),
                        false,
                    )
                }
            };
            let params = request
                .get("params")
                .cloned()
                .unwrap_or_else(JsonValue::empty_object);
            if params.as_object().is_none() {
                return (
                    transport_error(id, "INVALID_ARGUMENT", "params must be an object"),
                    false,
                );
            }
            let options = match decode_options(request.get("options")) {
                Ok(options) => options,
                Err((code, message)) => {
                    return (transport_error(id, code, &message), code == "PERMISSION_DENIED")
                }
            };
            let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let envelope = guard.app_mut().execute(&operation, params, &options);
            let now = guard.app().now_ms();
            (transport_ok(id, envelope, now), false)
        }
        _ => (
            transport_error(id, "INVALID_ARGUMENT", "action must be 'execute' or 'now'"),
            false,
        ),
    }
}
