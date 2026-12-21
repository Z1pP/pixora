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
//!   loopback connect timeout and skipped.
//!
//! Wire protocol: newline-delimited JSON over loopback TCP.
//! Request:  `{id, token, action:"execute"|"now", operation?, params?, options?}`
//! Response: `{id, ok, result?|error?, server_time_ms}`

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
/// Read/write timeout for regular RPC requests.
const IO_TIMEOUT: Duration = Duration::from_secs(60);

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
    Host { code: String, message: String },
}

impl RequestFailure {
    fn describe(&self) -> String {
        match self {
            RequestFailure::Transport(message) => message.clone(),
            RequestFailure::Host { code, message } => format!("{code}: {message}"),
        }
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
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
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
            .request_raw("now", None, None, None)
            .map_err(|error| format!("Attached AppHost handshake failed: {}", error.describe()))?;
        let _ = connection.reader.get_ref().set_read_timeout(Some(IO_TIMEOUT));
        Ok(connection)
    }

    fn read_response_line(&mut self) -> Result<String, String> {
        let mut line = Vec::new();
        {
            let mut limited = (&mut self.reader).take((MAX_RESPONSE_LINE_BYTES + 1) as u64);
            limited
                .read_until(b'\n', &mut line)
                .map_err(|error| format!("attached read error: {error}"))?;
        }
        if line.len() > MAX_RESPONSE_LINE_BYTES {
            return Err("attached response exceeds the maximum line size".into());
        }
        if line.is_empty() {
            return Err("attached AppHost closed the connection".into());
        }
        String::from_utf8(line).map_err(|_| "attached response is not valid UTF-8".to_string())
    }

    fn send_request(&mut self, request: JsonValue) -> Result<JsonValue, RequestFailure> {
        let mut text = request.to_json_string();
        text.push('\n');
        self.reader
            .get_mut()
            .write_all(text.as_bytes())
            .and_then(|_| self.reader.get_mut().flush())
            .map_err(|error| RequestFailure::Transport(format!("attached write error: {error}")))?;
        let line = self.read_response_line().map_err(RequestFailure::Transport)?;
        let response = JsonValue::parse(line.trim()).map_err(|error| {
            RequestFailure::Transport(format!("attached response is not valid JSON: {error:?}"))
        })?;
        if response.as_object().is_none() {
            return Err(RequestFailure::Transport(
                "attached response must be a JSON object".into(),
            ));
        }
        if let Some(server_time) = response.get("server_time_ms").and_then(JsonValue::as_i64) {
            if server_time >= 0 {
                self.last_server_time_ms = server_time as u64;
            }
        }
        let ok = response.get("ok").and_then(JsonValue::as_bool) == Some(true);
        if ok {
            return Ok(response);
        }
        let error_obj = response.get("error").cloned().unwrap_or(JsonValue::Null);
        let code = get_str(&error_obj, "code")
            .unwrap_or("INTERNAL_ERROR")
            .to_string();
        let message = get_str(&error_obj, "message")
            .unwrap_or("Attached AppHost rejected the request")
            .to_string();
        Err(RequestFailure::Host { code, message })
    }

    fn request_raw(
        &mut self,
        action: &str,
        operation: Option<&str>,
        params: Option<&JsonValue>,
        options: Option<&CallOptions>,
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
        self.send_request(obj)
    }

    fn request_audit(&mut self, event: &JsonValue) -> Result<JsonValue, RequestFailure> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let obj = JsonValue::object([
            ("id", (id as i64).into()),
            ("token", self.token.clone().into()),
            ("action", "audit".into()),
            ("event", event.clone()),
        ]);
        self.send_request(obj)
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
        let hint = if reason == "connection_lost" || reason == "attached_auth_failed" {
            "The operation may or may not have been applied. Verify state (get_document_info, get_document_preview) before retrying a mutation; this MCP server reconnects automatically on the next tool call."
        } else if reason == "desktop_unavailable" {
            "Start Pixora Desktop (pixora-desktop-native or pixora-desktop) and retry the same tool call; this MCP server stays running and reconnects automatically. Use --attach auto to follow Desktop restarts, or --headless --workspace <dir> to work without Desktop."
        } else {
            "Check the tool arguments or Desktop state and retry."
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

    fn unavailable_envelope(
        &self,
        operation: &str,
        reason: &str,
        message: &str,
        instance_id: Option<String>,
    ) -> JsonValue {
        let text = if reason == "connection_lost" {
            format!(
                "Lost connection to Pixora Desktop while executing {operation}: {message}. The operation may or may not have been applied; verify state before retrying a mutation. The MCP server reconnects automatically on the next tool call."
            )
        } else {
            format!(
                "Pixora Desktop is not running or not reachable for {operation}: {message}. Start Pixora Desktop and retry the same tool call; the MCP server reconnects automatically."
            )
        };
        envelope_error(
            ATTACHED_UNAVAILABLE,
            text,
            true,
            Some(self.details(operation, reason, true, instance_id)),
        )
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
                .request_raw("now", None, None, None)
                .map(|_| connection.last_server_time_ms)
        };
        match result {
            Ok(now) => now,
            Err(failure) => {
                if let Some(connection) = self.connection.take() {
                    self.last_instance_id = Some(connection.instance.instance_id);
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
            connection.request_audit(event)
        };
        match result {
            Ok(_) => Ok(()),
            Err(RequestFailure::Transport(message)) => {
                if let Some(connection) = self.connection.take() {
                    self.last_instance_id = Some(connection.instance.instance_id);
                }
                self.last_error = Some(message.clone());
                Err(message)
            }
            Err(RequestFailure::Host { code, message }) => {
                if code == "UNAUTHORIZED" {
                    if let Some(connection) = self.connection.take() {
                        self.last_instance_id = Some(connection.instance.instance_id);
                    }
                }
                let detail = format!("{code}: {message}");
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
        let result = {
            let connection = self.connection.as_mut().expect("connection established");
            connection.request_raw("execute", Some(operation), Some(&params), Some(options))
        };
        match result {
            Ok(response) => response.get("result").cloned().unwrap_or_else(|| {
                envelope_error_basic("INTERNAL_ERROR", "Attached response has no result", false)
            }),
            Err(RequestFailure::Transport(message)) => {
                let instance_id = self
                    .connection
                    .take()
                    .map(|connection| connection.instance.instance_id);
                if let Some(id) = &instance_id {
                    self.last_instance_id = Some(id.clone());
                }
                self.last_error = Some(message.clone());
                self.unavailable_envelope(operation, "connection_lost", &message, instance_id)
            }
            Err(RequestFailure::Host { code, message }) => {
                if code == "UNAUTHORIZED" {
                    if let Some(connection) = self.connection.take() {
                        self.last_instance_id = Some(connection.instance.instance_id);
                    }
                    self.last_error = Some(format!("{code}: {message}"));
                    let instance_id = self.last_instance_id.clone();
                    envelope_error(
                        &code,
                        format!(
                            "Attached Pixora Desktop rejected {operation}: {message}. Retry to reconnect; if the problem persists, restart Pixora Desktop and retry."
                        ),
                        true,
                        Some(self.details(operation, "attached_auth_failed", true, instance_id)),
                    )
                } else {
                    let instance_id = self.last_instance_id.clone();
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
