//! Stage 8 tests: live AI-context events for editing context, tool sessions,
//! lease lifecycle/renewal and document save.

mod common;

use common::*;
use pixora_app::PixoraApp;
use pixora_core::util::JsonValue;
use pixora_testkit::TempWorkspace;

fn subscribe(app: &mut PixoraApp, principal: &pixora_app::Principal) -> String {
    let sub = assert_ok(&call(
        app,
        "subscribe",
        obj(vec![(
            "filter",
            obj(vec![
                ("include_tasks", false.into()),
                ("include_workspace", true.into()),
            ]),
        )]),
        principal,
    ))
    .clone();
    s(&sub, "subscription_id").to_string()
}

fn poll_events(app: &mut PixoraApp, sub_id: &str, principal: &pixora_app::Principal) -> Vec<JsonValue> {
    let batch = assert_ok(&call(
        app,
        "poll_events",
        obj(vec![("subscription_id", sub_id.into()), ("limit", 50.into())]),
        principal,
    ))
    .clone();
    batch
        .get("events")
        .and_then(JsonValue::as_array)
        .map(|events| events.to_vec())
        .unwrap_or_default()
}

fn event_types(events: &[JsonValue]) -> Vec<&str> {
    events.iter().map(|event| s(event, "type")).collect()
}

fn context_changed_events(events: &[JsonValue]) -> Vec<&JsonValue> {
    events
        .iter()
        .filter(|event| s(event, "type") == "EditingContextChanged")
        .collect()
}

fn session_pointer(app: &mut PixoraApp, session: &str, kind: &str, x: i64, y: i64) -> JsonValue {
    call(
        app,
        "tool_pointer",
        obj(vec![
            ("session_id", session.into()),
            ("kind", kind.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    )
}

#[test]
fn editing_context_mutations_emit_safe_events_and_pointer_stream_is_silent() {
    let mut t = test_app();
    let (doc, layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let sub_id = subscribe(&mut t.app, &ui());

    // create_context -> context_created.
    let created = assert_ok(&call(
        &mut t.app,
        "create_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("active_layer_id", layer.clone().into()),
        ]),
        &ui(),
    ))
    .clone();
    let context_id = s(&created, "context_id").to_string();
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1, "events: {events:?}");
    assert_eq!(s(changed[0], "document_id"), doc);
    assert_eq!(s(changed[0], "data.reason"), "context_created");
    assert!(n(changed[0], "revision") >= 1);
    assert!(n(changed[0], "seq") > 0);
    let serialized = changed[0].to_json_string();
    assert!(!serialized.contains(&context_id));
    assert!(!serialized.contains("principal"));
    assert!(!serialized.contains('#'));

    // set_foreground_color / set_background_color -> safe reasons only, no color values.
    assert_ok(&call(
        &mut t.app,
        "set_foreground_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("color", color("#112233FF")),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "foreground_changed");
    let serialized = changed[0].to_json_string();
    assert!(!serialized.contains("112233"));
    assert!(!serialized.contains('#'));
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&ctx, "editing_context.foreground.hex"), "#112233FF");

    assert_ok(&call(
        &mut t.app,
        "set_background_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("color", color("#445566FF")),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "background_changed");
    assert!(!changed[0].to_json_string().contains("445566"));

    // update_context active layer/frame -> context_updated.
    assert_ok(&call(
        &mut t.app,
        "update_context",
        obj(vec![
            ("context_id", context_id.clone().into()),
            ("active_layer_id", layer.clone().into()),
            ("active_frame_index", 0.into()),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "context_updated");

    // Foreign principal cannot mutate this context and emits nothing.
    let foreign = call(
        &mut t.app,
        "update_context",
        obj(vec![
            ("context_id", context_id.clone().into()),
            ("active_layer_id", layer.clone().into()),
        ]),
        &mcp(),
    );
    assert_err(&foreign, "PERMISSION_DENIED");
    assert!(poll_events(&mut t.app, &sub_id, &ui()).is_empty());

    // Tool session lifecycle emits start/end/cancel events; pointer stream is silent.
    let zoom = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(1.5)),
        ]),
        &ui(),
    ))
    .clone();
    let session_id = s(&zoom, "session_id").to_string();
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "tool_session_started");
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&ctx, "editing_context.active_tool.tool_id"), "zoom");
    assert_eq!(s(&ctx, "editing_context.active_tool.session_id"), session_id);
    let seq_before = n(&ctx, "context_seq");

    assert_ok(&session_pointer(&mut t.app, &session_id, "down", 2, 3));
    assert_ok(&session_pointer(&mut t.app, &session_id, "move", 5, 6));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    assert!(
        events.is_empty(),
        "pointer stream must not emit events: {events:?}"
    );
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(n(&ctx, "context_seq") > seq_before);

    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session_id.into())]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "tool_session_ended");
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(ctx.get("editing_context").unwrap().get("active_tool").is_some());
    assert!(resolve_path(&ctx, "editing_context.active_tool").is_null());

    let zoom2 = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(1.5)),
        ]),
        &ui(),
    ))
    .clone();
    let session2 = s(&zoom2, "session_id").to_string();
    let _ = poll_events(&mut t.app, &sub_id, &ui());
    assert_ok(&call(
        &mut t.app,
        "tool_cancel",
        obj(vec![("session_id", session2.into())]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let changed = context_changed_events(&events);
    assert_eq!(changed.len(), 1);
    assert_eq!(s(changed[0], "data.reason"), "tool_session_cancelled");
}

fn resolve_path<'a>(value: &'a JsonValue, path: &str) -> &'a JsonValue {
    let mut current = value;
    for part in path.split('.') {
        current = current
            .as_object()
            .and_then(|map| map.get(part))
            .expect("path component");
    }
    current
}

#[test]
fn lease_lifecycle_renewal_expiry_and_save_events_are_emitted() {
    let mut t = test_app();
    let ws = TempWorkspace::new("stage8-events");
    t.app
        .set_workspace_root(ws.root().to_path_buf())
        .expect("workspace root");
    let (doc, layer, frame) = create_rgba(&mut t.app, 8, 8);
    let sub_id = subscribe(&mut t.app, &ui());

    // begin_transaction -> TransactionStarted + DocumentLeaseChanged(acquired).
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "stage8 lease".into()),
        ]),
        &ui(),
    ))
    .clone();
    let tx = s(&begin, "transaction_id").to_string();
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let types = event_types(&events);
    assert!(types.contains(&"TransactionStarted"), "{types:?}");
    let lease_changed = events
        .iter()
        .find(|e| s(e, "type") == "DocumentLeaseChanged")
        .expect("DocumentLeaseChanged on begin");
    assert_eq!(s(lease_changed, "document_id"), doc);
    assert_eq!(s(lease_changed, "data.holder_kind"), "ui");
    assert!(b(lease_changed, "data.acquired"));

    // renew_transaction -> DocumentLeaseChanged(renewed).
    assert_ok(&call(
        &mut t.app,
        "renew_transaction",
        obj(vec![
            ("transaction_id", tx.clone().into()),
            ("ttl_ms", 6_000.into()),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let renewed = events
        .iter()
        .find(|e| s(e, "type") == "DocumentLeaseChanged")
        .expect("DocumentLeaseChanged on renew");
    assert!(b(renewed, "data.renewed"));
    assert_eq!(s(renewed, "data.holder_kind"), "ui");
    assert!(n(renewed, "data.expires_at") > n(&begin, "expires_at"));

    // rollback_transaction -> TransactionRolledBack + DocumentLeaseChanged(released).
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let types = event_types(&events);
    assert!(types.contains(&"TransactionRolledBack"), "{types:?}");
    let rolled_back = events
        .iter()
        .find(|e| s(e, "type") == "TransactionRolledBack")
        .expect("rollback event");
    assert_eq!(s(rolled_back, "data.reason"), "rollback");
    let released = events
        .iter()
        .find(|e| s(e, "type") == "DocumentLeaseChanged")
        .expect("release event");
    assert!(b(released, "data.released"));

    // begin + revoke_write_lease -> TransactionLeaseRevoked + rollback + lease release.
    let begin2 = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "takeover".into()),
        ]),
        &ui(),
    ))
    .clone();
    let tx2 = s(&begin2, "transaction_id").to_string();
    let _ = poll_events(&mut t.app, &sub_id, &ui());
    assert_ok(&call(
        &mut t.app,
        "revoke_write_lease",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx2.clone().into()),
            ("reason", "stage8 takeover".into()),
        ]),
        &ui(),
    ));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let types = event_types(&events);
    assert!(types.contains(&"TransactionLeaseRevoked"), "{types:?}");
    assert!(types.contains(&"TransactionRolledBack"), "{types:?}");
    assert!(types.contains(&"DocumentLeaseChanged"), "{types:?}");
    let revoked = events
        .iter()
        .find(|e| s(e, "type") == "TransactionLeaseRevoked")
        .expect("revoke event");
    assert_eq!(s(revoked, "data.reason"), "stage8 takeover");
    assert_eq!(s(revoked, "data.holder_kind"), "ui");
    let rollback_reason = events
        .iter()
        .find(|e| s(e, "type") == "TransactionRolledBack")
        .expect("rollback event");
    assert_eq!(s(rollback_reason, "data.reason"), "lease_revoked");

    // Expiry via housekeeping: TransactionExpired + rollback + lease release.
    let begin3 = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("ttl_ms", 100.into()),
            ("label", "short lease".into()),
        ]),
        &ui(),
    ))
    .clone();
    let _ = begin3;
    let _ = poll_events(&mut t.app, &sub_id, &ui());
    t.clock.advance_ms(200);
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(ctx.get("lease").is_some_and(JsonValue::is_null));
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let types = event_types(&events);
    assert!(types.contains(&"TransactionExpired"), "{types:?}");
    assert!(types.contains(&"TransactionRolledBack"), "{types:?}");
    assert!(types.contains(&"DocumentLeaseChanged"), "{types:?}");
    let expired_rollback = events
        .iter()
        .find(|e| s(e, "type") == "TransactionRolledBack")
        .expect("expired rollback");
    assert_eq!(s(expired_rollback, "data.reason"), "expired");

    // Save emits DocumentSaved with document/revision metadata.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui(),
    ));
    let _ = poll_events(&mut t.app, &sub_id, &ui());
    let saved = assert_ok(&call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "stage8-events.pixora".into()),
        ]),
        &ui(),
    ))
    .clone();
    let saved_revision = n(&saved, "revision");
    let events = poll_events(&mut t.app, &sub_id, &ui());
    let saved_event = events
        .iter()
        .find(|e| s(e, "type") == "DocumentSaved")
        .expect("DocumentSaved event");
    assert_eq!(s(saved_event, "document_id"), doc);
    assert_eq!(n(saved_event, "revision"), saved_revision);
    assert_eq!(s(saved_event, "data.path"), "stage8-events.pixora");
    assert_eq!(n(saved_event, "data.saved_revision"), saved_revision);
    assert!(n(saved_event, "data.bytes") > 0);
    // A mutation before save emitted DocumentCommitted; ensure save itself is
    // the only new commit-free event after the draw was drained above.
    assert_eq!(event_types(&events), vec!["DocumentSaved"]);
}
