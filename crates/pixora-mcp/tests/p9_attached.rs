//! P9 attached-mode tests for `pixora-mcp`: discovery validation, handshake,
//! CLI `--attach <discovery.json>` over stdio and forwarding of tool calls to
//! a loopback AppHost RPC endpoint.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use pixora_app::JsonValue;
use pixora_mcp::{AttachedClient, ATTACH_PROTOCOL};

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

fn write_discovery(path: &std::path::Path, addr: &str, token: &str) {
    let discovery = obj(vec![
        ("protocol", ATTACH_PROTOCOL.into()),
        ("instance_id", "mock-desktop-1".into()),
        ("app", "pixora-desktop".into()),
        ("version", "0.1.0".into()),
        ("pid", 4242.into()),
        ("addr", addr.into()),
        ("token", token.into()),
        ("created_at_ms", 1_700_000_000_000i64.into()),
    ]);
    std::fs::write(path, discovery.to_json_string()).expect("write discovery");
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
    std::fs::write(&bad_proto, "{\"protocol\":\"wrong/9\"}").unwrap();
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
