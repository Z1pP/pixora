//! P9 Desktop UI recovery journal integration: entries appear in the snapshot,
//! restore opens an unsaved tab with the recovered pixels, discard clears it.

mod common;

use common::*;
use pixora_app::JsonValue;
use pixora_testkit::{RgbaImage, TempWorkspace};

fn recovery_entries(snapshot: &JsonValue) -> Vec<JsonValue> {
    snapshot
        .get("recovery")
        .and_then(JsonValue::as_array)
        .map(|items| items.to_vec())
        .unwrap_or_default()
}

#[test]
fn desktop_recovery_journal_restores_into_unsaved_tab_and_discards() {
    let ws = TempWorkspace::new("p9-recovery-ui");
    let journal = ws.path("recovery");
    let mut t = test_ui();
    // Journaling is opt-in for DesktopApp::from_app (tests/embedded hosts);
    // the CLI enables it by default.
    assert!(t.ui.recovery_entries().as_array().unwrap().is_empty());
    t.ui.enable_recovery_journal(journal.clone())
        .expect("enable recovery");
    assert!(t.ui.recovery_enabled());

    let doc =
        t.ui.create_document(&obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
            ("name", "Recovery UI Test".into()),
        ]))
        .expect("create document");
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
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
    t.ui.select_tool("pencil").expect("pencil");
    t.ui.set_color(&doc, true, "#FF0000").expect("fg");
    t.ui.pointer_down(&doc, 5.0, 5.0, &JsonValue::empty_object())
        .expect("down");
    t.ui.pointer_up(&doc, 5.0, 5.0, &JsonValue::empty_object())
        .expect("up");

    let snap = t.ui.snapshot();
    let entries = recovery_entries(&snap);
    assert_eq!(entries.len(), 1);
    let entry_id = s(&entries[0], "entry_id").to_string();
    assert_eq!(entry_id, doc);
    assert_eq!(s(&entries[0], "title"), "Recovery UI Test");
    assert_eq!(n(&entries[0], "revision"), 2);
    let listed =
        t.ui.web_command("recovery/list", &JsonValue::empty_object())
            .expect("recovery/list");
    assert_eq!(
        listed
            .get("entries")
            .and_then(JsonValue::as_array)
            .map(|e| e.len()),
        Some(1)
    );

    // Simulate a crash and a fresh Desktop start on the same journal directory.
    drop(t);
    let mut restarted = test_ui();
    // Advance the deterministic id sequence before enabling the journal so the
    // restored document gets a fresh id (in production ids are globally unique).
    let fresh = create_doc(&mut restarted.ui, 4, 4, "rgba");
    restarted
        .ui
        .close_document(&fresh, false, false)
        .expect("close fresh");
    restarted
        .ui
        .enable_recovery_journal(journal.clone())
        .expect("enable recovery after restart");
    let snap = restarted.ui.snapshot();
    assert!(at(&snap, "active_document_id").is_some_and(JsonValue::is_null));
    let entries = recovery_entries(&snap);
    assert_eq!(entries.len(), 1);
    assert_eq!(s(&entries[0], "entry_id"), entry_id);

    // Restore through the web command facade (used by the recovery dialog).
    let restored = restarted
        .ui
        .web_command(
            "recovery/restore",
            &obj(vec![("entry_id", entry_id.clone().into())]),
        )
        .expect("recovery/restore");
    let new_doc = s(&restored, "document_id").to_string();
    assert_ne!(new_doc, entry_id);
    let snap = restarted.ui.snapshot();
    assert_eq!(s(&snap, "active_document_id"), new_doc);
    assert_eq!(s(&snap, "document.info.title"), "Recovery UI Test");
    assert!(b(&snap, "document.info.saved.is_modified"));
    assert_eq!(n(&snap, "document.info.revision"), 1);
    assert!(at(&snap, "document.info.source_path").is_none());
    assert_eq!(
        snap.get("tabs").and_then(JsonValue::as_array).map(|t| t.len()),
        Some(1)
    );
    let entries = recovery_entries(&snap);
    assert_eq!(entries.len(), 1);
    assert_eq!(s(&entries[0], "entry_id"), new_doc);

    // Restored pixels render on the Canvas.
    let canvas = restarted
        .ui
        .render_canvas(&obj(vec![
            ("document_id", new_doc.clone().into()),
            ("zoom", JsonValue::Float(4.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 100.into()),
            ("viewport_height", 100.into()),
        ]))
        .expect("restored canvas");
    let image = RgbaImage::decode_png(
        &pixora_app::base64_decode(s(&canvas, "frame_png_base64")).expect("base64 PNG"),
    )
    .expect("PNG");
    assert_eq!(image.get_pixel(5, 5), Some([255, 0, 0, 255]));

    // Discard the new entry through the web facade; the recovery list is empty.
    let discarded = restarted
        .ui
        .web_command(
            "recovery/discard",
            &obj(vec![("entry_id", new_doc.clone().into())]),
        )
        .expect("recovery/discard");
    assert!(b(&discarded, "discarded"));
    assert!(recovery_entries(&restarted.ui.snapshot()).is_empty());
    let listed = restarted
        .ui
        .web_command("recovery/list", &JsonValue::empty_object())
        .expect("recovery/list after discard");
    assert_eq!(
        listed
            .get("entries")
            .and_then(JsonValue::as_array)
            .map(|e| e.len()),
        Some(0)
    );
    // Restoring the already removed entry fails cleanly.
    let err = restarted
        .ui
        .web_command("recovery/restore", &obj(vec![("entry_id", new_doc.into())]))
        .expect_err("missing recovery entry");
    assert_eq!(err.code, "NOT_FOUND");
}
