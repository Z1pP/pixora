//! Attached AppHost RPC endpoint (loopback-only JSON-lines TCP).
//!
//! `pixora-mcp --attach <instance>` connects here to forward Application API
//! calls to the running Desktop's in-process `PixoraApp`. This keeps attached
//! MCP clients on the same document state, leases, events and AI Activity as
//! the Desktop UI while remaining stateless across MCP process restarts.
//!
//! Security:
//! * loopback bind only (`127.0.0.1`);
//! * discovery is written atomically into a per-user private directory with
//!   owner-only permissions (Unix `0700`/`0600`, Windows protected owner-only
//!   DACL) and symlink/reparse-point checks;
//! * one capability token per profile (`viewer`, `editor`, `exporter`,
//!   `admin`); the token is authoritative for scopes and identity, clients may
//!   only narrow their scope set and can never claim `lease:revoke`;
//! * tokens are compared in constant time and redacted from `Debug`, logs and
//!   UI snapshots;
//! * bounded request line / connection timeouts.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pixora_app::{
    scope, AuditEvent, CallOptions, ContextId, JsonValue, OriginMeta, Principal, PrincipalKind, TransactionId,
};
use pixora_platform::{ensure_private_dir, remove_private_file, write_private_file_atomic};

use crate::controller::DesktopApp;
use crate::web::{constant_time_eq, WebServer};

/// Discovery protocol identifier (must match `pixora-mcp::attached::ATTACH_PROTOCOL`).
pub const ATTACH_PROTOCOL: &str = "pixora-attach/1";
/// Environment override for the discovery directory (tests/isolated hosts).
pub const INSTANCE_DIR_ENV: &str = "PIXORA_DESKTOP_INSTANCE_DIR";
/// Maximum accepted request line (16 MiB).
pub const MAX_REQUEST_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Capability profiles published for attached MCP clients.
pub const ATTACHED_PROFILES: [&str; 4] = ["viewer", "editor", "exporter", "admin"];
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(60);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Public metadata of a published attached AppHost endpoint.
#[derive(Clone)]
pub struct AttachedInfo {
    /// Instance id used as `pixora-mcp --attach <instance_id>`.
    pub instance_id: String,
    /// Loopback endpoint (`127.0.0.1:<port>`).
    pub endpoint: String,
    /// Default editor capability token (also written to the discovery file; never logged).
    pub token: String,
    /// Capability tokens per profile (`viewer`, `editor`, `exporter`, `admin`).
    pub profile_tokens: BTreeMap<String, String>,
    /// Discovery file path.
    pub discovery_path: PathBuf,
}

impl std::fmt::Debug for AttachedInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AttachedInfo")
            .field("instance_id", &self.instance_id)
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .field("profile_tokens", &"<redacted>")
            .field("discovery_path", &self.discovery_path)
            .finish()
    }
}

impl AttachedInfo {
    /// Safe UI/snapshot view (never includes tokens).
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

#[derive(Clone, Debug)]
struct AttachedCapability {
    profile: &'static str,
    scopes: BTreeSet<String>,
}

impl AttachedCapability {
    fn for_profile(profile: &'static str) -> Self {
        let names: &[&str] = match profile {
            "viewer" => &[scope::DOCUMENTS_READ],
            "editor" | "admin" => &[
                scope::DOCUMENTS_READ,
                scope::DOCUMENTS_CREATE,
                scope::DOCUMENTS_WRITE,
                scope::EXPORT,
            ],
            "exporter" => &[scope::DOCUMENTS_READ, scope::EXPORT],
            _ => &[scope::DOCUMENTS_READ],
        };
        Self {
            profile,
            scopes: names.iter().map(|name| (*name).to_string()).collect(),
        }
    }
}

fn capability_principal(capability: &AttachedCapability) -> Principal {
    Principal {
        id: format!("mcp_{}", capability.profile),
        kind: PrincipalKind::Mcp,
        display_name: Some(format!("pixora-mcp (attached profile: {})", capability.profile)),
        scopes: capability.scopes.clone(),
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
        let _ = remove_private_file(&self.info.discovery_path);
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
    let editor_token = WebServer::generate_token();
    let suffix: String = editor_token.chars().take(8).collect();
    let instance_id = format!("desktop-{}-{suffix}", std::process::id());
    let dir = instance_dir.unwrap_or_else(default_instance_dir);
    ensure_private_dir(&dir)?;
    let discovery_path = dir.join(format!("{instance_id}.json"));
    let mut profile_tokens = BTreeMap::new();
    let mut capabilities: BTreeMap<String, AttachedCapability> = BTreeMap::new();
    for profile in ATTACHED_PROFILES {
        let token = if profile == "editor" {
            editor_token.clone()
        } else {
            WebServer::generate_token()
        };
        profile_tokens.insert(profile.to_string(), token.clone());
        capabilities.insert(token, AttachedCapability::for_profile(profile));
    }
    let now = system_time_ms();
    let discovery = JsonValue::object([
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", instance_id.clone().into()),
        ("app", "pixora-desktop".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("pid", i64::from(std::process::id()).into()),
        ("addr", addr.to_string().into()),
        ("token", editor_token.clone().into()),
        (
            "tokens",
            JsonValue::object(
                profile_tokens
                    .iter()
                    .map(|(profile, token)| (profile.clone(), JsonValue::String(token.clone()))),
            ),
        ),
        ("created_at_ms", (now as i64).into()),
    ]);
    write_private_file_atomic(&discovery_path, discovery.to_json_string().as_bytes())?;
    let info = AttachedInfo {
        instance_id: instance_id.clone(),
        endpoint: addr.to_string(),
        token: editor_token,
        profile_tokens,
        discovery_path,
    };
    if let Ok(mut guard) = desktop.lock() {
        guard.set_mcp_attach_info(Some(info.to_ui_json()));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let desktop_thread = Arc::clone(&desktop);
    let capabilities = Arc::new(capabilities);
    let thread = match thread::Builder::new()
        .name("pixora-attach-rpc".into())
        .spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nonblocking(false);
                        let desktop_conn = Arc::clone(&desktop_thread);
                        let capabilities_conn = Arc::clone(&capabilities);
                        let _ = thread::Builder::new()
                            .name("pixora-attach-conn".into())
                            .spawn(move || {
                                let _ = handle_connection(stream, desktop_conn, capabilities_conn);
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
            let _ = remove_private_file(&info.discovery_path);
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
    capabilities: Arc<BTreeMap<String, AttachedCapability>>,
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
        let (response, close) = handle_request(&desktop, &capabilities, &request);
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

fn authorize_capability<'a>(
    capabilities: &'a BTreeMap<String, AttachedCapability>,
    supplied: &str,
) -> Option<&'a AttachedCapability> {
    let mut matched: Option<&AttachedCapability> = None;
    for (token, capability) in capabilities {
        if constant_time_eq(supplied.as_bytes(), token.as_bytes()) {
            matched = Some(capability);
        }
    }
    matched
}

fn parse_principal(
    value: &JsonValue,
    capability: &AttachedCapability,
) -> Result<Principal, (&'static str, String)> {
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options.principal must be an object".into()));
    }
    if let Some(raw_id) = value.get("id").filter(|value| !value.is_null()) {
        let Some(id) = raw_id.as_str().map(str::trim) else {
            return Err(("INVALID_ARGUMENT", "principal.id must be a string".into()));
        };
        if id.is_empty() || id.len() > 128 {
            return Err((
                "INVALID_ARGUMENT",
                "principal.id must be 1..=128 characters".into(),
            ));
        }
    }
    let kind = value.get("kind").and_then(JsonValue::as_str).unwrap_or("");
    if kind != "mcp" {
        return Err((
            "PERMISSION_DENIED",
            "Attached AppHost accepts MCP principals only".into(),
        ));
    }
    if let Some(raw_name) = value.get("display_name").filter(|value| !value.is_null()) {
        let Some(name) = raw_name.as_str() else {
            return Err((
                "INVALID_ARGUMENT",
                "principal.display_name must be a string".into(),
            ));
        };
        if name.len() > 128 {
            return Err((
                "INVALID_ARGUMENT",
                "principal.display_name must be at most 128 characters".into(),
            ));
        }
    }
    // The capability token is authoritative for scopes and identity. A client
    // may narrow its grants but can never expand beyond the token's profile.
    let mut scopes = capability.scopes.clone();
    if let Some(list) = value.get("scopes").filter(|v| !v.is_null()) {
        let Some(items) = list.as_array() else {
            return Err(("INVALID_ARGUMENT", "principal.scopes must be an array".into()));
        };
        let mut requested = BTreeSet::new();
        for item in items {
            let Some(scope_name) = item.as_str() else {
                return Err((
                    "INVALID_ARGUMENT",
                    "principal.scopes items must be strings".into(),
                ));
            };
            if !capability.scopes.contains(scope_name) {
                return Err((
                    "PERMISSION_DENIED",
                    format!(
                        "Attached capability '{}' does not grant scope {scope_name}",
                        capability.profile
                    ),
                ));
            }
            requested.insert(scope_name.to_string());
        }
        scopes = requested;
    }
    Ok(Principal {
        id: format!("mcp_{}", capability.profile),
        kind: PrincipalKind::Mcp,
        display_name: Some(format!("pixora-mcp (attached profile: {})", capability.profile)),
        scopes,
    })
}

fn decode_options(
    value: Option<&JsonValue>,
    capability: &AttachedCapability,
) -> Result<CallOptions, (&'static str, String)> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Err(("INVALID_ARGUMENT", "options.principal is required".into()));
    };
    if value.as_object().is_none() {
        return Err(("INVALID_ARGUMENT", "options must be an object".into()));
    }
    let principal_value = value.get("principal").cloned().unwrap_or(JsonValue::Null);
    let principal = parse_principal(&principal_value, capability)?;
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

fn valid_audit_text(value: &str, max_chars: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max_chars && value.chars().all(|ch| !ch.is_control())
}

fn decode_audit_event(value: Option<&JsonValue>) -> Result<AuditEvent, (&'static str, String)> {
    const ALLOWED: [&str; 12] = [
        "category",
        "operation",
        "request_id",
        "outcome",
        "origin",
        "args_digest",
        "error_code",
        "decision",
        "duration_ms",
        "document_id",
        "transaction_id",
        "task_id",
    ];
    let Some(raw) = value.filter(|value| !value.is_null()) else {
        return Err(("INVALID_ARGUMENT", "audit action requires an event object".into()));
    };
    let Some(obj) = raw.as_object() else {
        return Err(("INVALID_ARGUMENT", "audit event must be an object".into()));
    };
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(("INVALID_ARGUMENT", format!("Unknown audit event field {key:?}")));
        }
    }
    let required_text = |key: &str, max_chars: usize| -> Result<String, (&'static str, String)> {
        let Some(text) = obj.get(key).and_then(JsonValue::as_str) else {
            return Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be a non-empty string"),
            ));
        };
        if !valid_audit_text(text, max_chars) {
            return Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be 1..={max_chars} characters without control characters"),
            ));
        }
        Ok(text.to_string())
    };
    let optional_text = |key: &str, max_chars: usize| -> Result<Option<String>, (&'static str, String)> {
        match obj.get(key) {
            None | Some(JsonValue::Null) => Ok(None),
            Some(JsonValue::String(text)) if valid_audit_text(text, max_chars) => Ok(Some(text.clone())),
            Some(_) => Err((
                "INVALID_ARGUMENT",
                format!("event.{key} must be a non-empty string up to {max_chars} characters"),
            )),
        }
    };
    let category = required_text("category", 32)?;
    if !matches!(category.as_str(), "authorization" | "confirmation" | "policy") {
        return Err((
            "INVALID_ARGUMENT",
            "event.category must be authorization, confirmation or policy".into(),
        ));
    }
    let operation = required_text("operation", 128)?;
    let request_id = required_text("request_id", 128)?;
    let outcome = required_text("outcome", 16)?;
    if !matches!(outcome.as_str(), "ok" | "denied" | "error") {
        return Err((
            "INVALID_ARGUMENT",
            "event.outcome must be ok, denied or error".into(),
        ));
    }
    let error_code = optional_text("error_code", 64)?;
    if let Some(code) = &error_code {
        if !code
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.error_code must contain only uppercase letters, digits and underscores".into(),
            ));
        }
    }
    let decision = optional_text("decision", 64)?;
    if let Some(decision_value) = &decision {
        if !decision_value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.decision contains unsupported characters".into(),
            ));
        }
    }
    let args_digest = optional_text("args_digest", 128)?;
    if let Some(digest) = &args_digest {
        if digest.len() != 64
            || !digest
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
        {
            return Err((
                "INVALID_ARGUMENT",
                "event.args_digest must be a 64-character lowercase hex SHA-256 digest".into(),
            ));
        }
    }
    let duration_ms = match obj.get("duration_ms") {
        None | Some(JsonValue::Null) => 0,
        Some(value) => {
            let Some(ms) = value.as_i64().filter(|ms| (0..=3_600_000).contains(ms)) else {
                return Err((
                    "INVALID_ARGUMENT",
                    "event.duration_ms must be an integer in 0..=3600000".into(),
                ));
            };
            ms as u64
        }
    };
    let mut origin = OriginMeta::default();
    if let Some(raw_origin) = obj.get("origin").filter(|value| !value.is_null()) {
        let Some(origin_obj) = raw_origin.as_object() else {
            return Err(("INVALID_ARGUMENT", "event.origin must be an object".into()));
        };
        for key in origin_obj.keys() {
            if !matches!(key.as_str(), "agent" | "task_id" | "correlation_id") {
                return Err(("INVALID_ARGUMENT", format!("Unknown audit origin field {key:?}")));
            }
        }
        let origin_field = |key: &str| -> Result<Option<String>, (&'static str, String)> {
            match origin_obj.get(key) {
                None | Some(JsonValue::Null) => Ok(None),
                Some(JsonValue::String(text)) if valid_audit_text(text, 256) => Ok(Some(text.clone())),
                Some(_) => Err((
                    "INVALID_ARGUMENT",
                    format!("event.origin.{key} must be a non-empty string up to 256 characters"),
                )),
            }
        };
        origin = OriginMeta {
            agent: origin_field("agent")?,
            task_id: origin_field("task_id")?,
            correlation_id: origin_field("correlation_id")?,
        };
    }
    Ok(AuditEvent {
        category,
        operation,
        request_id,
        origin,
        args_digest,
        outcome,
        error_code,
        decision,
        duration_ms,
        document_id: optional_text("document_id", 128)?,
        transaction_id: optional_text("transaction_id", 128)?,
        task_id: optional_text("task_id", 128)?,
    })
}

fn handle_request(
    desktop: &Mutex<DesktopApp>,
    capabilities: &BTreeMap<String, AttachedCapability>,
    request: &JsonValue,
) -> (JsonValue, bool) {
    let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
    let supplied = request.get("token").and_then(JsonValue::as_str).unwrap_or("");
    let Some(capability) = authorize_capability(capabilities, supplied) else {
        return (
            transport_error(id, "UNAUTHORIZED", "Attached AppHost token is required"),
            true,
        );
    };
    let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
    match action {
        "now" => {
            let now = {
                let guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.app().now_ms()
            };
            (transport_ok(id, JsonValue::Null, now), false)
        }
        "audit" => {
            let event = match decode_audit_event(request.get("event")) {
                Ok(event) => event,
                Err((code, message)) => return (transport_error(id, code, &message), false),
            };
            let principal = capability_principal(capability);
            let now = {
                let mut guard = desktop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.app_mut().record_audit_event(&principal, &event);
                guard.app().now_ms()
            };
            (
                transport_ok(id, JsonValue::object([("recorded", true.into())]), now),
                false,
            )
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
            let options = match decode_options(request.get("options"), capability) {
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
