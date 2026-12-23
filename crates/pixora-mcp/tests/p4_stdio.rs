//! P4 stdio integration tests: spawn the real `pixora-mcp` binary, speak
//! newline-delimited JSON-RPC (discovery, catalog, headless vertical slice,
//! MRTR confirmation, resources, undo/redo) and verify the CLI contract.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

use common::*;
use pixora_app::{base64_decode, JsonValue};

struct ServerProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr: Option<ChildStderr>,
}

fn spawn_server(args: &[&str]) -> ServerProcess {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pixora-mcp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pixora-mcp");
    let stdin = child.stdin.take().expect("child stdin");
    let stdout = BufReader::new(child.stdout.take().expect("child stdout"));
    let stderr = child.stderr.take().expect("child stderr");
    ServerProcess {
        child,
        stdin: Some(stdin),
        stdout,
        stderr: Some(stderr),
    }
}

impl ServerProcess {
    fn send(&mut self, message: &JsonValue) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin
            .write_all(message.to_json_string().as_bytes())
            .expect("write request");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush request");
    }

    fn send_raw(&mut self, raw: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin.write_all(raw.as_bytes()).expect("write raw");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush raw");
    }

    fn read_value(&mut self) -> JsonValue {
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line).expect("read stdout line");
            assert!(read > 0, "unexpected EOF on MCP stdout");
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            return JsonValue::parse(line)
                .unwrap_or_else(|error| panic!("stdout line is not JSON ({error}): {line}"));
        }
    }

    fn request(&mut self, message: JsonValue) -> (JsonValue, Vec<JsonValue>) {
        let id = message.get("id").cloned().expect("request id");
        self.send(&message);
        let mut notifications = Vec::new();
        loop {
            let value = self.read_value();
            let matches_id = value.get("id") == Some(&id);
            if matches_id && (value.get("result").is_some() || value.get("error").is_some()) {
                return (value, notifications);
            }
            notifications.push(value);
        }
    }

    fn finish(mut self) -> (ExitStatus, String, String) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for pixora-mcp");
        let mut remaining_stdout = String::new();
        self.stdout
            .read_to_string(&mut remaining_stdout)
            .expect("drain stdout");
        let mut stderr_text = String::new();
        if let Some(mut stderr) = self.stderr.take() {
            stderr.read_to_string(&mut stderr_text).expect("read stderr");
        }
        (status, remaining_stdout, stderr_text)
    }
}

fn tool_call_process(
    process: &mut ServerProcess,
    id: i64,
    name: &str,
    arguments: JsonValue,
    client_caps: JsonValue,
) -> (JsonValue, Vec<JsonValue>) {
    process.request(tools_call_request(id, name, arguments, client_caps, Vec::new()))
}

fn ok_envelope(response: &JsonValue) -> JsonValue {
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error: {}",
        response.to_json_string()
    );
    let result = response.get("result").expect("result");
    assert_eq!(
        result.get("isError").and_then(JsonValue::as_bool),
        Some(false),
        "unexpected tool error: {}",
        response.to_json_string()
    );
    result
        .get("structuredContent")
        .expect("structuredContent")
        .clone()
}

fn error_envelope(response: &JsonValue) -> JsonValue {
    assert!(response.get("error").is_none(), "unexpected RPC error");
    let result = response.get("result").expect("result");
    assert_eq!(
        result.get("isError").and_then(JsonValue::as_bool),
        Some(true),
        "expected tool error: {}",
        response.to_json_string()
    );
    result
        .get("structuredContent")
        .expect("structuredContent")
        .clone()
}

fn assert_png_base64(encoded: &str) -> Vec<u8> {
    let bytes = base64_decode(encoded).expect("PNG base64 decodes");
    assert_eq!(
        &bytes[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "content is not a PNG"
    );
    bytes
}

fn preview_parts(response: &JsonValue) -> (JsonValue, String) {
    let result = response.get("result").expect("preview result");
    assert!(!(b(result, "isError")));
    let content = result
        .get("content")
        .and_then(JsonValue::as_array)
        .expect("preview content array");
    assert_eq!(content.len(), 3, "preview content: image + text + resource_link");
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[0], "mimeType"), "image/png");
    let image = s(&content[0], "data").to_string();
    assert_eq!(s(&content[1], "type"), "text");
    assert_eq!(s(&content[2], "type"), "resource_link");
    let structured = result
        .get("structuredContent")
        .expect("preview structuredContent")
        .clone();
    assert!(b(&structured, "ok"));
    assert_eq!(s(&content[2], "uri"), s(&structured, "data.resource_uri"));
    assert!(s(&structured, "data.artifact_id").starts_with("art_"));
    assert!(s(&content[2], "uri").starts_with("pixora://artifacts/art_"));
    assert!(
        structured
            .get("data")
            .and_then(|data| data.get("preview"))
            .and_then(|preview| preview.get("bytes_base64"))
            .is_none(),
        "preview structuredContent must not duplicate the PNG base64"
    );
    assert_eq!(s(&content[1], "text"), structured.to_json_string());
    (structured, image)
}

#[test]
fn stdio_vertical_slice_roundtrip_and_stderr_logs() {
    let mut process = spawn_server(&[
        "--transport",
        "stdio",
        "--headless",
        "--profile",
        "artist",
        "--log-level",
        "info",
    ]);
    let full_caps = caps(true, true);
    let elicitation_caps = caps(true, false);

    // server/discover works without _meta (bootstrap) and advertises capabilities.
    let (discover, extra) = process.request(obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", 1.into()),
        ("method", "server/discover".into()),
        ("params", JsonValue::empty_object()),
    ]));
    assert!(extra.is_empty());
    let result = response_result(&discover);
    assert_eq!(s(result, "protocolVersions.0"), "2026-07-28");
    assert_eq!(s(result, "serverInfo.name"), "pixora-mcp");
    assert_eq!(s(result, "serverInfo.version"), env!("CARGO_PKG_VERSION"));
    assert!(b(result, "capabilities.tools.listChanged"));
    assert!(b(result, "capabilities.resources.subscribe"));
    assert!(b(result, "capabilities.resources.listChanged"));
    assert!(!s(result, "instructions").is_empty());

    // tools/list: paginate through the 68-tool catalog.
    let mut tool_names: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut list_id = 2i64;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let (response, extra) = process.request(request(list_id, "tools/list", params, full_caps.clone()));
        assert!(extra.is_empty());
        let list = response_result(&response);
        assert_eq!(s(list, "resultType"), "complete");
        assert_eq!(s(list, "cacheScope"), "private");
        for tool in list
            .get("tools")
            .and_then(JsonValue::as_array)
            .expect("tools array")
        {
            tool_names.push(s(tool, "name").to_string());
        }
        cursor = list
            .get("nextCursor")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        list_id += 1;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(tool_names.len(), 68);
    assert_eq!(tool_names[0], "create_document");
    for expected in [
        "draw_pixel",
        "draw_line",
        "get_document_preview",
        "begin_transaction",
        "commit_transaction",
        "delete_layer",
        "erase_area",
        "apply_operations",
        "get_task_status",
    ] {
        assert!(
            tool_names.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }

    // create_document.
    let (response, extra) = tool_call_process(
        &mut process,
        10,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
            ("name", "Stdio Slice".into()),
        ]),
        full_caps.clone(),
    );
    assert!(extra.is_empty());
    let created = ok_envelope(&response);
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();
    assert!(doc.starts_with("doc_"));
    assert!(layer.starts_with("lyr_"));
    assert!(frame.starts_with("frm_"));
    assert_eq!(n(&created, "data.revision"), 1);
    assert_eq!(s(&created, "meta.tool"), "create_document");

    // begin_transaction -> staged draw -> staged preview -> commit.
    let (response, _) = tool_call_process(
        &mut process,
        11,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "stdio slice".into()),
            ("expected_revision", 1.into()),
        ]),
        full_caps.clone(),
    );
    let begin = ok_envelope(&response);
    let tx = s(&begin, "data.transaction_id").to_string();
    assert!(tx.starts_with("tx_"));
    assert_eq!(n(&begin, "data.base_revision"), 1);

    let (response, _) = tool_call_process(
        &mut process,
        12,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 3.into()),
            ("y", 4.into()),
            ("color", color("#FF8800FF")),
        ]),
        full_caps.clone(),
    );
    let pixel = ok_envelope(&response);
    assert_eq!(n(&pixel, "data.changed.pixels_changed"), 1);
    assert_eq!(n(&pixel, "meta.revision"), 1);
    assert_eq!(s(&pixel, "meta.transaction_id"), tx);

    let (response, _) = tool_call_process(
        &mut process,
        13,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        full_caps.clone(),
    );
    let (preview_env, image_a) = preview_parts(&response);
    assert!(b(&preview_env, "data.staged"));
    assert_eq!(n(&preview_env, "data.width"), 32);
    assert_eq!(n(&preview_env, "data.height"), 32);
    let png_a = assert_png_base64(&image_a);
    let artifact_uri = s(&preview_env, "data.resource_uri").to_string();

    // The resource_link target is readable as a PNG blob resource.
    let (resource_response, _) = process.request(request(
        14,
        "resources/read",
        obj(vec![("uri", artifact_uri.clone().into())]),
        full_caps.clone(),
    ));
    let resource = response_result(&resource_response);
    assert_eq!(s(resource, "resultType"), "complete");
    assert_eq!(s(resource, "contents.0.uri"), artifact_uri);
    assert_eq!(s(resource, "contents.0.mimeType"), "image/png");
    assert_eq!(s(resource, "contents.0.blob"), image_a);
    assert_eq!(n(resource, "contents.0._meta.bytes"), png_a.len() as i64);

    let (response, _) = tool_call_process(
        &mut process,
        15,
        "commit_transaction",
        obj(vec![
            ("transaction_id", tx.clone().into()),
            ("label", "stdio slice commit".into()),
            ("expected_revision", 1.into()),
        ]),
        full_caps.clone(),
    );
    let commit = ok_envelope(&response);
    assert_eq!(n(&commit, "data.revision"), 2);
    assert!(b(&commit, "data.committed"));
    assert!(!(b(&commit, "data.no_change")));
    assert!(s(&commit, "data.undo_entry_id").starts_with("undo_"));
    assert_eq!(s(&commit, "meta.transaction_id"), tx);

    let (response, _) = tool_call_process(
        &mut process,
        16,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        full_caps.clone(),
    );
    let info = ok_envelope(&response);
    assert_eq!(n(&info, "data.revision"), 2);
    assert!(b(&info, "data.saved.is_modified"));
    assert_eq!(n(&info, "data.counts.layers"), 1);
    assert_eq!(n(&info, "data.counts.frames"), 1);
    assert_eq!(s(&info, "data.title"), "Stdio Slice");
    assert_eq!(s(&info, "data.color_mode"), "rgba");

    // create_layer and MRTR confirmation for destructive delete_layer.
    let (response, _) = tool_call_process(
        &mut process,
        17,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Temp".into())]),
        full_caps.clone(),
    );
    let temp_layer = ok_envelope(&response);
    let temp_layer_id = s(&temp_layer, "data.layer_id").to_string();
    assert_eq!(n(&temp_layer, "data.order"), 1);
    let (response, _) = tool_call_process(
        &mut process,
        18,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("sections", JsonValue::array(["layers".into()])),
        ]),
        full_caps.clone(),
    );
    let structure = ok_envelope(&response);
    assert_eq!(
        resolve(&structure, "data.layers").as_array().map(|l| l.len()),
        Some(2)
    );

    let delete_args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", temp_layer_id.clone().into()),
    ]);
    let (response, _) = tool_call_process(
        &mut process,
        19,
        "delete_layer",
        delete_args.clone(),
        elicitation_caps.clone(),
    );
    let challenge = response_result(&response).clone();
    assert_eq!(s(&challenge, "resultType"), "input_required");
    assert!(challenge.get("content").is_none());
    assert!(challenge.get("structuredContent").is_none());
    assert_eq!(
        s(&challenge, "inputRequests.confirm.method"),
        "elicitation/create"
    );
    assert!(s(&challenge, "inputRequests.confirm.params.message").contains(&temp_layer_id));
    let request_state = s(&challenge, "requestState").to_string();
    assert!(request_state.contains('.'));

    let (response, _) = process.request(tools_call_request(
        20,
        "delete_layer",
        delete_args.clone(),
        elicitation_caps.clone(),
        vec![
            ("requestState", request_state.clone().into()),
            (
                "inputResponses",
                obj(vec![(
                    "confirm",
                    obj(vec![
                        ("action", "accept".into()),
                        ("content", obj(vec![("confirm", true.into())])),
                    ]),
                )]),
            ),
        ],
    ));
    let deleted = ok_envelope(&response);
    assert_eq!(n(&deleted, "data.removed.layers"), 1);
    assert_eq!(n(&deleted, "meta.revision"), 4);
    assert_eq!(s(&deleted, "meta.tool"), "delete_layer");

    let (response, _) = tool_call_process(
        &mut process,
        21,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("sections", JsonValue::array(["layers".into()])),
        ]),
        full_caps.clone(),
    );
    let structure = ok_envelope(&response);
    assert_eq!(
        resolve(&structure, "data.layers").as_array().map(|l| l.len()),
        Some(1)
    );

    // undo of delete_layer restores the empty layer; the rendered PNG is unchanged.
    let (response, _) = tool_call_process(
        &mut process,
        22,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        full_caps.clone(),
    );
    let undo1 = ok_envelope(&response);
    assert_eq!(n(&undo1, "data.revision"), 5);
    assert_eq!(s(&undo1, "data.direction"), "undo");
    assert!(b(&undo1, "data.can_redo"));
    let (response, _) = tool_call_process(
        &mut process,
        23,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        full_caps.clone(),
    );
    let (committed_preview, image_b) = preview_parts(&response);
    assert!(!(b(&committed_preview, "data.staged")));
    assert_eq!(image_b, image_a);

    // Second undo removes the created layer; third undo reverts the draw transaction.
    for id in [24i64, 25] {
        let (response, _) = tool_call_process(
            &mut process,
            id,
            "undo",
            obj(vec![("document_id", doc.clone().into())]),
            full_caps.clone(),
        );
        let undo = ok_envelope(&response);
        assert_eq!(s(&undo, "data.direction"), "undo");
        assert_eq!(n(&undo, "data.revision"), id - 18);
    }
    let (response, _) = tool_call_process(
        &mut process,
        26,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        full_caps.clone(),
    );
    let (_, image_undone) = preview_parts(&response);
    assert_ne!(image_undone, image_a);

    // redo restores the draw: the preview matches the committed pixel again.
    let (response, _) = tool_call_process(
        &mut process,
        27,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
        full_caps.clone(),
    );
    let redo = ok_envelope(&response);
    assert_eq!(n(&redo, "data.revision"), 8);
    assert_eq!(s(&redo, "data.direction"), "redo");
    assert!(b(&redo, "data.can_undo"));
    let (response, _) = tool_call_process(
        &mut process,
        28,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        full_caps.clone(),
    );
    let (_, image_redone) = preview_parts(&response);
    assert_eq!(image_redone, image_a);

    // ping works; malformed JSON gets -32700 and the stream stays usable.
    let (ping, _) = process.request(request(29, "ping", JsonValue::empty_object(), full_caps.clone()));
    assert_eq!(response_result(&ping), &JsonValue::empty_object());
    process.send_raw("{definitely not json");
    let parse_error = process.read_value();
    let rpc_error = assert_rpc_error(&parse_error, -32700);
    assert_eq!(s(&rpc_error, "message"), "Parse error");
    process.send_raw(r"[1,2,3]");
    let invalid_request = process.read_value();
    assert_rpc_error(&invalid_request, -32600);

    let (response, _) = tool_call_process(
        &mut process,
        30,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        full_caps.clone(),
    );
    let info_after = ok_envelope(&response);
    assert_eq!(n(&info_after, "data.revision"), 8);

    let (status, remaining_stdout, stderr_text) = process.finish();
    assert_eq!(status.code(), Some(0), "EOF must exit with code 0");
    assert!(
        remaining_stdout.trim().is_empty(),
        "unexpected extra stdout after EOF: {remaining_stdout}"
    );

    // stderr contains only structured JSON logs, never protocol output.
    let mut log_messages: Vec<String> = Vec::new();
    for line in stderr_text.lines().filter(|line| !line.trim().is_empty()) {
        let record = JsonValue::parse(line)
            .unwrap_or_else(|error| panic!("stderr line is not JSON ({error}): {line}"));
        assert_eq!(s(&record, "target"), "pixora-mcp");
        assert!(record.get("level").and_then(JsonValue::as_str).is_some());
        log_messages.push(s(&record, "message").to_string());
    }
    assert!(
        log_messages.iter().any(|message| message == "server_started"),
        "missing server_started log: {log_messages:?}"
    );
    assert!(log_messages.iter().any(|message| message == "tools/call"));
    assert!(
        !stderr_text.contains(&request_state),
        "MRTR token leaked to stderr"
    );
    assert!(!stderr_text.contains(&image_a), "PNG base64 leaked to stderr");
}

#[test]
fn stdio_cli_contract_and_read_only_process() {
    let exe = env!("CARGO_BIN_EXE_pixora-mcp");
    let empty_instances =
        std::env::temp_dir().join(format!("pixora-mcp-p4-empty-instances-{}", std::process::id()));
    let run_cli = |args: &[&str]| -> std::process::Output {
        Command::new(exe)
            .args(args)
            .env("PIXORA_DESKTOP_INSTANCE_DIR", &empty_instances)
            .stdin(Stdio::null())
            .output()
            .expect("run pixora-mcp CLI")
    };

    let version = run_cli(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    let expected_version = format!("pixora-mcp {}", env!("CARGO_PKG_VERSION"));
    assert!(String::from_utf8_lossy(&version.stdout).contains(expected_version.as_str()));
    let help = run_cli(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--transport"));
    assert!(help_text.contains("--headless"));
    assert!(help_text.contains("--profile"));
    assert!(help_text.contains("--read-only"));
    assert!(help_text.contains("--attach"));

    for (args, needle) in [
        (vec!["--legacy-compat", "2025-11-25"], "2025-11-25"),
        (vec!["--transport", "sse"], "not supported"),
        (
            vec!["--attach", "auto", "--headless"],
            "--headless cannot be combined with --attach",
        ),
        (
            vec!["--attach", "auto", "--workspace", "somewhere"],
            "--workspace cannot be combined with --attach",
        ),
        (vec!["--attach", ""], "requires a non-empty instance"),
        (vec!["--bind", "0.0.0.0"], "not a loopback address"),
        (vec!["--port", "70000"], "Invalid --port"),
        (vec!["--profile", "wizard"], "Unknown MCP profile"),
        (vec!["--log-level", "verbose"], "Unknown log level"),
        (vec!["--no-such-flag"], "Unknown argument"),
        (vec!["--workspace"], "requires a value"),
    ] {
        let output = run_cli(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?} should exit with code 2"
        );
        assert!(
            output.stdout.is_empty(),
            "CLI errors must not write protocol stdout: {args:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(needle),
            "args {args:?} stderr missing {needle:?}: {stderr}"
        );
    }

    // Attached mode is lazy: no Desktop instance at startup must not terminate
    // the MCP server; discovery/connect is retried when tools are called.
    let pending_attach = run_cli(&["--transport=stdio", "--attach", "auto", "--log-level", "warn"]);
    assert_eq!(pending_attach.status.code(), Some(0));
    assert!(pending_attach.stdout.is_empty());
    assert!(
        pending_attach.stderr.is_empty(),
        "warn level must suppress info logs: {}",
        String::from_utf8_lossy(&pending_attach.stderr)
    );
    let pending_instance = run_cli(&["--instance", "default", "--log-level", "warn"]);
    assert_eq!(pending_instance.status.code(), Some(0));
    assert!(pending_instance.stdout.is_empty());
    let attached_started = run_cli(&["--transport", "stdio", "--attach", "auto"]);
    assert_eq!(attached_started.status.code(), Some(0));
    let attached_stderr = String::from_utf8_lossy(&attached_started.stderr);
    let attached_lines: Vec<&str> = attached_stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(attached_lines.len(), 1, "expected one startup log line");
    let attached_record = JsonValue::parse(attached_lines[0]).expect("attached startup log is JSON");
    assert_eq!(s(&attached_record, "message"), "server_started");
    assert!(b(&attached_record, "fields.attached"));
    assert_eq!(s(&attached_record, "fields.attach_reference"), "auto");
    assert!(!b(&attached_record, "fields.attached_connected"));
    assert!(!b(&attached_record, "fields.read_only"));

    // Empty stdin (EOF immediately) exits 0; --log-level warn suppresses info logs.
    let quiet = run_cli(&["--transport=stdio", "--headless", "--log-level=warn"]);
    assert_eq!(quiet.status.code(), Some(0));
    assert!(quiet.stdout.is_empty());
    assert!(
        quiet.stderr.is_empty(),
        "warn level must not log server_started at info: {}",
        String::from_utf8_lossy(&quiet.stderr)
    );

    // Default run logs server_started as JSON on stderr only.
    let started = run_cli(&["--transport", "stdio", "--headless"]);
    assert_eq!(started.status.code(), Some(0));
    assert!(started.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&started.stderr);
    let lines: Vec<&str> = stderr.lines().filter(|line| !line.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "expected one startup log line, got: {stderr}");
    let record = JsonValue::parse(lines[0]).expect("startup log is JSON");
    assert_eq!(s(&record, "message"), "server_started");
    assert_eq!(s(&record, "target"), "pixora-mcp");
    assert_eq!(s(&record, "fields.transport"), "stdio");
    assert_eq!(s(&record, "fields.profile"), "artist");
    assert!(!(b(&record, "fields.read_only")));

    // Read-only process: catalog is narrowed and mutations are rejected as tools errors.
    let mut process = spawn_server(&[
        "--headless",
        "--profile",
        "artist",
        "--read-only",
        "--log-level",
        "error",
    ]);
    let plain_caps = caps(false, false);
    let (response, _) = process.request(request(
        1,
        "tools/list",
        JsonValue::empty_object(),
        plain_caps.clone(),
    ));
    let list = response_result(&response);
    let tools = list.get("tools").and_then(JsonValue::as_array).expect("tools");
    let names: Vec<&str> = tools.iter().map(|tool| s(tool, "name")).collect();
    assert_eq!(
        names,
        vec![
            "get_document_info",
            "get_document_structure",
            "get_layers",
            "get_pixel",
            "sample_color",
            "get_timeline",
            "get_animation_info",
            "get_palette",
            "get_canvas_info",
            "get_layer_info",
            "get_frame_info",
            "get_document_preview",
            "get_document_context",
            "get_document_changes",
            "get_image_diff",
            "inspect_region",
            "plan_operations",
            "get_history",
            "get_task_status"
        ]
    );
    let (response, _) = tool_call_process(
        &mut process,
        2,
        "draw_pixel",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
        plain_caps.clone(),
    );
    let denied = error_envelope(&response);
    assert_eq!(error_code(&denied), "READ_ONLY_PRINCIPAL");
    assert_eq!(s(&denied, "meta.tool"), "draw_pixel");
    let (response, _) = tool_call_process(
        &mut process,
        3,
        "create_document",
        obj(vec![("width", 8.into()), ("height", 8.into())]),
        plain_caps.clone(),
    );
    let denied_create = error_envelope(&response);
    assert_eq!(error_code(&denied_create), "READ_ONLY_PRINCIPAL");
    assert_eq!(
        s(&denied_create, "error.details.required_scope"),
        "documents:create"
    );

    let (status, remaining_stdout, stderr_text) = process.finish();
    assert_eq!(status.code(), Some(0));
    assert!(remaining_stdout.trim().is_empty());
    assert!(
        stderr_text.trim().is_empty(),
        "error log level suppresses info tools/call logs: {stderr_text}"
    );
}

#[test]
fn stdio_ai_context_plan_apply_verify_and_undo_roundtrip() {
    let mut process = spawn_server(&[
        "--transport",
        "stdio",
        "--headless",
        "--profile",
        "artist",
        "--log-level",
        "error",
    ]);
    let full_caps = caps(false, false);
    let (response, _) = tool_call_process(
        &mut process,
        1,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "Stdio E2E".into()),
        ]),
        full_caps.clone(),
    );
    let created = ok_envelope(&response);
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();

    // resources/read over stdio resolves the alias and exposes the context snapshot.
    let (context_response, _) = process.request(request(
        2,
        "resources/read",
        obj(vec![(
            "uri",
            "pixora://document/current/context?detail=summary".into(),
        )]),
        full_caps.clone(),
    ));
    let context_result = response_result(&context_response);
    assert_eq!(
        s(context_result, "contents.0.uri"),
        format!("pixora://documents/{doc}/context?detail=summary")
    );
    let baseline = JsonValue::parse(s(context_result, "contents.0.text")).expect("context JSON");
    let rev1 = n(&baseline, "revision");
    let epoch = s(&baseline, "revision_epoch").to_string();
    let hash1 = s(&baseline, "state_hash").to_string();

    let operations = JsonValue::array([obj(vec![
        ("op", "draw_pixel".into()),
        (
            "params",
            obj(vec![
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", 4.into()),
                ("y", 5.into()),
                ("color", color("#FF8800")),
            ]),
        ),
    ])]);
    let (plan_response, _) = tool_call_process(
        &mut process,
        3,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("include_preview", false.into()),
            ("expected_revision", rev1.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash1.clone().into()),
        ]),
        full_caps.clone(),
    );
    let planned = ok_envelope(&plan_response);
    assert!(b(&planned, "data.valid"));
    assert_eq!(n(&planned, "data.revision"), rev1);
    assert_eq!(n(&planned, "data.predicted_revision"), rev1 + 1);
    assert_eq!(s(&planned, "data.state_hash_before"), hash1);

    let (apply_response, _) = tool_call_process(
        &mut process,
        4,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations),
            ("expected_revision", rev1.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash1.clone().into()),
            ("label", "stdio guarded edit".into()),
        ]),
        full_caps.clone(),
    );
    let applied = ok_envelope(&apply_response);
    assert_eq!(n(&applied, "data.revision"), rev1 + 1);
    assert_eq!(n(&applied, "data.completed"), 1);
    assert!(s(&applied, "data.undo_entry_id").starts_with("undo_"));

    let (diff_response, _) = tool_call_process(
        &mut process,
        5,
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "base",
                obj(vec![
                    ("revision", rev1.into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
            (
                "target",
                obj(vec![
                    ("revision", (rev1 + 1).into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
        ]),
        full_caps.clone(),
    );
    let diff = ok_envelope(&diff_response);
    assert_eq!(n(&diff, "data.changed_pixels"), 1);
    assert_eq!(n(&diff, "data.bbox.x"), 4);
    assert_eq!(n(&diff, "data.bbox.y"), 5);

    let (undo_response, _) = tool_call_process(
        &mut process,
        6,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        full_caps.clone(),
    );
    let undone = ok_envelope(&undo_response);
    assert_eq!(s(&undone, "data.direction"), "undo");
    assert!(b(&undone, "data.can_redo"));
    assert!(!b(&undone, "data.can_undo"));
    let (after_undo_response, _) = process.request(request(
        7,
        "resources/read",
        obj(vec![("uri", format!("pixora://documents/{doc}/context").into())]),
        full_caps.clone(),
    ));
    let after_undo = response_result(&after_undo_response);
    let after_undo_ctx = JsonValue::parse(s(after_undo, "contents.0.text")).expect("context JSON");
    assert_eq!(s(&after_undo_ctx, "state_hash"), hash1);

    let (status, remaining_stdout, stderr_text) = process.finish();
    assert_eq!(status.code(), Some(0));
    assert!(remaining_stdout.trim().is_empty());
    assert!(
        stderr_text.trim().is_empty(),
        "error log level suppresses info logs: {stderr_text}"
    );
}
