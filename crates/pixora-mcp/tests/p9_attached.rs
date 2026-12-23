//! P9 attached-mode tests for `pixora-mcp`: discovery validation, handshake,
//! CLI `--attach <discovery.json>` over stdio and forwarding of tool calls to
//! a loopback AppHost RPC endpoint.

use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pixora_app::JsonValue;
use pixora_mcp::{AttachedClient, ATTACHED_UNAVAILABLE, ATTACH_PROTOCOL};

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
    let mut current = value;
    for part in path.split('.') {
        current = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|index| items.get(index))
        } else {
            None
        }
        .unwrap_or_else(|| panic!("'{path}' missing in {}", value.to_json_string()));
    }
    current
        .as_str()
        .unwrap_or_else(|| panic!("'{path}' is not a string"))
}

fn b(value: &JsonValue, path: &str) -> bool {
    let mut current = value;
    for part in path.split('.') {
        current = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|index| items.get(index))
        } else {
            None
        }
        .unwrap_or_else(|| panic!("'{path}' missing in {}", value.to_json_string()));
    }
    current
        .as_bool()
        .unwrap_or_else(|| panic!("'{path}' is not a bool"))
}

fn n(value: &JsonValue, path: &str) -> i64 {
    let mut current = value;
    for part in path.split('.') {
        current = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|index| items.get(index))
        } else {
            None
        }
        .unwrap_or_else(|| panic!("'{path}' missing in {}", value.to_json_string()));
    }
    current
        .as_i64()
        .unwrap_or_else(|| panic!("'{path}' is not an int"))
}

fn write_private_discovery(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        pixora_platform::ensure_private_dir(parent).expect("private discovery directory");
    }
    pixora_platform::write_private_file_atomic(path, bytes).expect("write private discovery");
}

fn write_discovery_with(path: &Path, instance_id: &str, addr: &str, token: &str, created_at_ms: i64) {
    let discovery = obj(vec![
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", instance_id.into()),
        ("app", "pixora-desktop".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("pid", 4242.into()),
        ("addr", addr.into()),
        ("token", token.into()),
        ("created_at_ms", created_at_ms.into()),
    ]);
    write_private_discovery(path, discovery.to_json_string().as_bytes());
}

fn write_discovery(path: &Path, addr: &str, token: &str) {
    write_discovery_with(path, "mock-desktop-1", addr, token, 1_700_000_000_000);
}

fn mock_apphost(listener: TcpListener, token: String, captured: Arc<Mutex<Vec<JsonValue>>>) {
    let (stream, _) = listener.accept().expect("mock accept");
    let mut reader = BufReader::new(stream.try_clone().expect("mock clone"));
    let mut writer = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).expect("mock read") == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request = JsonValue::parse(trimmed).expect("mock parse");
        captured.lock().expect("captured").push(request.clone());
        let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
        let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
        let supplied = request.get("token").and_then(JsonValue::as_str).unwrap_or("");
        let response = if supplied != token {
            obj(vec![
                ("id", id),
                ("ok", false.into()),
                (
                    "error",
                    obj(vec![
                        ("code", "UNAUTHORIZED".into()),
                        ("message", "Attached AppHost token is required".into()),
                    ]),
                ),
            ])
        } else if action == "now" {
            obj(vec![
                ("id", id),
                ("ok", true.into()),
                ("result", JsonValue::Null),
                ("server_time_ms", 1_700_000_000_123i64.into()),
            ])
        } else {
            let operation = request.get("operation").and_then(JsonValue::as_str).unwrap_or("");
            let envelope = match operation {
                "create_document" => obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("document_id", "doc_attached_1".into()),
                            ("revision", 1.into()),
                            ("title", "Attached Mock".into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]),
                "get_document_info" => obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("document_id", "doc_attached_1".into()),
                            ("revision", 7.into()),
                            ("title", "Attached Mock".into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]),
                "begin_transaction" => obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("transaction_id", "tx_000001".into()),
                            ("base_revision", 7.into()),
                            ("expires_at", 1_700_000_005_000i64.into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]),
                "draw_pixel" => obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("transaction_id", "tx_000001".into()),
                            ("revision", 8.into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]),
                "commit_transaction" => obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("transaction_id", "tx_000001".into()),
                            ("committed", true.into()),
                            ("revision", 9.into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]),
                other => obj(vec![
                    ("ok", false.into()),
                    (
                        "error",
                        obj(vec![
                            ("code", "INVALID_ARGUMENT".into()),
                            (
                                "message",
                                JsonValue::String(format!("mock has no operation {other}")),
                            ),
                        ]),
                    ),
                ]),
            };
            obj(vec![
                ("id", id),
                ("ok", true.into()),
                ("result", envelope),
                ("server_time_ms", 1_700_000_000_456i64.into()),
            ])
        };
        let mut out = response.to_json_string();
        out.push('\n');
        writer.write_all(out.as_bytes()).expect("mock write");
        writer.flush().expect("mock flush");
    }
}

fn mcp_request(
    writer: &mut BufWriter<std::process::ChildStdin>,
    reader: &mut BufReader<std::process::ChildStdout>,
    id: i64,
    method: &str,
    params: JsonValue,
) -> JsonValue {
    let mut request = obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", id.into()),
        ("method", method.into()),
        ("params", params),
    ]);
    if method != "server/discover" {
        let Some(map) = request.as_object_mut() else {
            panic!("request object");
        };
        if let Some(params) = map.get_mut("params").and_then(JsonValue::as_object_mut) {
            params.insert(
                "_meta".into(),
                obj(vec![
                    ("io.modelcontextprotocol/protocolVersion", "2026-07-28".into()),
                    (
                        "io.modelcontextprotocol/clientInfo",
                        obj(vec![
                            ("name", "p9-attached-client".into()),
                            ("version", "1.0".into()),
                        ]),
                    ),
                    ("io.modelcontextprotocol/clientCapabilities", obj(vec![])),
                ]),
            );
        }
    }
    let mut line = request.to_json_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).expect("write MCP request");
    writer.flush().expect("flush MCP request");
    loop {
        let mut response = String::new();
        let read = reader.read_line(&mut response).expect("read MCP response");
        assert!(read > 0, "pixora-mcp closed stdout unexpectedly");
        let value = JsonValue::parse(response.trim()).expect("MCP response JSON");
        if value.get("id").and_then(JsonValue::as_i64) == Some(id) {
            return value;
        }
    }
}

#[test]
fn attached_cli_forwards_tool_calls_and_transactions_over_discovery_file() {
    let ws = pixora_testkit::TempWorkspace::new("p9-mcp-attach");
    let token = "attached_token_0123456789abcdef0123456789abcdef";
    // Bind the mock AppHost on a free loopback port.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
    let addr = listener.local_addr().expect("mock addr").to_string();
    let captured = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
    let mock_captured = Arc::clone(&captured);
    let mock_token = token.to_string();
    let mock = thread::spawn(move || mock_apphost(listener, mock_token, mock_captured));
    let discovery_path = ws.path("mock-instance.json");
    write_discovery(&discovery_path, &addr, token);

    // Discovery validation errors are explicit and do not echo tokens.
    let bad_path = ws.path("bad-instance.json");
    write_discovery(&bad_path, "192.0.2.10:9999", token);
    let err = match AttachedClient::connect(bad_path.to_str().unwrap()) {
        Ok(_) => panic!("non-loopback discovery must be rejected"),
        Err(error) => error,
    };
    assert!(err.contains("loopback"), "unexpected error: {err}");
    let missing = match AttachedClient::connect(ws.path("missing-instance.json").to_str().unwrap()) {
        Ok(_) => panic!("missing discovery must be rejected"),
        Err(error) => error,
    };
    assert!(
        missing.contains("Cannot read discovery file"),
        "unexpected error: {missing}"
    );
    let bad_proto = ws.path("bad-proto.json");
    write_private_discovery(&bad_proto, b"{\"protocol\":\"wrong/9\"}");
    let err = match AttachedClient::connect(bad_proto.to_str().unwrap()) {
        Ok(_) => panic!("wrong protocol must be rejected"),
        Err(error) => error,
    };
    assert!(
        err.contains("Unsupported attached AppHost protocol"),
        "unexpected error: {err}"
    );

    // Spawn real pixora-mcp attached over stdio to the mock AppHost.
    let mut child = Command::new(env!("CARGO_BIN_EXE_pixora-mcp"))
        .args([
            "--transport",
            "stdio",
            "--attach",
            discovery_path.to_str().unwrap(),
            "--profile",
            "artist",
            "--log-level",
            "error",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn attached pixora-mcp");
    let mut writer = BufWriter::new(child.stdin.take().expect("stdin"));
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));

    let discover = mcp_request(&mut writer, &mut reader, 1, "server/discover", obj(vec![]));
    assert_eq!(s(&discover, "result.protocolVersions.0"), "2026-07-28");

    let create = mcp_request(
        &mut writer,
        &mut reader,
        2,
        "tools/call",
        obj(vec![
            ("name", "create_document".into()),
            (
                "arguments",
                obj(vec![
                    ("width", 16.into()),
                    ("height", 16.into()),
                    ("color_mode", "rgba".into()),
                    ("name", "Attached".into()),
                ]),
            ),
        ]),
    );
    assert!(!b(&create, "result.isError"));
    assert_eq!(
        s(&create, "result.structuredContent.data.document_id"),
        "doc_attached_1"
    );

    let info = mcp_request(
        &mut writer,
        &mut reader,
        3,
        "tools/call",
        obj(vec![
            ("name", "get_document_info".into()),
            ("arguments", obj(vec![("document_id", "doc_attached_1".into())])),
        ]),
    );
    assert!(!b(&info, "result.isError"));
    assert_eq!(n(&info, "result.structuredContent.data.revision"), 7);

    let begin = mcp_request(
        &mut writer,
        &mut reader,
        4,
        "tools/call",
        obj(vec![
            ("name", "begin_transaction".into()),
            (
                "arguments",
                obj(vec![
                    ("document_id", "doc_attached_1".into()),
                    ("label", "attached task".into()),
                ]),
            ),
        ]),
    );
    assert!(!b(&begin, "result.isError"));
    assert_eq!(
        s(&begin, "result.structuredContent.data.transaction_id"),
        "tx_000001"
    );

    let draw = mcp_request(
        &mut writer,
        &mut reader,
        5,
        "tools/call",
        obj(vec![
            ("name", "draw_pixel".into()),
            (
                "arguments",
                obj(vec![
                    ("document_id", "doc_attached_1".into()),
                    ("transaction_id", "tx_000001".into()),
                    ("x", 2.into()),
                    ("y", 3.into()),
                    ("color", obj(vec![("hex", "#00FF00".into())])),
                ]),
            ),
        ]),
    );
    assert!(!b(&draw, "result.isError"));
    assert_eq!(n(&draw, "result.structuredContent.data.revision"), 8);

    let commit = mcp_request(
        &mut writer,
        &mut reader,
        6,
        "tools/call",
        obj(vec![
            ("name", "commit_transaction".into()),
            ("arguments", obj(vec![("transaction_id", "tx_000001".into())])),
        ]),
    );
    assert!(!b(&commit, "result.isError"));
    assert!(b(&commit, "result.structuredContent.data.committed"));

    drop(writer);
    let output = child.wait_with_output().expect("wait attached pixora-mcp");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = mock.join();

    let captured = captured.lock().expect("captured lock");
    let requests: &Vec<JsonValue> = &captured;
    assert!(
        requests.len() >= 6,
        "expected handshake + forwarded calls, got {}",
        requests.len()
    );
    assert!(requests.iter().all(|req| s(req, "token") == token));
    assert!(requests.iter().any(|req| s(req, "action") == "now"));
    let executes: Vec<&JsonValue> = requests
        .iter()
        .filter(|req| req.get("action").and_then(JsonValue::as_str) == Some("execute"))
        .collect();
    let operations: Vec<&str> = executes
        .iter()
        .map(|req| req.get("operation").and_then(JsonValue::as_str).unwrap_or(""))
        .collect();
    assert_eq!(
        operations,
        vec![
            "create_document",
            "get_document_info",
            "begin_transaction",
            "draw_pixel",
            "commit_transaction"
        ]
    );
    let first = executes[0];
    assert_eq!(s(first, "options.principal.kind"), "mcp");
    assert_eq!(s(first, "options.principal.id"), "mcp_artist");
    let scopes = at(first, "options.principal.scopes")
        .and_then(JsonValue::as_array)
        .expect("principal scopes");
    assert!(scopes
        .iter()
        .any(|scope| scope.as_str() == Some("documents:create")));
    assert!(scopes.iter().all(|scope| scope.as_str() != Some("lease:revoke")));
    let origin_agent = at(first, "options.origin.agent")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(
        origin_agent.contains("p9-attached-client"),
        "origin agent was {origin_agent:?}"
    );
    let correlation = at(first, "options.origin.correlation_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(correlation.starts_with("mcp:"), "correlation was {correlation:?}");
    let draw_exec = executes[3];
    assert_eq!(s(draw_exec, "params.transaction_id"), "tx_000001");
    assert_eq!(s(draw_exec, "params.document_id"), "doc_attached_1");
    assert_eq!(n(draw_exec, "params.x"), 2);
    let draw_origin_task = at(draw_exec, "options.origin.task_id").and_then(JsonValue::as_str);
    assert_eq!(draw_origin_task, None);
}

fn mock_operation_envelope(operation: &str, label: &str) -> JsonValue {
    match operation {
        "create_document" => obj(vec![
            ("ok", true.into()),
            (
                "data",
                obj(vec![
                    ("document_id", "doc_attached_1".into()),
                    ("revision", 1.into()),
                    ("title", label.into()),
                ]),
            ),
            ("meta", obj(vec![])),
        ]),
        "get_document_info" => obj(vec![
            ("ok", true.into()),
            (
                "data",
                obj(vec![
                    ("document_id", "doc_attached_1".into()),
                    ("revision", 7.into()),
                    ("title", label.into()),
                ]),
            ),
            ("meta", obj(vec![])),
        ]),
        other => obj(vec![
            ("ok", false.into()),
            (
                "error",
                obj(vec![
                    ("code", "INVALID_ARGUMENT".into()),
                    ("message", format!("mock has no operation {other}").into()),
                ]),
            ),
        ]),
    }
}

fn handle_mock_host_connection(
    stream: TcpStream,
    token: String,
    captured: Arc<Mutex<Vec<JsonValue>>>,
    stop: Arc<AtomicBool>,
    label: String,
) {
    let read_stream = match stream.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let _ = read_stream.set_read_timeout(Some(Duration::from_millis(100)));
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
                    ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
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
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request.clone());
        let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
        let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
        let supplied = request.get("token").and_then(JsonValue::as_str).unwrap_or("");
        let response = if supplied != token {
            obj(vec![
                ("id", id),
                ("ok", false.into()),
                (
                    "error",
                    obj(vec![
                        ("code", "UNAUTHORIZED".into()),
                        ("message", "Attached AppHost token is required".into()),
                    ]),
                ),
            ])
        } else if action == "now" {
            obj(vec![
                ("id", id),
                ("ok", true.into()),
                ("result", JsonValue::Null),
                ("server_time_ms", 1_700_000_000_123i64.into()),
            ])
        } else {
            let operation = request.get("operation").and_then(JsonValue::as_str).unwrap_or("");
            let envelope = mock_operation_envelope(operation, &label);
            obj(vec![
                ("id", id),
                ("ok", true.into()),
                ("result", envelope),
                ("server_time_ms", 1_700_000_000_456i64.into()),
            ])
        };
        let mut out = response.to_json_string();
        out.push('\n');
        if writer
            .write_all(out.as_bytes())
            .and_then(|_| writer.flush())
            .is_err()
        {
            break;
        }
    }
}

struct MockHost {
    addr: String,
    token: String,
    captured: Arc<Mutex<Vec<JsonValue>>>,
    stop: Arc<AtomicBool>,
    streams: Arc<Mutex<Vec<TcpStream>>>,
    accept_thread: Option<thread::JoinHandle<()>>,
}

impl MockHost {
    fn start(label: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock host");
        listener.set_nonblocking(true).expect("nonblocking mock host");
        let addr = listener.local_addr().expect("mock host addr").to_string();
        let token = format!("{label}_token_0123456789abcdef0123456789abcdef");
        let captured = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let streams = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
        let thread_captured = Arc::clone(&captured);
        let thread_stop = Arc::clone(&stop);
        let thread_streams = Arc::clone(&streams);
        let thread_token = token.clone();
        let accept_thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_nodelay(true);
                        if let Ok(clone) = stream.try_clone() {
                            thread_streams
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push(clone);
                        }
                        let conn_captured = Arc::clone(&thread_captured);
                        let conn_stop = Arc::clone(&thread_stop);
                        let conn_token = thread_token.clone();
                        let conn_label = label.to_string();
                        let _ = thread::Builder::new()
                            .name("mock-host-conn".into())
                            .spawn(move || {
                                handle_mock_host_connection(
                                    stream,
                                    conn_token,
                                    conn_captured,
                                    conn_stop,
                                    conn_label,
                                );
                            });
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            token,
            captured,
            stop,
            streams,
            accept_thread: Some(accept_thread),
        }
    }

    fn publish(&self, dir: &Path, file_name: &str, instance_id: &str, created_at_ms: i64) -> PathBuf {
        let path = dir.join(file_name);
        write_discovery_with(&path, instance_id, &self.addr, &self.token, created_at_ms);
        path
    }

    fn stop(&mut self) -> Vec<JsonValue> {
        if let Some(handle) = self.accept_thread.take() {
            self.stop.store(true, Ordering::SeqCst);
            if let Ok(streams) = self.streams.lock() {
                for stream in streams.iter() {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            let _ = handle.join();
            if let Ok(streams) = self.streams.lock() {
                for stream in streams.iter() {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            thread::sleep(Duration::from_millis(30));
        }
        self.captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Drop for MockHost {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[test]
fn attached_cli_selects_profile_capability_token_and_rejects_insecure_discovery() {
    let ws = pixora_testkit::TempWorkspace::new("p9-mcp-profiles");

    // Default-permission discovery files are rejected before parsing/connecting.
    let insecure_dir = ws.path("insecure");
    std::fs::create_dir_all(&insecure_dir).expect("insecure dir");
    let insecure_file = insecure_dir.join("instance.json");
    std::fs::write(&insecure_file, b"{}").expect("insecure file");
    let error = AttachedClient::connect(insecure_file.to_str().expect("path"))
        .err()
        .expect("insecure discovery must be rejected");
    assert!(
        error.contains("not private"),
        "unexpected insecure discovery error: {error}"
    );

    // A discovery file with per-profile capability tokens: --profile viewer must
    // select the viewer token (not the legacy/editor token).
    let private_dir = ws.path("private");
    let discovery_path = private_dir.join("instance.json");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
    let addr = listener.local_addr().expect("mock addr").to_string();
    let viewer_token = "viewer_token_0123456789abcdef0123456789abcdef";
    let editor_token = "editor_token_0123456789abcdef0123456789abcdef";
    let exporter_token = "exporter_token_0123456789abcdef0123456789ab";
    let admin_token = "admin_token_0123456789abcdef0123456789abcde";
    let discovery = obj(vec![
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", "desktop-profiles".into()),
        ("app", "pixora-desktop".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
        ("pid", 4242.into()),
        ("addr", addr.into()),
        ("token", editor_token.into()),
        (
            "tokens",
            obj(vec![
                ("viewer", viewer_token.into()),
                ("editor", editor_token.into()),
                ("exporter", exporter_token.into()),
                ("admin", admin_token.into()),
            ]),
        ),
        ("created_at_ms", 1_700_000_000_000i64.into()),
    ]);
    write_private_discovery(&discovery_path, discovery.to_json_string().as_bytes());

    let captured = Arc::new(Mutex::new(Vec::<JsonValue>::new()));
    let captured_thread = Arc::clone(&captured);
    let server = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().expect("mock clone"));
        let mut writer = stream;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let request = JsonValue::parse(trimmed).expect("mock parse");
            captured_thread.lock().expect("captured").push(request.clone());
            let id = request.get("id").cloned().unwrap_or(JsonValue::Null);
            let action = request.get("action").and_then(JsonValue::as_str).unwrap_or("");
            let response = if action == "now" {
                obj(vec![
                    ("id", id),
                    ("ok", true.into()),
                    ("result", JsonValue::Null),
                    ("server_time_ms", 1_700_000_000_123i64.into()),
                ])
            } else {
                let envelope = obj(vec![
                    ("ok", true.into()),
                    (
                        "data",
                        obj(vec![
                            ("document_id", "doc_viewer".into()),
                            ("revision", 1.into()),
                            ("title", "Viewer view".into()),
                        ]),
                    ),
                    ("meta", obj(vec![])),
                ]);
                obj(vec![
                    ("id", id),
                    ("ok", true.into()),
                    ("result", envelope),
                    ("server_time_ms", 1_700_000_000_456i64.into()),
                ])
            };
            let mut out = response.to_json_string();
            out.push('\n');
            if writer.write_all(out.as_bytes()).is_err() || writer.flush().is_err() {
                break;
            }
        }
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_pixora-mcp"))
        .args([
            "--transport",
            "stdio",
            "--attach",
            discovery_path.to_str().expect("discovery path"),
            "--profile",
            "viewer",
            "--log-level",
            "error",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn attached viewer");
    let mut writer = BufWriter::new(child.stdin.take().expect("stdin"));
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));
    let response = mcp_request(
        &mut writer,
        &mut reader,
        1,
        "tools/call",
        obj(vec![
            ("name", "get_document_info".into()),
            ("arguments", obj(vec![("document_id", "doc_viewer".into())])),
        ]),
    );
    assert_eq!(s(&response, "result.structuredContent.data.title"), "Viewer view");
    let requests = captured.lock().expect("captured").clone();
    assert!(requests.len() >= 2, "expected handshake + forwarded call");
    assert!(
        requests
            .iter()
            .all(|request| request.get("token").and_then(JsonValue::as_str) == Some(viewer_token)),
        "viewer profile must use only the viewer capability token: {}",
        JsonValue::Array(requests).to_json_string()
    );
    let execute = requests
        .iter()
        .find(|request| request.get("action").and_then(JsonValue::as_str) == Some("execute"))
        .expect("execute request");
    let scopes = at(execute, "options.principal.scopes")
        .and_then(JsonValue::as_array)
        .expect("principal scopes");
    assert_eq!(scopes.len(), 1);
    assert_eq!(scopes[0].as_str(), Some("documents:read"));

    // Adapter-level scope denials are forwarded to the attached AppHost audit
    // trail via the `audit` RPC action (never by calling the denied operation).
    let denied = mcp_request(
        &mut writer,
        &mut reader,
        2,
        "tools/call",
        obj(vec![
            ("name", "draw_pixel".into()),
            (
                "arguments",
                obj(vec![
                    ("document_id", "doc_viewer".into()),
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("color", obj(vec![("hex", "#123456FF".into())])),
                ]),
            ),
        ]),
    );
    assert_eq!(
        s(&denied, "result.structuredContent.error.code"),
        "READ_ONLY_PRINCIPAL",
        "{}",
        denied.to_json_string()
    );
    let requests = captured.lock().expect("captured").clone();
    assert!(
        !requests
            .iter()
            .any(|request| request.get("operation").and_then(JsonValue::as_str) == Some("draw_pixel")),
        "adapter scope denial must not dispatch the denied operation"
    );
    let audit = requests
        .iter()
        .find(|request| request.get("action").and_then(JsonValue::as_str) == Some("audit"))
        .unwrap_or_else(|| {
            panic!(
                "missing audit request: {}",
                JsonValue::Array(requests.clone()).to_json_string()
            )
        });
    assert_eq!(s(audit, "token"), viewer_token);
    assert_eq!(s(audit, "event.category"), "authorization");
    assert_eq!(s(audit, "event.operation"), "draw_pixel");
    assert_eq!(s(audit, "event.outcome"), "denied");
    assert_eq!(s(audit, "event.error_code"), "READ_ONLY_PRINCIPAL");
    assert_eq!(s(audit, "event.decision"), "scope_denied");
    assert_eq!(s(audit, "event.args_digest").len(), 64);
    assert_eq!(s(audit, "event.origin.agent"), "p9-attached-client/1.0");
    assert!(!audit.to_json_string().contains("#123456FF"));

    let _ = child.kill();
    let _ = child.wait();
    let _ = server.join();
}

#[test]
fn attached_cli_lazy_connect_auto_reconnects_and_skips_stale_discovery() {
    let ws = pixora_testkit::TempWorkspace::new("p9-mcp-attach-lazy");
    let instances = ws.path("instances");
    std::fs::create_dir_all(&instances).expect("instances dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_pixora-mcp"))
        .args([
            "--transport",
            "stdio",
            "--attach",
            "auto",
            "--profile",
            "artist",
            "--log-level",
            "error",
        ])
        .env("PIXORA_DESKTOP_INSTANCE_DIR", &instances)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lazy attached pixora-mcp");
    let mut writer = BufWriter::new(child.stdin.take().expect("stdin"));
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));

    let discover = mcp_request(&mut writer, &mut reader, 1, "server/discover", obj(vec![]));
    assert_eq!(s(&discover, "result.protocolVersions.0"), "2026-07-28");
    assert!(s(&discover, "result.instructions").contains("ATTACHED_UNAVAILABLE"));
    assert!(s(&discover, "result.instructions").contains("reconnects automatically"));
    assert!(s(&discover, "result.instructions").contains("Python/Pillow"));
    assert!(s(&discover, "result.instructions").contains("apply_operations"));

    // resources/list degrades gracefully while Desktop is unavailable so
    // OpenCode/OpenChamber session setup does not log MCP resource failures.
    let resources = mcp_request(&mut writer, &mut reader, 20, "resources/list", obj(vec![]));
    assert!(
        resources.get("error").is_none(),
        "resources/list must not fail while Desktop is absent: {}",
        resources.to_json_string()
    );
    let resource_items = at(&resources, "result.resources")
        .and_then(JsonValue::as_array)
        .expect("resource list");
    assert!(resource_items
        .iter()
        .any(|item| item.get("uri").and_then(JsonValue::as_str) == Some("pixora://workspace/documents")));

    // Tool call without a running Desktop: structured retryable error and the
    // MCP server process stays alive for later reconnects.
    let unavailable = mcp_request(
        &mut writer,
        &mut reader,
        2,
        "tools/call",
        obj(vec![
            ("name", "create_document".into()),
            (
                "arguments",
                obj(vec![
                    ("width", 16.into()),
                    ("height", 16.into()),
                    ("color_mode", "rgba".into()),
                    ("name", "Lazy".into()),
                ]),
            ),
        ]),
    );
    assert!(
        b(&unavailable, "result.isError"),
        "expected tool error: {}",
        unavailable.to_json_string()
    );
    let envelope = unavailable
        .get("result")
        .and_then(|result| result.get("structuredContent"))
        .expect("structured error envelope");
    assert_eq!(s(envelope, "error.code"), ATTACHED_UNAVAILABLE);
    assert!(b(envelope, "error.retryable"));
    assert_eq!(s(envelope, "error.details.reason"), "desktop_unavailable");
    assert_eq!(s(envelope, "error.details.attach_reference"), "auto");
    assert_eq!(s(envelope, "meta.tool"), "create_document");
    assert!(s(envelope, "error.message").contains("Pixora Desktop"));
    assert!(s(envelope, "error.message").contains("reconnects automatically"));
    assert!(
        s(envelope, "error.details.hint").contains("Start Pixora Desktop"),
        "hint: {}",
        s(envelope, "error.details.hint")
    );
    assert!(
        child.try_wait().expect("try_wait").is_none(),
        "MCP server must stay alive while Desktop is absent"
    );

    // Desktop A starts after the MCP server; the next tool call connects lazily.
    let mut host_a = MockHost::start("host-a");
    let file_a = host_a.publish(&instances, "desktop-mock-a.json", "desktop-mock-a", 2_000);
    let create = mcp_request(
        &mut writer,
        &mut reader,
        3,
        "tools/call",
        obj(vec![
            ("name", "create_document".into()),
            (
                "arguments",
                obj(vec![
                    ("width", 16.into()),
                    ("height", 16.into()),
                    ("color_mode", "rgba".into()),
                    ("name", "Lazy".into()),
                ]),
            ),
        ]),
    );
    assert!(
        !b(&create, "result.isError"),
        "lazy connect failed: {}",
        create.to_json_string()
    );
    assert_eq!(
        s(&create, "result.structuredContent.data.document_id"),
        "doc_attached_1"
    );
    assert_eq!(s(&create, "result.structuredContent.data.title"), "host-a");

    // Desktop A exits, Desktop B starts, and a newer stale discovery file points
    // nowhere: the next call reconnects to B while skipping the stale candidate.
    let captured_a = host_a.stop();
    assert!(captured_a
        .iter()
        .any(|req| req.get("operation").and_then(JsonValue::as_str) == Some("create_document")));
    let _ = std::fs::remove_file(&file_a);
    let mut host_b = MockHost::start("host-b");
    let _ = host_b.publish(&instances, "desktop-mock-b.json", "desktop-mock-b", 3_000);
    let dead_port = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("reserve dead port");
        let addr = listener.local_addr().expect("dead port addr");
        drop(listener);
        addr.to_string()
    };
    write_discovery_with(
        &instances.join("desktop-stale.json"),
        "desktop-stale",
        &dead_port,
        "stale_token_0123456789abcdef0123456789abcdef",
        9_000,
    );
    // A newer stale discovery file whose port accepts TCP but never answers
    // must not delay reconnecting to the live Desktop B.
    let hanging_listener = TcpListener::bind("127.0.0.1:0").expect("bind hanging stale candidate");
    let hanging_addr = hanging_listener
        .local_addr()
        .expect("hanging stale addr")
        .to_string();
    let hang_stop = Arc::new(AtomicBool::new(false));
    let hang_stop_thread = Arc::clone(&hang_stop);
    let hanging_thread = thread::spawn(move || {
        if let Ok((_stream, _)) = hanging_listener.accept() {
            for _ in 0..100 {
                if hang_stop_thread.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    });
    write_discovery_with(
        &instances.join("desktop-hanging.json"),
        "desktop-hanging",
        &hanging_addr,
        "hanging_token_0123456789abcdef0123456789abcdef",
        10_000,
    );
    let started = Instant::now();
    let info = mcp_request(
        &mut writer,
        &mut reader,
        4,
        "tools/call",
        obj(vec![
            ("name", "get_document_info".into()),
            ("arguments", obj(vec![("document_id", "doc_attached_1".into())])),
        ]),
    );
    let elapsed = started.elapsed();
    assert!(
        !b(&info, "result.isError"),
        "auto reconnect failed: {}",
        info.to_json_string()
    );
    assert_eq!(s(&info, "result.structuredContent.data.title"), "host-b");
    assert_eq!(n(&info, "result.structuredContent.data.revision"), 7);
    assert!(
        elapsed < Duration::from_secs(1),
        "reconnect waited on a hanging stale candidate: {elapsed:?}"
    );
    hang_stop.store(true, Ordering::SeqCst);
    let _ = hanging_thread.join();

    // Desktop B disappears: the next call returns retryable ATTACHED_UNAVAILABLE
    // again (and never leaks discovery tokens), while the process stays alive.
    let captured_b = host_b.stop();
    assert!(captured_b
        .iter()
        .any(|req| req.get("operation").and_then(JsonValue::as_str) == Some("get_document_info")));
    let after_down = mcp_request(
        &mut writer,
        &mut reader,
        5,
        "tools/call",
        obj(vec![
            ("name", "get_document_info".into()),
            ("arguments", obj(vec![("document_id", "doc_attached_1".into())])),
        ]),
    );
    assert!(
        b(&after_down, "result.isError"),
        "expected unavailable error: {}",
        after_down.to_json_string()
    );
    let down_env = after_down
        .get("result")
        .and_then(|result| result.get("structuredContent"))
        .expect("envelope");
    assert_eq!(s(down_env, "error.code"), ATTACHED_UNAVAILABLE);
    assert!(b(down_env, "error.retryable"));
    let reason = s(down_env, "error.details.reason");
    assert!(
        reason == "connection_lost" || reason == "desktop_unavailable",
        "unexpected reason: {reason}"
    );
    let serialized = after_down.to_json_string();
    assert!(!serialized.contains("host-a_token"));
    assert!(!serialized.contains("host-b_token"));
    assert!(!serialized.contains("stale_token"));
    assert!(child.try_wait().expect("try_wait").is_none());

    drop(writer);
    let output = child.wait_with_output().expect("wait lazy attached pixora-mcp");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    drop(host_b);
}
