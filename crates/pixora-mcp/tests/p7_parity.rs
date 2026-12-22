//! P7 parity tests: every one of the 63 MCP tools is exercised through
//! `tools/call` and compared byte-for-byte (structuredContent) with a direct
//! Application API call on an identically seeded app.
//!
//! Two independent apps are driven through the same call sequence, each with
//! its own temporary workspace root.

mod common;

use std::collections::BTreeSet;

use common::*;
use pixora_app::{CallOptions, ConfirmationPolicy, JsonValue, OriginMeta, Policy};
use pixora_mcp::{catalog, Profile};
use pixora_testkit::TempWorkspace;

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

struct Scenario {
    api: McpTest,
    mcp: McpTest,
    covered: BTreeSet<String>,
    next_id: i64,
}

impl Scenario {
    fn new() -> (Self, TempWorkspace, TempWorkspace) {
        let ws_api = TempWorkspace::new("p7-parity-api");
        let ws_mcp = TempWorkspace::new("p7-parity-mcp");
        let policy = || {
            let mut policy = Policy::for_tests();
            policy.mcp.confirmation_policy = ConfirmationPolicy::Disabled;
            policy
        };
        let api_root = ws_api.root().to_string_lossy().into_owned();
        let mcp_root = ws_mcp.root().to_string_lossy().into_owned();
        let api = build_server(policy(), Profile::Artist, false, move |config| {
            config.workspace_root = Some(api_root);
        });
        let mcp = build_server(policy(), Profile::Artist, false, move |config| {
            config.workspace_root = Some(mcp_root);
        });
        (
            Self {
                api,
                mcp,
                covered: BTreeSet::new(),
                next_id: 1,
            },
            ws_api,
            ws_mcp,
        )
    }

    fn call(&mut self, tool: &str, args: JsonValue) -> JsonValue {
        let id = self.next_id;
        self.next_id += 1;
        let options = direct_options(&self.api.server, id);
        let direct = self.api.server.app_mut().execute(tool, args.clone(), &options);
        let response = tool_call_one(&mut self.mcp.server, id, tool, args, caps(true, true));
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
            assert_eq!(content.len(), 3);
            assert_eq!(s(&content[0], "type"), "image");
            assert_eq!(s(&content[1], "type"), "text");
            assert_eq!(s(&content[1], "text"), mcp_text);
            assert_eq!(s(&content[2], "type"), "resource_link");
            let direct_b64 = remove_preview_b64(&mut expected).expect("direct preview envelope has bytes");
            assert_eq!(s(&content[0], "data"), direct_b64);
            assert!(remove_preview_b64(&mut structured).is_none());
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
        self.covered.insert(tool.to_string());
        structured
    }

    fn call_ok(&mut self, tool: &str, args: JsonValue) -> JsonValue {
        let envelope = self.call(tool, args);
        assert_eq!(
            envelope.get("ok").and_then(JsonValue::as_bool),
            Some(true),
            "{tool} unexpectedly failed: {}",
            envelope.to_json_string()
        );
        envelope
    }

    fn execute_direct_both(&mut self, tool: &str, args: JsonValue) -> (JsonValue, JsonValue) {
        let id = self.next_id;
        self.next_id += 1;
        let api_options = direct_options(&self.api.server, id);
        let api_result = self
            .api
            .server
            .app_mut()
            .execute(tool, args.clone(), &api_options);
        let mcp_options = direct_options(&self.mcp.server, id);
        let mcp_result = self.mcp.server.app_mut().execute(tool, args, &mcp_options);
        (api_result, mcp_result)
    }
}

fn rect(x: i64, y: i64, width: i64, height: i64) -> JsonValue {
    obj(vec![
        ("x", x.into()),
        ("y", y.into()),
        ("width", width.into()),
        ("height", height.into()),
    ])
}

#[test]
fn all_63_tools_match_direct_application_api() {
    let (mut sc, ws_api, ws_mcp) = Scenario::new();

    let created = sc.call_ok(
        "create_document",
        obj(vec![
            ("width", 32.into()),
            ("height", 32.into()),
            ("color_mode", "rgba".into()),
            ("name", "P7 Parity".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let base = s(&created, "data.layer_id").to_string();
    let frame1 = s(&created, "data.frame_id").to_string();

    sc.call_ok(
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    sc.call_ok("get_canvas_info", obj(vec![("document_id", doc.clone().into())]));
    sc.call_ok(
        "get_document_structure",
        obj(vec![("document_id", doc.clone().into())]),
    );
    sc.call_ok("get_layers", obj(vec![("document_id", doc.clone().into())]));

    let top_res = sc.call_ok(
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
    );
    let top = s(&top_res, "data.layer_id").to_string();
    sc.call_ok(
        "rename_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("name", "Top renamed".into()),
        ]),
    );
    sc.call_ok(
        "set_layer_visibility",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("visible", false.into()),
        ]),
    );
    sc.call_ok(
        "set_layer_visibility",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("visible", true.into()),
        ]),
    );
    sc.call_ok(
        "set_layer_opacity",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("opacity", 200.into()),
        ]),
    );
    sc.call_ok(
        "set_layer_blend_mode",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("blend_mode", "multiply".into()),
        ]),
    );
    let group_res = sc.call_ok(
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Group".into()),
            ("kind", "group".into()),
        ]),
    );
    let group = s(&group_res, "data.layer_id").to_string();
    sc.call_ok(
        "move_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("parent_id", group.clone().into()),
            ("index", 0.into()),
        ]),
    );
    let temp_res = sc.call_ok(
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Temp".into())]),
    );
    let temp = s(&temp_res, "data.layer_id").to_string();
    sc.call_ok(
        "delete_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", temp.into()),
        ]),
    );

    let palette_res = sc.call_ok(
        "create_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "P7 Palette".into()),
            (
                "entries",
                JsonValue::array([
                    color("#00000000"),
                    color("#FF0000FF"),
                    color("#00FF00FF"),
                    color("#0000FFFF"),
                ]),
            ),
        ]),
    );
    let palette = s(&palette_res, "data.palette_id").to_string();
    sc.call_ok("get_palette", obj(vec![("document_id", doc.clone().into())]));
    sc.call_ok(
        "add_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette.clone().into()),
            ("color", color("#FFFF00FF")),
            ("name", "yellow".into()),
        ]),
    );
    sc.call_ok(
        "remove_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette.clone().into()),
            ("index", 4.into()),
        ]),
    );
    sc.call_ok(
        "set_foreground_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("color", color("#FF00FFFF")),
        ]),
    );
    sc.call_ok(
        "set_background_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("color", color("#000000FF")),
        ]),
    );

    sc.call_ok(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    sc.call_ok(
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("from", point(0, 0)),
            ("to", point(10, 5)),
            ("color", color("#00FF00FF")),
        ]),
    );
    sc.call_ok(
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("rect", rect(4, 4, 8, 6)),
            ("filled", true.into()),
            ("color", color("#0000FFFF")),
        ]),
    );
    sc.call_ok(
        "draw_ellipse",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("from", point(2, 2)),
            ("to", point(12, 12)),
            ("filled", false.into()),
            ("width", 1.into()),
            ("color", color("#FFFF00FF")),
        ]),
    );
    sc.call_ok(
        "draw_polygon",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            (
                "points",
                JsonValue::array([point(15, 2), point(20, 10), point(10, 10)]),
            ),
            ("filled", true.into()),
            ("color", color("#FF00FFFF")),
        ]),
    );
    sc.call_ok(
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
            ("color", color("#00FFFFFF")),
            ("tolerance", 0.into()),
            ("contiguous", true.into()),
            ("connectivity", 4.into()),
            ("source", "active_layer".into()),
        ]),
    );
    sc.call_ok(
        "erase_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("rect", rect(6, 6, 2, 2)),
        ]),
    );
    sc.call_ok(
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
        ]),
    );
    sc.call_ok(
        "sample_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("source", "composite".into()),
        ]),
    );

    let selection_shape = obj(vec![
        ("type", "rectangle".into()),
        ("x", 0.into()),
        ("y", 0.into()),
        ("width", 12.into()),
        ("height", 12.into()),
    ]);
    sc.call_ok(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("shape", selection_shape),
            ("operation", "replace".into()),
        ]),
    );
    sc.call_ok("invert_selection", obj(vec![("document_id", doc.clone().into())]));
    sc.call_ok("clear_selection", obj(vec![("document_id", doc.clone().into())]));
    let ellipse_selection = obj(vec![
        ("type", "ellipse".into()),
        ("x", 2.into()),
        ("y", 2.into()),
        ("width", 12.into()),
        ("height", 12.into()),
    ]);
    sc.call_ok(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("shape", ellipse_selection),
        ]),
    );
    sc.call_ok(
        "move_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("dx", 1.into()),
            ("dy", 1.into()),
        ]),
    );
    sc.call_ok(
        "delete_selection_content",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
        ]),
    );
    sc.call_ok("clear_selection", obj(vec![("document_id", doc.clone().into())]));

    let frame2_res = sc.call_ok(
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 120.into()),
        ]),
    );
    let frame2 = s(&frame2_res, "data.frame_id").to_string();
    let frame3_res = sc.call_ok(
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame2.clone().into())])),
            ("insert_at", 2.into()),
            ("mode", "copy".into()),
            ("duration_ms", 150.into()),
        ]),
    );
    let frame3 = s(&frame3_res, "data.frame_id").to_string();
    sc.call_ok(
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame3.clone().into()),
            ("duration_ms", 200.into()),
        ]),
    );
    sc.call_ok(
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame3.clone().into()),
        ]),
    );
    let tag_res = sc.call_ok(
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "walk".into()),
            ("start_frame_id", frame1.clone().into()),
            ("end_frame_id", frame2.clone().into()),
            ("direction", "forward".into()),
            ("repeat", 2.into()),
            ("color", "#FF00AA".into()),
        ]),
    );
    let tag = s(&tag_res, "data.tag_id").to_string();
    sc.call_ok(
        "get_timeline",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_from", 0.into()),
            ("frame_limit", 10.into()),
            ("include_cels", true.into()),
        ]),
    );
    sc.call_ok(
        "get_animation_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag.clone().into()),
        ]),
    );

    sc.call_ok("undo", obj(vec![("document_id", doc.clone().into())]));
    sc.call_ok("redo", obj(vec![("document_id", doc.clone().into())]));
    let tx_res = sc.call_ok(
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "P7 tx".into()),
        ]),
    );
    let tx = s(&tx_res, "data.transaction_id").to_string();
    sc.call_ok(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 20.into()),
            ("y", 20.into()),
            ("color", color("#FFFFFFFF")),
        ]),
    );
    sc.call_ok(
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
    );
    let tx2_res = sc.call_ok(
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "P7 tx rollback".into()),
        ]),
    );
    let tx2 = s(&tx2_res, "data.transaction_id").to_string();
    sc.call_ok(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx2.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 21.into()),
            ("y", 21.into()),
            ("color", color("#000000FF")),
        ]),
    );
    sc.call_ok("rollback_transaction", obj(vec![("transaction_id", tx2.into())]));
    sc.call_ok(
        "get_history",
        obj(vec![("document_id", doc.clone().into()), ("limit", 20.into())]),
    );

    sc.call_ok(
        "get_layer_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("include_cels", true.into()),
            ("frame_from", 0.into()),
            ("frame_limit", 10.into()),
        ]),
    );
    sc.call_ok(
        "get_frame_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("include_cels", true.into()),
        ]),
    );
    sc.call_ok(
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame1.clone().into()),
            ("scale", 1.into()),
        ]),
    );
    let ctx = sc.call_ok(
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "summary".into()),
        ]),
    );
    sc.call_ok(
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", n(&ctx, "data.revision").into()),
            (
                "revision_epoch",
                s(&ctx, "data.revision_epoch").to_string().into(),
            ),
            ("since_state_hash", s(&ctx, "data.state_hash").to_string().into()),
            ("include_history", false.into()),
        ]),
    );
    sc.call_ok(
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("include_preview", false.into()),
        ]),
    );
    sc.call_ok(
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 4.into()),
            ("height", 4.into()),
            ("include_image", false.into()),
        ]),
    );

    sc.call_ok(
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", base.clone().into()),
                            ("name", "Planned Base".into()),
                        ]),
                    ),
                ])]),
            ),
            ("include_preview", false.into()),
        ]),
    );
    sc.call_ok(
        "export_png",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("background", "transparent".into()),
        ]),
    );
    sc.call_ok(
        "export_gif",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag.clone().into()),
            ("background", "transparent".into()),
        ]),
    );
    sc.call_ok(
        "export_spritesheet",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("data_format", "hash".into()),
            ("background", "transparent".into()),
        ]),
    );
    sc.call_ok(
        "export_json_metadata",
        obj(vec![("document_id", doc.clone().into())]),
    );
    sc.call_ok("export_ase", obj(vec![("document_id", doc.clone().into())]));

    // File-backed export + save/open/close lifecycle in both workspaces.
    sc.call_ok(
        "export_png",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("path", "hero.png".into()),
        ]),
    );
    sc.call_ok(
        "export_png",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("path", "hero.png".into()),
            ("overwrite", true.into()),
        ]),
    );
    sc.call_ok(
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "hero.pixora".into()),
        ]),
    );
    sc.call_ok(
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "hero.pixora".into()),
            ("overwrite", true.into()),
        ]),
    );
    let opened = sc.call_ok("open_document", obj(vec![("path", "hero.png".into())]));
    let opened_doc = s(&opened, "data.document_id").to_string();
    assert_ne!(opened_doc, doc);
    sc.call_ok("close_document", obj(vec![("document_id", opened_doc.into())]));

    sc.call_ok(
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "P7 apply".into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", base.clone().into()),
                            ("x", 22.into()),
                            ("y", 22.into()),
                            ("color", color("#112233FF")),
                        ]),
                    ),
                ])]),
            ),
        ]),
    );

    // Background plan executed directly on both apps, then task tools via MCP.
    let background_plan = obj(vec![
        ("document_id", doc.clone().into()),
        ("background", true.into()),
        (
            "operations",
            JsonValue::array([obj(vec![
                ("op", "draw_pixel".into()),
                (
                    "params",
                    obj(vec![
                        ("layer_id", base.clone().into()),
                        ("x", 23.into()),
                        ("y", 23.into()),
                        ("color", color("#445566FF")),
                    ]),
                ),
            ])]),
        ),
    ]);
    let (api_task, mcp_task) = sc.execute_direct_both("apply_operations", background_plan);
    assert_eq!(api_task.get("ok").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(mcp_task.get("ok").and_then(JsonValue::as_bool), Some(true));
    let task_id = s(&api_task, "data.task_id").to_string();
    assert_eq!(s(&mcp_task, "data.task_id"), task_id);
    sc.call_ok(
        "get_task_status",
        obj(vec![
            ("task_id", task_id.clone().into()),
            ("include_result", true.into()),
        ]),
    );
    let cancel_envelope = sc.call(
        "cancel_task",
        obj(vec![
            ("task_id", task_id.into()),
            ("reason", "parity check".into()),
        ]),
    );
    assert_eq!(
        cancel_envelope.get("ok").and_then(JsonValue::as_bool),
        Some(false)
    );

    sc.call_ok(
        "draw_pixels",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_index", 0.into()),
            (
                "runs",
                JsonValue::array([obj(vec![
                    ("y", 4.into()),
                    ("x0", 1.into()),
                    ("x1", 5.into()),
                    ("color", "#112233FF".into()),
                ])]),
            ),
            (
                "pixels",
                JsonValue::array([obj(vec![
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("color", color("#445566FF")),
                ])]),
            ),
        ]),
    );

    let png = pixora_app::encode_png_rgba(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]);
    std::fs::write(ws_api.path("import.png"), &png).expect("write import png api");
    std::fs::write(ws_mcp.path("import.png"), &png).expect("write import png mcp");
    sc.call_ok(
        "import_image",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_index", 0.into()),
            ("path", "import.png".into()),
            ("x", 1.into()),
            ("y", 6.into()),
            ("mode", "overlay".into()),
        ]),
    );

    sc.call_ok(
        "outline_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_index", 0.into()),
            ("color", color("#000000FF")),
            ("thickness", 1.into()),
            ("connectivity", 4.into()),
        ]),
    );
    sc.call_ok(
        "transform_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", base.clone().into()),
            ("frame_index", 0.into()),
            ("rect", rect(1, 1, 3, 5)),
            ("dx", 2.into()),
            ("dy", 2.into()),
            ("flip_horizontal", true.into()),
        ]),
    );

    sc.call_ok(
        "close_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("discard", true.into()),
        ]),
    );

    let expected: BTreeSet<String> = catalog().into_iter().map(|tool| tool.name.to_string()).collect();
    let missing: Vec<&String> = expected.difference(&sc.covered).collect();
    let extra: Vec<&String> = sc.covered.difference(&expected).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "coverage mismatch: missing={missing:?} extra={extra:?}"
    );
    assert_eq!(sc.covered.len(), 68);
}
