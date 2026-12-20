//! Attached AppHost client.
//!
//! Connects `pixora-mcp` to a running Pixora Desktop instance over the
//! loopback-only AppHost RPC endpoint. The Desktop publishes a per-run
//! discovery file (instance id, loopback address, single-use token) under the
//! OS temp directory; the MCP adapter reads it and forwards every Application
//! API operation to the shared in-process `PixoraApp` owned by Desktop.
//!
//! Wire protocol: newline-delimited JSON over loopback TCP.
//! Request:  `{id, token, action:"execute"|"now", operation?, params?, options?}`
//! Response: `{id, ok, result?|error?, server_time_ms}`

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pixora_app::{CallOptions, JsonValue, Principal};

/// Discovery protocol identifier.
pub const ATTACH_PROTOCOL: &str = "pixora-attach/1";
/// Environment override for the discovery directory (tests/isolated hosts).
pub const INSTANCE_DIR_ENV: &str = "PIXORA_DESKTOP_INSTANCE_DIR";
/// Maximum discovery file size.
const MAX_DISCOVERY_BYTES: usize = 64 * 1024;
/// Maximum accepted response line from the AppHost RPC endpoint.
const MAX_RESPONSE_LINE_BYTES: usize = 64 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// One published Desktop AppHost instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedInstance {
    pub instance_id: String,
    pub app: String,
    pub version: String,
    pub pid: i64,
    pub addr: String,
    pub token: String,
    pub created_at_ms: i64,
    pub discovery_path: PathBuf,
}

fn get_str<'a>(value: &'a JsonValue, key: &str) -> Option<&'a str> {
    value.get(key).and_then(JsonValue::as_str)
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
        .filter(|token| token.len() >= 32)
        .ok_or_else(|| "Discovery file is missing a valid token".to_string())?
        .to_string();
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
    let metadata = fs::metadata(path)
        .map_err(|error| format!("Cannot read discovery file {}: {error}", path.display()))?;
    if metadata.len() > MAX_DISCOVERY_BYTES as u64 {
        return Err(format!(
            "Discovery file {} exceeds {MAX_DISCOVERY_BYTES} bytes",
            path.display()
        ));
    }
    let bytes =
        fs::read(path).map_err(|error| format!("Cannot read discovery file {}: {error}", path.display()))?;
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

fn list_instances() -> Vec<AttachedInstance> {
    let dir = instance_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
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
    instances
}

/// Resolves `--attach <reference>`:
/// * `auto` / `latest` — all published instances, newest first;
/// * a path to a discovery file;
/// * an instance id published in the discovery directory.
pub fn resolve_instances(reference: &str) -> Result<Vec<AttachedInstance>, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err("--attach requires a non-empty instance reference".into());
    }
    let direct = Path::new(reference);
    let looks_like_path = reference.contains('/')
        || reference.contains('\\')
        || reference.ends_with(".json")
        || direct.is_absolute();
    if reference == "auto" || reference == "latest" {
        let all = list_instances();
        if all.is_empty() {
            return Err(format!(
                "No Pixora Desktop instance is published in {}; start pixora-desktop (attached RPC is enabled by default)",
                instance_dir().display()
            ));
        }
        return Ok(all);
    }
    if looks_like_path {
        let instance = read_instance_file(direct)?;
        return Ok(vec![instance]);
    }
    let candidate = instance_dir().join(format!("{reference}.json"));
    if candidate.is_file() {
        return Ok(vec![read_instance_file(&candidate)?]);
    }
    let matches: Vec<AttachedInstance> = list_instances()
        .into_iter()
        .filter(|instance| instance.instance_id == reference)
        .collect();
    if matches.is_empty() {
        return Err(format!(
            "No Pixora Desktop instance '{reference}' was found in {}; start pixora-desktop or pass an instance id/path (or 'auto')",
            instance_dir().display()
        ));
    }
    Ok(matches)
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

fn envelope_error(code: &str, message: impl Into<String>, retryable: bool) -> JsonValue {
    JsonValue::object([
        ("ok", false.into()),
        (
            "error",
            JsonValue::object([
                ("code", code.to_string().into()),
                ("message", message.into().into()),
                ("retryable", retryable.into()),
            ]),
        ),
    ])
}

/// Connected client for a running Desktop AppHost.
pub struct AttachedClient {
    instance: AttachedInstance,
    reader: BufReader<TcpStream>,
    next_id: u64,
    last_server_time_ms: u64,
}

impl AttachedClient {
    /// Connects to a published Desktop instance (`auto`, instance id or discovery path).
    pub fn connect(reference: &str) -> Result<Self, String> {
        let candidates = resolve_instances(reference)?;
        let mut last_error: Option<String> = None;
        for instance in candidates {
            match Self::connect_instance(instance) {
                Ok(client) => return Ok(client),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| "No reachable Pixora Desktop instance found".into()))
    }

    fn connect_instance(instance: AttachedInstance) -> Result<Self, String> {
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
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_nodelay(true);
        let reader = BufReader::new(stream);
        let mut client = Self {
            instance,
            reader,
            next_id: 1,
            last_server_time_ms: 0,
        };
        // Handshake: validates the token and learns the host clock.
        client
            .now_ms_checked()
            .map_err(|message| format!("Attached AppHost handshake failed: {message}"))?;
        Ok(client)
    }

    /// Metadata of the connected Desktop instance (never log the token).
    pub fn instance(&self) -> &AttachedInstance {
        &self.instance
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

    fn request(
        &mut self,
        action: &str,
        operation: Option<&str>,
        params: Option<&JsonValue>,
        options: Option<&CallOptions>,
    ) -> Result<JsonValue, String> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut obj = JsonValue::object([
            ("id", (id as i64).into()),
            ("token", self.instance.token.clone().into()),
            ("action", action.to_string().into()),
        ]);
        if let Some(operation) = operation {
            obj.insert("operation", JsonValue::String(operation.to_string()));
            obj.insert("params", params.cloned().unwrap_or_else(JsonValue::empty_object));
            if let Some(options) = options {
                obj.insert("options", options_json(options));
            }
        }
        let mut text = obj.to_json_string();
        text.push('\n');
        self.reader
            .get_mut()
            .write_all(text.as_bytes())
            .and_then(|_| self.reader.get_mut().flush())
            .map_err(|error| format!("attached write error: {error}"))?;
        let line = self.read_response_line()?;
        let response = JsonValue::parse(line.trim())
            .map_err(|error| format!("attached response is not valid JSON: {error:?}"))?;
        if response.as_object().is_none() {
            return Err("attached response must be a JSON object".into());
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
        Err(format!("{code}: {message}"))
    }

    fn now_ms_checked(&mut self) -> Result<u64, String> {
        let response = self.request("now", None, None, None)?;
        Ok(response
            .get("server_time_ms")
            .and_then(JsonValue::as_i64)
            .filter(|value| *value >= 0)
            .map_or(self.last_server_time_ms, |value| value as u64))
    }

    /// Host clock in epoch milliseconds (fetched from the attached AppHost).
    pub(crate) fn now_ms(&mut self) -> u64 {
        match self.now_ms_checked() {
            Ok(now) => now,
            Err(_) => {
                if self.last_server_time_ms > 0 {
                    self.last_server_time_ms
                } else {
                    system_time_ms()
                }
            }
        }
    }

    /// Forwards one Application API operation to the attached AppHost.
    pub(crate) fn execute(&mut self, operation: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
        match self.request("execute", Some(operation), Some(&params), Some(options)) {
            Ok(response) => response.get("result").cloned().unwrap_or_else(|| {
                envelope_error("INTERNAL_ERROR", "Attached response has no result", false)
            }),
            Err(message) => envelope_error(
                "ATTACHED_UNAVAILABLE",
                format!("Attached AppHost request failed: {message}"),
                true,
            ),
        }
    }
}
