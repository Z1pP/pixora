//! P4 protocol tests: discovery, version checks, profiles, pagination and the
//! in-memory vertical slice (create -> transaction -> draw -> preview -> commit -> undo).

mod common;

use common::*;
use pixora_app::{base64_decode, JsonValue};

#[test]
fn discover_protocol_version_profiles_and_catalog_pagination() {
    let mut t = limited_page_server();
    // server/discover is allowed without _meta for bootstrap.
    let bootstrap = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", 1.into()),
            ("method", "server/discover".into()),
            ("params", JsonValue::empty_object()),
        ]),
    );
    let response = find_response(&bootstrap, 1);
    let result = response_result(&response);
    assert_eq!(s(result, "protocolVersions.0"), "2026-07-28");
    assert!(b(result, "capabilities.tools.listChanged"));
    assert!(b(result, "capabilities.resources.subscribe"));
    assert!(!(b(result, "capabilities.prompts.listChanged")));
    assert!(result
        .get("capabilities")
        .and_then(|c| c.get("extensions"))
        .and_then(|e| e.get("io.modelcontextprotocol/tasks"))
        .is_some());
    assert_eq!(s(result, "serverInfo.name"), "pixora-mcp");
    assert!(!s(result, "instructions").is_empty());

    // Unsupported protocol version: JSON-RPC error with supportedVersions, no execution.
    let bad_meta = obj(vec![(
        "io.modelcontextprotocol/protocolVersion",
        "1999-01-01".into(),
    )]);
    let bad = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", 2.into()),
            ("method", "tools/list".into()),
            ("params", obj(vec![("_meta", bad_meta)])),
        ]),
    );
    let err = assert_rpc_error(&find_response(&bad, 2), -32602);
    assert_eq!(s(&err, "data.reason"), "unsupported_protocol_version");
    assert_eq!(s(&err, "data.requestedVersion"), "1999-01-01");
    assert_eq!(s(&err, "data.supportedVersions.0"), "2026-07-28");

    // Missing protocolVersion is rejected on regular requests.
    let missing = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", 3.into()),
            ("method", "tools/list".into()),
            ("params", JsonValue::empty_object()),
        ]),
    );
    let err = assert_rpc_error(&find_response(&missing, 3), -32602);
    assert_eq!(s(&err, "data.reason"), "protocol_version_required");
    assert_eq!(s(&err, "data.supportedVersions.0"), "2026-07-28");

    // Pagination and deterministic order (artist page size = 4 in this server).
    let caps = caps(false, false);
    let mut cursor: Option<String> = None;
    let mut names = Vec::new();
    let mut first_page_shape_checked = false;
    let mut id = 10i64;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let msgs = send(&mut t.server, request(id, "tools/list", params, caps.clone()));
        let response = find_response(&msgs, id);
        let result = response_result(&response);
        assert_eq!(s(result, "resultType"), "complete");
        assert_eq!(n(result, "ttlMs"), 300_000);
        assert_eq!(s(result, "cacheScope"), "private");
        let tools = result
            .get("tools")
            .and_then(JsonValue::as_array)
            .expect("tools array");
        assert!(!tools.is_empty());
        if !first_page_shape_checked {
            first_page_shape_checked = true;
            assert_eq!(tools.len(), 4);
            let first = &tools[0];
            assert_eq!(s(first, "name"), "create_document");
            assert!(!(b(first, "annotations.readOnlyHint")));
            assert!(!(b(first, "annotations.destructiveHint")));
            assert!(!(b(first, "annotations.openWorldHint")));
            assert!(!s(first, "description").is_empty());
            let schema = first.get("inputSchema").expect("inputSchema");
            assert_eq!(s(schema, "type"), "object");
            assert!(!(b(schema, "additionalProperties")));
            assert!(schema
                .get("required")
                .and_then(JsonValue::as_array)
                .is_some_and(|r| r.len() == 2));
            assert!(schema.get("$defs").and_then(JsonValue::as_object).is_some());
            assert!(first
                .get("outputSchema")
                .and_then(|o| o.get("properties"))
                .is_some());
        }
        for tool in tools {
            names.push(s(tool, "name").to_string());
        }
        match result.get("nextCursor").and_then(JsonValue::as_str) {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
        id += 1;
    }
    assert_eq!(names.len(), 68);
    let unique: std::collections::BTreeSet<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), 68);
    assert_eq!(names[0], "create_document");
    assert_eq!(names[63], "cancel_task");
    assert!(names.iter().any(|n| n == "delete_layer"));
    assert!(names.iter().any(|n| n == "apply_operations"));

    // Invalid cursor and stale-scope cursor are protocol errors.
    let bad_cursor = send(
        &mut t.server,
        request(
            50,
            "tools/list",
            obj(vec![("cursor", "not-a-cursor".into())]),
            caps.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_cursor, 50), -32602);
    let valid_cursor = {
        let msgs = send(
            &mut t.server,
            request(51, "tools/list", JsonValue::empty_object(), caps.clone()),
        );
        let response = find_response(&msgs, 51);
        s(response_result(&response), "nextCursor").to_string()
    };
    let mut viewer = viewer_server();
    let stale = send(
        &mut viewer.server,
        request(
            52,
            "tools/list",
            obj(vec![("cursor", valid_cursor.into())]),
            caps.clone(),
        ),
    );
    assert_rpc_error(&find_response(&stale, 52), -32602);

    // Viewer profile: read-only catalog (14 tools) and write attempts are rejected.
    let mut viewer_cursor: Option<String> = None;
    let mut viewer_names = Vec::new();
    let mut id = 60i64;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &viewer_cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let msgs = send(
            &mut viewer.server,
            request(id, "tools/list", params, caps.clone()),
        );
        let response = find_response(&msgs, id);
        let result = response_result(&response);
        for tool in result.get("tools").and_then(JsonValue::as_array).unwrap() {
            viewer_names.push(s(tool, "name").to_string());
        }
        viewer_cursor = result
            .get("nextCursor")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        if viewer_cursor.is_none() {
            break;
        }
        id += 1;
    }
    assert_eq!(
        viewer_names,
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
    let denied = tool_error(
        &mut viewer.server,
        70,
        "draw_pixel",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&denied), "READ_ONLY_PRINCIPAL");
    assert_eq!(s(&denied, "meta.tool"), "draw_pixel");

    // Exporter profile also lacks document write scopes.
    let mut exporter = build_server(
        pixora_app::Policy::for_tests(),
        pixora_mcp::Profile::Exporter,
        false,
        |_| {},
    );
    let msgs = send(
        &mut exporter.server,
        request(71, "tools/list", JsonValue::empty_object(), caps.clone()),
    );
    let list = find_response(&msgs, 71);
    let tools = response_result(&list)
        .get("tools")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert!(tools
        .iter()
        .all(|tool| !s(tool, "name").starts_with("draw") && s(tool, "name") != "create_document"));

    // Unknown methods/payloads and modern-mode initialize.
    let init = send(
        &mut t.server,
        request(80, "initialize", JsonValue::empty_object(), caps.clone()),
    );
    assert_rpc_error(&find_response(&init, 80), -32601);
    let unknown = send(
        &mut t.server,
        request(81, "unknown/method", JsonValue::empty_object(), caps.clone()),
    );
    assert_rpc_error(&find_response(&unknown, 81), -32601);
    let bad_params = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", 82.into()),
            ("method", "tools/list".into()),
            ("params", JsonValue::Array(Vec::new())),
        ]),
    );
    assert_rpc_error(&find_response(&bad_params, 82), -32602);
    let parse_lines = t.server.handle_line("{not json");
    assert_eq!(parse_lines.len(), 1);
    let parsed = JsonValue::parse(&parse_lines[0]).unwrap();
    assert_rpc_error(&parsed, -32700);
    let notification = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("method", "notifications/progress_unknown".into()),
        ]),
    );
    assert!(notification.is_empty());
    let ping = send(
        &mut t.server,
        request(83, "ping", JsonValue::empty_object(), caps.clone()),
    );
    assert_eq!(
        response_result(&find_response(&ping, 83)),
        &JsonValue::empty_object()
    );
}

#[test]
fn strict_schema_validation_and_api_error_mapping() {
    let mut t = artist_server();
    let caps = caps(true, true);
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    assert_eq!(n(&created, "data.revision"), 1);
    assert_eq!(s(&created, "meta.tool"), "create_document");
    assert_eq!(s(&created, "meta.document_id"), doc.as_str());

    // Tool execution errors keep the MCP CallToolResult shape and structuredContent.
    let extra_field = tool_error(
        &mut t.server,
        2,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
            ("corner_radius", 4.into()),
        ]),
    );
    assert_eq!(error_code(&extra_field), "INVALID_ARGUMENT");
    assert_eq!(s(&extra_field, "error.details.field"), "corner_radius");
    assert_eq!(s(&extra_field, "meta.tool"), "draw_pixel");
    assert!(!(b(&extra_field, "error.retryable")));

    let missing_color = tool_error(
        &mut t.server,
        3,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
    );
    assert_eq!(error_code(&missing_color), "INVALID_ARGUMENT");
    assert_eq!(s(&missing_color, "error.details.field"), "color");

    let bad_range = tool_error(
        &mut t.server,
        4,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", (-1i64).into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&bad_range), "INVALID_ARGUMENT");
    assert_eq!(s(&bad_range, "error.details.field"), "x");

    let bad_type = tool_error(
        &mut t.server,
        5,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 2.into()),
                    ("height", 2.into()),
                ]),
            ),
            ("filled", "yes".into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&bad_type), "INVALID_ARGUMENT");
    assert_eq!(s(&bad_type, "error.details.field"), "filled");

    let bad_enum = tool_error(
        &mut t.server,
        6,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
            ("ink", "lock_alpha".into()),
        ]),
    );
    assert_eq!(error_code(&bad_enum), "INVALID_ARGUMENT");
    assert_eq!(s(&bad_enum, "error.details.field"), "ink");

    // Protocol-level errors vs tool execution errors.
    let unknown = send(
        &mut t.server,
        tools_call_request(7, "no_such_tool", obj(vec![]), caps.clone(), vec![]),
    );
    let err = assert_rpc_error(&find_response(&unknown, 7), -32602);
    assert_eq!(s(&err, "data.reason"), "unknown_tool");
    let mut bad_args_request = tools_call_request(8, "draw_pixel", obj(vec![]), caps.clone(), vec![]);
    if let Some(obj) = bad_args_request.as_object_mut() {
        if let Some(params) = obj.get_mut("params").and_then(JsonValue::as_object_mut) {
            params.insert("arguments".into(), JsonValue::String("not-an-object".into()));
        }
    }
    let bad_args = send(&mut t.server, bad_args_request);
    assert_rpc_error(&find_response(&bad_args, 8), -32602);

    // API domain errors are mapped as tool execution errors (isError=true).
    let out_of_bounds = tool_error(
        &mut t.server,
        9,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 99.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&out_of_bounds), "OUT_OF_BOUNDS");
    let missing_doc = tool_error(
        &mut t.server,
        10,
        "get_document_info",
        obj(vec![("document_id", "doc_missing".into())]),
    );
    assert_eq!(error_code(&missing_doc), "DOCUMENT_NOT_FOUND");
    let mut fresh = artist_server();
    let no_active = tool_error(
        &mut fresh.server,
        11,
        "get_document_info",
        obj(vec![("document_id", "active".into())]),
    );
    assert_eq!(error_code(&no_active), "NO_ACTIVE_DOCUMENT");

    // A valid call returns content[0] text equal to structuredContent JSON.
    let response = tool_call_one(
        &mut t.server,
        12,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        caps.clone(),
    );
    let result = response_result(&response);
    let structured = result.get("structuredContent").unwrap();
    let content = result.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(s(&content[0], "type"), "text");
    assert_eq!(s(&content[0], "text"), structured.to_json_string());
    assert_eq!(s(structured, "meta.tool"), "get_document_info");
    assert_eq!(n(structured, "meta.revision"), 1);
}

#[test]
fn headless_vertical_slice_through_mcp() {
    let mut t = artist_server();
    let caps = caps(true, true);
    // Before creating any document, active-document queries fail with the API code.
    let no_active = tool_error(&mut t.server, 1, "get_canvas_info", JsonValue::empty_object());
    assert_eq!(error_code(&no_active), "NO_ACTIVE_DOCUMENT");

    let created = create_document(
        &mut t.server,
        2,
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "indexed".into()),
            ("name", "Slice".into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([
                            "#00000000".into(),
                            "#FF0000".into(),
                            "#00FF00".into(),
                            "#0000FF".into(),
                            "#FFFF00".into(),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                ]),
            ),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();
    assert_eq!(n(&created, "data.revision"), 1);
    assert_eq!(s(&created, "meta.document_id"), doc.as_str());

    let canvas = tool_success(
        &mut t.server,
        3,
        "get_canvas_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&canvas, "data.width"), 16);
    assert_eq!(n(&canvas, "data.height"), 16);
    assert_eq!(s(&canvas, "data.color_mode"), "indexed");
    assert_eq!(n(&canvas, "data.transparent_index"), 0);
    assert_eq!(n(&canvas, "data.frame_count"), 1);

    let structure = tool_success(
        &mut t.server,
        4,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "sections",
                JsonValue::array(["canvas".into(), "layers".into(), "frames".into()]),
            ),
        ]),
    );
    assert_eq!(s(&structure, "data.layers.0.id"), layer.as_str());
    assert_eq!(n(&structure, "data.frames.total"), 1);

    let begin = tool_success(
        &mut t.server,
        5,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "AI: vertical slice".into()),
            ("expected_revision", 1.into()),
        ]),
    );
    let tx = s(&begin, "data.transaction_id").to_string();
    assert_eq!(n(&begin, "data.base_revision"), 1);
    assert_eq!(s(&begin, "meta.transaction_id"), tx.as_str());

    let pixel = tool_success(
        &mut t.server,
        6,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", obj(vec![("palette_index", 1.into())])),
        ]),
    );
    assert_eq!(n(&pixel, "data.changed.pixels_changed"), 1);
    assert_eq!(n(&pixel, "meta.revision"), 1);
    assert_eq!(s(&pixel, "meta.transaction_id"), tx);
    assert_eq!(
        pixel.get("meta").and_then(|m| m.get("undo_entry_id")),
        Some(&JsonValue::Null)
    );

    let line = tool_success(
        &mut t.server,
        7,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("from", point(0, 15)),
            ("to", point(15, 0)),
            ("color", obj(vec![("palette_index", 2.into())])),
            ("width", 2.into()),
        ]),
    );
    assert!(b(&line, "ok"));
    assert_eq!(s(&line, "data.changed.layer_id"), layer);

    let rect = tool_success(
        &mut t.server,
        8,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 4.into()),
                    ("y", 4.into()),
                    ("width", 5.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", obj(vec![("palette_index", 3.into())])),
        ]),
    );
    assert_eq!(n(&rect, "data.changed.pixels_changed"), 25);

    let fill = tool_success(
        &mut t.server,
        9,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", obj(vec![("palette_index", 4.into())])),
            ("tolerance", 0.into()),
        ]),
    );
    assert!(b(&fill, "ok"));

    // Staged preview: image content + structured metadata + resource_link, deterministic PNG.
    let staged_preview = tool_call_one(
        &mut t.server,
        10,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        caps.clone(),
    );
    let preview_result = response_result(&staged_preview);
    let content = preview_result
        .get("content")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[0], "mimeType"), "image/png");
    let image_b64 = s(&content[0], "data").to_string();
    assert!(!image_b64.is_empty());
    let png = base64_decode(&image_b64).expect("preview image base64");
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    assert_eq!(s(&content[1], "type"), "text");
    assert_eq!(content.len(), 3);
    assert_eq!(s(&content[2], "type"), "resource_link");
    assert!(s(&content[2], "uri").starts_with("pixora://artifacts/art_"));
    assert_eq!(
        s(&content[2], "uri"),
        s(preview_result, "structuredContent.data.resource_uri")
    );
    let preview_structured = preview_result.get("structuredContent").unwrap();
    assert!(b(preview_structured, "data.staged"));
    assert_eq!(n(preview_structured, "data.width"), 32);
    assert_eq!(n(preview_structured, "data.source_size.width"), 16);
    assert!(preview_structured
        .get("data")
        .and_then(|d| d.get("preview"))
        .and_then(|p| p.get("bytes_base64"))
        .is_none());
    assert_eq!(n(preview_structured, "data.revision"), 1);

    // Commit publishes one revision / one Undo entry.
    let commit = tool_success(
        &mut t.server,
        11,
        "commit_transaction",
        obj(vec![
            ("transaction_id", tx.clone().into()),
            ("label", "AI: vertical slice commit".into()),
            ("expected_revision", 1.into()),
        ]),
    );
    assert_eq!(n(&commit, "data.revision"), 2);
    assert!(b(&commit, "data.committed"));
    assert!(!(b(&commit, "data.no_change")));
    assert!(s(&commit, "data.undo_entry_id").starts_with("undo_"));
    assert_eq!(s(&commit, "meta.transaction_id"), tx);

    let committed_preview = tool_call_one(
        &mut t.server,
        12,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        caps.clone(),
    );
    let committed_image = s(response_result(&committed_preview), "content.0.data").to_string();
    assert_eq!(committed_image, image_b64);
    assert!(
        !(b(
            response_result(&committed_preview)
                .get("structuredContent")
                .unwrap(),
            "data.staged"
        ))
    );

    let info = tool_success(
        &mut t.server,
        13,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&info, "data.revision"), 2);
    assert!(b(&info, "data.saved.is_modified"));
    assert_eq!(n(&info, "data.counts.layers"), 1);

    // Undo/redo with preview difference.
    let undo = tool_success(
        &mut t.server,
        14,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&undo, "data.revision"), 3);
    assert_eq!(s(&undo, "data.direction"), "undo");
    assert!(b(&undo, "data.can_redo"));
    let undone_preview = tool_call_one(
        &mut t.server,
        15,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        caps.clone(),
    );
    let undone_image = s(response_result(&undone_preview), "content.0.data").to_string();
    assert_ne!(undone_image, image_b64);
    let redo = tool_success(
        &mut t.server,
        16,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&redo, "data.revision"), 4);
    assert!(b(&redo, "data.can_undo"));

    // create_layer + layer query + duplicate_frame in a second document.
    let layer_res = tool_success(
        &mut t.server,
        17,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
    );
    let top = s(&layer_res, "data.layer_id").to_string();
    assert_eq!(n(&layer_res, "data.order"), 1);
    let frame_res = tool_success(
        &mut t.server,
        18,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame.clone().into())])),
            ("mode", "copy".into()),
        ]),
    );
    let new_frame = s(&frame_res, "data.frame_id").to_string();
    assert_ne!(new_frame, frame);
    assert_eq!(n(&frame_res, "data.copied_cels"), 1);
    let draw_top = tool_success(
        &mut t.server,
        19,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", new_frame.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("palette_index", 1.into())])),
        ]),
    );
    assert!(b(&draw_top, "ok"));
    let _ = s(&draw_top, "data.changed.layer_id");
}

#[test]
fn legacy_initialize_handshake_and_legacy_shapes_are_supported() {
    let mut t = artist_server();
    let raw = |id: i64, method: &str, params: JsonValue| {
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", id.into()),
            ("method", method.into()),
            ("params", params),
        ])
    };

    // Standard MCP `initialize` without 2026-07-28 `_meta` envelopes (OpenCode/OpenChamber default).
    let init = send(
        &mut t.server,
        raw(
            1,
            "initialize",
            obj(vec![
                ("protocolVersion", "2025-11-25".into()),
                (
                    "capabilities",
                    obj(vec![
                        ("elicitation", JsonValue::empty_object()),
                        ("roots", obj(vec![("listChanged", true.into())])),
                    ]),
                ),
                (
                    "clientInfo",
                    obj(vec![("name", "opencode".into()), ("version", "2.3.0".into())]),
                ),
            ]),
        ),
    );
    let init_result = response_result(&find_response(&init, 1)).clone();
    assert_eq!(s(&init_result, "protocolVersion"), "2025-11-25");
    assert_eq!(s(&init_result, "serverInfo.name"), "pixora-mcp");
    assert!(init_result
        .get("capabilities")
        .and_then(|caps| caps.get("tools"))
        .is_some());
    assert!(!s(&init_result, "instructions").is_empty());
    assert!(init_result.get("resultType").is_none());

    let initialized = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("method", "notifications/initialized".into()),
        ]),
    );
    assert!(initialized.is_empty(), "notification must not produce a response");

    // Legacy clients send no _meta on later requests, get the full catalog in one page
    // and receive classic result shapes (no resultType/ttlMs/cacheScope/nextCursor).
    let list = send(&mut t.server, raw(2, "tools/list", JsonValue::empty_object()));
    let list_result = response_result(&find_response(&list, 2)).clone();
    assert!(list_result.get("resultType").is_none());
    assert!(list_result.get("ttlMs").is_none());
    assert!(list_result.get("cacheScope").is_none());
    assert!(list_result.get("nextCursor").is_none());
    let legacy_tools = list_result
        .get("tools")
        .and_then(JsonValue::as_array)
        .expect("legacy tools array");
    assert_eq!(legacy_tools.len(), 68);
    assert_eq!(s(&legacy_tools[0], "name"), "create_document");

    let create = send(
        &mut t.server,
        raw(
            3,
            "tools/call",
            obj(vec![
                ("name", "create_document".into()),
                (
                    "arguments",
                    obj(vec![
                        ("width", 8.into()),
                        ("height", 8.into()),
                        ("color_mode", "rgba".into()),
                        ("name", "Legacy Client".into()),
                    ]),
                ),
            ]),
        ),
    );
    let create_result = response_result(&find_response(&create, 3)).clone();
    assert!(create_result.get("resultType").is_none());
    assert_eq!(
        create_result.get("isError").and_then(JsonValue::as_bool),
        Some(false)
    );
    let create_env = create_result.get("structuredContent").expect("structuredContent");
    assert!(b(create_env, "ok"));
    let doc = s(create_env, "data.document_id").to_string();
    assert!(doc.starts_with("doc_"));

    // Legacy protocol has no MRTR input_required round-trip: destructive tools first
    // return an actionable NEEDS_CONFIRMATION error, then accept explicit confirm=true.
    let create_layer = send(
        &mut t.server,
        raw(
            4,
            "tools/call",
            obj(vec![
                ("name", "create_layer".into()),
                (
                    "arguments",
                    obj(vec![("document_id", doc.clone().into()), ("name", "Temp".into())]),
                ),
            ]),
        ),
    );
    let layer_result = response_result(&find_response(&create_layer, 4)).clone();
    assert_eq!(
        layer_result.get("isError").and_then(JsonValue::as_bool),
        Some(false)
    );
    let layer_env = layer_result.get("structuredContent").expect("structuredContent");
    let layer_id = s(layer_env, "data.layer_id").to_string();
    let delete_no_confirm = send(
        &mut t.server,
        raw(
            5,
            "tools/call",
            obj(vec![
                ("name", "delete_layer".into()),
                (
                    "arguments",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", layer_id.clone().into()),
                    ]),
                ),
            ]),
        ),
    );
    let delete_result = response_result(&find_response(&delete_no_confirm, 5)).clone();
    assert!(delete_result.get("resultType").is_none());
    assert_eq!(
        delete_result.get("isError").and_then(JsonValue::as_bool),
        Some(true)
    );
    let delete_env = delete_result.get("structuredContent").expect("structuredContent");
    assert_eq!(s(delete_env, "error.code"), "NEEDS_CONFIRMATION");
    assert_eq!(s(delete_env, "error.details.reason"), "confirmation_required");
    let delete_confirmed = send(
        &mut t.server,
        raw(
            6,
            "tools/call",
            obj(vec![
                ("name", "delete_layer".into()),
                (
                    "arguments",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", layer_id.into()),
                        ("confirm", true.into()),
                    ]),
                ),
            ]),
        ),
    );
    let confirmed_result = response_result(&find_response(&delete_confirmed, 6)).clone();
    assert_eq!(
        confirmed_result.get("isError").and_then(JsonValue::as_bool),
        Some(false)
    );

    let resources = send(&mut t.server, raw(7, "resources/list", JsonValue::empty_object()));
    let resources_result = response_result(&find_response(&resources, 7)).clone();
    assert!(resources_result.get("resultType").is_none());
    assert!(resources_result
        .get("resources")
        .and_then(JsonValue::as_array)
        .is_some());
    let prompts = send(&mut t.server, raw(8, "prompts/list", JsonValue::empty_object()));
    let prompts_result = response_result(&find_response(&prompts, 8)).clone();
    assert!(prompts_result.get("resultType").is_none());
    assert_eq!(
        prompts_result
            .get("prompts")
            .and_then(JsonValue::as_array)
            .map(|items| items.len()),
        Some(8)
    );

    // Legacy responses are single-shot: progress notifications are omitted
    // because clients such as OpenCode dispatch them asynchronously and report
    // an unknown progress token after the response clears the handler.
    let progress_call = send(
        &mut t.server,
        obj(vec![
            ("jsonrpc", "2.0".into()),
            ("id", 9.into()),
            ("method", "tools/call".into()),
            (
                "params",
                obj(vec![
                    ("name", "get_document_info".into()),
                    ("arguments", obj(vec![("document_id", doc.clone().into())])),
                    ("_meta", obj(vec![("progressToken", 77.into())])),
                ]),
            ),
        ]),
    );
    assert_eq!(
        progress_call.len(),
        1,
        "legacy tools/call must not emit progress notifications"
    );
    assert_eq!(progress_call[0].get("id").and_then(JsonValue::as_i64), Some(9));
    assert!(progress_call[0].get("result").is_some());
}
