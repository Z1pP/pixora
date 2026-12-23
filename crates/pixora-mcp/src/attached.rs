//! Attached AppHost client.
//!
//! Connects `pixora-mcp` to a running Pixora Desktop instance over the
//! loopback-only AppHost RPC endpoint. The Desktop publishes a private per-user
//! discovery file (owner-only permissions, symlink/reparse checks) with the
//! instance id, loopback address and per-profile capability tokens (`viewer`,
//! `editor`, `exporter`, `admin`). The adapter selects the token matching its
//! launch profile, rejects insecure discovery files, and forwards every
//! Application API operation to the shared in-process `PixoraApp` owned by
//! Desktop.
//!
//! The client is resilient to the Desktop lifecycle:
//! * `--attach auto` starts even when Desktop is not running yet and
//!   returns structured `ATTACHED_UNAVAILABLE` tool errors until it appears;
//! * a dead/restarted Desktop connection is dropped and re-resolved
//!   automatically on the next tool call (newest reachable instance first);
//! * unreachable/stale discovery files are probed in parallel with a short
//!   loopback connect timeout and skipped;
//! * per-request timeouts derive from `CallOptions::timeout_ms` (1 ms..300 s,
//!   default 60 s), every response id is verified, and unhealthy connections
//!   (transport/timeout/protocol/auth or `close:true`) are dropped while
//!   retryable `SERVER_BUSY`/`REQUEST_TIMEOUT` host errors keep a healthy
//!   connection reusable.
//!
//! Wire protocol: newline-delimited JSON over loopback TCP.
//! Request:  `{id, token, action:"execute"|"now"|"audit", operation?, params?, options?}`
//! Response: `{id, ok, result?|error?, server_time_ms, close?}`
//! Error:    `error` carries `code`, `message` and optional `retryable`/`retry_after_ms`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pixora_app::{CallOptions, JsonValue, Principal};
use pixora_platform::{read_private_file, verify_private_dir};

/// Discovery protocol identifier.
pub const ATTACH_PROTOCOL: &str = "pixora-attach/1";
/// Environment override for the discovery directory (tests/isolated hosts).
pub const INSTANCE_DIR_ENV: &str = "PIXORA_DESKTOP_INSTANCE_DIR";
/// Structured Application API error code for an unreachable/lost Desktop.
pub const ATTACHED_UNAVAILABLE: &str = "ATTACHED_UNAVAILABLE";
/// Maximum discovery file size.
const MAX_DISCOVERY_BYTES: usize = 64 * 1024;
/// Maximum accepted response line from the AppHost RPC endpoint.
const MAX_RESPONSE_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound of discovery files probed in one reconnect attempt (newest first).
const MAX_PROBE_CANDIDATES: usize = 128;
/// Loopback TCP connect timeout for each discovery candidate. A listening
/// loopback endpoint accepts immediately; stale ports on Windows can take
/// seconds to report refusal, so keep the probe short.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// Timeout for the `now` handshake right after connecting. A real Desktop
/// answers on loopback in milliseconds; a stale port that now belongs to
/// another local service must not stall the MCP request.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(1500);
/// Overall deadline for probing all published discovery candidates. The first
/// candidate that completes the handshake wins; slow/stale probes are ignored
/// instead of delaying the tool call past client request timeouts.
const PROBE_DEADLINE: Duration = Duration::from_millis(1500);
/// Default per-request timeout when the caller does not specify `timeout_ms`.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Bounds for the client-side per-request timeout derived from `timeout_ms`.
const MIN_REQUEST_TIMEOUT_MS: u64 = 1;
const MAX_REQUEST_TIMEOUT_MS: u64 = 300_000;
/// Timeout for best-effort adapter audit forwarding.
const AUDIT_TIMEOUT: Duration = Duration::from_secs(5);

/// One published Desktop AppHost instance.
#[derive(Clone, PartialEq, Eq)]
pub struct AttachedInstance {
    pub instance_id: String,
    pub app: String,
    pub version: String,
    pub pid: i64,
    pub addr: String,
    /// Default editor token (legacy `token` field; kept for compatibility).
    pub token: String,
    /// Capability tokens keyed by profile name (`viewer`, `editor`, `exporter`, `admin`).
    pub profile_tokens: BTreeMap<String, String>,
    pub created_at_ms: i64,
    pub discovery_path: PathBuf,
}

impl std::fmt::Debug for AttachedInstance {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AttachedInstance")
            .field("instance_id", &self.instance_id)
            .field("app", &self.app)
            .field("version", &self.version)
            .field("pid", &self.pid)
            .field("addr", &self.addr)
            .field("token", &"<redacted>")
            .field("profile_tokens", &"<redacted>")
            .field("created_at_ms", &self.created_at_ms)
            .field("discovery_path", &self.discovery_path)
            .finish()
    }
}

impl AttachedInstance {
    fn token_for_profile(&self, profile: &str) -> Option<&str> {
        self.profile_tokens.get(profile).map(String::as_str)
    }
}

fn get_str<'a>(value: &'a JsonValue, key: &str) -> Option<&'a str> {
    value.get(key).and_then(JsonValue::as_str)
}

fn valid_token(token: &str) -> bool {
    (32..=512).contains(&token.len())
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn parse_instance(value: &JsonValue, path: &Path) -> Result<AttachedInstance, String> {
    let protocol = get_str(value, "protocol").unwrap_or("");
    if protocol != ATTACH_PROTOCOL {
        return Err(format!(
            "Unsupported attached AppHost protocol {protocol:?}; expected {ATTACH_PROTOCOL}"
        ));
    }
    let instance_id = get_str(value, "instance_id")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Discovery file is missing instance_id".to_string())?
        .to_string();
    let addr = get_str(value, "addr")
        .filter(|addr| !addr.is_empty())
        .ok_or_else(|| "Discovery file is missing addr".to_string())?
        .to_string();
    let token = get_str(value, "token")
        .filter(|token| valid_token(token))
        .ok_or_else(|| "Discovery file is missing a valid token".to_string())?
        .to_string();
    let mut profile_tokens = BTreeMap::new();
    if let Some(raw_tokens) = value.get("tokens").filter(|value| !value.is_null()) {
        let Some(tokens) = raw_tokens.as_object() else {
            return Err("Discovery file tokens must be an object".into());
        };
        for (profile, raw_token) in tokens {
            if !matches!(profile.as_str(), "viewer" | "editor" | "exporter" | "admin") {
                return Err(format!(
                    "Discovery file contains unknown capability profile {profile:?}"
                ));
            }
            let Some(profile_token) = raw_token.as_str().filter(|token| valid_token(token)) else {
                return Err(format!(
                    "Discovery file capability profile {profile:?} has an invalid token"
                ));
            };
            profile_tokens.insert(profile.clone(), profile_token.to_string());
        }
    }
    if !profile_tokens.contains_key("editor") {
        // Legacy discovery files (and simple mocks) publish only the editor token.
        profile_tokens.insert("editor".to_string(), token.clone());
    }
    let parsed_addr: SocketAddr = addr
        .parse()
        .map_err(|_| format!("Discovery file has invalid addr {addr:?}"))?;
    if !parsed_addr.ip().is_loopback() {
        return Err(format!(
            "Attached AppHost address {addr:?} is not a loopback address"
        ));
    }
    Ok(AttachedInstance {
        instance_id,
        app: get_str(value, "app").unwrap_or("pixora-desktop").to_string(),
        version: get_str(value, "version").unwrap_or("0.0.0").to_string(),
        pid: value.get("pid").and_then(JsonValue::as_i64).unwrap_or(0),
        addr,
        token,
        profile_tokens,
        created_at_ms: value
            .get("created_at_ms")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0),
        discovery_path: path.to_path_buf(),
    })
}

/// Returns the discovery directory (env override or the default temp path).
pub fn instance_dir() -> PathBuf {
    std::env::var_os(INSTANCE_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop").join("instances"))
}

fn read_instance_file(path: &Path) -> Result<AttachedInstance, String> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        verify_private_dir(parent).map_err(|error| {
            format!(
                "Cannot read discovery file {}: parent directory is not private: {error}",
                path.display()
            )
        })?;
    }
    let bytes = read_private_file(path, MAX_DISCOVERY_BYTES)
        .map_err(|error| format!("Cannot read discovery file {}: {error}", path.display()))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| format!("Discovery file {} is not valid UTF-8", path.display()))?;
    let value = JsonValue::parse(text)
        .map_err(|error| format!("Discovery file {} is not valid JSON: {error:?}", path.display()))?;
    if value.as_object().is_none() {
        return Err(format!(
            "Discovery file {} must contain a JSON object",
            path.display()
        ));
    }
    parse_instance(&value, path)
}

fn list_instances() -> Result<Vec<AttachedInstance>, String> {
    let dir = instance_dir();
    match fs::symlink_metadata(&dir) {
        Ok(_) => verify_private_dir(&dir).map_err(|error| {
            format!(
                "Discovery directory {} is not private to the current user: {error}",
                dir.display()
            )
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "Cannot inspect discovery directory {}: {error}",
                dir.display()
            ))
        }
    }
    let entries = fs::read_dir(&dir)
        .map_err(|error| format!("Cannot read discovery directory {}: {error}", dir.display()))?;
    let mut instances: Vec<AttachedInstance> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .filter_map(|path| read_instance_file(&path).ok())
        .collect();
    instances.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.instance_id.cmp(&b.instance_id))
    });
    Ok(instances)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AttachTarget {
    Auto,
    Path(PathBuf),
    InstanceId(String),
}

impl AttachTarget {
    fn parse(reference: &str) -> Result<Self, String> {
        let reference = reference.trim();
        if reference.is_empty() {
            return Err("--attach requires a non-empty instance reference".into());
        }
        if reference == "auto" || reference == "latest" {
            return Ok(Self::Auto);
        }
        let direct = Path::new(reference);
        let looks_like_path = reference.contains('/')
            || reference.contains('\\')
            || reference.ends_with(".json")
            || direct.is_absolute();
        if looks_like_path {
            Ok(Self::Path(PathBuf::from(reference)))
        } else {
            Ok(Self::InstanceId(reference.to_string()))
        }
    }
}

fn resolve_target(target: &AttachTarget) -> Result<Vec<AttachedInstance>, String> {
    match target {
        AttachTarget::Auto => {
            let all = list_instances()?;
            if all.is_empty() {
                return Err(format!(
                    "No Pixora Desktop instance is published in {}; start pixora-desktop (attached RPC is enabled by default)",
                    instance_dir().display()
                ));
            }
            Ok(all)
        }
        AttachTarget::Path(path) => Ok(vec![read_instance_file(path)?]),
        AttachTarget::InstanceId(id) => {
            let candidate = instance_dir().join(format!("{id}.json"));
            if candidate.is_file() {
                return Ok(vec![read_instance_file(&candidate)?]);
            }
            let matches: Vec<AttachedInstance> = list_instances()?
                .into_iter()
                .filter(|instance| instance.instance_id == *id)
                .collect();
            if matches.is_empty() {
                return Err(format!(
                    "No Pixora Desktop instance '{id}' was found in {}; start pixora-desktop or pass an instance id/path (or 'auto' to follow Desktop restarts)",
                    instance_dir().display()
                ));
            }
            Ok(matches)
        }
    }
}

/// Resolves `--attach <reference>`:
/// * `auto` / `latest` — all published instances, newest first;
/// * a path to a discovery file;
/// * an instance id published in the discovery directory.
pub fn resolve_instances(reference: &str) -> Result<Vec<AttachedInstance>, String> {
    let target = AttachTarget::parse(reference)?;
    resolve_target(&target)
}

fn system_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn principal_json(principal: &Principal) -> JsonValue {
    JsonValue::object([
        ("id", principal.id.clone().into()),
        ("kind", principal.kind.as_str().into()),
        (
            "display_name",
            principal
                .display_name
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        (
            "scopes",
            JsonValue::array(
                principal
                    .scopes
                    .iter()
                    .map(|scope_name| JsonValue::String(scope_name.clone())),
            ),
        ),
    ])
}

fn options_json(options: &CallOptions) -> JsonValue {
    let opt_string = |value: &Option<String>| value.clone().map_or(JsonValue::Null, JsonValue::String);
    let mut obj = JsonValue::object([
        ("principal", principal_json(&options.principal)),
        (
            "origin",
            JsonValue::object([
                ("agent", opt_string(&options.origin.agent)),
                ("task_id", opt_string(&options.origin.task_id)),
                ("correlation_id", opt_string(&options.origin.correlation_id)),
            ]),
        ),
    ]);
    if let Some(tx) = &options.transaction_id {
        obj.insert("transaction_id", JsonValue::String(tx.as_str().to_string()));
    }
    if let Some(revision) = options.expected_revision {
        obj.insert("expected_revision", JsonValue::from(revision as i64));
    }
    if let Some(key) = &options.idempotency_key {
        obj.insert("idempotency_key", JsonValue::String(key.clone()));
    }
    if let Some(context_id) = &options.context_id {
        obj.insert("context_id", JsonValue::String(context_id.as_str().to_string()));
    }
    if let Some(timeout) = options.timeout_ms {
        obj.insert("timeout_ms", JsonValue::from(timeout as i64));
    }
    obj
}

fn envelope_error(
    code: &str,
    message: impl Into<String>,
    retryable: bool,
    details: Option<JsonValue>,
) -> JsonValue {
    let mut error = JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.into().into()),
        ("retryable", retryable.into()),
    ]);
    if let Some(details) = details {
        error.insert("details", details);
    }
    JsonValue::object([("ok", false.into()), ("error", error)])
}

// Keep the historical local error builder for adapter-internal failures.
fn envelope_error_basic(code: &str, message: impl Into<String>, retryable: bool) -> JsonValue {
    envelope_error(code, message, retryable, None)
}

enum RequestFailure {
    Transport(String),
    Timeout {
        elapsed_ms: u64,
    },
    Protocol(String),
    Host {
        code: String,
        message: String,
        retryable: bool,
        retry_after_ms: Option<u64>,
        close_connection: bool,
    },
}

impl RequestFailure {
    fn describe(&self) -> String {
        match self {
            RequestFailure::Transport(message) | RequestFailure::Protocol(message) => message.clone(),
            RequestFailure::Timeout { elapsed_ms } => {
                format!("attached request timed out after {elapsed_ms} ms")
            }
            RequestFailure::Host { code, message, .. } => format!("{code}: {message}"),
        }
    }

    fn closes_connection(&self) -> bool {
        match self {
            RequestFailure::Transport(_) | RequestFailure::Timeout { .. } | RequestFailure::Protocol(_) => {
                true
            }
            RequestFailure::Host {
                code,
                close_connection,
                ..
            } => *close_connection || matches!(code.as_str(), "UNAUTHORIZED" | "PERMISSION_DENIED"),
        }
    }
}

fn request_timeout(options: &CallOptions) -> Duration {
    match options.timeout_ms {
        Some(ms) => Duration::from_millis(ms.clamp(MIN_REQUEST_TIMEOUT_MS, MAX_REQUEST_TIMEOUT_MS)),
        None => DEFAULT_REQUEST_TIMEOUT,
    }
}

struct Connection {
    instance: AttachedInstance,
    token: String,
    reader: BufReader<TcpStream>,
    next_id: u64,
    last_server_time_ms: u64,
}

impl Connection {
    fn connect(instance: AttachedInstance, capability_profile: &str) -> Result<Self, String> {
        let token = instance
            .token_for_profile(capability_profile)
            .ok_or_else(|| {
                format!(
                    "Pixora Desktop instance '{}' does not publish capability profile '{}'",
                    instance.instance_id, capability_profile
                )
            })?
            .to_string();
        let addr: SocketAddr = instance
            .addr
            .parse()
            .map_err(|_| format!("Invalid attached AppHost address {:?}", instance.addr))?;
        if !addr.ip().is_loopback() {
            return Err(format!(
                "Attached AppHost address {} is not loopback",
                instance.addr
            ));
        }
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|error| {
            format!(
                "Cannot connect to Pixora Desktop instance '{}' at {}: {error}",
                instance.instance_id, instance.addr
            )
        })?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(DEFAULT_REQUEST_TIMEOUT));
        let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
        let reader = BufReader::new(stream);
        let mut connection = Self {
            instance,
            token,
            reader,
            next_id: 1,
            last_server_time_ms: 0,
        };
        // Handshake: validates the token and learns the host clock.
        connection
            .request_raw("now", None, None, None, HANDSHAKE_TIMEOUT)
            .map_err(|error| format!("Attached AppHost handshake failed: {}", error.describe()))?;
        Ok(connection)
    }

    fn read_response_line(&mut self) -> Result<String, RequestFailure> {
        let mut line = Vec::new();
        let read = {
            let mut limited = (&mut self.reader).take((MAX_RESPONSE_LINE_BYTES + 1) as u64);
            limited.read_until(b'\n', &mut line)
        };
        if let Err(error) = read {
            return if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) {
                Err(RequestFailure::Timeout { elapsed_ms: 0 })
            } else {
                Err(RequestFailure::Transport(format!("attached read error: {error}")))
            };
        }
        if line.len() > MAX_RESPONSE_LINE_BYTES {
            return Err(RequestFailure::Protocol(
                "attached response exceeds the maximum line size".into(),
            ));
        }
        if line.is_empty() {
            return Err(RequestFailure::Transport(
                "attached AppHost closed the connection".into(),
            ));
        }
        String::from_utf8(line)
            .map_err(|_| RequestFailure::Protocol("attached response is not valid UTF-8".into()))
    }

    fn send_request(
        &mut self,
        request: JsonValue,
        expected_id: u64,
        timeout: Duration,
    ) -> Result<JsonValue, RequestFailure> {
        let started = Instant::now();
        let timeout = timeout.max(Duration::from_millis(1));
        let _ = self.reader.get_ref().set_write_timeout(Some(timeout));
        let _ = self.reader.get_ref().set_read_timeout(Some(timeout));
        let mut text = request.to_json_string();
        text.push('\n');
        self.reader
            .get_mut()
            .write_all(text.as_bytes())
            .and_then(|_| self.reader.get_mut().flush())
            .map_err(|error| {
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) {
                    RequestFailure::Timeout {
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    }
                } else {
                    RequestFailure::Transport(format!("attached write error: {error}"))
                }
            })?;
        let line = self.read_response_line().map_err(|failure| match failure {
            RequestFailure::Timeout { .. } => RequestFailure::Timeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
            },
            other => other,
        })?;
        let response = JsonValue::parse(line.trim()).map_err(|error| {
            RequestFailure::Protocol(format!("attached response is not valid JSON: {error:?}"))
        })?;
        if response.as_object().is_none() {
            return Err(RequestFailure::Protocol(
                "attached response must be a JSON object".into(),
            ));
        }
        if let Some(server_time) = response.get("server_time_ms").and_then(JsonValue::as_i64) {
            if server_time >= 0 {
                self.last_server_time_ms = server_time as u64;
            }
        }
        let response_id = response.get("id").cloned().unwrap_or(JsonValue::Null);
        let expected_json = JsonValue::from(expected_id as i64);
        let ok = response.get("ok").and_then(JsonValue::as_bool);
        // The only accepted id-less error is the server's immediate
        // connection-limit busy reply, which explicitly closes the connection.
        let immediate_busy = ok == Some(false)
            && response_id.is_null()
            && response.get("close").and_then(JsonValue::as_bool) == Some(true)
            && response.get("error").and_then(|error| get_str(error, "code")) == Some("SERVER_BUSY");
        if response_id != expected_json && !immediate_busy {
            return Err(RequestFailure::Protocol(format!(
                "attached response id {response_id:?} does not match request id {expected_id}"
            )));
        }
        if ok == Some(true) {
            return Ok(response);
        }
        let error_obj = response.get("error").cloned().unwrap_or(JsonValue::Null);
        if error_obj.as_object().is_none() {
            return Err(RequestFailure::Protocol(
                "attached error response is missing error object".into(),
            ));
        }
        let code = get_str(&error_obj, "code")
            .filter(|code| !code.is_empty())
            .ok_or_else(|| RequestFailure::Protocol("attached error response is missing error.code".into()))?
            .to_string();
        let message = get_str(&error_obj, "message")
            .unwrap_or("Attached AppHost rejected the request")
            .to_string();
        let retryable = error_obj
            .get("retryable")
            .and_then(JsonValue::as_bool)
            .unwrap_or(matches!(
                code.as_str(),
                "SERVER_BUSY" | "REQUEST_TIMEOUT" | "UNAUTHORIZED"
            ));
        let retry_after_ms = error_obj
            .get("retry_after_ms")
            .and_then(JsonValue::as_i64)
            .filter(|ms| *ms >= 0)
            .map(|ms| ms as u64);
        let close_connection = response
            .get("close")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
            || matches!(code.as_str(), "UNAUTHORIZED" | "PERMISSION_DENIED");
        Err(RequestFailure::Host {
            code,
            message,
            retryable,
            retry_after_ms,
            close_connection,
        })
    }

    fn request_raw(
        &mut self,
        action: &str,
        operation: Option<&str>,
        params: Option<&JsonValue>,
        options: Option<&CallOptions>,
        timeout: Duration,
    ) -> Result<JsonValue, RequestFailure> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut obj = JsonValue::object([
            ("id", (id as i64).into()),
            ("token", self.token.clone().into()),
            ("action", action.to_string().into()),
        ]);
        if let Some(operation) = operation {
            obj.insert("operation", JsonValue::String(operation.to_string()));
            obj.insert("params", params.cloned().unwrap_or_else(JsonValue::empty_object));
            if let Some(options) = options {
                obj.insert("options", options_json(options));
            }
        }
        self.send_request(obj, id, timeout)
    }

    fn request_audit(&mut self, event: &JsonValue, timeout: Duration) -> Result<JsonValue, RequestFailure> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let obj = JsonValue::object([
            ("id", (id as i64).into()),
            ("token", self.token.clone().into()),
            ("action", "audit".into()),
            ("event", event.clone()),
        ]);
        self.send_request(obj, id, timeout)
    }
}

/// Connects to discovery candidates in parallel (newest first); returns the
/// first one that answers the handshake without waiting for slower probes.
/// Stale/unreachable files are skipped and the whole probe is bounded by
/// `PROBE_DEADLINE` so an MCP request never blocks on stale local ports.
fn connect_first(candidates: &[AttachedInstance], capability_profile: &str) -> Result<Connection, String> {
    if candidates.is_empty() {
        return Err("No Pixora Desktop discovery candidates were provided".into());
    }
    let capped = &candidates[..candidates.len().min(MAX_PROBE_CANDIDATES)];
    if capped.len() == 1 {
        return Connection::connect(capped[0].clone(), capability_profile);
    }
    let (tx, rx) = mpsc::channel::<Result<Connection, String>>();
    let mut probes = 0usize;
    let mut first_error: Option<String> = None;
    for instance in capped.iter().cloned() {
        let sender = tx.clone();
        let profile = capability_profile.to_string();
        match std::thread::Builder::new()
            .name("pixora-attach-probe".into())
            .spawn(move || {
                let _ = sender.send(Connection::connect(instance, &profile));
            }) {
            Ok(_handle) => probes += 1,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(format!("Failed to spawn attach probe thread: {error}"));
                }
            }
        }
    }
    drop(tx);
    let deadline = Instant::now() + PROBE_DEADLINE;
    let mut remaining = probes;
    while remaining > 0 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(Ok(connection)) => return Ok(connection),
            Ok(Err(error)) => {
                remaining -= 1;
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let newest = &capped[0];
    Err(format!(
        "No reachable Pixora Desktop instance among {} published candidate(s) in {} (newest '{}' at {}): {}",
        capped.len(),
        instance_dir().display(),
        newest.instance_id,
        newest.addr,
        first_error
            .unwrap_or_else(|| { format!("no candidate answered within {} ms", PROBE_DEADLINE.as_millis()) })
    ))
}

/// Connected client for a running Desktop AppHost, with lazy discovery and
/// automatic reconnect support.
fn normalize_capability_profile(profile: &str) -> Result<&'static str, String> {
    match profile {
        "artist" | "editor" => Ok("editor"),
        "viewer" => Ok("viewer"),
        "exporter" => Ok("exporter"),
        "admin" => Ok("admin"),
        other => Err(format!(
            "Unknown attached capability profile {other:?}; expected viewer, editor, exporter or admin"
        )),
    }
}

pub struct AttachedClient {
    reference: String,
    target: AttachTarget,
    capability_profile: &'static str,
    connection: Option<Connection>,
    last_instance_id: Option<String>,
    last_error: Option<String>,
}

impl AttachedClient {
    /// Connects eagerly to a published Desktop instance (`auto`, instance id
    /// or discovery path). Fails when the reference is invalid or unreachable.
    pub fn connect(reference: &str) -> Result<Self, String> {
        Self::connect_with_profile(reference, "editor")
    }

    /// Connects eagerly using the capability token for `profile`.
    pub fn connect_with_profile(reference: &str, profile: &str) -> Result<Self, String> {
        let reference = reference.trim();
        let target = AttachTarget::parse(reference)?;
        let capability_profile = normalize_capability_profile(profile)?;
        let candidates = resolve_target(&target)?;
        let connection = connect_first(&candidates, capability_profile)?;
        let last_instance_id = Some(connection.instance.instance_id.clone());
        Ok(Self {
            reference: reference.to_string(),
            target,
            capability_profile,
            connection: Some(connection),
            last_instance_id,
            last_error: None,
        })
    }

    /// Creates a lazy attached client: tries to connect once at startup but
    /// never fails when Desktop is not running yet. Every tool call retries
    /// discovery/reconnect automatically.
    pub fn lazy(reference: &str) -> Result<Self, String> {
        Self::lazy_with_profile(reference, "editor")
    }

    /// Creates a lazy attached client bound to the capability profile token.
    pub fn lazy_with_profile(reference: &str, profile: &str) -> Result<Self, String> {
        let reference = reference.trim();
        let target = AttachTarget::parse(reference)?;
        let capability_profile = normalize_capability_profile(profile)?;
        let mut client = Self {
            reference: reference.to_string(),
            target,
            capability_profile,
            connection: None,
            last_instance_id: None,
            last_error: None,
        };
        let _ = client.try_connect();
        Ok(client)
    }

    /// Original `--attach` reference (without credentials).
    pub fn reference(&self) -> &str {
        &self.reference
    }

    /// Whether a Desktop AppHost connection is currently open.
    pub fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    /// Metadata of the connected Desktop instance, if connected (never log the token).
    pub fn instance(&self) -> Option<&AttachedInstance> {
        self.connection.as_ref().map(|connection| &connection.instance)
    }

    /// Last attach/connection error (safe to log; never contains the token).
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn try_connect(&mut self) -> Result<(), String> {
        match resolve_target(&self.target)
            .and_then(|candidates| connect_first(&candidates, self.capability_profile))
        {
            Ok(connection) => {
                self.last_instance_id = Some(connection.instance.instance_id.clone());
                self.connection = Some(connection);
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                self.last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn details(
        &self,
        operation: &str,
        reason: &str,
        retryable: bool,
        instance_id: Option<String>,
    ) -> JsonValue {
        let hint = match reason {
            "connection_lost" | "attached_auth_failed" | "request_timeout" | "protocol_error" => {
                "The operation may or may not have been applied. Verify state (get_document_info, get_document_preview) before retrying a mutation; this MCP server reconnects automatically on the next tool call."
            }
            "desktop_unavailable" => {
                "Start Pixora Desktop (pixora-desktop-native or pixora-desktop) and retry the same tool call; this MCP server stays running and reconnects automatically. Use --attach auto to follow Desktop restarts, or --headless --workspace <dir> to work without Desktop."
            }
            "server_busy" => {
                "Pixora Desktop is temporarily busy; wait retry_after_ms and retry the same tool call. The MCP server reconnects automatically if the connection was closed."
            }
            "queue_timeout" => {
                "The request expired in the Desktop queue before it was executed; wait retry_after_ms and retry the same tool call. The connection stays open."
            }
            "host_retryable" => {
                "Pixora Desktop rejected the request temporarily; wait retry_after_ms (if provided) and retry the same tool call."
            }
            _ => "Check the tool arguments or Desktop state and retry.",
        };
        JsonValue::object([
            ("operation", operation.to_string().into()),
            ("reason", reason.to_string().into()),
            ("attach_reference", self.reference.clone().into()),
            (
                "instance_id",
                instance_id.map_or(JsonValue::Null, JsonValue::String),
            ),
            (
                "discovery_dir",
                instance_dir().to_string_lossy().into_owned().into(),
            ),
            ("retryable", retryable.into()),
            ("hint", hint.to_string().into()),
        ])
    }

    fn retry_details(
        &self,
        operation: &str,
        reason: &str,
        instance_id: Option<String>,
        retry_after_ms: Option<u64>,
    ) -> JsonValue {
        let mut details = self.details(operation, reason, true, instance_id);
        if let Some(ms) = retry_after_ms {
            details.insert("retry_after_ms", ms.min(i64::MAX as u64) as i64);
        }
        details
    }

    fn unavailable_envelope(
        &self,
        operation: &str,
        reason: &str,
        message: &str,
        instance_id: Option<String>,
    ) -> JsonValue {
        let text = match reason {
            "connection_lost" => format!(
                "Lost connection to Pixora Desktop while executing {operation}: {message}. The operation may or may not have been applied; verify state before retrying a mutation. The MCP server reconnects automatically on the next tool call."
            ),
            "request_timeout" => format!(
                "Timed out waiting for Pixora Desktop while executing {operation}: {message}. The operation may or may not have been applied; verify state before retrying a mutation. The MCP server reconnects automatically on the next tool call."
            ),
            "protocol_error" => format!(
                "Received an invalid response from Pixora Desktop while executing {operation}: {message}. The connection was closed and the operation may or may not have been applied; verify state before retrying a mutation. The MCP server reconnects automatically on the next tool call."
            ),
            _ => format!(
                "Pixora Desktop is not running or not reachable for {operation}: {message}. Start Pixora Desktop and retry the same tool call; the MCP server reconnects automatically."
            ),
        };
        envelope_error(
            ATTACHED_UNAVAILABLE,
            text,
            true,
            Some(self.details(operation, reason, true, instance_id)),
        )
    }

    fn drop_connection(&mut self) -> Option<String> {
        let instance_id = self
            .connection
            .take()
            .map(|connection| connection.instance.instance_id);
        if let Some(id) = &instance_id {
            self.last_instance_id = Some(id.clone());
        }
        instance_id
    }

    /// Host clock in epoch milliseconds. When Desktop is unreachable the local
    /// system clock is used so rate-limit windows keep advancing.
    pub(crate) fn now_ms(&mut self) -> u64 {
        if self.connection.is_none() {
            return system_time_ms();
        }
        let result = {
            let connection = self.connection.as_mut().expect("connection checked");
            connection
                .request_raw("now", None, None, None, HANDSHAKE_TIMEOUT)
                .map(|_| connection.last_server_time_ms)
        };
        match result {
            Ok(now) => now,
            Err(failure) => {
                if failure.closes_connection() {
                    let _ = self.drop_connection();
                }
                self.last_error = Some(failure.describe());
                system_time_ms()
            }
        }
    }

    /// Best-effort forwarding of an adapter security audit event to the
    /// attached AppHost. No-op while disconnected; drops a dead connection.
    pub(crate) fn record_audit_event(&mut self, event: &JsonValue) -> Result<(), String> {
        let result = {
            let Some(connection) = self.connection.as_mut() else {
                return Ok(());
            };
            connection.request_audit(event, AUDIT_TIMEOUT)
        };
        match result {
            Ok(_) => Ok(()),
            Err(failure) => {
                if failure.closes_connection() {
                    let _ = self.drop_connection();
                }
                let detail = failure.describe();
                self.last_error = Some(detail.clone());
                Err(detail)
            }
        }
    }

    /// Forwards one Application API operation to the attached AppHost.
    pub(crate) fn execute(&mut self, operation: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
        if self.connection.is_none() {
            if let Err(error) = self.try_connect() {
                let instance_id = self.last_instance_id.clone();
                return self.unavailable_envelope(operation, "desktop_unavailable", &error, instance_id);
            }
        }
        let timeout = request_timeout(options);
        let result = {
            let connection = self.connection.as_mut().expect("connection established");
            connection.request_raw("execute", Some(operation), Some(&params), Some(options), timeout)
        };
        match result {
            Ok(response) => response.get("result").cloned().unwrap_or_else(|| {
                envelope_error_basic("INTERNAL_ERROR", "Attached response has no result", false)
            }),
            Err(failure) => {
                let instance_id = if failure.closes_connection() {
                    self.drop_connection()
                } else {
                    self.last_instance_id.clone()
                };
                match failure {
                    RequestFailure::Transport(message) => {
                        self.last_error = Some(message.clone());
                        self.unavailable_envelope(operation, "connection_lost", &message, instance_id)
                    }
                    RequestFailure::Timeout { elapsed_ms } => {
                        let message = format!("no response within {elapsed_ms} ms");
                        self.last_error = Some(message.clone());
                        self.unavailable_envelope(operation, "request_timeout", &message, instance_id)
                    }
                    RequestFailure::Protocol(message) => {
                        self.last_error = Some(message.clone());
                        self.unavailable_envelope(operation, "protocol_error", &message, instance_id)
                    }
                    RequestFailure::Host {
                        code,
                        message,
                        retryable,
                        retry_after_ms,
                        close_connection: _,
                    } => {
                        self.last_error = Some(format!("{code}: {message}"));
                        if code == "UNAUTHORIZED" {
                            envelope_error(
                                &code,
                                format!(
                                    "Attached Pixora Desktop rejected {operation}: {message}. Retry to reconnect; if the problem persists, restart Pixora Desktop and retry."
                                ),
                                true,
                                Some(self.details(operation, "attached_auth_failed", true, instance_id)),
                            )
                        } else if retryable || matches!(code.as_str(), "SERVER_BUSY" | "REQUEST_TIMEOUT") {
                            let reason = match code.as_str() {
                                "SERVER_BUSY" => "server_busy",
                                "REQUEST_TIMEOUT" => "queue_timeout",
                                _ => "host_retryable",
                            };
                            envelope_error(
                                &code,
                                format!(
                                    "Attached Pixora Desktop is temporarily unavailable for {operation}: {message}"
                                ),
                                true,
                                Some(self.retry_details(operation, reason, instance_id, retry_after_ms)),
                            )
                        } else {
                            envelope_error(
                                &code,
                                format!("Attached Pixora Desktop rejected {operation}: {message}"),
                                false,
                                Some(self.details(operation, "host_rejected", false, instance_id)),
                            )
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    struct TestDiscovery {
        path: PathBuf,
        dir: PathBuf,
    }

    impl Drop for TestDiscovery {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
        JsonValue::object(pairs)
    }

    fn at<'a>(value: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
        let mut current = value;
        for part in path.split('.') {
            current = if let Some(map) = current.as_object() {
                map.get(part)
            } else if let Some(items) = current.as_array() {
                part.parse::<usize>().ok().and_then(|index| items.get(index))
            } else {
                None
            }?;
        }
        Some(current)
    }

    fn s<'a>(value: &'a JsonValue, path: &str) -> &'a str {
        at(value, path)
            .and_then(JsonValue::as_str)
            .unwrap_or_else(|| panic!("'{path}' is not a string in {}", value.to_json_string()))
    }

    fn b(value: &JsonValue, path: &str) -> bool {
        at(value, path)
            .and_then(JsonValue::as_bool)
            .unwrap_or_else(|| panic!("'{path}' is not a bool in {}", value.to_json_string()))
    }

    fn n(value: &JsonValue, path: &str) -> i64 {
        at(value, path)
            .and_then(JsonValue::as_i64)
            .unwrap_or_else(|| panic!("'{path}' is not an integer in {}", value.to_json_string()))
    }

    enum MockReply {
        Json(JsonValue),
        Raw(String),
        JsonAfter(Duration, JsonValue),
        Close,
    }

    type MockHandler = Arc<Mutex<Box<dyn FnMut(&JsonValue) -> MockReply + Send>>>;

    struct MockServer {
        addr: String,
        token: String,
        connections: Arc<AtomicUsize>,
        requests: Arc<Mutex<Vec<JsonValue>>>,
        stop: Arc<AtomicBool>,
        streams: Arc<Mutex<Vec<TcpStream>>>,
        thread: Option<JoinHandle<()>>,
    }

    impl MockServer {
        fn start<F>(token: &str, handler: F) -> Self
        where
            F: FnMut(&JsonValue) -> MockReply + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock host");
            listener.set_nonblocking(true).expect("nonblocking mock");
            let addr = listener.local_addr().expect("mock addr").to_string();
            let token = token.to_string();
            let connections = Arc::new(AtomicUsize::new(0));
            let requests = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let streams = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
            let handler: MockHandler = Arc::new(Mutex::new(Box::new(handler)));
            let accept = {
                let token = token.clone();
                let connections = Arc::clone(&connections);
                let requests = Arc::clone(&requests);
                let stop = Arc::clone(&stop);
                let streams = Arc::clone(&streams);
                thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_nodelay(true);
                                connections.fetch_add(1, Ordering::SeqCst);
                                if let Ok(clone) = stream.try_clone() {
                                    streams
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                                        .push(clone);
                                }
                                let token = token.clone();
                                let requests = Arc::clone(&requests);
                                let stop = Arc::clone(&stop);
                                let handler = Arc::clone(&handler);
                                thread::spawn(move || {
                                    handle_mock_connection(stream, token, requests, handler, stop);
                                });
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(5));
                            }
                            Err(_) => break,
                        }
                    }
                })
            };
            Self {
                addr,
                token,
                connections,
                requests,
                stop,
                streams,
                thread: Some(accept),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Ok(streams) = self.streams.lock() {
                for stream in streams.iter() {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    fn write_mock_line(writer: &mut TcpStream, line: &str) {
        let mut out = line.to_string();
        out.push('\n');
        let _ = writer.write_all(out.as_bytes()).and_then(|_| writer.flush());
    }

    fn handle_mock_connection(
        stream: TcpStream,
        token: String,
        requests: Arc<Mutex<Vec<JsonValue>>>,
        handler: MockHandler,
        stop: Arc<AtomicBool>,
    ) {
        let read_stream = match stream.try_clone() {
            Ok(stream) => stream,
            Err(_) => return,
        };
        let _ = read_stream.set_read_timeout(Some(Duration::from_millis(50)));
        let mut reader = BufReader::new(read_stream);
        let mut writer = stream;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(request) = JsonValue::parse(trimmed) else {
                break;
            };
            requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.clone());
            let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
            let supplied = get_str(&request, "token").unwrap_or("");
            let action = get_str(&request, "action").unwrap_or("");
            let reply = if supplied != token {
                MockReply::Json(obj(vec![
                    ("id", id),
                    ("ok", false.into()),
                    (
                        "error",
                        obj(vec![
                            ("code", "UNAUTHORIZED".into()),
                            ("message", "bad token".into()),
                        ]),
                    ),
                ]))
            } else if action == "now" {
                MockReply::Json(obj(vec![
                    ("id", id),
                    ("ok", true.into()),
                    ("result", JsonValue::Null),
                    ("server_time_ms", 1_700_000_000_123i64.into()),
                ]))
            } else {
                let mut guard = handler.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard(&request)
            };
            match reply {
                MockReply::Json(value) => {
                    write_mock_line(&mut writer, &value.to_json_string());
                }
                MockReply::Raw(text) => {
                    write_mock_line(&mut writer, &text);
                }
                MockReply::JsonAfter(delay, value) => {
                    thread::sleep(delay);
                    write_mock_line(&mut writer, &value.to_json_string());
                }
                MockReply::Close => {
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    break;
                }
            }
        }
    }

    fn ok_envelope(operation: &str) -> JsonValue {
        obj(vec![
            ("ok", true.into()),
            (
                "data",
                obj(vec![("revision", 7.into()), ("title", operation.into())]),
            ),
            ("meta", obj(vec![])),
        ])
    }

    fn ok_response(id: JsonValue, operation: &str) -> JsonValue {
        obj(vec![
            ("id", id),
            ("ok", true.into()),
            ("result", ok_envelope(operation)),
            ("server_time_ms", 1_700_000_000_456i64.into()),
        ])
    }

    fn host_error_response(
        id: JsonValue,
        code: &str,
        message: &str,
        retryable: bool,
        retry_after_ms: Option<i64>,
        close: bool,
    ) -> JsonValue {
        let mut error = obj(vec![
            ("code", code.into()),
            ("message", message.into()),
            ("retryable", retryable.into()),
        ]);
        if let Some(ms) = retry_after_ms {
            error.insert("retry_after_ms", ms);
        }
        let mut response = obj(vec![("id", id), ("ok", false.into()), ("error", error)]);
        if close {
            response.insert("close", true);
        }
        response
    }

    fn request_id(request: &JsonValue) -> JsonValue {
        request.get("id").cloned().unwrap_or(JsonValue::Null)
    }

    fn request_operation(request: &JsonValue) -> String {
        get_str(request, "operation").unwrap_or("").to_string()
    }

    const TOKEN: &str = "client_test_token_0123456789abcdef0123456789abcdef";

    fn write_discovery(server: &MockServer, name: &str) -> TestDiscovery {
        let dir = std::env::temp_dir().join(format!("pixora-p13-client-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        pixora_platform::ensure_private_dir(&dir).expect("private instances dir");
        let path = dir.join("mock-desktop.json");
        let discovery = obj(vec![
            ("protocol", ATTACH_PROTOCOL.into()),
            ("instance_id", "mock-desktop-1".into()),
            ("app", "pixora-desktop".into()),
            ("version", env!("CARGO_PKG_VERSION").into()),
            ("pid", 4242.into()),
            ("addr", server.addr.clone().into()),
            ("token", server.token.clone().into()),
            ("created_at_ms", 1_700_000_000_000i64.into()),
        ]);
        pixora_platform::write_private_file_atomic(&path, discovery.to_json_string().as_bytes())
            .expect("write private discovery");
        TestDiscovery { path, dir }
    }

    #[test]
    fn client_timeout_drops_connection_and_reconnects() {
        let mut slow_once = true;
        let server = MockServer::start(TOKEN, move |request| {
            let id = request_id(request);
            let operation = request_operation(request);
            let response = ok_response(id, &operation);
            if slow_once && operation == "get_document_info" {
                slow_once = false;
                MockReply::JsonAfter(Duration::from_millis(300), response)
            } else {
                MockReply::Json(response)
            }
        });
        let discovery = write_discovery(&server, "timeout");
        let mut client =
            AttachedClient::connect(discovery.path.to_str().expect("discovery path")).expect("connect");
        let mut options = CallOptions::new(pixora_app::Principal::mcp("agent-1"));
        options.timeout_ms = Some(80);
        let started = Instant::now();
        let failed = client.execute("get_document_info", obj(vec![]), &options);
        assert!(
            started.elapsed() < Duration::from_millis(260),
            "client timeout took too long: {:?}",
            started.elapsed()
        );
        assert_eq!(s(&failed, "error.code"), ATTACHED_UNAVAILABLE);
        assert!(b(&failed, "error.retryable"));
        assert_eq!(s(&failed, "error.details.reason"), "request_timeout");
        assert!(
            !client.is_connected(),
            "timed-out connection must be dropped to avoid stale responses"
        );
        assert_eq!(server.connections.load(Ordering::SeqCst), 1);

        // The next call reconnects automatically and succeeds.
        options.timeout_ms = None;
        let recovered = client.execute("get_document_info", obj(vec![]), &options);
        assert!(b(&recovered, "ok"), "{}", recovered.to_json_string());
        assert_eq!(s(&recovered, "data.title"), "get_document_info");
        assert!(client.is_connected());
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);
        let requests = server
            .requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert_eq!(
            requests
                .iter()
                .filter(|request| get_str(request, "action") == Some("now"))
                .count(),
            2,
            "reconnect must perform a fresh handshake"
        );
        assert_eq!(
            requests
                .iter()
                .filter(|request| get_str(request, "operation") == Some("get_document_info"))
                .count(),
            2
        );
    }

    #[test]
    fn client_maps_server_close_to_connection_lost_and_reconnects() {
        let mut close_once = true;
        let server = MockServer::start(TOKEN, move |request| {
            if close_once {
                close_once = false;
                MockReply::Close
            } else {
                MockReply::Json(ok_response(request_id(request), &request_operation(request)))
            }
        });
        let discovery = write_discovery(&server, "close");
        let mut client =
            AttachedClient::connect(discovery.path.to_str().expect("discovery path")).expect("connect");
        let options = CallOptions::new(pixora_app::Principal::mcp("agent-1"));
        let failed = client.execute("get_document_info", obj(vec![]), &options);
        assert_eq!(s(&failed, "error.code"), ATTACHED_UNAVAILABLE);
        assert!(b(&failed, "error.retryable"));
        assert_eq!(s(&failed, "error.details.reason"), "connection_lost");
        assert!(!client.is_connected());

        let recovered = client.execute("get_document_info", obj(vec![]), &options);
        assert!(b(&recovered, "ok"), "{}", recovered.to_json_string());
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn client_rejects_mismatched_response_ids_and_drops_connection() {
        let mut mismatch_once = true;
        let server = MockServer::start(TOKEN, move |request| {
            let id = request_id(request);
            let operation = request_operation(request);
            if mismatch_once {
                mismatch_once = false;
                let wrong_id = JsonValue::from(id.as_i64().unwrap_or(0) + 100);
                MockReply::Json(ok_response(wrong_id, &operation))
            } else {
                MockReply::Json(ok_response(id, &operation))
            }
        });
        let discovery = write_discovery(&server, "id");
        let mut client =
            AttachedClient::connect(discovery.path.to_str().expect("discovery path")).expect("connect");
        let options = CallOptions::new(pixora_app::Principal::mcp("agent-1"));
        let failed = client.execute("get_document_info", obj(vec![]), &options);
        assert_eq!(s(&failed, "error.code"), ATTACHED_UNAVAILABLE);
        assert!(b(&failed, "error.retryable"));
        assert_eq!(s(&failed, "error.details.reason"), "protocol_error");
        assert!(!client.is_connected());

        let recovered = client.execute("get_document_info", obj(vec![]), &options);
        assert!(b(&recovered, "ok"), "{}", recovered.to_json_string());
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn client_maps_malformed_responses_to_protocol_error_and_reconnects() {
        let mut malformed_once = true;
        let server = MockServer::start(TOKEN, move |request| {
            let id = request_id(request);
            let operation = request_operation(request);
            if malformed_once {
                malformed_once = false;
                MockReply::Raw("{not valid json".into())
            } else {
                MockReply::Json(ok_response(id, &operation))
            }
        });
        let discovery = write_discovery(&server, "malformed");
        let mut client =
            AttachedClient::connect(discovery.path.to_str().expect("discovery path")).expect("connect");
        let options = CallOptions::new(pixora_app::Principal::mcp("agent-1"));
        let failed = client.execute("get_document_info", obj(vec![]), &options);
        assert_eq!(s(&failed, "error.code"), ATTACHED_UNAVAILABLE);
        assert!(b(&failed, "error.retryable"));
        assert_eq!(s(&failed, "error.details.reason"), "protocol_error");
        assert!(!client.is_connected());

        let recovered = client.execute("get_document_info", obj(vec![]), &options);
        assert!(b(&recovered, "ok"), "{}", recovered.to_json_string());
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn client_surfaces_retryable_busy_and_reuses_healthy_connection() {
        let mut info_busy_once = true;
        let mut workspace_timeout_once = true;
        let mut close_busy_once = true;
        let mut immediate_busy_once = true;
        let server = MockServer::start(TOKEN, move |request| {
            let id = request_id(request);
            let operation = request_operation(request);
            match operation.as_str() {
                "get_document_info" if info_busy_once => {
                    info_busy_once = false;
                    MockReply::Json(host_error_response(
                        id,
                        "SERVER_BUSY",
                        "in-flight limit reached",
                        true,
                        Some(25),
                        false,
                    ))
                }
                "get_workspace_state" if workspace_timeout_once => {
                    workspace_timeout_once = false;
                    MockReply::Json(host_error_response(
                        id,
                        "REQUEST_TIMEOUT",
                        "queue wait deadline exceeded",
                        true,
                        Some(40),
                        false,
                    ))
                }
                "get_capabilities" if close_busy_once => {
                    close_busy_once = false;
                    MockReply::Json(host_error_response(
                        id,
                        "SERVER_BUSY",
                        "connection limit reached",
                        true,
                        Some(25),
                        true,
                    ))
                }
                "list_roots" if immediate_busy_once => {
                    immediate_busy_once = false;
                    MockReply::Raw(
                        host_error_response(
                            JsonValue::Null,
                            "SERVER_BUSY",
                            "connection limit reached",
                            true,
                            Some(25),
                            true,
                        )
                        .to_json_string(),
                    )
                }
                _ => MockReply::Json(ok_response(id, &operation)),
            }
        });
        let discovery = write_discovery(&server, "busy");
        let mut client =
            AttachedClient::connect(discovery.path.to_str().expect("discovery path")).expect("connect");
        let options = CallOptions::new(pixora_app::Principal::mcp("agent-1"));

        let busy = client.execute("get_document_info", obj(vec![]), &options);
        assert_eq!(s(&busy, "error.code"), "SERVER_BUSY");
        assert!(b(&busy, "error.retryable"));
        assert_eq!(s(&busy, "error.details.reason"), "server_busy");
        assert_eq!(n(&busy, "error.details.retry_after_ms"), 25);
        assert!(
            client.is_connected(),
            "non-closing busy errors must keep the connection open"
        );
        let ok = client.execute("get_document_info", obj(vec![]), &options);
        assert!(b(&ok, "ok"), "{}", ok.to_json_string());

        let timed_out = client.execute("get_workspace_state", obj(vec![]), &options);
        assert_eq!(s(&timed_out, "error.code"), "REQUEST_TIMEOUT");
        assert!(b(&timed_out, "error.retryable"));
        assert_eq!(s(&timed_out, "error.details.reason"), "queue_timeout");
        assert_eq!(n(&timed_out, "error.details.retry_after_ms"), 40);
        assert!(client.is_connected());
        let ok = client.execute("get_workspace_state", obj(vec![]), &options);
        assert!(b(&ok, "ok"), "{}", ok.to_json_string());
        assert_eq!(
            server.connections.load(Ordering::SeqCst),
            1,
            "busy/timeout errors must reuse the same TCP connection"
        );

        // A busy error with close=true (connection limit) drops the connection
        // and reconnects on the next call.
        let closed_busy = client.execute("get_capabilities", obj(vec![]), &options);
        assert_eq!(s(&closed_busy, "error.code"), "SERVER_BUSY");
        assert!(b(&closed_busy, "error.retryable"));
        assert!(!client.is_connected());
        let ok = client.execute("get_capabilities", obj(vec![]), &options);
        assert!(b(&ok, "ok"), "{}", ok.to_json_string());
        assert_eq!(server.connections.load(Ordering::SeqCst), 2);

        // The id-less immediate SERVER_BUSY reply sent before reading the
        // request is recognised as a retryable host error, not as a protocol
        // mismatch, and drops the closed connection.
        let immediate_busy = client.execute("list_roots", obj(vec![]), &options);
        assert_eq!(s(&immediate_busy, "error.code"), "SERVER_BUSY");
        assert!(b(&immediate_busy, "error.retryable"));
        assert_eq!(s(&immediate_busy, "error.details.reason"), "server_busy");
        assert_eq!(n(&immediate_busy, "error.details.retry_after_ms"), 25);
        assert!(!client.is_connected());
        let ok = client.execute("list_roots", obj(vec![]), &options);
        assert!(b(&ok, "ok"), "{}", ok.to_json_string());
        assert_eq!(server.connections.load(Ordering::SeqCst), 3);
    }
}
