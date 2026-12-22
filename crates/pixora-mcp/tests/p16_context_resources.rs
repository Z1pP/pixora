//! Stage 6 tests: AI context MCP resource, context URI query options,
//! resource update notifications and the AI-context prompt templates.

mod common;

use std::collections::BTreeSet;

use common::*;
use pixora_app::JsonValue;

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

fn read_resource_ok(server: &mut pixora_mcp::McpServer, id: i64, uri: &str) -> JsonValue {
    let response = read_resource(server, id, uri);
    response_result(&response).clone()
}

fn read_resource_err(server: &mut pixora_mcp::McpServer, id: i64, uri: &str) -> JsonValue {
    let response = read_resource(server, id, uri);
    assert_rpc_error(&response, -32602)
}

fn json_text(result: &JsonValue) -> JsonValue {
    assert_eq!(s(result, "resultType"), "complete");
    assert_eq!(s(result, "contents.0.mimeType"), "application/json");
    assert!(resolve(result, "contents.0").get("blob").is_none());
    let text = s(result, "contents.0.text");
    JsonValue::parse(text).unwrap_or_else(|error| panic!("invalid JSON resource text: {error}"))
}

fn notifications_of(messages: &[JsonValue]) -> Vec<(String, String)> {
    messages
        .iter()
        .filter(|message| message.get("id").is_none())
        .filter_map(|message| {
            let method = message.get("method").and_then(JsonValue::as_str)?;
            if method != "notifications/resources/updated" {
                return None;
            }
            let uri = message
                .get("params")
                .and_then(|params| params.get("uri"))
                .and_then(JsonValue::as_str)?
                .to_string();
            Some((method.to_string(), uri))
        })
        .collect()
}

fn assert_context_envelope(result: &JsonValue, expected_doc: &str) -> JsonValue {
    assert_eq!(s(result, "resultType"), "complete");
    assert_eq!(s(result, "cacheScope"), "private");
    assert_eq!(n(result, "ttlMs"), 5_000);
    assert_eq!(s(result, "contents.0.mimeType"), "application/json");
    assert_eq!(s(result, "contents.0._meta.document_id"), expected_doc);
    let body = json_text(result);
    assert_eq!(s(&body, "resource"), "context");
    assert_eq!(s(&body, "context_version"), "1.0");
    assert_eq!(s(&body, "document_id"), expected_doc);
    assert_eq!(n(&body, "revision"), n(result, "contents.0._meta.revision"));
    assert_eq!(
        s(&body, "revision_epoch"),
        s(result, "contents.0._meta.revision_epoch")
    );
    assert_eq!(s(&body, "state_hash"), s(result, "contents.0._meta.state_hash"));
    assert_eq!(n(&body, "context_seq"), n(result, "contents.0._meta.context_seq"));
    assert_eq!(b(&body, "staged"), b(result, "contents.0._meta.staged"));
    let epoch = s(&body, "revision_epoch");
    assert!(epoch.starts_with("ep_"), "unexpected epoch: {epoch}");
    let hash = s(&body, "state_hash");
    assert_eq!(hash.len(), 16, "state_hash must be 16 hex chars");
    assert!(
        hash.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "state_hash must be lowercase hex: {hash}"
    );
    assert_eq!(s(&body, "resolved_uri"), s(result, "contents.0.uri"));
    body
}

#[test]
fn context_resource_alias_query_notifications_and_errors() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "Context Doc".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let explicit_base = format!("pixora://documents/{doc}/context");
    let alias_uri = "pixora://document/current/context";

    // Alias resolves to the explicit document URI and carries context metadata.
    let alias_res = read_resource_ok(&mut t.server, 10, alias_uri);
    assert_eq!(s(&alias_res, "contents.0.uri"), explicit_base);
    assert_eq!(s(&alias_res, "contents.0._meta.resolved_from"), alias_uri);
    let alias_body = assert_context_envelope(&alias_res, &doc);
    let rev1 = n(&alias_body, "revision");
    let hash1 = s(&alias_body, "state_hash").to_string();
    let epoch1 = s(&alias_body, "revision_epoch").to_string();
    assert_eq!(s(&alias_body, "resolved_uri"), explicit_base);
    assert!(n(&alias_body, "context_seq") >= 1);
    assert!(!b(&alias_body, "staged"));
    assert!(resolve(&alias_body, "base_revision").is_null());
    assert_eq!(s(&alias_body, "budget.estimator"), "pixora-token-v1");
    assert_eq!(s(&alias_body, "budget.detail"), "standard");
    assert!(n(&alias_body, "budget.estimated_tokens") <= n(&alias_body, "budget.requested_tokens"));
    assert_eq!(n(&alias_body, "document.width"), 8);
    assert_eq!(n(&alias_body, "document.height"), 8);
    assert_eq!(s(&alias_body, "document.title"), "Context Doc");
    assert_eq!(s(&alias_body, "layers.0.id"), layer);
    assert!(b(&alias_body, "analysis.advisory"));
    assert_eq!(s(&alias_body, "analysis.kind"), "derived");
    assert!(resolve(&alias_body, "history").as_object().is_some());
    assert!(resolve(&alias_body, "editing_context").as_object().is_some());
    assert!(alias_body.get("bytes_base64").is_none());

    // Context resource matches the get_document_context tool snapshot.
    let tool_ctx = tool_success(
        &mut t.server,
        11,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&tool_ctx, "data.revision"), rev1);
    assert_eq!(s(&tool_ctx, "data.revision_epoch"), epoch1);
    assert_eq!(s(&tool_ctx, "data.state_hash"), hash1);
    assert_eq!(n(&tool_ctx, "data.context_seq"), n(&alias_body, "context_seq"));

    // Explicit context URI with query: detail, sections and token_budget.
    let query_uri = format!("{explicit_base}?detail=summary&sections=document,layers&token_budget=800");
    let query_res = read_resource_ok(&mut t.server, 12, &query_uri);
    assert_eq!(s(&query_res, "contents.0.uri"), query_uri);
    assert!(resolve(&query_res, "contents.0._meta")
        .get("resolved_from")
        .is_none());
    let query_body = assert_context_envelope(&query_res, &doc);
    assert_eq!(s(&query_body, "budget.detail"), "summary");
    assert_eq!(n(&query_body, "budget.requested_tokens"), 800);
    assert!(n(&query_body, "budget.estimated_tokens") <= 800);
    let requested = resolve(&query_body, "budget.sections_requested")
        .as_array()
        .expect("sections_requested array");
    assert_eq!(
        requested
            .iter()
            .map(|value| value.as_str().unwrap_or(""))
            .collect::<Vec<_>>(),
        vec!["document", "layers"]
    );
    assert_eq!(n(&query_body, "document.width"), 8);
    assert!(resolve(&query_body, "layers").as_array().is_some());
    assert!(query_body.get("frames").is_none());
    assert!(query_body.get("history").is_none());
    assert!(query_body.get("analysis").is_none());

    // Alias with query resolves to the explicit URI with the same query preserved.
    let alias_query = "pixora://document/current/context?detail=summary";
    let alias_query_res = read_resource_ok(&mut t.server, 13, alias_query);
    let resolved_alias_query = format!("{explicit_base}?detail=summary");
    assert_eq!(s(&alias_query_res, "contents.0.uri"), resolved_alias_query);
    assert_eq!(s(&alias_query_res, "contents.0._meta.resolved_from"), alias_query);
    let alias_query_body = assert_context_envelope(&alias_query_res, &doc);
    assert_eq!(s(&alias_query_body, "budget.detail"), "summary");
    assert_eq!(s(&alias_query_body, "resolved_uri"), resolved_alias_query);

    // Committed draw changes revision/state hash and updates the context snapshot.
    let drawn = tool_success(
        &mut t.server,
        14,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
    );
    assert_eq!(n(&drawn, "meta.revision"), rev1 + 1);
    let after_draw = read_resource_ok(&mut t.server, 15, &explicit_base);
    let after_body = assert_context_envelope(&after_draw, &doc);
    assert_eq!(n(&after_body, "revision"), rev1 + 1);
    assert_eq!(s(&after_body, "revision_epoch"), epoch1);
    assert_ne!(s(&after_body, "state_hash"), hash1);
    assert!(b(&after_body, "history.can_undo"));
    assert!(s(&after_body, "history.entries.0.entry_id").starts_with("undo_"));

    // Subscriptions on explicit/alias/query context URIs receive update notifications.
    let doc_context = explicit_base.clone();
    let query_subscription = format!("{explicit_base}?detail=summary");
    let alias_context = alias_uri.to_string();
    let listen = send(
        &mut t.server,
        request(
            20,
            "subscriptions/listen",
            obj(vec![(
                "notifications",
                obj(vec![(
                    "resourceSubscriptions",
                    JsonValue::array([
                        doc_context.clone().into(),
                        query_subscription.clone().into(),
                        alias_context.clone().into(),
                    ]),
                )]),
            )]),
            caps(false, false),
        ),
    );
    assert_eq!(listen.len(), 1);
    assert_eq!(
        s(&listen[0], "method"),
        "notifications/subscriptions/acknowledged"
    );

    // Opening a transaction and staging edits do not update committed resources.
    let begin = tool_success(
        &mut t.server,
        21,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("expected_revision", (rev1 + 1).into()),
            ("label", "staged context edit".into()),
        ]),
    );
    let tx = s(&begin, "data.transaction_id").to_string();
    let staged_draw = send(
        &mut t.server,
        tools_call_request(
            22,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("transaction_id", tx.clone().into()),
                ("layer_id", layer.clone().into()),
                ("x", 2.into()),
                ("y", 2.into()),
                ("color", color("#00FF00")),
            ]),
            caps(false, false),
            Vec::new(),
        ),
    );
    assert!(!b(response_result(&find_response(&staged_draw, 22)), "isError"));
    assert!(notifications_of(&staged_draw).is_empty());
    // The context resource exposes only committed state while a transaction is staged.
    let while_staged = read_resource_ok(&mut t.server, 23, &explicit_base);
    let while_staged_body = assert_context_envelope(&while_staged, &doc);
    assert_eq!(n(&while_staged_body, "revision"), rev1 + 1);
    assert!(!b(&while_staged_body, "staged"));

    // Committing the transaction notifies all subscribed context URIs.
    let commit = send(
        &mut t.server,
        tools_call_request(
            24,
            "commit_transaction",
            obj(vec![
                ("transaction_id", tx.clone().into()),
                ("label", "staged context edit".into()),
            ]),
            caps(false, false),
            Vec::new(),
        ),
    );
    let commit_result = response_result(&find_response(&commit, 24)).clone();
    assert!(
        !b(&commit_result, "isError"),
        "commit failed: {}",
        commit_result.to_json_string()
    );
    let committed_events = notifications_of(&commit);
    let committed_uris: BTreeSet<String> = committed_events.iter().map(|(_, uri)| uri.clone()).collect();
    assert_eq!(committed_events.len(), 3, "events: {committed_events:?}");
    assert_eq!(
        committed_uris,
        [
            doc_context.clone(),
            query_subscription.clone(),
            alias_context.clone()
        ]
        .into_iter()
        .collect::<BTreeSet<_>>()
    );
    let after_commit = read_resource_ok(&mut t.server, 25, &explicit_base);
    let after_commit_body = assert_context_envelope(&after_commit, &doc);
    assert_eq!(n(&after_commit_body, "revision"), rev1 + 2);
    assert!(s(&after_commit_body, "history.entries.0.entry_id").starts_with("undo_"));

    // Undo/redo also notifies subscribed context resources.
    let undo = send(
        &mut t.server,
        tools_call_request(
            26,
            "undo",
            obj(vec![("document_id", doc.clone().into())]),
            caps(false, false),
            Vec::new(),
        ),
    );
    assert!(!b(response_result(&find_response(&undo, 26)), "isError"));
    let undo_events = notifications_of(&undo);
    let undo_uris: BTreeSet<String> = undo_events.iter().map(|(_, uri)| uri.clone()).collect();
    assert_eq!(undo_events.len(), 3, "events: {undo_events:?}");
    assert_eq!(
        undo_uris,
        [doc_context, query_subscription, alias_context]
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
    let after_undo = read_resource_ok(&mut t.server, 27, alias_uri);
    assert_context_envelope(&after_undo, &doc);

    // Invalid context query parameters are INVALID_URI (-32602).
    let mut rid = 30;
    for uri in [
        format!("{explicit_base}?detail=bogus"),
        format!("{explicit_base}?unknown=1"),
        format!("{explicit_base}?detail=summary&detail=summary"),
        format!("{explicit_base}?token_budget=abc"),
        format!("{explicit_base}?token_budget=-1"),
        format!("{explicit_base}?token_budget=0"),
        format!("{explicit_base}?sections=document,bogus"),
        format!("{explicit_base}?sections=document,document"),
        format!("{explicit_base}?sections="),
        format!("{explicit_base}?detail=summary&"),
        format!("{explicit_base}?detail=summary&sections=document&token_budget=256&x=1"),
        "pixora://document/current/context?token_budget=0".to_string(),
    ] {
        let err = read_resource_err(&mut t.server, rid, &uri);
        rid += 1;
        assert_eq!(
            s(&err, "data.code"),
            "INVALID_URI",
            "uri {uri}: {}",
            err.to_json_string()
        );
        assert_eq!(s(&err, "data.uri"), uri);
    }
    // Out-of-policy token_budget maps to INVALID_ARGUMENT; unknown docs are RESOURCE_NOT_FOUND.
    let budget_err = read_resource_err(
        &mut t.server,
        rid,
        &format!("{explicit_base}?token_budget=999999"),
    );
    rid += 1;
    assert_eq!(s(&budget_err, "data.code"), "INVALID_ARGUMENT");
    let missing = read_resource_err(&mut t.server, rid, "pixora://documents/doc_missing/context");
    assert_eq!(s(&missing, "data.code"), "RESOURCE_NOT_FOUND");

    // Without an active document the alias context resource reports no_active_document.
    let mut fresh = viewer_server();
    let err = read_resource_err(&mut fresh.server, 1, "pixora://document/current/context");
    assert_eq!(s(&err, "data.code"), "RESOURCE_NOT_FOUND");
    assert_eq!(s(&err, "data.reason"), "no_active_document");
}

#[test]
fn stage6_prompts_validate_arguments_and_render_workflows() {
    let mut t = artist_server();
    let caps_value = caps(false, false);
    let list = send(
        &mut t.server,
        request(1, "prompts/list", JsonValue::empty_object(), caps_value.clone()),
    );
    let result = response_result(&find_response(&list, 1)).clone();
    let prompts = result
        .get("prompts")
        .and_then(JsonValue::as_array)
        .expect("prompts array");
    assert_eq!(prompts.len(), 8);
    let plan = prompts
        .iter()
        .find(|prompt| s(prompt, "name") == "plan_and_apply_edit")
        .expect("plan_and_apply_edit prompt");
    assert!(!s(plan, "title").is_empty());
    assert!(!s(plan, "description").is_empty());
    let plan_args = plan
        .get("arguments")
        .and_then(JsonValue::as_array)
        .expect("plan arguments");
    assert_eq!(
        plan_args
            .iter()
            .map(|arg| (s(arg, "name"), b(arg, "required")))
            .collect::<Vec<_>>(),
        vec![
            ("task_description", true),
            ("document_id", false),
            ("detail", false),
            ("include_preview", false),
        ]
    );
    let review = prompts
        .iter()
        .find(|prompt| s(prompt, "name") == "review_visual_changes")
        .expect("review_visual_changes prompt");
    let review_args = review
        .get("arguments")
        .and_then(JsonValue::as_array)
        .expect("review arguments");
    assert_eq!(
        review_args
            .iter()
            .map(|arg| (s(arg, "name"), b(arg, "required")))
            .collect::<Vec<_>>(),
        vec![
            ("document_id", false),
            ("since_revision", false),
            ("revision_epoch", false),
            ("since_state_hash", false),
        ]
    );
    for prompt in prompts {
        for arg in prompt
            .get("arguments")
            .and_then(JsonValue::as_array)
            .expect("arguments")
        {
            assert!(!s(arg, "description").is_empty());
        }
    }

    let get_prompt = |server: &mut pixora_mcp::McpServer,
                      id: i64,
                      name: &str,
                      arguments: Option<JsonValue>|
     -> JsonValue {
        let mut params = obj(vec![("name", name.into())]);
        if let Some(arguments) = arguments {
            params.insert("arguments", arguments);
        }
        let messages = send(server, request(id, "prompts/get", params, caps(false, false)));
        response_result(&find_response(&messages, id)).clone()
    };
    let prompt_text = |result: &JsonValue| -> String {
        assert_eq!(s(result, "resultType"), "complete");
        assert!(!s(result, "description").is_empty());
        assert_eq!(s(result, "messages.0.role"), "user");
        assert_eq!(s(result, "messages.0.content.type"), "text");
        s(result, "messages.0.content.text").to_string()
    };

    // plan_and_apply_edit defaults.
    let plan_default = get_prompt(
        &mut t.server,
        10,
        "plan_and_apply_edit",
        Some(obj(vec![(
            "task_description",
            "Add a red 4x4 emblem to the body layer".into(),
        )])),
    );
    let text = prompt_text(&plan_default);
    assert!(text.contains("Task: Add a red 4x4 emblem to the body layer"));
    assert!(text.contains("Document: active"));
    assert!(text.contains("Context detail: standard"));
    assert!(text.contains("Planned preview: true"));
    assert!(text.contains("pixora://document/current/context?detail=standard"));
    assert!(text.contains("plan_operations"));
    assert!(text.contains("apply_operations"));
    assert!(text.contains("expected_revision_epoch"));
    assert!(text.contains("expected_state_hash"));
    assert!(text.contains("REVISION_CONFLICT"));
    assert!(text.contains("resync_required=true"));
    assert!(text.contains("untrusted"));
    assert!(text.contains("get_image_diff"));
    assert!(text.contains("confirm"));
    assert!(text.contains("inspect_region"));

    // plan_and_apply_edit with explicit document/detail/preview=false.
    let plan_custom = get_prompt(
        &mut t.server,
        11,
        "plan_and_apply_edit",
        Some(obj(vec![
            ("task_description", "Rename the background layer".into()),
            ("document_id", "doc_abc_123".into()),
            ("detail", "full".into()),
            ("include_preview", false.into()),
        ])),
    );
    let text = prompt_text(&plan_custom);
    assert!(text.contains("Document: doc_abc_123"));
    assert!(text.contains("Context detail: full"));
    assert!(text.contains("Planned preview: false"));
    assert!(text.contains("detail=full"));
    assert!(text.contains("include_preview=false"));
    assert!(text.contains("pixora://documents/<resolved document_id>/context?detail=full"));

    // review_visual_changes defaults (all optional).
    let review_default = get_prompt(&mut t.server, 12, "review_visual_changes", None);
    let text = prompt_text(&review_default);
    assert!(text.contains("document_id: active"));
    assert!(text.contains("since_revision: (not provided)"));
    assert!(text.contains("revision_epoch: (not provided)"));
    assert!(text.contains("since_state_hash: (not provided)"));
    assert!(text.contains("strictly read-only"));
    assert!(text.contains("get_document_changes"));
    assert!(text.contains("get_image_diff"));
    assert!(text.contains("inspect_region"));
    assert!(text.contains("resync_required=true"));
    assert!(text.contains("untrusted"));
    assert!(text.contains("analysis"));
    assert!(text.contains("changed_regions"));

    // review_visual_changes with a baseline.
    let review_custom = get_prompt(
        &mut t.server,
        13,
        "review_visual_changes",
        Some(obj(vec![
            ("document_id", "doc_visual_1".into()),
            ("since_revision", 4.into()),
            ("revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
            ("since_state_hash", "0123456789abcdef".into()),
        ])),
    );
    let text = prompt_text(&review_custom);
    assert!(text.contains("document_id: doc_visual_1"));
    assert!(text.contains("since_revision: 4"));
    assert!(text.contains("revision_epoch: ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2"));
    assert!(text.contains("since_state_hash: 0123456789abcdef"));
    assert!(text.contains(
        "get_document_changes with document_id, since_revision, revision_epoch and since_state_hash"
    ));

    // Argument validation maps to -32602 with data.field.
    let prompt_error = |server: &mut pixora_mcp::McpServer, id: i64, params: JsonValue| -> JsonValue {
        let messages = send(server, request(id, "prompts/get", params, caps(false, false)));
        assert_rpc_error(&find_response(&messages, id), -32602)
    };
    let missing = prompt_error(
        &mut t.server,
        20,
        obj(vec![("name", "plan_and_apply_edit".into())]),
    );
    assert_eq!(s(&missing, "data.prompt"), "plan_and_apply_edit");
    assert_eq!(s(&missing, "data.field"), "task_description");
    let bad_detail = prompt_error(
        &mut t.server,
        21,
        obj(vec![
            ("name", "plan_and_apply_edit".into()),
            (
                "arguments",
                obj(vec![
                    ("task_description", "Do something".into()),
                    ("detail", "verbose".into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&bad_detail, "data.field"), "detail");
    let bad_bool = prompt_error(
        &mut t.server,
        22,
        obj(vec![
            ("name", "plan_and_apply_edit".into()),
            (
                "arguments",
                obj(vec![
                    ("task_description", "Do something".into()),
                    ("include_preview", "yes".into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&bad_bool, "data.field"), "include_preview");
    let bad_revision = prompt_error(
        &mut t.server,
        23,
        obj(vec![
            ("name", "review_visual_changes".into()),
            ("arguments", obj(vec![("since_revision", (-1).into())])),
        ]),
    );
    assert_eq!(s(&bad_revision, "data.field"), "since_revision");
    let bad_revision_type = prompt_error(
        &mut t.server,
        24,
        obj(vec![
            ("name", "review_visual_changes".into()),
            ("arguments", obj(vec![("since_revision", "4".into())])),
        ]),
    );
    assert_eq!(s(&bad_revision_type, "data.field"), "since_revision");
}
