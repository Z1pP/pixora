//! Stage 7 end-to-end acceptance tests for the AI Context + plan workflow
//! through MCP (in-memory protocol, fault injection and loopback HTTP).

mod common;

use common::*;
use pixora_app::{CallOptions, JsonValue, Principal};
use pixora_mcp::{handle_http_request, HttpConfig, HttpRequest};

type StaleCase<'a> = (Vec<(&'a str, JsonValue)>, &'a str, Option<&'a str>);

const HTTP_TOKEN: &str = "stage7-http-token-0123456789abcdef0123456789";

fn read_resource(server: &mut pixora_mcp::McpServer, id: i64, uri: &str) -> JsonValue {
    let messages = send(
        server,
        request(
            id,
            "resources/read",
            obj(vec![("uri", uri.into())]),
            caps(false, false),
        ),
    );
    find_response(&messages, id)
}

fn read_context(server: &mut pixora_mcp::McpServer, id: i64, uri: &str) -> JsonValue {
    let response = read_resource(server, id, uri);
    let result = response_result(&response).clone();
    assert_eq!(s(&result, "contents.0.mimeType"), "application/json");
    let text = s(&result, "contents.0.text");
    let body = JsonValue::parse(text).expect("context resource JSON");
    assert_eq!(s(&body, "resource"), "context");
    body
}

fn operations_plan(layer: &str, frame: &str) -> JsonValue {
    JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![("layer_id", layer.into()), ("name", "Staged Body".into())]),
            ),
        ]),
        obj(vec![
            ("op", "draw_rectangle".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.into()),
                    ("frame_id", frame.into()),
                    (
                        "rect",
                        obj(vec![
                            ("x", 2.into()),
                            ("y", 2.into()),
                            ("width", 3.into()),
                            ("height", 3.into()),
                        ]),
                    ),
                    ("filled", true.into()),
                    ("color", color("#FF0000")),
                ]),
            ),
        ]),
    ])
}

#[test]
fn ai_context_plan_apply_verify_undo_redo_e2e() {
    let mut t = artist_server();
    let caps_tasks = caps(true, true);
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "E2E Doc".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();

    // Prompt template can be fetched and points at the context/plan workflow.
    let prompt = send(
        &mut t.server,
        request(
            2,
            "prompts/get",
            obj(vec![
                ("name", "plan_and_apply_edit".into()),
                (
                    "arguments",
                    obj(vec![(
                        "task_description",
                        "Draw a red 3x3 emblem and rename the layer".into(),
                    )]),
                ),
            ]),
            caps(false, false),
        ),
    );
    let prompt_result = response_result(&find_response(&prompt, 2)).clone();
    let prompt_text = s(&prompt_result, "messages.0.content.text");
    assert!(prompt_text.contains("plan_operations"));
    assert!(prompt_text.contains("expected_state_hash"));

    // 1. Read the AI context resource (alias) and record the baseline.
    let baseline = read_context(
        &mut t.server,
        3,
        "pixora://document/current/context?detail=standard",
    );
    let rev1 = n(&baseline, "revision");
    let epoch1 = s(&baseline, "revision_epoch").to_string();
    let hash1 = s(&baseline, "state_hash").to_string();
    assert_eq!(s(&baseline, "document.title"), "E2E Doc");
    assert_eq!(n(&baseline, "document.layer_count"), 1);

    // No-op delta at baseline.
    let no_change = tool_success(
        &mut t.server,
        4,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev1.into()),
            ("revision_epoch", epoch1.clone().into()),
            ("since_state_hash", hash1.clone().into()),
        ]),
    );
    assert!(b(&no_change, "data.no_change"));
    assert!(!b(&no_change, "data.resync_required"));

    // 2. Dry-run the plan with guards and a preview.
    let operations = operations_plan(&layer, &frame);
    let plan_response = tool_call_one(
        &mut t.server,
        5,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("include_preview", true.into()),
            ("expected_revision", rev1.into()),
            ("expected_revision_epoch", epoch1.clone().into()),
            ("expected_state_hash", hash1.clone().into()),
        ]),
        caps_tasks.clone(),
    );
    let plan_result = response_result(&plan_response).clone();
    assert_eq!(
        plan_result.get("isError").and_then(JsonValue::as_bool),
        Some(false)
    );
    let content = plan_result
        .get("content")
        .and_then(JsonValue::as_array)
        .expect("plan content");
    assert_eq!(content.len(), 3);
    assert_eq!(s(&content[0], "type"), "image");
    assert_eq!(s(&content[1], "type"), "text");
    assert_eq!(s(&content[2], "type"), "resource_link");
    let plan = plan_result
        .get("structuredContent")
        .and_then(|v| v.get("data"))
        .expect("plan structured data")
        .clone();
    assert_eq!(s(&plan, "plan_version"), "1.0");
    assert!(b(&plan, "valid"));
    assert!(!b(&plan, "no_change"));
    assert_eq!(n(&plan, "revision"), rev1);
    assert_eq!(s(&plan, "revision_epoch"), epoch1);
    assert_eq!(s(&plan, "state_hash_before"), hash1);
    assert_eq!(n(&plan, "predicted_revision"), rev1 + 1);
    assert_eq!(n(&plan, "completed_count"), 2);
    assert_eq!(n(&plan, "operations_total"), 2);
    assert!(b(&plan, "impact.changed"));
    assert!(b(&plan, "impact.pixel_changes.changed"));
    assert_eq!(n(&plan, "impact.counts.layers.modified"), 1);
    assert_eq!(n(&plan, "impact.counts.cels.added"), 1);
    assert!(s(&plan, "artifact_id").starts_with("art_"));
    assert!(plan.get("preview").and_then(|p| p.get("bytes_base64")).is_none());
    assert_eq!(s(&content[2], "uri"), s(&plan, "resource_uri"));

    // Dry-run did not change committed state or the context resource.
    let after_plan_ctx = read_context(&mut t.server, 7, &format!("pixora://documents/{doc}/context"));
    assert_eq!(n(&after_plan_ctx, "revision"), rev1);
    assert_eq!(s(&after_plan_ctx, "state_hash"), hash1);

    // 3. Stale guard variants fail without mutating.
    let stale_cases: Vec<StaleCase> = vec![
        (
            vec![("expected_revision", (rev1 + 1).into())],
            "REVISION_CONFLICT",
            None,
        ),
        (
            vec![
                ("expected_revision", rev1.into()),
                ("expected_revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
            ],
            "REVISION_CONFLICT",
            Some("revision_epoch_mismatch"),
        ),
        (
            vec![
                ("expected_revision", rev1.into()),
                ("expected_revision_epoch", epoch1.clone().into()),
                ("expected_state_hash", "0000000000000000".into()),
            ],
            "REVISION_CONFLICT",
            Some("state_hash_mismatch"),
        ),
    ];
    for (extra, expected_code, expected_reason) in stale_cases {
        let mut args = obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
        ]);
        for (key, value) in extra {
            args.insert(key, value);
        }
        let stale = tool_error(&mut t.server, 8, "apply_operations", args);
        assert_eq!(error_code(&stale), expected_code);
        if let Some(reason) = expected_reason {
            assert_eq!(s(&stale, "error.details.reason"), reason);
        }
        assert!(b(&stale, "error.retryable"));
        let unchanged = read_context(&mut t.server, 9, &format!("pixora://documents/{doc}/context"));
        assert_eq!(n(&unchanged, "revision"), rev1);
        assert_eq!(s(&unchanged, "state_hash"), hash1);
    }

    // 4. Guarded apply commits atomically (one Undo entry).
    let applied = tool_success(
        &mut t.server,
        10,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations.clone()),
            ("expected_revision", n(&plan, "revision").into()),
            (
                "expected_revision_epoch",
                s(&plan, "revision_epoch").to_string().into(),
            ),
            (
                "expected_state_hash",
                s(&plan, "state_hash_before").to_string().into(),
            ),
            ("label", "E2E guarded edit".into()),
        ]),
    );
    assert_eq!(n(&applied, "data.revision"), rev1 + 1);
    assert_eq!(n(&applied, "data.completed"), 2);
    assert_eq!(n(&applied, "data.failed_count"), 0);
    assert!(s(&applied, "data.undo_entry_id").starts_with("undo_"));

    // 5. Context resource reflects the commit and the structure/delta matches.
    let after_apply = read_context(&mut t.server, 11, &format!("pixora://documents/{doc}/context"));
    let rev2 = n(&after_apply, "revision");
    let hash2 = s(&after_apply, "state_hash").to_string();
    assert_eq!(rev2, rev1 + 1);
    assert_ne!(hash2, hash1);
    assert_eq!(s(&after_apply, "layers.0.name"), "Staged Body");
    assert_eq!(s(&after_apply, "history.entries.0.label"), "E2E guarded edit");
    assert_eq!(n(&after_apply, "history.undo_depth"), 1);

    let delta = tool_success(
        &mut t.server,
        12,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev1.into()),
            ("revision_epoch", epoch1.clone().into()),
            ("since_state_hash", hash1.clone().into()),
        ]),
    );
    assert!(!b(&delta, "data.no_change"));
    assert!(!b(&delta, "data.resync_required"));
    assert_eq!(n(&delta, "data.to_revision"), rev2);
    assert_eq!(s(&delta, "data.to_state_hash"), hash2);
    assert_eq!(n(&delta, "data.counts.layers.modified"), 1);
    assert_eq!(n(&delta, "data.counts.cels.added"), 1);
    assert!(b(&delta, "data.changes.pixel_changes.changed"));

    // Wrong epoch returns a successful resync_required response, not an error.
    let resync = tool_success(
        &mut t.server,
        13,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev1.into()),
            ("revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
            ("since_state_hash", hash1.clone().into()),
        ]),
    );
    assert!(b(&resync, "data.resync_required"));
    assert_eq!(s(&resync, "data.resync_reason"), "revision_epoch_mismatch");
    assert!(resync.get("data").unwrap().get("changes").unwrap().is_null());

    // 6. Visual verification: image diff + region inspection.
    let diff_response = tool_call_one(
        &mut t.server,
        14,
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "base",
                obj(vec![
                    ("revision", rev1.into()),
                    ("revision_epoch", epoch1.clone().into()),
                ]),
            ),
            (
                "target",
                obj(vec![
                    ("revision", rev2.into()),
                    ("revision_epoch", epoch1.clone().into()),
                ]),
            ),
            ("include_preview", true.into()),
        ]),
        caps_tasks.clone(),
    );
    let diff_result = response_result(&diff_response).clone();
    assert_eq!(
        diff_result.get("isError").and_then(JsonValue::as_bool),
        Some(false)
    );
    let diff_content = diff_result
        .get("content")
        .and_then(JsonValue::as_array)
        .expect("diff content");
    assert_eq!(s(&diff_content[0], "type"), "image");
    let diff = diff_result
        .get("structuredContent")
        .and_then(|v| v.get("data"))
        .expect("diff data")
        .clone();
    assert!(!b(&diff, "identical"));
    assert_eq!(n(&diff, "changed_pixels"), 9);
    assert_eq!(n(&diff, "bbox.x"), 2);
    assert_eq!(n(&diff, "bbox.y"), 2);
    assert_eq!(n(&diff, "bbox.width"), 3);
    assert_eq!(n(&diff, "bbox.height"), 3);
    assert!(s(&diff, "preview.artifact_id").starts_with("art_"));

    let inspect_response = tool_call_one(
        &mut t.server,
        15,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 8.into()),
            ("height", 8.into()),
            ("include_image", true.into()),
        ]),
        caps_tasks.clone(),
    );
    let inspect_result = response_result(&inspect_response).clone();
    let inspect = inspect_result
        .get("structuredContent")
        .and_then(|v| v.get("data"))
        .expect("inspect data")
        .clone();
    assert_eq!(n(&inspect, "opaque_pixels"), 9);
    assert_eq!(n(&inspect, "transparent_pixels"), 55);
    assert_eq!(s(&inspect, "colors.0.hex"), "#FF0000FF");
    assert_eq!(n(&inspect, "colors.0.pixels"), 9);
    assert!(s(&inspect, "image.artifact_id").starts_with("art_"));

    // 7. Undo restores the exact baseline state hash; redo restores the edit.
    tool_success(
        &mut t.server,
        16,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let after_undo = read_context(&mut t.server, 17, &format!("pixora://documents/{doc}/context"));
    assert_eq!(s(&after_undo, "state_hash"), hash1);
    assert_eq!(s(&after_undo, "layers.0.name"), "Layer 1");
    let undo_rev = n(&after_undo, "revision");
    let undo_diff = tool_success(
        &mut t.server,
        18,
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "base",
                obj(vec![
                    ("revision", rev1.into()),
                    ("revision_epoch", epoch1.clone().into()),
                ]),
            ),
            (
                "target",
                obj(vec![
                    ("revision", undo_rev.into()),
                    ("revision_epoch", epoch1.clone().into()),
                ]),
            ),
        ]),
    );
    assert!(b(&undo_diff, "data.identical"));
    assert_eq!(n(&undo_diff, "data.changed_pixels"), 0);

    tool_success(
        &mut t.server,
        19,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let after_redo = read_context(&mut t.server, 20, &format!("pixora://documents/{doc}/context"));
    assert_eq!(s(&after_redo, "state_hash"), hash2);
    assert_eq!(s(&after_redo, "layers.0.name"), "Staged Body");
    assert_eq!(s(&after_redo, "history.entries.0.label"), "E2E guarded edit");
}

#[test]
fn ai_context_fault_injection_matrix_through_mcp() {
    let mut t = artist_server();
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
    let layer = s(&created, "data.layer_id").to_string();
    let frame = s(&created, "data.frame_id").to_string();
    let baseline = tool_success(
        &mut t.server,
        2,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let rev = n(&baseline, "data.revision");
    let epoch = s(&baseline, "data.revision_epoch").to_string();
    let hash = s(&baseline, "data.state_hash").to_string();

    // Malformed context resource queries are INVALID_URI and never touch state.
    let base_uri = format!("pixora://documents/{doc}/context");
    let mut rid = 30;
    for query in [
        "detail=summary&detail=summary",
        "token_budget=256&token_budget=256",
        "detail=standard&unknown=x",
        "sections=document,analysis,analysis",
        "sections=document,",
        "token_budget=not-a-number",
        "token_budget=-5",
        "detail=full&token_budget=0",
        "sections=document%2Clayers",
    ] {
        let uri = format!("{base_uri}?{query}");
        let response = read_resource(&mut t.server, rid, &uri);
        rid += 1;
        let err = assert_rpc_error(&response, -32602);
        assert_eq!(
            s(&err, "data.code"),
            "INVALID_URI",
            "query {query}: {}",
            err.to_json_string()
        );
    }
    let missing = read_resource(&mut t.server, rid, "pixora://documents/doc_missing/context");
    let missing_err = assert_rpc_error(&missing, -32602);
    assert_eq!(s(&missing_err, "data.code"), "RESOURCE_NOT_FOUND");
    let no_active = viewer_server();
    let mut no_active = no_active;
    let alias = read_resource(&mut no_active.server, 1, "pixora://document/current/context");
    let alias_err = assert_rpc_error(&alias, -32602);
    assert_eq!(s(&alias_err, "data.code"), "RESOURCE_NOT_FOUND");
    assert_eq!(s(&alias_err, "data.reason"), "no_active_document");

    // Schema-level malformed plan arguments are tool errors.
    for (id, args) in [
        (40, obj(vec![("document_id", doc.clone().into())])),
        (
            41,
            obj(vec![
                ("document_id", doc.clone().into()),
                ("operations", JsonValue::array([])),
            ]),
        ),
        (
            42,
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "operations",
                    JsonValue::array([obj(vec![("op", "rename_layer".into())])]),
                ),
                ("expected_state_hash", "UPPERCASE0000000".into()),
            ]),
        ),
    ] {
        let response = tool_call_one(&mut t.server, id, "plan_operations", args, caps(false, false));
        let result = response_result(&response);
        // Either strict schema validation or API validation returns a tool error.
        assert_eq!(
            result.get("isError").and_then(JsonValue::as_bool),
            Some(true),
            "expected tool error for case {id}: {}",
            response.to_json_string()
        );
    }
    // Domain validation errors surface stable API codes.
    let bad_epoch = tool_error(
        &mut t.server,
        43,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations_plan(&layer, &frame)),
            ("expected_revision_epoch", "not-an-epoch".into()),
        ]),
    );
    assert_eq!(error_code(&bad_epoch), "INVALID_ARGUMENT");
    let unknown_doc = tool_error(
        &mut t.server,
        44,
        "plan_operations",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("operations", operations_plan(&layer, &frame)),
        ]),
    );
    assert_eq!(error_code(&unknown_doc), "DOCUMENT_NOT_FOUND");

    // UI holds a write lease: MCP mutations fail retryably, read-only context
    // and planner still work on committed state, and UI transactions stay private.
    let ui_options = CallOptions::new(Principal::ui("user-1"));
    let ui_begin = t.server.app_mut().execute(
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "UI edit".into()),
        ]),
        &ui_options,
    );
    assert!(b(&ui_begin, "ok"));
    let ui_tx = s(&ui_begin, "data.transaction_id").to_string();
    let ctx = tool_success(
        &mut t.server,
        45,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&ctx, "data.revision"), rev);
    assert_eq!(s(&ctx, "data.lease.holder_kind"), "ui");
    assert!(!b(&ctx, "data.lease.is_mine"));
    let foreign_ctx = tool_error(
        &mut t.server,
        46,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", ui_tx.clone().into()),
        ]),
    );
    assert_eq!(error_code(&foreign_ctx), "TRANSACTION_NOT_OWNER");
    let foreign_plan = tool_error(
        &mut t.server,
        47,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", ui_tx.clone().into()),
            ("operations", operations_plan(&layer, &frame)),
        ]),
    );
    assert_eq!(error_code(&foreign_plan), "TRANSACTION_NOT_OWNER");
    let committed_plan = tool_success(
        &mut t.server,
        48,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations_plan(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
        ]),
    );
    assert!(b(&committed_plan, "data.valid"));
    assert_eq!(n(&committed_plan, "data.revision"), rev);
    let blocked = tool_error(
        &mut t.server,
        49,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations_plan(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
        ]),
    );
    assert_eq!(error_code(&blocked), "WRITE_LEASE_HELD");
    assert!(b(&blocked, "error.retryable"));
    assert_eq!(s(&blocked, "error.details.holder.kind"), "ui");
    assert_eq!(s(&blocked, "error.details.conflicting_transaction_id"), ui_tx);

    // UI releases the lease (different principal); MCP can commit the plan.
    let revoked = t.server.app_mut().execute(
        "revoke_write_lease",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("reason", "stage7 takeover".into()),
        ]),
        &ui_options,
    );
    assert!(b(&revoked, "ok"));
    let applied = tool_success(
        &mut t.server,
        50,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations_plan(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
            ("label", "after takeover".into()),
        ]),
    );
    assert_eq!(n(&applied, "data.revision"), rev + 1);
    let after = read_context(&mut t.server, 51, &format!("pixora://documents/{doc}/context"));
    assert_eq!(n(&after, "revision"), rev + 1);
    assert_ne!(s(&after, "state_hash"), hash);
    assert_eq!(s(&after, "layers.0.name"), "Staged Body");
}

fn http_post(id: i64, method: &str, params: JsonValue) -> HttpRequest {
    let body = request(id, method, params, caps(false, false)).to_json_string();
    HttpRequest::new(
        "POST",
        "/mcp",
        vec![
            ("Host".to_string(), "127.0.0.1:8765".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Authorization".to_string(), format!("Bearer {HTTP_TOKEN}")),
        ],
        body.into_bytes(),
    )
}

fn http_tool(id: i64, name: &str, arguments: JsonValue) -> HttpRequest {
    http_post(
        id,
        "tools/call",
        obj(vec![("name", name.into()), ("arguments", arguments)]),
    )
}

#[test]
fn ai_context_workflow_over_loopback_http_transport() {
    let mut t = artist_server();
    let http_config = HttpConfig::new(HTTP_TOKEN);

    let created = handle_http_request(
        &mut t.server,
        &http_config,
        &http_tool(
            1,
            "create_document",
            obj(vec![
                ("width", 8.into()),
                ("height", 8.into()),
                ("color_mode", "rgba".into()),
            ]),
        ),
    );
    assert_eq!(created.status, 200);
    let created_json = created.body_json();
    assert!(!b(&created_json, "result.isError"));
    let doc = s(&created_json, "result.structuredContent.data.document_id").to_string();
    let layer = s(&created_json, "result.structuredContent.data.layer_id").to_string();
    let frame = s(&created_json, "result.structuredContent.data.frame_id").to_string();

    // resources/read over HTTP returns the alias-resolved context snapshot.
    let context_http = handle_http_request(
        &mut t.server,
        &http_config,
        &http_post(
            2,
            "resources/read",
            obj(vec![(
                "uri",
                "pixora://document/current/context?detail=summary".into(),
            )]),
        ),
    );
    assert_eq!(context_http.status, 200);
    let context_json = context_http.body_json();
    assert_eq!(
        s(&context_json, "result.contents.0.uri"),
        format!("pixora://documents/{doc}/context?detail=summary")
    );
    assert_eq!(s(&context_json, "result.contents.0.mimeType"), "application/json");
    let baseline = JsonValue::parse(s(&context_json, "result.contents.0.text")).expect("context JSON");
    let rev = n(&baseline, "revision");
    let epoch = s(&baseline, "revision_epoch").to_string();
    let hash = s(&baseline, "state_hash").to_string();

    let operations = JsonValue::array([obj(vec![
        ("op", "draw_pixel".into()),
        (
            "params",
            obj(vec![
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", 3.into()),
                ("y", 4.into()),
                ("color", color("#00FF00")),
            ]),
        ),
    ])]);
    let planned = handle_http_request(
        &mut t.server,
        &http_config,
        &http_tool(
            3,
            "plan_operations",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("operations", operations.clone()),
                ("include_preview", false.into()),
                ("expected_revision", rev.into()),
                ("expected_revision_epoch", epoch.clone().into()),
                ("expected_state_hash", hash.clone().into()),
            ]),
        ),
    );
    assert_eq!(planned.status, 200);
    let planned_json = planned.body_json();
    assert!(!b(&planned_json, "result.isError"));
    assert!(b(&planned_json, "result.structuredContent.data.valid"));
    assert_eq!(
        n(&planned_json, "result.structuredContent.data.predicted_revision"),
        rev + 1
    );

    let applied = handle_http_request(
        &mut t.server,
        &http_config,
        &http_tool(
            4,
            "apply_operations",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("operations", operations),
                ("expected_revision", rev.into()),
                ("expected_revision_epoch", epoch.clone().into()),
                ("expected_state_hash", hash.clone().into()),
                ("label", "http edit".into()),
            ]),
        ),
    );
    assert_eq!(applied.status, 200);
    let applied_json = applied.body_json();
    assert!(!b(&applied_json, "result.isError"));
    assert_eq!(
        n(&applied_json, "result.structuredContent.data.revision"),
        rev + 1
    );

    let diff = handle_http_request(
        &mut t.server,
        &http_config,
        &http_tool(
            5,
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
                (
                    "target",
                    obj(vec![
                        ("revision", (rev + 1).into()),
                        ("revision_epoch", epoch.into()),
                    ]),
                ),
            ]),
        ),
    );
    assert_eq!(diff.status, 200);
    let diff_json = diff.body_json();
    assert!(!b(&diff_json, "result.isError"));
    assert_eq!(n(&diff_json, "result.structuredContent.data.changed_pixels"), 1);
    assert_eq!(n(&diff_json, "result.structuredContent.data.bbox.x"), 3);
    assert_eq!(n(&diff_json, "result.structuredContent.data.bbox.y"), 4);
}
