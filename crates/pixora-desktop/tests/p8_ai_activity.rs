//! P8 AI Activity tests: leases/banner, blocked UI editing, staged previews,
//! takeover/revoke, commit + recent actions + Undo AI, rollback, expiry and
//! task journal integration.

mod common;

use common::*;
use pixora_app::JsonValue;
use pixora_testkit::RgbaImage;

fn reset_view(ui: &mut pixora_desktop::DesktopApp, doc: &str) {
    ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(4.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 100.into()),
                    ("viewport_height", 100.into()),
                ]),
            ),
        ]),
    )
    .expect("view update");
}

fn preview(ui: &mut pixora_desktop::DesktopApp, doc: &str) -> RgbaImage {
    let data = ui
        .api(
            "get_document_preview",
            obj(vec![
                ("document_id", doc.into()),
                ("target", "frame".into()),
                ("scale", 1.into()),
            ]),
        )
        .expect("preview");
    let bytes = pixora_app::base64_decode(s(&data, "preview.bytes_base64")).expect("base64");
    RgbaImage::decode_png(&bytes).expect("PNG")
}

fn decode_base64_png(value: &str) -> RgbaImage {
    let bytes = pixora_app::base64_decode(value).expect("base64 PNG");
    RgbaImage::decode_png(&bytes).expect("PNG")
}

fn catalog_command(snapshot: &JsonValue, id: &str) -> JsonValue {
    snapshot
        .get("commands")
        .and_then(JsonValue::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(JsonValue::as_str) == Some(id))
        })
        .cloned()
        .unwrap_or_else(|| panic!("command {id} missing from catalog"))
}

fn begin_agent_tx(ui: &mut pixora_desktop::DesktopApp, doc: &str, label: &str) -> String {
    let data = agent_call(
        ui,
        "begin_transaction",
        obj(vec![("document_id", doc.into()), ("label", label.into())]),
    );
    s(&data, "transaction_id").to_string()
}

fn stage_pixel(
    ui: &mut pixora_desktop::DesktopApp,
    doc: &str,
    tx: &str,
    x: i64,
    y: i64,
    hex: &str,
) -> JsonValue {
    agent_call(
        ui,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("transaction_id", tx.into()),
            ("x", x.into()),
            ("y", y.into()),
            ("color", obj(vec![("hex", hex.into())])),
        ]),
    )
}

fn ui_pencil_dot(ui: &mut pixora_desktop::DesktopApp, doc: &str, hex: &str, screen: f64) {
    ui.select_tool("pencil").expect("pencil");
    ui.set_color(doc, true, hex).expect("fg");
    ui.pointer_down(doc, screen, screen, &JsonValue::empty_object())
        .expect("down");
    ui.pointer_up(doc, screen, screen, &JsonValue::empty_object())
        .expect("up");
}

#[test]
fn ai_lease_banner_blocks_ui_staged_preview_and_takeover() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    reset_view(&mut t.ui, &doc);
    ui_pencil_dot(&mut t.ui, &doc, "#0000FF", 5.0); // canvas pixel (1,1)
    let baseline = preview(&mut t.ui, &doc);
    assert_eq!(baseline.get_pixel(1, 1), Some([0, 0, 255, 255]));

    let tx = begin_agent_tx(&mut t.ui, &doc, "agent edit");
    t.ui.poll().expect("poll lease start");
    let snap = t.ui.snapshot();
    assert_eq!(s(&snap, "ai.lease.holder.kind"), "mcp");
    assert_eq!(s(&snap, "ai.lease.holder.transaction_id"), tx);
    assert_eq!(s(&snap, "document.info.lease.holder.transaction_id"), tx);
    let pencil = catalog_command(&snap, "tool.pencil");
    assert!(!b(&pencil, "enabled"));
    assert_eq!(s(&pencil, "reason"), "WRITE_LEASE_HELD");
    let undo = catalog_command(&snap, "edit.undo");
    assert!(!b(&undo, "enabled"));
    let zoom = catalog_command(&snap, "tool.zoom");
    assert!(b(&zoom, "enabled"));
    assert!(b(&catalog_command(&snap, "ai.takeover"), "enabled"));

    // UI editing is blocked with a retryable WRITE_LEASE_HELD error and localized toast.
    let err = t.ui.select_tool("pencil").expect_err("tool select blocked");
    assert_eq!(err.code, "WRITE_LEASE_HELD");
    let err =
        t.ui.pointer_down(&doc, 10.0, 10.0, &JsonValue::empty_object())
            .expect_err("drawing blocked");
    assert_eq!(err.code, "WRITE_LEASE_HELD");
    assert!(err.retryable);
    let err = t.ui.handle_shortcut("Ctrl+Z").expect_err("undo blocked");
    assert_eq!(err.code, "WRITE_LEASE_HELD");
    let last_toast = t.ui.state().toasts.last().expect("error toast");
    assert_eq!(last_toast.code.as_deref(), Some("WRITE_LEASE_HELD"));
    assert!(last_toast.message.contains("редактир"), "{}", last_toast.message);
    // The underlying document is unchanged.
    assert!(preview(&mut t.ui, &doc).pixels() == baseline.pixels());

    // Agent stages a pixel: visible only through staged preview/render.
    stage_pixel(&mut t.ui, &doc, &tx, 5, 5, "#FF0000");
    t.ui.poll().expect("poll staged");
    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "ai.staged_operation_count"), 1);
    assert_eq!(s(&snap, "ai.last_staged_operation"), "draw_pixel");
    assert_eq!(s(&snap, "ai.lease.holder.transaction_id"), tx);
    assert!(preview(&mut t.ui, &doc).pixels() == baseline.pixels());

    let staged = t.ui.staged_preview(&doc).expect("staged preview");
    assert_eq!(s(&staged, "transaction_id"), tx);
    let staged_png = s(&staged, "preview_png_base64");
    assert!(staged_png.starts_with("iVBOR"));
    let staged_img = decode_base64_png(staged_png);
    assert_eq!((staged_img.width(), staged_img.height()), (24, 24));
    assert_eq!(staged_img.get_pixel(5, 5), Some([255, 0, 0, 255]));
    assert_eq!(staged_img.get_pixel(1, 1), Some([0, 0, 255, 255]));
    assert!(at(&t.ui.snapshot(), "document.staged_preview").is_some_and(|v| !v.is_null()));

    // Canvas rendering includes the staged tile and the magenta staged border.
    let canvas =
        t.ui.render_canvas(&obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(4.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 100.into()),
            ("viewport_height", 100.into()),
            ("staged_preview", true.into()),
        ]))
        .expect("staged canvas");
    assert!(b(&canvas, "staged"));
    let canvas_img = decode_base64_png(s(&canvas, "frame_png_base64"));
    assert_eq!(canvas_img.get_pixel(22, 22), Some([255, 0, 0, 255])); // canvas (5,5)
    assert_eq!(canvas_img.get_pixel(6, 6), Some([0, 0, 255, 255])); // canvas (1,1)
    let border = canvas_img.get_pixel(0, 0).unwrap();
    assert!(
        border[0] > 200 && border[2] > 150 && border[1] < 120,
        "staged border {border:?}"
    );

    // Takeover revokes the agent lease and clears staged state.
    let takeover = t.ui.takeover(&doc).expect("takeover");
    assert!(takeover
        .get("revoked")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true));
    let snap = t.ui.snapshot();
    assert!(at(&snap, "ai.lease").is_some_and(JsonValue::is_null));
    assert!(at(&snap, "document.info.lease").is_none_or(JsonValue::is_null));
    assert_eq!(n(&snap, "ai.staged_operation_count"), 0);
    assert!(at(&snap, "ai.last_staged_operation").is_some_and(JsonValue::is_null));
    assert!(at(&snap, "document.staged_preview").is_some_and(JsonValue::is_null));
    assert!(b(&catalog_command(&snap, "tool.pencil"), "enabled"));
    assert!(!b(&catalog_command(&snap, "ai.takeover"), "enabled"));

    // The revoked agent can no longer commit or stage.
    let commit = agent_execute(
        &mut t.ui,
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
    );
    assert_eq!(commit.get("ok").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(s(&commit, "error.code"), "LEASE_REVOKED");
    let staged_attempt = agent_execute(
        &mut t.ui,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.into()),
            ("x", 6.into()),
            ("y", 6.into()),
            ("color", obj(vec![("hex", "#00FF00".into())])),
        ]),
    );
    assert_eq!(staged_attempt.get("ok").and_then(JsonValue::as_bool), Some(false));

    // Canvas no longer shows staged tiles or the staged border.
    let canvas =
        t.ui.render_canvas(&obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(4.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 100.into()),
            ("viewport_height", 100.into()),
            ("staged_preview", true.into()),
        ]))
        .expect("canvas after takeover");
    assert!(!b(&canvas, "staged"));
    let canvas_img = decode_base64_png(s(&canvas, "frame_png_base64"));
    assert_eq!(canvas_img.get_pixel(22, 22), Some([196, 196, 200, 255]));
    assert_eq!(canvas_img.get_pixel(0, 0), Some([196, 196, 200, 255]));

    // UI editing works again.
    let rev_before = n(&t.ui.snapshot(), "document.info.revision");
    ui_pencil_dot(&mut t.ui, &doc, "#00FF00", 9.0); // canvas (2,2)
    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "document.info.revision"), rev_before + 1);
    assert_eq!(preview(&mut t.ui, &doc).get_pixel(2, 2), Some([0, 255, 0, 255]));

    // No lease to take over.
    let err = t.ui.takeover(&doc).expect_err("no lease");
    assert_eq!(err.code, "CONFLICT");
}

#[test]
fn agent_commit_undo_ai_rollback_expiry_and_tasks() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    reset_view(&mut t.ui, &doc);
    ui_pencil_dot(&mut t.ui, &doc, "#0000FF", 5.0); // (1,1)
    let baseline = preview(&mut t.ui, &doc);
    let rev_baseline = n(&t.ui.snapshot(), "document.info.revision");

    // Staged transaction with two operations, then commit.
    let tx = begin_agent_tx(&mut t.ui, &doc, "draw landmark");
    stage_pixel(&mut t.ui, &doc, &tx, 2, 2, "#FF0000");
    stage_pixel(&mut t.ui, &doc, &tx, 3, 3, "#00FF00");
    t.ui.poll().expect("poll staged");
    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "ai.staged_operation_count"), 2);
    assert_eq!(s(&snap, "ai.last_staged_operation"), "draw_pixel");
    assert!(preview(&mut t.ui, &doc).pixels() == baseline.pixels());
    let commit = agent_call(
        &mut t.ui,
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
    );
    assert!(b(&commit, "committed"));
    let revision = n(&commit, "revision");
    assert_eq!(revision, rev_baseline + 1);
    t.ui.poll().expect("poll commit");
    let snap = t.ui.snapshot();
    assert!(at(&snap, "ai.lease").is_some_and(JsonValue::is_null));
    assert_eq!(n(&snap, "ai.staged_operation_count"), 0);
    assert!(at(&snap, "ai.last_staged_operation").is_some_and(JsonValue::is_null));
    assert!(at(&snap, "document.staged_preview").is_some_and(JsonValue::is_null));
    assert_eq!(n(&snap, "document.info.revision"), revision);
    let recent = at(&snap, "ai.recent_actions")
        .and_then(JsonValue::as_array)
        .map(|items| items.to_vec())
        .unwrap_or_default();
    assert_eq!(recent.len(), 1, "one AI action in recent list: {snap:?}");
    assert_eq!(s(&recent[0], "origin.kind"), "mcp");
    assert!(b(&catalog_command(&snap, "edit.undo_ai"), "enabled"));
    assert!(b(&catalog_command(&snap, "edit.undo"), "enabled"));
    assert!(!b(&catalog_command(&snap, "ai.takeover"), "enabled"));
    let committed = preview(&mut t.ui, &doc);
    assert_eq!(committed.get_pixel(2, 2), Some([255, 0, 0, 255]));
    assert_eq!(committed.get_pixel(3, 3), Some([0, 255, 0, 255]));
    assert_eq!(committed.get_pixel(1, 1), Some([0, 0, 255, 255]));

    // Undo AI reverts the agent commit.
    let undone = t.ui.undo_ai(&doc).expect("undo ai");
    assert!(b(&undone, "can_redo"));
    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "document.info.revision"), revision + 1);
    assert!(preview(&mut t.ui, &doc).pixels() == baseline.pixels());
    assert!(!b(&catalog_command(&snap, "edit.undo_ai"), "enabled"));
    let recent = at(&snap, "ai.recent_actions")
        .and_then(JsonValue::as_array)
        .map(|items| items.to_vec())
        .unwrap_or_default();
    assert!(recent.is_empty(), "AI lines undone: {recent:?}");

    // A UI stroke after that makes undo_ai refuse (top entry is not AI).
    ui_pencil_dot(&mut t.ui, &doc, "#FFFF00", 17.0); // canvas (4,4)
    let err = t.ui.undo_ai(&doc).expect_err("top entry is UI");
    assert_eq!(err.code, "INVALID_ARGUMENT");
    let preview_after_ui = preview(&mut t.ui, &doc);
    assert_eq!(preview_after_ui.get_pixel(4, 4), Some([255, 255, 0, 255]));

    // Rollback path on a fresh document (baseline is fully transparent).
    let doc2 = create_doc(&mut t.ui, 16, 16, "rgba");
    reset_view(&mut t.ui, &doc2);
    let base2 = preview(&mut t.ui, &doc2);
    let rev2 = n(&t.ui.snapshot(), "document.info.revision");
    let tx2 = begin_agent_tx(&mut t.ui, &doc2, "rollback me");
    stage_pixel(&mut t.ui, &doc2, &tx2, 5, 5, "#FF0000");
    t.ui.poll().expect("poll staged 2");
    assert_eq!(n(&t.ui.snapshot(), "ai.staged_operation_count"), 1);
    assert_eq!(s(&t.ui.snapshot(), "ai.lease.holder.kind"), "mcp");
    agent_call(
        &mut t.ui,
        "rollback_transaction",
        obj(vec![("transaction_id", tx2.clone().into())]),
    );
    t.ui.poll().expect("poll rollback");
    let snap = t.ui.snapshot();
    assert!(at(&snap, "ai.lease").is_some_and(JsonValue::is_null));
    assert_eq!(n(&snap, "ai.staged_operation_count"), 0);
    assert!(at(&snap, "document.staged_preview").is_some_and(JsonValue::is_null));
    assert_eq!(n(&snap, "document.info.revision"), rev2);
    assert!(preview(&mut t.ui, &doc2).pixels() == base2.pixels());
    let err = t.ui.staged_preview(&doc2).expect_err("no ai tx");
    assert_eq!(err.code, "CONFLICT");

    // Expiry path: TTL elapses, housekeeping emits expiry/rollback on next poll.
    let tx3 = begin_agent_tx(&mut t.ui, &doc2, "expire me");
    stage_pixel(&mut t.ui, &doc2, &tx3, 6, 6, "#FF00FF");
    t.ui.poll().expect("poll staged 3");
    assert_eq!(s(&t.ui.snapshot(), "ai.lease.holder.kind"), "mcp");
    t.clock.advance_ms(10_000);
    t.ui.poll().expect("poll expired");
    let snap = t.ui.snapshot();
    assert!(at(&snap, "ai.lease").is_some_and(JsonValue::is_null));
    assert_eq!(n(&snap, "ai.staged_operation_count"), 0);
    assert!(preview(&mut t.ui, &doc2).pixels() == base2.pixels());
    let commit_expired = agent_execute(
        &mut t.ui,
        "commit_transaction",
        obj(vec![("transaction_id", tx3.into())]),
    );
    assert_eq!(commit_expired.get("ok").and_then(JsonValue::as_bool), Some(false));
    let code = s(&commit_expired, "error.code");
    assert!(
        matches!(code, "LEASE_REVOKED" | "TRANSACTION_EXPIRED"),
        "unexpected expiry code {code}"
    );

    // Background task journal integration.
    let applied =
        t.ui.api(
            "apply_operations",
            obj(vec![
                ("document_id", doc2.clone().into()),
                ("background", true.into()),
                ("label", "background batch".into()),
                (
                    "operations",
                    JsonValue::Array(vec![obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 7.into()),
                                ("y", 7.into()),
                                ("color", obj(vec![("hex", "#00FFFF".into())])),
                            ]),
                        ),
                    ])]),
                ),
            ]),
        )
        .expect("background apply");
    let task_id = s(&applied, "task_id").to_string();
    assert_eq!(s(&applied, "status"), "completed");
    t.ui.poll().expect("poll task");
    let snap = t.ui.snapshot();
    let tasks = at(&snap, "ai.tasks")
        .and_then(JsonValue::as_array)
        .map(|items| items.to_vec())
        .unwrap_or_default();
    let task = tasks
        .iter()
        .find(|task| task.get("task_id").and_then(JsonValue::as_str) == Some(task_id.as_str()))
        .unwrap_or_else(|| panic!("task {task_id} not in AI activity: {tasks:?}"));
    assert_eq!(s(task, "status"), "completed");
    let err =
        t.ui.cancel_task(&task_id)
            .expect_err("completed task not cancellable");
    assert_eq!(err.code, "TASK_NOT_CANCELLABLE");
    let err =
        t.ui.execute_command("ai.stop_task", &JsonValue::empty_object())
            .expect_err("no cancellable task");
    assert_eq!(err.code, "TASK_NOT_FOUND");
    assert_eq!(
        preview(&mut t.ui, &doc2).get_pixel(7, 7),
        Some([0, 255, 255, 255])
    );
}
