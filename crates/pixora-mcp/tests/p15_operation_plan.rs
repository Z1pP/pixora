//! Stage 5 MCP tests: operation planner dry-run, preview packing and guarded apply.

mod common;

use common::*;
use pixora_app::JsonValue;

#[test]
fn plan_operations_mcp_preview_and_guarded_apply() {
    let mut t = artist_server();
    let created = tool_success(
        &mut t.server,
        1,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();
    let operations = JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("name", "Planned".into()),
                ]),
            ),
        ]),
        obj(vec![
            ("op", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("frame_id", frame.clone().into()),
                    ("x", 2.into()),
                    ("y", 3.into()),
                    ("color", color("#FF0000")),
                ]),
            ),
        ]),
    ]);
    let response = tool_call_one(
        &mut t.server,
        2,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("include_preview", true.into()),
        ]),
        caps(true, true),
    );
    let result = response_result(&response);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(false));
    let content = result.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(content.len(), 3);
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[1], "type"), "text");
    assert_eq!(s(&content[2], "type"), "resource_link");
    let structured = result.get("structuredContent").unwrap();
    assert_eq!(s(structured, "data.plan_version"), "1.0");
    assert!(b(structured, "data.valid"));
    assert_eq!(n(structured, "data.completed_count"), 2);
    assert!(b(structured, "data.impact.changed"));
    assert!(structured
        .get("data")
        .unwrap()
        .get("preview")
        .unwrap()
        .get("bytes_base64")
        .is_none());
    assert_eq!(s(&content[2], "uri"), s(structured, "data.resource_uri"));
    let revision_epoch = s(structured, "data.revision_epoch").to_string();
    let state_hash = s(structured, "data.state_hash_before").to_string();
    let revision = n(structured, "data.revision");

    // Commit the same plan with the plan's state guards.
    let applied = tool_success(
        &mut t.server,
        3,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("expected_revision", revision.into()),
            ("expected_revision_epoch", revision_epoch.clone().into()),
            ("expected_state_hash", state_hash.clone().into()),
            ("label", "Planned edit".into()),
        ]),
    );
    assert_eq!(n(&applied, "data.revision"), revision + 1);
    assert_eq!(n(&applied, "data.completed"), 2);

    // Stale guard through MCP is a tool error with REVISION_CONFLICT.
    let stale = tool_error(
        &mut t.server,
        4,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("expected_revision", revision.into()),
        ]),
    );
    assert_eq!(error_code(&stale), "REVISION_CONFLICT");

    // Invalid runtime step is a successful planner response with valid=false.
    let bad_plan = tool_success(
        &mut t.server,
        5,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "delete_layer".into()),
                    ("params", obj(vec![("layer_id", "lyr_missing1".into())])),
                ])]),
            ),
        ]),
    );
    assert!(!b(&bad_plan, "data.valid"));
    assert_eq!(n(&bad_plan, "data.failed_count"), 1);
    assert_eq!(s(&bad_plan, "data.failed_step.error.code"), "LAYER_NOT_FOUND");

    // Strict schema validation: missing required `operations` / unknown property.
    let missing = tool_call_one(
        &mut t.server,
        6,
        "plan_operations",
        obj(vec![("document_id", doc.clone().into())]),
        caps(true, true),
    );
    let result = response_result(&missing);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(true));
    let unknown = tool_call_one(
        &mut t.server,
        7,
        "plan_operations",
        obj(vec![("operations", JsonValue::array([])), ("nope", true.into())]),
        caps(true, true),
    );
    let result = response_result(&unknown);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(true));

    // Viewer profile may call the planner (domain error for missing document, not denied).
    let mut viewer = viewer_server();
    let viewer_missing = tool_error(
        &mut viewer.server,
        8,
        "plan_operations",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("operations", JsonValue::array([])),
        ]),
    );
    assert!(
        matches!(
            error_code(&viewer_missing),
            "INVALID_ARGUMENT" | "DOCUMENT_NOT_FOUND"
        ),
        "unexpected viewer error: {}",
        viewer_missing.to_json_string()
    );
    let _ = layer;
    let _ = frame;
}
