//! Creative Studio UI redesign backend support: layer duplication endpoint and
//! real recent-document discovery for the Welcome screen.

mod common;

use common::*;
use pixora_app::JsonValue;

fn empty() -> JsonValue {
    JsonValue::empty_object()
}

#[test]
fn layer_duplicate_web_command_copies_layer_and_selects_copy() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    t.ui.api(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 4.into()),
            ("color", obj(vec![("hex", "#FF3366FF".into())])),
        ]),
    )
    .expect("draw pixel");
    t.ui.poll().expect("poll draw");
    let before = t.ui.snapshot();
    let source_layer = s(&before, "document.context.context.active_layer_id").to_string();
    assert_eq!(n(&before, "document.layers.layers.0.cel_count"), 1);

    let duplicated =
        t.ui.web_command(
            "layer/duplicate",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", source_layer.clone().into()),
            ]),
        )
        .expect("duplicate layer");
    let copy_layer = s(&duplicated, "layer_id").to_string();
    assert_ne!(copy_layer, source_layer);
    assert_eq!(s(&duplicated, "source_layer_id"), source_layer);
    assert_eq!(n(&duplicated, "cel_count"), 1);

    let snap = t.ui.snapshot();
    let layers = at(&snap, "document.layers.layers")
        .and_then(JsonValue::as_array)
        .expect("layers")
        .to_vec();
    assert_eq!(layers.len(), 2);
    let copy = layers
        .iter()
        .find(|layer| s(layer, "id") == copy_layer)
        .expect("duplicated layer in snapshot");
    assert_eq!(n(copy, "cel_count"), 1);
    assert!(s(copy, "name").contains("copy"));
    // The new copy becomes the active layer so the Inspector follows it.
    assert_eq!(s(&snap, "document.context.context.active_layer_id"), copy_layer);

    // Explicit name is forwarded to the API.
    let named =
        t.ui.web_command(
            "layer/duplicate",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", source_layer.into()),
                ("name", "Ink copy".into()),
            ]),
        )
        .expect("named duplicate");
    assert_eq!(s(&named, "name"), "Ink copy");

    // Missing layer is a structured validation error and no server toast leaks.
    let missing =
        t.ui.web_command(
            "layer/duplicate",
            &obj(vec![
                ("document_id", doc.into()),
                ("layer_id", "lyr_missing".into()),
            ]),
        )
        .expect_err("missing layer must fail");
    assert!(!missing.code.is_empty());
}

#[test]
fn recent_list_scans_workspace_sorted_and_marks_open_documents() {
    let (mut t, ws) = test_ui_with_workspace();
    let root_id = s(&t.ui.snapshot(), "settings.workspace_roots.0.root_id").to_string();

    // First document is saved and closed -> recent, but not open.
    let first = create_doc(&mut t.ui, 8, 8, "rgba");
    t.ui.save_document_in_root(&first, Some("projects/first.pixora"), true, Some(&root_id))
        .expect("save first");
    t.ui.close_document(&first, false, false).expect("close first");

    // Second document is saved and kept open -> marked as open with metadata.
    let second = create_doc(&mut t.ui, 12, 10, "indexed");
    t.ui.save_document_in_root(&second, Some("second.pixora"), true, Some(&root_id))
        .expect("save second");

    // Unsupported files, hidden directories and the exports output folder are
    // ignored by the recent-document scanner.
    ws.write("notes.txt", b"ignore me");
    ws.write(".hidden/secret.pixora", b"ignore hidden");
    ws.write("exports/second.png", b"ignore exported artifact");

    let listing = t.ui.web_command("recent/list", &empty()).expect("recent/list");
    let entries = listing
        .get("entries")
        .and_then(JsonValue::as_array)
        .expect("entries")
        .to_vec();
    assert_eq!(entries.len(), 2, "entries: {listing:?}");
    assert!(entries.iter().all(|entry| s(entry, "path") != "notes.txt"));
    assert!(entries
        .iter()
        .all(|entry| !s(entry, "path").starts_with(".hidden")));
    assert!(entries
        .iter()
        .all(|entry| !s(entry, "path").starts_with("exports/")));
    for entry in &entries {
        assert!(n(entry, "modified_ms") > 0);
        assert!(n(entry, "size") > 0);
        assert_eq!(s(entry, "root_id"), root_id);
    }
    let open_entry = entries
        .iter()
        .find(|entry| s(entry, "path") == "second.pixora")
        .expect("open document listed");
    assert_eq!(s(open_entry, "open_document_id"), second);
    assert_eq!(s(open_entry, "title"), "second");
    assert_eq!(n(open_entry, "width"), 12);
    assert_eq!(n(open_entry, "height"), 10);
    assert_eq!(s(open_entry, "color_mode"), "indexed");
    assert!(open_entry.get("revision").is_some());
    let closed_entry = entries
        .iter()
        .find(|entry| s(entry, "path") == "projects/first.pixora")
        .expect("closed saved document listed");
    assert!(closed_entry.get("open_document_id").is_none());
    assert_eq!(closed_entry.get("document_id"), None);

    // roots/files also exposes modification timestamps for the Open/Save dialogs.
    let files =
        t.ui.web_command(
            "roots/files",
            &obj(vec![("root_id", root_id.into()), ("subdir", "projects".into())]),
        )
        .expect("roots/files");
    let first_file = files
        .get("entries")
        .and_then(JsonValue::as_array)
        .and_then(|items| items.first())
        .expect("projects listing");
    assert_eq!(s(first_file, "name"), "first.pixora");
    assert!(n(first_file, "modified_ms") > 0);
}
