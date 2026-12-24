//! P9 recovery journal tests: snapshots on commits, save/undo cleanup,
//! crash-restart listing, restore into an unsaved live document, discard and
//! entry-id validation.

mod common;

use std::fs;

use common::*;
use pixora_core::util::JsonValue;
use pixora_testkit::TempWorkspace;

fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn color(hex: &str) -> JsonValue {
    obj(vec![("hex", hex.into())])
}

fn draw(t: &mut TestApp, doc: &str, x: i64, y: i64, hex: &str) -> JsonValue {
    call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
            ("color", color(hex)),
        ]),
        &ui(),
    )
}

fn recovery_entries(t: &mut TestApp) -> Vec<JsonValue> {
    let response = call(&mut t.app, "recovery_list", JsonValue::empty_object(), &ui());
    assert_ok(&response)
        .get("entries")
        .and_then(JsonValue::as_array)
        .map(|items| items.to_vec())
        .unwrap_or_default()
}

#[test]
fn recovery_journal_snapshots_restores_discards_and_cleans_up() {
    let ws = TempWorkspace::new("p9-recovery-app");
    let journal = ws.path("recovery");
    let mut t = test_app();
    t.app
        .enable_recovery_journal(journal.clone())
        .expect("enable recovery journal");
    assert_eq!(t.app.recovery_journal_dir(), Some(journal.as_path()));
    assert!(recovery_entries(&mut t).is_empty());

    // New document is clean and has no recovery entry yet.
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "Recovery Test".into()),
        ]),
        &ui(),
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    assert!(recovery_entries(&mut t).is_empty());

    // A committed edit writes an atomic .pixora snapshot + JSON sidecar.
    assert_ok(&draw(&mut t, &doc, 2, 3, "#FF0000"));
    let files: Vec<String> = fs::read_dir(&journal)
        .expect("journal dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(files.iter().any(|name| name == &format!("{doc}.pixora")));
    assert!(files.iter().any(|name| name == &format!("{doc}.json")));
    let entries = recovery_entries(&mut t);
    assert_eq!(entries.len(), 1);
    assert_eq!(s(&entries[0], "entry_id"), doc);
    assert_eq!(s(&entries[0], "document_id"), doc);
    assert_eq!(s(&entries[0], "title"), "Recovery Test");
    assert_eq!(n(&entries[0], "revision"), 2);
    assert!(n(&entries[0], "bytes") > 0);
    assert_eq!(s(&entries[0], "format"), "pixora");

    // Saving removes the recovery entry (document no longer modified).
    t.app.set_workspace_root(ws.root()).expect("workspace root");
    assert_ok(&call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "hero.pixora".into()),
        ]),
        &ui(),
    ));
    assert!(ws.exists("hero.pixora"));
    assert!(recovery_entries(&mut t).is_empty());
    assert!(!journal.join(format!("{doc}.pixora")).exists());
    assert!(!journal.join(format!("{doc}.json")).exists());

    // Edit after save creates a new entry; undo back to the saved baseline clears it.
    assert_ok(&draw(&mut t, &doc, 4, 4, "#00FF00"));
    assert_eq!(recovery_entries(&mut t).len(), 1);
    let undone = assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(!b(&undone, "is_modified"));
    assert!(recovery_entries(&mut t).is_empty());

    // Simulate a crash: an unsaved edit remains in the journal and a fresh
    // AppHost instance (new ports/state) starts with the same journal directory.
    assert_ok(&draw(&mut t, &doc, 5, 6, "#0000FF"));
    let entries = recovery_entries(&mut t);
    assert_eq!(entries.len(), 1);
    let entry_id = s(&entries[0], "entry_id").to_string();
    drop(t);

    let mut restarted = test_app();
    // Advance the deterministic id sequence before enabling the journal so the
    // new live document cannot reuse the crashed document's id in this test.
    let fresh = assert_ok(&call(
        &mut restarted.app,
        "create_document",
        obj(vec![
            ("width", 2.into()),
            ("height", 2.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_ok(&call(
        &mut restarted.app,
        "close_document",
        obj(vec![("document_id", s(&fresh, "document_id").into())]),
        &ui(),
    ));
    restarted
        .app
        .enable_recovery_journal(journal.clone())
        .expect("enable recovery journal after restart");
    let entries = recovery_entries(&mut restarted);
    assert_eq!(entries.len(), 1, "journal survives AppHost restart");
    assert_eq!(s(&entries[0], "entry_id"), entry_id);
    assert_eq!(s(&entries[0], "title"), "Recovery Test");
    // Invalid ids are rejected without touching the filesystem.
    let bad = call(
        &mut restarted.app,
        "recovery_restore",
        obj(vec![("entry_id", "../../etc/passwd".into())]),
        &ui(),
    );
    assert_eq!(
        bad.get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("INVALID_ARGUMENT")
    );
    let missing = call(
        &mut restarted.app,
        "recovery_restore",
        obj(vec![("entry_id", "doc_missing".into())]),
        &ui(),
    );
    assert_eq!(
        missing
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("NOT_FOUND")
    );

    // Restore creates a fresh unsaved live document with the journal contents.
    let restored = assert_ok(&call(
        &mut restarted.app,
        "recovery_restore",
        obj(vec![("entry_id", entry_id.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(b(&restored, "recovered"));
    assert_eq!(s(&restored, "recovery_entry_id"), entry_id);
    let new_doc = s(&restored, "document_id").to_string();
    assert_ne!(new_doc, entry_id);
    let info = assert_ok(&call(
        &mut restarted.app,
        "get_document_info",
        obj(vec![("document_id", new_doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&info, "title"), "Recovery Test");
    assert!(b(&info, "saved.is_modified"), "restored document is unsaved");
    assert!(info
        .get("saved")
        .and_then(|saved| saved.get("saved_revision"))
        .is_some_and(JsonValue::is_null));
    assert!(
        info.get("source_path").is_none(),
        "restored doc is not bound to a file"
    );
    let pixel = assert_ok(&call(
        &mut restarted.app,
        "get_pixel",
        obj(vec![
            ("document_id", new_doc.clone().into()),
            ("x", 5.into()),
            ("y", 6.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&pixel, "pixel.color.hex"), "#0000FF");
    let history = assert_ok(&call(
        &mut restarted.app,
        "get_history",
        obj(vec![("document_id", new_doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(!b(&history, "state.can_undo"), "restored doc has fresh history");

    // The old entry was replaced by a journal entry bound to the new doc id.
    let entries = recovery_entries(&mut restarted);
    assert_eq!(entries.len(), 1);
    assert_eq!(s(&entries[0], "entry_id"), new_doc);
    assert!(!journal.join(format!("{entry_id}.pixora")).exists());

    // Saving the restored document clears its journal entry.
    restarted
        .app
        .set_workspace_root(ws.root())
        .expect("workspace root 2");
    assert_ok(&call(
        &mut restarted.app,
        "save_document",
        obj(vec![
            ("document_id", new_doc.clone().into()),
            ("path", "restored.pixora".into()),
        ]),
        &ui(),
    ));
    assert!(ws.exists("restored.pixora"));
    assert!(recovery_entries(&mut restarted).is_empty());

    // Editing then discarding the entry removes the journal files.
    assert_ok(&draw(&mut restarted, &new_doc, 1, 1, "#FFFF00"));
    let entries = recovery_entries(&mut restarted);
    assert_eq!(entries.len(), 1);
    let discard_id = s(&entries[0], "entry_id").to_string();
    let discarded = assert_ok(&call(
        &mut restarted.app,
        "recovery_discard",
        obj(vec![("entry_id", discard_id.clone().into())]),
        &ui(),
    ))
    .clone();
    assert!(b(&discarded, "discarded"));
    assert_eq!(s(&discarded, "entry_id"), discard_id);
    assert!(recovery_entries(&mut restarted).is_empty());
    assert!(!journal.join(format!("{discard_id}.pixora")).exists());

    // Closing a modified document with discard also clears its entry.
    assert_ok(&draw(&mut restarted, &new_doc, 2, 2, "#FF00FF"));
    assert_eq!(recovery_entries(&mut restarted).len(), 1);
    assert_ok(&call(
        &mut restarted.app,
        "close_document",
        obj(vec![
            ("document_id", new_doc.clone().into()),
            ("discard", true.into()),
        ]),
        &ui(),
    ));
    assert!(recovery_entries(&mut restarted).is_empty());
    let _ = t;
}

#[test]
fn recovery_journal_keeps_bounded_history_and_restores_archived_revisions() {
    let ws = TempWorkspace::new("p9-recovery-history");
    let journal = ws.path("recovery");
    let mut t = test_app();
    t.app
        .enable_recovery_journal(journal.clone())
        .expect("enable recovery journal");
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "History Test".into()),
        ]),
        &ui(),
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();

    // Revision 2..=5: each edit archives the previous primary snapshot.
    assert_ok(&draw(&mut t, &doc, 0, 0, "#FF0000"));
    assert_ok(&draw(&mut t, &doc, 1, 0, "#00FF00"));
    assert_ok(&draw(&mut t, &doc, 2, 0, "#0000FF"));
    assert_ok(&draw(&mut t, &doc, 3, 0, "#FFFF00"));
    let entries = recovery_entries(&mut t);
    assert_eq!(entries.len(), 1);
    assert_eq!(n(&entries[0], "revision"), 5);
    let history = entries[0]
        .get("history")
        .and_then(JsonValue::as_array)
        .expect("history array")
        .to_vec();
    let revisions: Vec<i64> = history.iter().map(|item| n(item, "revision")).collect();
    assert_eq!(revisions, vec![4, 3, 2], "history newest first");
    assert!(history.iter().all(|item| s(item, "entry_id") == doc));
    assert!(history.iter().all(|item| n(item, "bytes") > 0));
    assert!(!journal.join("history").join(&doc).join("1.pixora").exists());

    // Restoring an archived revision yields the pixels and fresh unsaved doc.
    let restored = assert_ok(&call(
        &mut t.app,
        "recovery_restore",
        obj(vec![("entry_id", doc.clone().into()), ("revision", 2.into())]),
        &ui(),
    ))
    .clone();
    assert!(b(&restored, "recovered"));
    assert_eq!(n(&restored, "recovery_revision"), 2);
    let restored_doc = s(&restored, "document_id").to_string();
    let red = assert_ok(&call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", restored_doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&red, "pixel.color.hex"), "#FF0000");
    let green = assert_ok(&call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", restored_doc.clone().into()),
            ("x", 1.into()),
            ("y", 0.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_ne!(
        s(&green, "pixel.color.hex"),
        "#00FF00",
        "revision 2 predates the green pixel"
    );
    // Restoring consumes the old entry and all of its history.
    assert!(!journal.join("history").join(&doc).exists());

    // Rebuild history on the newly restored document and verify pruning and
    // single-revision discard.
    let doc = restored_doc;
    for step in 0..10i64 {
        assert_ok(&draw(&mut t, &doc, step % 8, 2, "#ABCDEF"));
    }
    let entries = recovery_entries(&mut t);
    let history = entries[0]
        .get("history")
        .and_then(JsonValue::as_array)
        .expect("history array")
        .to_vec();
    assert_eq!(history.len(), 5, "history is bounded");
    assert!(history.iter().all(|item| s(item, "title") == "History Test"));
    let newest_history_rev = n(&history[0], "revision");
    let discarded = assert_ok(&call(
        &mut t.app,
        "recovery_discard",
        obj(vec![
            ("entry_id", doc.clone().into()),
            ("revision", newest_history_rev.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert!(b(&discarded, "discarded"));
    assert_eq!(n(&discarded, "revision"), newest_history_rev);
    let entries = recovery_entries(&mut t);
    let history = entries[0]
        .get("history")
        .and_then(JsonValue::as_array)
        .expect("history array")
        .to_vec();
    assert_eq!(history.len(), 4);
    assert!(history
        .iter()
        .all(|item| n(item, "revision") != newest_history_rev));
    let missing = call(
        &mut t.app,
        "recovery_restore",
        obj(vec![("entry_id", doc.clone().into()), ("revision", 999.into())]),
        &ui(),
    );
    assert_eq!(
        missing
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("NOT_FOUND")
    );
    let invalid = call(
        &mut t.app,
        "recovery_restore",
        obj(vec![("entry_id", doc.clone().into()), ("revision", 0.into())]),
        &ui(),
    );
    assert_eq!(
        invalid
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("INVALID_ARGUMENT")
    );

    // Saving removes the primary snapshot and the whole history directory.
    t.app.set_workspace_root(ws.root()).expect("workspace root");
    assert_ok(&call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "history.pixora".into()),
        ]),
        &ui(),
    ));
    assert!(recovery_entries(&mut t).is_empty());
    assert!(!journal.join("history").join(&doc).exists());
}

#[test]
fn recovery_list_is_empty_when_journal_disabled() {
    let mut t = test_app();
    assert_eq!(t.app.recovery_journal_dir(), None);
    assert!(recovery_entries(&mut t).is_empty());
    // Restore/discard report NOT_FOUND when the journal is disabled.
    let restore = call(
        &mut t.app,
        "recovery_restore",
        obj(vec![("entry_id", "doc_none".into())]),
        &ui(),
    );
    assert_eq!(
        restore
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("NOT_FOUND")
    );
    let discard = call(
        &mut t.app,
        "recovery_discard",
        obj(vec![("entry_id", "doc_none".into())]),
        &ui(),
    );
    assert_eq!(
        discard
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(JsonValue::as_str),
        Some("NOT_FOUND")
    );
}
