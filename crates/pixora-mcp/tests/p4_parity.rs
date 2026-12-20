//! P4 parity tests: every tool call through MCP returns the same envelope and
//! data as calling the Application API directly on an identically seeded app.

mod common;

use common::*;
use pixora_app::{CallOptions, JsonValue, OriginMeta};

fn direct_options(server: &pixora_mcp::McpServer, id: i64) -> CallOptions {
    let mut options = CallOptions::new(server.principal().clone());
    options.origin = OriginMeta {
        agent: Some("test-host/1.0".into()),
        task_id: None,
        correlation_id: Some(format!("mcp:i:{id}")),
    };
    options
}

fn remove_preview_b64(envelope: &mut JsonValue) -> Option<String> {
    let data = envelope.as_object_mut()?.get_mut("data")?.as_object_mut()?;
    let preview = data.get_mut("preview")?.as_object_mut()?;
    preview
        .remove("bytes_base64")
        .and_then(|value| value.as_str().map(str::to_string))
}

fn parity_call(a: &mut McpTest, b: &mut McpTest, id: i64, tool: &str, args: JsonValue) -> JsonValue {
    let options = direct_options(&a.server, id);
    let direct = a.server.app_mut().execute(tool, args.clone(), &options);
    let response = tool_call_one(&mut b.server, id, tool, args, caps(true, true));
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error for {tool}: {}",
        response.to_json_string()
    );
    let result = response_result(&response);
    let direct_ok = direct.get("ok").and_then(JsonValue::as_bool) == Some(true);
    assert_eq!(
        result.get("isError").and_then(JsonValue::as_bool),
        Some(!direct_ok),
        "isError mismatch for {tool}: {}",
        response.to_json_string()
    );
    let mut structured = result
        .get("structuredContent")
        .cloned()
        .unwrap_or_else(|| panic!("missing structuredContent for {tool}"));
    let mcp_text = structured.to_json_string();
    let removed_tool = structured
        .as_object_mut()
        .and_then(|obj| obj.get_mut("meta"))
        .and_then(JsonValue::as_object_mut)
        .and_then(|meta| meta.remove("tool"));
    assert_eq!(
        removed_tool,
        Some(JsonValue::String(tool.to_string())),
        "meta.tool mismatch for {tool}"
    );
    let content = result
        .get("content")
        .and_then(JsonValue::as_array)
        .unwrap_or_else(|| panic!("missing content for {tool}"));
    let mut expected = direct;
    if tool == "get_document_preview" && direct_ok {
        assert_eq!(
            content.len(),
            3,
            "preview content must be image + text + resource_link: {}",
            response.to_json_string()
        );
        assert_eq!(s(&content[0], "type"), "image");
        assert_eq!(s(&content[0], "mimeType"), "image/png");
        let image_b64 = s(&content[0], "data").to_string();
        assert!(!image_b64.is_empty());
        assert_eq!(s(&content[1], "type"), "text");
        assert_eq!(s(&content[1], "text"), mcp_text);
        assert_eq!(s(&content[2], "type"), "resource_link");
        assert_eq!(s(&content[2], "uri"), s(&structured, "data.resource_uri"));
        assert_eq!(s(&content[2], "mimeType"), "image/png");
        let direct_b64 =
            remove_preview_b64(&mut expected).expect("direct preview envelope carries bytes_base64");
        assert_eq!(direct_b64, image_b64, "preview PNG content mismatch");
        assert!(
            remove_preview_b64(&mut structured).is_none(),
            "MCP preview structuredContent must not duplicate bytes_base64"
        );
    } else {
        assert_eq!(
            content.len(),
            1,
            "unexpected content for {tool}: {}",
            response.to_json_string()
        );
        assert_eq!(s(&content[0], "type"), "text");
        assert_eq!(s(&content[0], "text"), mcp_text);
    }
    assert_eq!(
        structured,
        expected,
        "MCP/direct parity mismatch for {tool}: mcp={} direct={}",
        structured.to_json_string(),
        expected.to_json_string()
    );
    structured
}

fn palette_color(index: i64) -> JsonValue {
    obj(vec![("palette_index", index.into())])
}

#[test]
fn mcp_tool_calls_match_direct_application_api_envelopes() {
    let mut api = artist_server();
    let mut mcp = artist_server();

    let create_args = obj(vec![
        ("width", 16.into()),
        ("height", 16.into()),
        ("color_mode", "indexed".into()),
        ("name", "Parity".into()),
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
                ("name", "Parity palette".into()),
            ]),
        ),
    ]);
    let created = parity_call(&mut api, &mut mcp, 1, "create_document", create_args);
    let doc = s(&created, "data.document_id").to_string();
    let layer0 = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();

    parity_call(
        &mut api,
        &mut mcp,
        2,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        3,
        "get_canvas_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let top_res = parity_call(
        &mut api,
        &mut mcp,
        4,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
    );
    let top = s(&top_res, "data.layer_id").to_string();
    assert_eq!(n(&top_res, "data.order"), 1);

    parity_call(
        &mut api,
        &mut mcp,
        5,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
            ("color", palette_color(1)),
            ("expected_revision", 1.into()),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        6,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            ("from", point(0, 0)),
            ("to", point(10, 5)),
            ("color", palette_color(2)),
            ("width", 1.into()),
            ("pixel_perfect", true.into()),
            ("ink", "normal".into()),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        7,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", palette_color(3)),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        8,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 4.into()),
            ("y", 4.into()),
            ("color", palette_color(2)),
            ("tolerance", 0.into()),
            ("contiguous", true.into()),
            ("connectivity", 4.into()),
            ("source", "active_layer".into()),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        9,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        10,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "layer".into()),
            ("frame_id", frame.clone().into()),
            ("layer_id", top.clone().into()),
            ("scale", 1.into()),
            ("background", "transparent".into()),
        ]),
    );
    let begin = parity_call(
        &mut api,
        &mut mcp,
        11,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "Parity tx".into()),
            ("expected_revision", 5.into()),
        ]),
    );
    let tx = s(&begin, "data.transaction_id").to_string();
    parity_call(
        &mut api,
        &mut mcp,
        12,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 5.into()),
            ("y", 1.into()),
            ("color", palette_color(1)),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        13,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 10.into()),
                    ("y", 10.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", palette_color(3)),
        ]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        14,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.clone().into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
    );
    let commit = parity_call(
        &mut api,
        &mut mcp,
        15,
        "commit_transaction",
        obj(vec![
            ("transaction_id", tx.clone().into()),
            ("label", "Parity commit".into()),
            ("expected_revision", 5.into()),
        ]),
    );
    assert!(b(&commit, "data.committed"));
    let rev_after_commit = n(&commit, "data.revision");

    let undo = parity_call(
        &mut api,
        &mut mcp,
        16,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&undo, "data.revision"), rev_after_commit + 1);
    parity_call(
        &mut api,
        &mut mcp,
        17,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        18,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    parity_call(
        &mut api,
        &mut mcp,
        19,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "sections",
                JsonValue::array([
                    "canvas".into(),
                    "layers".into(),
                    "frames".into(),
                    "tags".into(),
                    "palettes".into(),
                ]),
            ),
        ]),
    );

    // apply_operations: atomic success, atomic failure/rollback, non-atomic partial.
    let good_plan = obj(vec![
        ("document_id", doc.clone().into()),
        ("label", "Parity plan".into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_line".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("from", point(2, 12)),
                            ("to", point(9, 12)),
                            ("color", palette_color(4)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 0.into()),
                            ("y", 0.into()),
                            ("color", palette_color(1)),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let applied = parity_call(&mut api, &mut mcp, 20, "apply_operations", good_plan);
    assert_eq!(n(&applied, "data.completed"), 2);

    let bad_plan = obj(vec![
        ("document_id", doc.clone().into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 6.into()),
                            ("y", 6.into()),
                            ("color", palette_color(1)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 999.into()),
                            ("y", 6.into()),
                            ("color", palette_color(1)),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    parity_call(&mut api, &mut mcp, 21, "apply_operations", bad_plan);

    let partial_plan = obj(vec![
        ("document_id", doc.clone().into()),
        ("atomic", false.into()),
        ("stop_on_error", false.into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 7.into()),
                            ("y", 7.into()),
                            ("color", palette_color(3)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 999.into()),
                            ("y", 7.into()),
                            ("color", palette_color(3)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", top.clone().into()),
                            ("x", 8.into()),
                            ("y", 7.into()),
                            ("color", palette_color(3)),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let partial = parity_call(&mut api, &mut mcp, 22, "apply_operations", partial_plan);
    assert_eq!(n(&partial, "data.completed"), 2);
    assert_eq!(n(&partial, "data.failed_count"), 1);

    parity_call(
        &mut api,
        &mut mcp,
        23,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_index", 0.into()),
            ("scale", 1.into()),
            ("background", "transparent".into()),
        ]),
    );

    // Rollback lifecycle: stage, rollback, then reuse of the rolled-back tx errors identically.
    let rollback_begin = parity_call(
        &mut api,
        &mut mcp,
        24,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "Parity rollback".into()),
        ]),
    );
    let rollback_tx = s(&rollback_begin, "data.transaction_id").to_string();
    parity_call(
        &mut api,
        &mut mcp,
        25,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", rollback_tx.clone().into()),
            ("layer_id", top.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 6.into()),
            ("y", 2.into()),
            ("color", palette_color(1)),
        ]),
    );
    let rolled_back = parity_call(
        &mut api,
        &mut mcp,
        26,
        "rollback_transaction",
        obj(vec![("transaction_id", rollback_tx.clone().into())]),
    );
    assert!(b(&rolled_back, "data.rolled_back"));
    let conflict = parity_call(
        &mut api,
        &mut mcp,
        27,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", rollback_tx.clone().into()),
            ("x", 6.into()),
            ("y", 3.into()),
            ("color", palette_color(1)),
        ]),
    );
    assert_eq!(error_code(&conflict), "CONFLICT");
    let final_info = parity_call(
        &mut api,
        &mut mcp,
        28,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(s(&final_info, "data.document_id"), doc);
    assert_eq!(n(&final_info, "data.counts.layers"), 2);
    let _ = layer0;
}
