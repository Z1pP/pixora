//! Stage 8 tests: live MCP resource notifications for editing context, tool
//! sessions, lease lifecycle, document save and document open.

mod common;

use std::collections::BTreeSet;

use common::*;
use pixora_app::{CallOptions, JsonValue, Principal};
use pixora_mcp::McpServer;
use pixora_testkit::TempWorkspace;

fn notifications_of(messages: &[JsonValue]) -> Vec<(String, String, String)> {
    messages
        .iter()
        .filter(|message| message.get("id").is_none())
        .filter_map(|message| {
            let method = message.get("method").and_then(JsonValue::as_str)?;
            let params = message.get("params")?;
            let subscription = params
                .get("_meta")
                .and_then(|meta| meta.get("io.modelcontextprotocol/subscriptionId"))
                .map(JsonValue::to_json_string)
                .unwrap_or_default();
            if method == "notifications/resources/list_changed" {
                return Some((method.to_string(), String::new(), subscription));
            }
            let uri = params
                .get("uri")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            Some((method.to_string(), uri, subscription))
        })
        .collect()
}

fn updated_uris(messages: &[JsonValue], subscription: Option<&str>) -> BTreeSet<String> {
    notifications_of(messages)
        .into_iter()
        .filter(|(method, _, _)| method == "notifications/resources/updated")
        .filter(|(_, _, sub)| subscription.is_none_or(|wanted| sub == wanted))
        .map(|(_, uri, _)| uri)
        .collect()
}

fn listen(server: &mut McpServer, id: i64, list_changed: bool, uris: &[String]) -> JsonValue {
    let mut notifications = vec![(
        "resourceSubscriptions",
        JsonValue::array(uris.iter().cloned().map(JsonValue::String).collect::<Vec<_>>()),
    )];
    if list_changed {
        notifications.push(("resourcesListChanged", true.into()));
    }
    let messages = send(
        server,
        request(
            id,
            "subscriptions/listen",
            obj(vec![("notifications", obj(notifications))]),
            caps(false, false),
        ),
    );
    assert_eq!(messages.len(), 1, "listen should only return ack: {messages:?}");
    assert_eq!(
        s(&messages[0], "method"),
        "notifications/subscriptions/acknowledged"
    );
    messages[0].clone()
}

fn read_context_resource(server: &mut McpServer, id: i64, uri: &str) -> JsonValue {
    let messages = send(
        server,
        request(
            id,
            "resources/read",
            obj(vec![("uri", uri.into())]),
            caps(false, false),
        ),
    );
    let response = find_response(&messages, id);
    let result = response_result(&response);
    let text = s(result, "contents.0.text");
    JsonValue::parse(text).expect("context resource JSON")
}

#[test]
fn context_and_lease_subscriptions_are_targeted_and_coalesced() {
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
    let alias_context = "pixora://document/current/context".to_string();
    let explicit_context = format!("pixora://documents/{doc}/context");
    let query_context = format!("pixora://documents/{doc}/context?detail=summary");
    let alias_summary = "pixora://document/current".to_string();
    let explicit_summary = format!("pixora://documents/{doc}");
    let layers_uri = format!("pixora://documents/{doc}/layers");
    let history_uri = format!("pixora://documents/{doc}/history");
    let workspace_uri = "pixora://workspace/documents".to_string();
    let context_uris: BTreeSet<String> = [
        alias_context.clone(),
        explicit_context.clone(),
        query_context.clone(),
    ]
    .into_iter()
    .collect();
    let lease_uris: BTreeSet<String> = [
        alias_context.clone(),
        explicit_context.clone(),
        query_context.clone(),
        alias_summary.clone(),
        explicit_summary.clone(),
        workspace_uri.clone(),
    ]
    .into_iter()
    .collect();
    let uris = vec![
        alias_context.clone(),
        explicit_context.clone(),
        query_context.clone(),
        alias_summary.clone(),
        explicit_summary.clone(),
        layers_uri.clone(),
        history_uri.clone(),
        workspace_uri.clone(),
    ];
    listen(&mut t.server, 500, false, &uris);

    // set_foreground_color / set_background_color update only context URIs.
    for (id, tool, hex, reason_check) in [
        (600, "set_foreground_color", "#112233FF", "#112233FF"),
        (601, "set_background_color", "#445566FF", "#445566FF"),
    ] {
        let messages = send(
            &mut t.server,
            tools_call_request(
                id,
                tool,
                obj(vec![("document_id", doc.clone().into()), ("color", color(hex))]),
                caps(false, false),
                Vec::new(),
            ),
        );
        assert!(!b(response_result(&find_response(&messages, id)), "isError"));
        assert_eq!(
            updated_uris(&messages, None),
            context_uris,
            "{tool} notifications: {:?}",
            notifications_of(&messages)
        );
        let body = read_context_resource(&mut t.server, id + 10, &explicit_context);
        if tool == "set_foreground_color" {
            assert_eq!(s(&body, "editing_context.foreground.hex"), reason_check);
        } else {
            assert_eq!(s(&body, "editing_context.background.hex"), reason_check);
        }
        assert!(n(&body, "revision") >= 1);
    }

    // Multiple ephemeral changes coalesce into one notification per URI per poll.
    let principal = t.server.principal().clone();
    let options = CallOptions::new(principal.clone());
    for step in 0..10 {
        let updated = t.server.app_mut().execute(
            "set_foreground_color",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "color",
                    color(if step % 2 == 0 { "#010203FF" } else { "#040506FF" }),
                ),
            ]),
            &options,
        );
        assert!(b(&updated, "ok"));
    }
    let poll_messages = send(
        &mut t.server,
        request(
            605,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(
        updated_uris(&poll_messages, None),
        context_uris,
        "coalesced notifications: {:?}",
        notifications_of(&poll_messages)
    );

    // create_context/update_context executed via the API principal emit
    // EditingContextChanged; notifications are delivered on the next MCP poll.
    let created_context = t.server.app_mut().execute(
        "create_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("active_layer_id", layer.clone().into()),
        ]),
        &options,
    );
    assert!(b(&created_context, "ok"));
    let context_id = s(&created_context, "data.context_id").to_string();
    let poll_messages = send(
        &mut t.server,
        request(
            610,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(
        updated_uris(&poll_messages, None),
        context_uris,
        "create_context notifications: {:?}",
        notifications_of(&poll_messages)
    );
    let updated_context = t.server.app_mut().execute(
        "update_context",
        obj(vec![
            ("context_id", context_id.into()),
            ("active_layer_id", layer.clone().into()),
        ]),
        &options,
    );
    assert!(b(&updated_context, "ok"));
    let poll_messages = send(
        &mut t.server,
        request(
            611,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(
        updated_uris(&poll_messages, None),
        context_uris,
        "update_context notifications: {:?}",
        notifications_of(&poll_messages)
    );

    // begin_transaction -> TransactionStarted + DocumentLeaseChanged; only
    // summary/context/workspace are interested (coalesced per URI).
    let begin_messages = send(
        &mut t.server,
        tools_call_request(
            620,
            "begin_transaction",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("label", "stage8 mcp lease".into()),
            ]),
            caps(false, false),
            Vec::new(),
        ),
    );
    let begin = response_result(&find_response(&begin_messages, 620)).clone();
    assert!(!b(&begin, "isError"), "{}", begin.to_json_string());
    let tx = s(&begin, "structuredContent.data.transaction_id").to_string();
    assert_eq!(
        updated_uris(&begin_messages, None),
        lease_uris,
        "begin_transaction notifications: {:?}",
        notifications_of(&begin_messages)
    );

    // Staged edits stay silent for committed resources.
    let staged_messages = send(
        &mut t.server,
        tools_call_request(
            621,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("transaction_id", tx.clone().into()),
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", 1.into()),
                ("y", 1.into()),
                ("color", color("#FF0000")),
            ]),
            caps(false, false),
            Vec::new(),
        ),
    );
    assert!(!b(
        response_result(&find_response(&staged_messages, 621)),
        "isError"
    ));
    assert!(
        notifications_of(&staged_messages).is_empty(),
        "staged edit must not notify: {:?}",
        notifications_of(&staged_messages)
    );

    // renew_transaction -> DocumentLeaseChanged(renewed) for lease resources.
    let renewed = t.server.app_mut().execute(
        "renew_transaction",
        obj(vec![
            ("transaction_id", tx.clone().into()),
            ("ttl_ms", 6_000.into()),
        ]),
        &options,
    );
    assert!(b(&renewed, "ok"));
    let poll_messages = send(
        &mut t.server,
        request(
            622,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(
        updated_uris(&poll_messages, None),
        lease_uris,
        "renew notifications: {:?}",
        notifications_of(&poll_messages)
    );

    // rollback_transaction -> TransactionRolledBack + DocumentLeaseChanged.
    let rollback_messages = send(
        &mut t.server,
        tools_call_request(
            623,
            "rollback_transaction",
            obj(vec![("transaction_id", tx.clone().into())]),
            caps(false, false),
            Vec::new(),
        ),
    );
    assert!(!b(
        response_result(&find_response(&rollback_messages, 623)),
        "isError"
    ));
    assert_eq!(
        updated_uris(&rollback_messages, None),
        lease_uris,
        "rollback notifications: {:?}",
        notifications_of(&rollback_messages)
    );

    // A lease held by another (UI) principal still notifies subscribed lease
    // resources; UI takeover revokes it and notifies again.
    let ui_options = CallOptions::new(Principal::ui("user-1"));
    let ui_begin = t.server.app_mut().execute(
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "ui lease".into()),
        ]),
        &ui_options,
    );
    assert!(b(&ui_begin, "ok"));
    let ui_tx = s(&ui_begin, "data.transaction_id").to_string();
    let poll_messages = send(
        &mut t.server,
        request(
            624,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(updated_uris(&poll_messages, None), lease_uris);
    let revoked = t.server.app_mut().execute(
        "revoke_write_lease",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", ui_tx.into()),
            ("reason", "stage8 takeover".into()),
        ]),
        &ui_options,
    );
    assert!(b(&revoked, "ok"));
    let poll_messages = send(
        &mut t.server,
        request(
            625,
            "tools/call",
            obj(vec![
                ("name", "get_document_context".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(false, false),
        ),
    );
    assert_eq!(
        updated_uris(&poll_messages, None),
        lease_uris,
        "takeover notifications: {:?}",
        notifications_of(&poll_messages)
    );
}

#[test]
fn save_notifies_context_summary_metadata_history_and_workspace_only() {
    let mut t = artist_server();
    let ws = TempWorkspace::new("stage8-mcp-save");
    t.server
        .app_mut()
        .set_workspace_root(ws.root().to_path_buf())
        .expect("workspace root");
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
    tool_success(
        &mut t.server,
        2,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
    );
    let alias_context = "pixora://document/current/context".to_string();
    let explicit_context = format!("pixora://documents/{doc}/context");
    let alias_summary = "pixora://document/current".to_string();
    let explicit_summary = format!("pixora://documents/{doc}");
    let alias_metadata = "pixora://document/current/metadata".to_string();
    let explicit_metadata = format!("pixora://documents/{doc}/metadata");
    let explicit_layers = format!("pixora://documents/{doc}/layers");
    let explicit_history = format!("pixora://documents/{doc}/history");
    let alias_preview = "pixora://document/current/preview".to_string();
    let explicit_preview = format!("pixora://documents/{doc}/preview");
    let explicit_timeline = format!("pixora://documents/{doc}/timeline");
    listen(
        &mut t.server,
        500,
        false,
        &[
            alias_context.clone(),
            explicit_context.clone(),
            alias_summary.clone(),
            explicit_summary.clone(),
            alias_metadata.clone(),
            explicit_metadata.clone(),
            explicit_layers.clone(),
            explicit_history.clone(),
        ],
    );
    listen(
        &mut t.server,
        501,
        false,
        &[
            alias_preview.clone(),
            explicit_preview.clone(),
            explicit_timeline.clone(),
            explicit_layers.clone(),
        ],
    );

    let save_messages = send(
        &mut t.server,
        tools_call_request(
            700,
            "save_document",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("path", "stage8-save.pixora".into()),
            ]),
            caps(false, false),
            Vec::new(),
        ),
    );
    assert!(!b(
        response_result(&find_response(&save_messages, 700)),
        "isError"
    ));
    assert!(ws.exists("stage8-save.pixora"));
    let expected_sub1: BTreeSet<String> = [
        alias_context,
        explicit_context.clone(),
        alias_summary,
        explicit_summary,
        alias_metadata,
        explicit_metadata,
        explicit_history,
    ]
    .into_iter()
    .collect();
    assert_eq!(
        updated_uris(&save_messages, Some("500")),
        expected_sub1,
        "save notifications: {:?}",
        notifications_of(&save_messages)
    );
    assert!(
        updated_uris(&save_messages, Some("501")).is_empty(),
        "layers/preview/timeline must not be notified on save: {:?}",
        notifications_of(&save_messages)
    );
    let body = read_context_resource(&mut t.server, 701, &explicit_context);
    assert!(body.get("document").is_some());
    assert!(!s(&body, "budget.detail").is_empty());
}

#[test]
fn document_opened_emits_list_changed_and_alias_updates() {
    let mut t = artist_server();
    let ws = TempWorkspace::new("stage8-mcp-open");
    t.server
        .app_mut()
        .set_workspace_root(ws.root().to_path_buf())
        .expect("workspace root");
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let old_doc = s(&created, "data.document_id").to_string();
    tool_success(
        &mut t.server,
        2,
        "save_document",
        obj(vec![
            ("document_id", old_doc.clone().into()),
            ("path", "opened-stage8.pixora".into()),
        ]),
    );
    tool_success(
        &mut t.server,
        3,
        "close_document",
        obj(vec![("document_id", old_doc.clone().into())]),
    );
    let alias_context = "pixora://document/current/context".to_string();
    let alias_layers = "pixora://document/current/layers".to_string();
    let old_explicit_context = format!("pixora://documents/{old_doc}/context");
    let workspace_uri = "pixora://workspace/documents".to_string();
    listen(
        &mut t.server,
        500,
        true,
        &[
            alias_context.clone(),
            alias_layers.clone(),
            old_explicit_context.clone(),
            workspace_uri.clone(),
        ],
    );
    let principal = t.server.principal().clone();
    let opened = t.server.app_mut().execute(
        "open_document",
        obj(vec![("path", "opened-stage8.pixora".into())]),
        &CallOptions::new(principal),
    );
    assert!(b(&opened, "ok"), "{}", opened.to_json_string());
    let new_doc = s(&opened, "data.document_id").to_string();
    assert_ne!(new_doc, old_doc);
    let messages = send(
        &mut t.server,
        request(
            800,
            "resources/list",
            JsonValue::empty_object(),
            caps(false, false),
        ),
    );
    let notifications = notifications_of(&messages);
    let list_changed: Vec<_> = notifications
        .iter()
        .filter(|(method, _, _)| method == "notifications/resources/list_changed")
        .collect();
    assert_eq!(list_changed.len(), 1, "{notifications:?}");
    let expected: BTreeSet<String> = [alias_context, alias_layers, workspace_uri].into_iter().collect();
    assert_eq!(updated_uris(&messages, None), expected, "{notifications:?}");
    assert!(
        !updated_uris(&messages, None).contains(&old_explicit_context),
        "explicit old document must not be notified on open: {notifications:?}"
    );
}
