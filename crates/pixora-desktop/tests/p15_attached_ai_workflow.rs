//! Stage 7 attached RPC end-to-end tests: the full AI Context plan/apply/
//! verify/undo workflow over the shared Desktop AppHost, concurrent read-only
//! clients during commit, lease/takeover faults and guard/resync injection.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::Duration;

use common::*;
use pixora_app::{CallOptions, JsonValue, Policy, Principal};
use pixora_desktop::attached_rpc::{start_attached_host_with_config, AttachedHost, AttachedHostConfig};
use pixora_desktop::DesktopApp;
use pixora_testkit::TempWorkspace;

fn options_json() -> JsonValue {
    obj(vec![
        (
            "principal",
            obj(vec![
                ("id", "mcp_attached".into()),
                ("kind", "mcp".into()),
                (
                    "scopes",
                    JsonValue::array([
                        "documents:read".into(),
                        "documents:create".into(),
                        "documents:write".into(),
                        "export".into(),
                    ]),
                ),
            ]),
        ),
        ("origin", obj(vec![("agent", "p15-test-agent".into())])),
    ])
}

fn connect(addr: SocketAddr) -> (TcpStream, BufReader<TcpStream>) {
    let stream = TcpStream::connect(addr).expect("connect attached rpc");
    stream.set_nodelay(true).expect("nodelay");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    let reader = BufReader::new(stream.try_clone().expect("clone stream"));
    (stream, reader)
}

fn rpc(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, value: &JsonValue) -> JsonValue {
    let mut line = value.to_json_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).expect("write rpc");
    stream.flush().expect("flush rpc");
    let mut response = String::new();
    reader.read_line(&mut response).expect("read rpc response");
    assert!(!response.is_empty(), "attached RPC closed connection");
    JsonValue::parse(response.trim()).expect("valid RPC response JSON")
}

fn execute(
    stream: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    id: i64,
    token: &str,
    operation: &str,
    params: JsonValue,
) -> JsonValue {
    rpc(
        stream,
        reader,
        &obj(vec![
            ("id", id.into()),
            ("token", token.into()),
            ("action", "execute".into()),
            ("operation", operation.into()),
            ("params", params),
            ("options", options_json()),
        ]),
    )
}

fn ok_data(response: &JsonValue) -> JsonValue {
    assert!(
        b(response, "ok") && b(response, "result.ok"),
        "attached operation failed: {}",
        response.to_json_string()
    );
    response
        .get("result")
        .and_then(|r| r.get("data"))
        .expect("result data")
        .clone()
}

fn api_ok_data(envelope: &JsonValue) -> JsonValue {
    assert!(
        b(envelope, "ok"),
        "API operation failed: {}",
        envelope.to_json_string()
    );
    envelope.get("data").expect("API envelope data").clone()
}

fn error_json(response: &JsonValue) -> JsonValue {
    assert!(
        b(response, "ok"),
        "expected envelope: {}",
        response.to_json_string()
    );
    assert!(
        !b(response, "result.ok"),
        "expected API error: {}",
        response.to_json_string()
    );
    response
        .get("result")
        .and_then(|r| r.get("error"))
        .expect("API error")
        .clone()
}

fn start_host() -> (
    AttachedHost,
    Arc<Mutex<DesktopApp>>,
    TempWorkspace,
    SocketAddr,
    pixora_desktop::attached_rpc::AttachedInfo,
) {
    let ws = TempWorkspace::new("p15-attached-workflow");
    let desktop = Arc::new(Mutex::new(DesktopApp::new(Policy::for_tests())));
    let host = start_attached_host_with_config(
        Arc::clone(&desktop),
        Some(ws.path("instances")),
        AttachedHostConfig::default(),
    )
    .expect("start attached host");
    let info = host.info().clone();
    let addr: SocketAddr = info.endpoint.parse().expect("endpoint addr");
    (host, desktop, ws, addr, info)
}

fn plan_operations(layer: &str, frame: &str) -> JsonValue {
    JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![("layer_id", layer.into()), ("name", "Base".into())]),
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
                            ("x", 4.into()),
                            ("y", 5.into()),
                            ("width", 4.into()),
                            ("height", 3.into()),
                        ]),
                    ),
                    ("filled", true.into()),
                    ("color", obj(vec![("hex", "#FF0000".into())])),
                ]),
            ),
        ]),
    ])
}

#[test]
fn attached_ai_plan_apply_verify_undo_workflow_with_concurrent_readers() {
    let (host, desktop, _ws, addr, info) = start_host();
    let token = info.token.clone();
    let (mut stream, mut reader) = connect(addr);

    let created = ok_data(&execute(
        &mut stream,
        &mut reader,
        1,
        &token,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
            ("name", "Attached E2E".into()),
        ]),
    ));
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    let frame = s(&created, "frame_id").to_string();
    let base = ok_data(&execute(
        &mut stream,
        &mut reader,
        2,
        &token,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "standard".into()),
        ]),
    ));
    let rev1 = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let hash1 = s(&base, "state_hash").to_string();

    // Two concurrent read-only clients poll context while the main client
    // plans and commits; all snapshots must remain internally consistent.
    let barrier = Arc::new(Barrier::new(3));
    let mut readers = Vec::new();
    for worker in 0..2 {
        let barrier = Arc::clone(&barrier);
        let token = token.clone();
        let doc = doc.clone();
        readers.push(thread::spawn(move || {
            let (mut stream, mut reader) = connect(addr);
            barrier.wait();
            let mut revisions = std::collections::BTreeSet::new();
            for id in 0..8 {
                let response = execute(
                    &mut stream,
                    &mut reader,
                    (worker * 100 + id) as i64,
                    &token,
                    "get_document_context",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("detail", "summary".into()),
                    ]),
                );
                let data = ok_data(&response);
                let revision = n(&data, "revision");
                let hash = s(&data, "state_hash").to_string();
                assert_eq!(hash.len(), 16);
                assert!(revision >= 1);
                revisions.insert(revision);
            }
            revisions
        }));
    }
    barrier.wait();

    let planned = ok_data(&execute(
        &mut stream,
        &mut reader,
        3,
        &token,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("include_preview", true.into()),
            ("expected_revision", rev1.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash1.clone().into()),
        ]),
    ));
    assert!(b(&planned, "valid"));
    assert_eq!(n(&planned, "revision"), rev1);
    assert_eq!(s(&planned, "revision_epoch"), epoch);
    assert_eq!(s(&planned, "state_hash_before"), hash1);
    assert_eq!(n(&planned, "predicted_revision"), rev1 + 1);
    assert_eq!(s(&planned, "preview.media_type"), "image/png");
    assert!(s(&planned, "artifact_id").starts_with("art_"));
    assert_eq!(
        s(&planned, "resource_uri"),
        format!("pixora://artifacts/{}", s(&planned, "artifact_id"))
    );

    let applied = ok_data(&execute(
        &mut stream,
        &mut reader,
        4,
        &token,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_revision", rev1.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash1.clone().into()),
            ("label", "Attached guarded edit".into()),
        ]),
    ));
    assert_eq!(n(&applied, "revision"), rev1 + 1);
    assert_eq!(n(&applied, "completed"), 2);
    assert!(s(&applied, "undo_entry_id").starts_with("undo_"));

    for handle in readers {
        let revisions = handle.join().expect("reader thread");
        assert!(
            revisions.iter().all(|r| *r == rev1 || *r == rev1 + 1),
            "unexpected concurrent revisions: {revisions:?}"
        );
    }

    let after = ok_data(&execute(
        &mut stream,
        &mut reader,
        5,
        &token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    let rev2 = n(&after, "revision");
    let hash2 = s(&after, "state_hash").to_string();
    assert_eq!(rev2, rev1 + 1);
    assert_ne!(hash2, hash1);
    assert_eq!(s(&after, "layers.0.name"), "Base");

    // Visual verification through the two-phase visual operations.
    let diff = ok_data(&execute(
        &mut stream,
        &mut reader,
        6,
        &token,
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
                    ("revision", rev2.into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
            ("include_preview", true.into()),
        ]),
    ));
    assert!(!b(&diff, "identical"));
    assert_eq!(n(&diff, "changed_pixels"), 12);
    assert_eq!(n(&diff, "bbox.x"), 4);
    assert_eq!(n(&diff, "bbox.y"), 5);
    assert_eq!(n(&diff, "bbox.width"), 4);
    assert_eq!(n(&diff, "bbox.height"), 3);
    assert!(s(&diff, "preview.artifact_id").starts_with("art_"));
    let inspect = ok_data(&execute(
        &mut stream,
        &mut reader,
        7,
        &token,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 10.into()),
            ("height", 10.into()),
            ("include_image", true.into()),
        ]),
    ));
    assert_eq!(n(&inspect, "opaque_pixels"), 12);
    assert_eq!(s(&inspect, "colors.0.hex"), "#FF0000FF");
    assert!(s(&inspect, "image.artifact_id").starts_with("art_"));

    let delta = ok_data(&execute(
        &mut stream,
        &mut reader,
        8,
        &token,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev1.into()),
            ("revision_epoch", epoch.clone().into()),
            ("since_state_hash", hash1.clone().into()),
        ]),
    ));
    assert!(!b(&delta, "no_change"));
    assert_eq!(n(&delta, "counts.layers.modified"), 1);
    assert_eq!(n(&delta, "counts.cels.added"), 1);

    let undone = ok_data(&execute(
        &mut stream,
        &mut reader,
        9,
        &token,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(s(&undone, "direction"), "undo");
    let after_undo = ok_data(&execute(
        &mut stream,
        &mut reader,
        10,
        &token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(s(&after_undo, "state_hash"), hash1);
    let redone = ok_data(&execute(
        &mut stream,
        &mut reader,
        11,
        &token,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(s(&redone, "direction"), "redo");
    let after_redo = ok_data(&execute(
        &mut stream,
        &mut reader,
        12,
        &token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(s(&after_redo, "state_hash"), hash2);

    // Shared Desktop AppHost sees the same committed state and audit records.
    {
        let guard = desktop.lock().expect("desktop lock");
        let audits: Vec<&str> = guard
            .app()
            .audit_records()
            .iter()
            .filter(|record| record.principal_id == "mcp_editor")
            .map(|record| record.operation.as_str())
            .collect();
        for expected in [
            "get_document_context",
            "plan_operations",
            "apply_operations",
            "get_image_diff",
            "inspect_region",
            "get_document_changes",
            "undo",
            "redo",
        ] {
            assert!(
                audits.contains(&expected),
                "missing audit for {expected}: {audits:?}"
            );
        }
    }
    let ui_info = {
        let mut guard = desktop.lock().expect("desktop lock");
        api_ok_data(&guard.app_mut().execute(
            "get_document_context",
            obj(vec![("document_id", doc.clone().into())]),
            &CallOptions::new(Principal::ui("user-1")),
        ))
    };
    assert_eq!(s(&ui_info, "state_hash"), hash2);
    drop(reader);
    drop(stream);
    drop(host);
}

#[test]
fn attached_lease_conflict_resync_and_malformed_guard_faults() {
    let (host, desktop, _ws, addr, info) = start_host();
    let admin_token = info
        .profile_tokens
        .get("admin")
        .cloned()
        .expect("admin profile token");
    let editor_token = info.token.clone();
    let (mut admin_stream, mut admin_reader) = connect(addr);
    let (mut editor_stream, mut editor_reader) = connect(addr);

    let created = ok_data(&execute(
        &mut admin_stream,
        &mut admin_reader,
        1,
        &admin_token,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    ));
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    let frame = s(&created, "frame_id").to_string();
    let base = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        2,
        &editor_token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    let rev = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let hash = s(&base, "state_hash").to_string();

    // Admin profile holds a transaction lease; editor is a different principal.
    let begin = ok_data(&execute(
        &mut admin_stream,
        &mut admin_reader,
        3,
        &admin_token,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "admin lease".into()),
        ]),
    ));
    let admin_tx = s(&begin, "transaction_id").to_string();
    let staged = ok_data(&execute(
        &mut admin_stream,
        &mut admin_reader,
        4,
        &admin_token,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", admin_tx.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("hex", "#00FF00FF".into())])),
        ]),
    ));
    assert_eq!(n(&staged, "changed.pixels_changed"), 1);

    let ctx = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        5,
        &editor_token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(n(&ctx, "revision"), rev);
    assert_eq!(s(&ctx, "lease.label"), "admin lease");
    assert!(!b(&ctx, "lease.is_mine"));

    // Foreign transaction ids are rejected for context, planning and apply.
    let foreign_ctx = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        6,
        &editor_token,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", admin_tx.clone().into()),
        ]),
    ));
    assert_eq!(s(&foreign_ctx, "code"), "TRANSACTION_NOT_OWNER");
    let foreign_plan = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        7,
        &editor_token,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", admin_tx.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
        ]),
    ));
    assert_eq!(s(&foreign_plan, "code"), "TRANSACTION_NOT_OWNER");

    // Read-only planner works on committed state while the lease is held.
    let committed_plan = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        8,
        &editor_token,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
        ]),
    ));
    assert!(b(&committed_plan, "valid"));
    assert_eq!(n(&committed_plan, "revision"), rev);

    // Applying without guards is blocked by the lease; with stale guards it is
    // rejected before touching the lease/state.
    let blocked = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        9,
        &editor_token,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
        ]),
    ));
    assert_eq!(s(&blocked, "code"), "WRITE_LEASE_HELD");
    assert!(b(&blocked, "retryable"));
    assert_eq!(s(&blocked, "details.holder.kind"), "mcp");
    assert_eq!(s(&blocked, "details.conflicting_transaction_id"), admin_tx);

    let stale = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        10,
        &editor_token,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", "0000000000000000".into()),
        ]),
    ));
    // Guards are validated before lease acquisition.
    assert_eq!(s(&stale, "code"), "REVISION_CONFLICT");
    assert_eq!(s(&stale, "details.reason"), "state_hash_mismatch");

    let malformed_guard = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        11,
        &editor_token,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_state_hash", "ABCDEF0123456789".into()),
        ]),
    ));
    assert_eq!(s(&malformed_guard, "code"), "INVALID_ARGUMENT");
    let nested_forbidden = error_json(&execute(
        &mut editor_stream,
        &mut editor_reader,
        12,
        &editor_token,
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
                            ("document_id", doc.clone().into()),
                            ("layer_id", layer.clone().into()),
                            ("name", "Nope".into()),
                        ]),
                    ),
                ])]),
            ),
        ]),
    ));
    assert_eq!(s(&nested_forbidden, "code"), "INVALID_ARGUMENT");

    // Wrong epoch delta is a successful full-resync response.
    let resync = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        13,
        &editor_token,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev.into()),
            ("revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
            ("since_state_hash", hash.clone().into()),
        ]),
    ));
    assert!(b(&resync, "resync_required"));
    assert_eq!(s(&resync, "resync_reason"), "revision_epoch_mismatch");
    assert!(resync.get("changes").is_some_and(JsonValue::is_null));

    // UI takes over the lease; the staged admin overlay is discarded and the
    // editor can commit the same plan with the original guards.
    let revoked = {
        let mut guard = desktop.lock().expect("desktop lock");
        api_ok_data(&guard.app_mut().execute(
            "revoke_write_lease",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("reason", "stage7 takeover".into()),
            ]),
            &CallOptions::new(Principal::ui("user-1")),
        ))
    };
    assert!(b(&revoked, "revoked"));
    let applied = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        14,
        &editor_token,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", plan_operations(&layer, &frame)),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
            ("label", "editor after takeover".into()),
        ]),
    ));
    assert_eq!(n(&applied, "revision"), rev + 1);
    assert_eq!(n(&applied, "completed"), 2);
    assert!(s(&applied, "undo_entry_id").starts_with("undo_"));
    let after = ok_data(&execute(
        &mut editor_stream,
        &mut editor_reader,
        15,
        &editor_token,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
    ));
    assert_eq!(n(&after, "revision"), rev + 1);
    assert!(after.get("lease").is_some_and(JsonValue::is_null));
    assert_eq!(s(&after, "layers.0.name"), "Base");

    // Admin's stale transaction id no longer authorizes anything.
    let admin_ctx = execute(
        &mut admin_stream,
        &mut admin_reader,
        16,
        &admin_token,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", admin_tx.clone().into()),
        ]),
    );
    assert!(!b(&admin_ctx, "result.ok"));
    let admin_rollback = execute(
        &mut admin_stream,
        &mut admin_reader,
        17,
        &admin_token,
        "rollback_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", admin_tx.clone().into()),
        ]),
    );
    assert!(!b(&admin_rollback, "result.ok"));
    let after_admin_ctx = ok_data(&execute(
        &mut admin_stream,
        &mut admin_reader,
        18,
        &admin_token,
        "get_document_context",
        obj(vec![("document_id", doc.into())]),
    ));
    assert_eq!(s(&after_admin_ctx, "state_hash"), s(&after, "state_hash"));

    drop(editor_reader);
    drop(editor_stream);
    drop(admin_reader);
    drop(admin_stream);
    drop(host);
}
