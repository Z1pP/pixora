//! Stage 4 MCP tests: AI Context tools, visual content packing and rate category.

mod common;

use common::*;
use pixora_app::JsonValue;
use pixora_mcp::{Profile, ServerConfig};

fn artist() -> McpTest {
    artist_server()
}

#[test]
fn ai_context_tools_and_visual_results_through_mcp() {
    let mut t = artist();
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

    let ctx = tool_success(
        &mut t.server,
        2,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "standard".into()),
        ]),
    );
    assert_eq!(s(&ctx, "data.context_version"), "1.0");
    let epoch = s(&ctx, "data.revision_epoch").to_string();
    let hash = s(&ctx, "data.state_hash").to_string();
    let rev = n(&ctx, "data.revision");
    assert!(epoch.starts_with("ep_"));
    assert_eq!(hash.len(), 16);
    assert_eq!(s(&ctx, "data.analysis.kind"), "derived");

    let no_change = tool_success(
        &mut t.server,
        3,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev.into()),
            ("revision_epoch", epoch.clone().into()),
            ("since_state_hash", hash.clone().into()),
        ]),
    );
    assert!(b(&no_change, "data.no_change"));
    assert!(!b(&no_change, "data.resync_required"));

    let resync = tool_success(
        &mut t.server,
        4,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev.into()),
            ("revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
            ("since_state_hash", hash.clone().into()),
        ]),
    );
    assert!(b(&resync, "data.resync_required"));
    assert_eq!(s(&resync, "data.resync_reason"), "revision_epoch_mismatch");

    // Draw a pixel so visual tools have content.
    tool_success(
        &mut t.server,
        5,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
            ("color", color("#FF8800")),
        ]),
    );

    // inspect_region: image content + resource link, base64 stripped from structuredContent.
    let response = tool_call_one(
        &mut t.server,
        6,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 4.into()),
            ("height", 4.into()),
            ("include_image", true.into()),
        ]),
        caps(true, true),
    );
    let result = response_result(&response);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(false));
    let content = result.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(content.len(), 3);
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[0], "mimeType"), "image/png");
    assert!(!s(&content[0], "data").is_empty());
    assert_eq!(s(&content[1], "type"), "text");
    assert_eq!(s(&content[2], "type"), "resource_link");
    assert_eq!(
        s(&content[2], "uri"),
        s(result, "structuredContent.data.image.resource_uri")
    );
    assert!(result
        .get("structuredContent")
        .unwrap()
        .get("data")
        .unwrap()
        .get("image")
        .unwrap()
        .get("bytes_base64")
        .is_none());
    assert_eq!(s(result, "structuredContent.data.colors.0.hex"), "#FF8800FF");

    // include_image=false returns text-only content (no image/resource_link).
    let text_only = tool_call_one(
        &mut t.server,
        7,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 2.into()),
            ("height", 2.into()),
            ("include_image", false.into()),
        ]),
        caps(true, true),
    );
    let result = response_result(&text_only);
    let content = result.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(s(&content[0], "type"), "text");
    assert!(result
        .get("structuredContent")
        .unwrap()
        .get("data")
        .unwrap()
        .get("image")
        .unwrap()
        .is_null());

    // get_image_diff with preview: image content + resource_link, base64 stripped.
    let now = tool_success(
        &mut t.server,
        8,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let current_rev = n(&now, "data.revision");
    let response = tool_call_one(
        &mut t.server,
        9,
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "base",
                obj(vec![
                    ("revision", rev.into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
            ("target", obj(vec![("frame_id", frame.clone().into())])),
            ("include_preview", true.into()),
        ]),
        caps(true, true),
    );
    let result = response_result(&response);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(false));
    let content = result.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(content.len(), 3);
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[2], "type"), "resource_link");
    assert_eq!(
        s(&content[2], "uri"),
        s(result, "structuredContent.data.preview.resource_uri")
    );
    assert!(result
        .get("structuredContent")
        .unwrap()
        .get("data")
        .unwrap()
        .get("preview")
        .unwrap()
        .get("bytes_base64")
        .is_none());
    assert_eq!(n(result, "structuredContent.data.changed_pixels"), 1);
    assert_eq!(s(result, "structuredContent.data.target.revision_epoch"), epoch);
    let _ = current_rev;

    // Historical preview through MCP with revision+epoch.
    let preview = tool_success(
        &mut t.server,
        10,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("revision", rev.into()),
            ("revision_epoch", epoch.clone().into()),
        ]),
    );
    assert_eq!(n(&preview, "data.revision"), rev);
    assert_eq!(s(&preview, "data.state_hash"), hash);

    // Viewer profile can call AI Context read-only tools (missing doc is a domain error, not denied).
    let mut viewer = viewer_server();
    let missing_doc = tool_error(
        &mut viewer.server,
        11,
        "get_document_context",
        obj(vec![("document_id", "doc_missing".into())]),
    );
    assert_eq!(error_code(&missing_doc), "DOCUMENT_NOT_FOUND");
}

#[test]
fn visual_context_tools_use_previews_rate_category_and_validate_schema() {
    let mut t = build_server(
        pixora_app::Policy::for_tests(),
        Profile::Artist,
        false,
        |config: &mut ServerConfig| {
            config.policy.rate_limit.previews_per_minute = 1;
        },
    );
    let created = tool_success(
        &mut t.server,
        1,
        "create_document",
        obj(vec![("width", 4.into()), ("height", 4.into())]),
    );
    let doc = s(&created, "data.document_id").to_string();

    // First Previews-category call succeeds; second is rate limited.
    tool_success(
        &mut t.server,
        2,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 2.into()),
            ("height", 2.into()),
            ("include_image", false.into()),
        ]),
    );
    let limited = tool_error(
        &mut t.server,
        3,
        "get_image_diff",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(error_code(&limited), "RATE_LIMITED");

    // Context tools use the general request category and still work.
    let ctx = tool_success(
        &mut t.server,
        4,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(s(&ctx, "data.document_id"), doc);

    // Strict schema: unknown property and missing required argument are rejected.
    let bad = tool_call_one(
        &mut t.server,
        5,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 2.into()),
            ("height", 2.into()),
            ("nope", true.into()),
        ]),
        caps(true, true),
    );
    let result = response_result(&bad);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(true));
    let missing = tool_call_one(
        &mut t.server,
        6,
        "get_document_changes",
        obj(vec![("document_id", doc.into())]),
        caps(true, true),
    );
    let result = response_result(&missing);
    assert_eq!(result.get("isError").and_then(JsonValue::as_bool), Some(true));
}
