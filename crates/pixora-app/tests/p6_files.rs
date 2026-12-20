//! P6 file operations tests: workspace roots, `.pixora` open/save, PNG/ASE
//! import, path security, palette import/export and audit/capabilities.

#![allow(clippy::bool_assert_comparison)]

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use pixora_app::{scope, PixoraApp, Principal};
use pixora_core::color::Rgba8;
use pixora_core::formats::palette_codecs::{decode_palette, PaletteFormat};
use pixora_core::formats::pixora::PIXORA_MAGIC;
use pixora_core::formats::png::{decode_png, encode_png_gray, encode_png_indexed, encode_png_rgba};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn setup() -> (TestApp, TempWorkspace) {
    let mut t = test_app();
    let ws = TempWorkspace::new("p6_files");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    (t, ws)
}

fn setup_with_policy(mutate: impl FnOnce(&mut Policy)) -> (TestApp, TempWorkspace) {
    let mut policy = Policy::for_tests();
    mutate(&mut policy);
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy, Arc::new(clock.clone()), ids.clone(), 4096);
    let mut t = TestApp { app, clock, ids };
    let ws = TempWorkspace::new("p6_files_policy");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    (t, ws)
}

fn call_ok(t: &mut TestApp, op: &str, params: JsonValue) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_ok(&response).clone()
}

fn call_err(t: &mut TestApp, op: &str, params: JsonValue, code: &str) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_err(&response, code).clone()
}

fn draw(t: &mut TestApp, doc: &str, layer: &str, frame: Option<&str>, x: i64, y: i64, hex: &str) {
    let mut params = obj(vec![
        ("document_id", doc.into()),
        ("layer_id", layer.into()),
        ("x", x.into()),
        ("y", y.into()),
        ("color", color(hex)),
    ]);
    if let Some(frame) = frame {
        params.insert("frame_id".to_string(), JsonValue::String(frame.to_string()));
    }
    call_ok(t, "draw_pixel", params);
}

fn doc_info(t: &mut TestApp, doc: &str) -> JsonValue {
    call_ok(t, "get_document_info", obj(vec![("document_id", doc.into())]))
}

fn preview_bytes_base64(t: &mut TestApp, doc: &str) -> String {
    let data = call_ok(
        t,
        "get_document_preview",
        obj(vec![("document_id", doc.into()), ("target", "document".into())]),
    );
    s(&data, "preview.bytes_base64").to_string()
}

fn try_symlink_file(src: &Path, dst: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(src, dst).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (src, dst);
        false
    }
}

// ======================================================================
// Roots and capabilities
// ======================================================================

#[test]
fn list_roots_workspace_state_and_capabilities() {
    let (mut t, ws) = setup();
    let roots = call_ok(&mut t, "list_roots", JsonValue::empty_object());
    let list = roots.get("roots").unwrap().as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(s(&list[0], "root_id"), "root_1");
    assert_eq!(s(&list[0], "display_name"), "Workspace");
    assert_eq!(b(&list[0], "writable"), true);
    let read = list[0].get("formats_read").unwrap().as_array().unwrap();
    let write = list[0].get("formats_write").unwrap().as_array().unwrap();
    let read_names: Vec<&str> = read.iter().filter_map(JsonValue::as_str).collect();
    let write_names: Vec<&str> = write.iter().filter_map(JsonValue::as_str).collect();
    for fmt in ["pixora", "png", "aseprite"] {
        assert!(read_names.contains(&fmt), "missing read format {fmt}");
    }
    for fmt in ["pixora", "png", "gif", "json_metadata", "gpl", "act", "hex"] {
        assert!(write_names.contains(&fmt), "missing write format {fmt}");
    }
    // Absolute workspace path is never exposed.
    let root_text = ws.root().to_string_lossy().to_string();
    assert!(!roots.to_json_string().contains(&root_text));

    // Add a read-only second root.
    let ws2 = TempWorkspace::new("p6_files_second");
    t.app
        .add_workspace_root("extra", "Extra", ws2.root().to_path_buf(), false)
        .unwrap();
    let roots = call_ok(&mut t, "list_roots", JsonValue::empty_object());
    let list = roots.get("roots").unwrap().as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(s(&list[1], "root_id"), "extra");
    assert_eq!(b(&list[1], "writable"), false);
    // Adding a duplicate root id is rejected.
    let dup = t
        .app
        .add_workspace_root("extra", "Dup", ws2.root().to_path_buf(), true);
    assert!(dup.is_err());

    // Documents and roots in workspace_state.
    let (doc, _, _) = create_rgba(&mut t.app, 4, 4);
    let state = call_ok(&mut t, "get_workspace_state", JsonValue::empty_object());
    assert_eq!(state.get("documents").unwrap().as_array().unwrap().len(), 1);
    assert_eq!(state.get("roots").unwrap().as_array().unwrap().len(), 2);
    assert_eq!(s(&state, "documents.0.document_id"), doc);
    assert_eq!(s(&state, "active_document_id"), doc);

    // Clearing roots makes file operations fail with PATH_NOT_ALLOWED.
    t.app.clear_workspace_roots();
    let roots = call_ok(&mut t, "list_roots", JsonValue::empty_object());
    assert_eq!(roots.get("roots").unwrap().as_array().unwrap().len(), 0);
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "a.pixora".into())]),
        "PATH_NOT_ALLOWED",
    );
    call_err(
        &mut t,
        "save_document",
        obj(vec![("document_id", doc.into()), ("path", "a.pixora".into())]),
        "PATH_NOT_ALLOWED",
    );

    // Capabilities advertise all P6 operations.
    let caps = call_ok(&mut t, "get_capabilities", JsonValue::empty_object());
    let ops: Vec<&str> = caps
        .get("operations")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    for op in [
        "open_document",
        "save_document",
        "save_document_as",
        "export_png",
        "export_gif",
        "export_spritesheet",
        "export_json_metadata",
        "export_ase",
        "export_palette",
        "import_palette",
        "list_roots",
    ] {
        assert!(ops.contains(&op), "capabilities missing {op}");
    }
}

// ======================================================================
// Save / open / already_open / FILE_CHANGED_ON_DISK
// ======================================================================

#[test]
fn save_open_roundtrip_and_saved_state() {
    let (mut t, ws) = setup();
    let (doc, layer, frame) = create_rgba(&mut t.app, 8, 8);
    draw(&mut t, &doc, &layer, None, 1, 1, "#FF0000");
    draw(&mut t, &doc, &layer, Some(&frame), 2, 2, "#00FF00");
    let info = doc_info(&mut t, &doc);
    let revision_before = n(&info, "revision");
    assert_eq!(b(&info, "saved.is_modified"), true);
    assert_eq!(
        info.get("saved").unwrap().get("saved_revision"),
        Some(&JsonValue::Null)
    );

    // Saving a new document without a path requires `path`.
    call_err(
        &mut t,
        "save_document",
        obj(vec![("document_id", doc.clone().into())]),
        "SAVE_PATH_REQUIRED",
    );
    call_err(
        &mut t,
        "save_document_as",
        obj(vec![("document_id", doc.clone().into())]),
        "INVALID_ARGUMENT",
    );

    // Save to a relative path inside the workspace.
    let saved = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/hero.pixora".into()),
        ]),
    );
    assert_eq!(s(&saved, "path"), "art/hero.pixora");
    assert_eq!(s(&saved, "format"), "pixora");
    assert_eq!(n(&saved, "revision"), revision_before);
    assert_eq!(n(&saved, "saved_revision"), revision_before);
    assert!(n(&saved, "bytes_written") > 0);
    assert_eq!(saved.get("warnings").unwrap().as_array().unwrap().len(), 0);
    let file_bytes = ws.read("art/hero.pixora");
    assert_eq!(file_bytes.len() as i64, n(&saved, "bytes_written"));
    assert_eq!(&file_bytes[..8], &PIXORA_MAGIC);
    // No leftover temporary files.
    let entries: Vec<String> = std::fs::read_dir(ws.path("art"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        entries.iter().all(|n| !n.starts_with(".pixora-tmp-")),
        "leftover temp files: {entries:?}"
    );
    let info = doc_info(&mut t, &doc);
    assert_eq!(b(&info, "saved.is_modified"), false);
    assert_eq!(n(&info, "saved.saved_revision"), revision_before);
    assert_eq!(s(&info, "source_path"), "art/hero.pixora");
    let state = call_ok(&mut t, "get_workspace_state", JsonValue::empty_object());
    assert_eq!(s(&state, "documents.0.source_path"), "art/hero.pixora");

    // Modify and save again without a path (overwrites the current file).
    draw(&mut t, &doc, &layer, None, 3, 3, "#0000FF");
    let info = doc_info(&mut t, &doc);
    let revision2 = n(&info, "revision");
    assert_eq!(b(&info, "saved.is_modified"), true);
    assert_eq!(n(&info, "saved.saved_revision"), revision_before);
    let saved = call_ok(
        &mut t,
        "save_document",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(s(&saved, "path"), "art/hero.pixora");
    assert_eq!(n(&saved, "saved_revision"), revision2);
    assert_ne!(ws.read("art/hero.pixora"), file_bytes);
    assert_eq!(b(&doc_info(&mut t, &doc), "saved.is_modified"), false);

    // Save-as new path updates the source path; existing targets require overwrite.
    let saved2 = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/copy.pixora".into()),
        ]),
    );
    assert_eq!(s(&saved2, "path"), "art/copy.pixora");
    let info = doc_info(&mut t, &doc);
    assert_eq!(s(&info, "source_path"), "art/copy.pixora");
    // Saving to the current path (save-as the same path) overwrites without a flag.
    let same_path = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/copy.pixora".into()),
        ]),
    );
    assert_eq!(s(&same_path, "path"), "art/copy.pixora");
    // A different existing file is protected unless overwrite=true.
    ws.write("art/occupied.pixora", b"occupied");
    call_err(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/occupied.pixora".into()),
        ]),
        "FILE_EXISTS",
    );
    assert_eq!(ws.read("art/occupied.pixora"), b"occupied".to_vec());
    let overwritten = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/occupied.pixora".into()),
            ("overwrite", true.into()),
        ]),
    );
    assert_eq!(s(&overwritten, "path"), "art/occupied.pixora");
    assert_ne!(ws.read("art/occupied.pixora"), b"occupied".to_vec());
    let info = doc_info(&mut t, &doc);
    assert_eq!(s(&info, "source_path"), "art/occupied.pixora");
    // Invalid compression level.
    call_err(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/bad.pixora".into()),
            ("options", obj(vec![("compression_level", 12.into())])),
        ]),
        "VALUE_OUT_OF_RANGE",
    );
    // save_document_as requires path.
    call_err(
        &mut t,
        "save_document_as",
        obj(vec![("document_id", doc.clone().into())]),
        "INVALID_ARGUMENT",
    );
    let saved_as = call_ok(
        &mut t,
        "save_document_as",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "art/final.pixora".into()),
            (
                "options",
                obj(vec![
                    ("include_preview", false.into()),
                    ("include_thumbnails", false.into()),
                    ("compression_level", 0.into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&saved_as, "path"), "art/final.pixora");
    assert!(!ws.read("art/final.pixora").is_empty());

    // Open the saved file as a new document.
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "art/hero.pixora".into())]),
    );
    let opened_id = s(&opened, "document_id").to_string();
    assert_ne!(opened_id, doc);
    assert_eq!(s(&opened, "format"), "pixora");
    assert_eq!(s(&opened, "title"), "");
    assert_eq!(n(&opened, "canvas.width"), 8);
    assert_eq!(n(&opened, "canvas.height"), 8);
    assert_eq!(s(&opened, "color_mode"), "rgba");
    assert_eq!(b(&opened, "already_open"), false);
    assert_eq!(b(&opened, "no_change"), false);
    assert_eq!(s(&opened, "source_path"), "art/hero.pixora");
    assert_eq!(n(&opened, "revision"), 1);
    assert_eq!(opened.get("warnings").unwrap().as_array().unwrap().len(), 0);
    assert!(opened.get("context_id").and_then(JsonValue::as_str).is_some());
    assert_eq!(
        preview_bytes_base64(&mut t, &doc),
        preview_bytes_base64(&mut t, &opened_id)
    );

    // Opening the same file again returns the existing document.
    let again = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "art/hero.pixora".into())]),
    );
    assert_eq!(s(&again, "document_id"), opened_id);
    assert_eq!(b(&again, "already_open"), true);
    assert_eq!(b(&again, "no_change"), true);
    assert_eq!(n(&again, "revision"), 1);

    // External modification of an open file is detected.
    let mut changed = ws.read("art/hero.pixora");
    changed.push(0);
    ws.write("art/hero.pixora", &changed);
    let response = call(
        &mut t.app,
        "open_document",
        obj(vec![("path", "art/hero.pixora".into())]),
        &ui(),
    );
    let err = assert_err(&response, "FILE_CHANGED_ON_DISK");
    assert_eq!(err.get("retryable").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(s(err, "details.path"), "art/hero.pixora");
    assert_eq!(s(err, "details.document_id"), opened_id);
    // Saving the modified document after the file changed on disk fails.
    let info = doc_info(&mut t, &opened_id);
    assert_eq!(s(&info, "source_path"), "art/hero.pixora");
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", opened_id.clone().into())]),
    );
    let opened_layer = s(&structure, "layers.0.id").to_string();
    draw(&mut t, &opened_id, &opened_layer, None, 1, 1, "#FFFFFF");
    let response = call(
        &mut t.app,
        "save_document",
        obj(vec![("document_id", opened_id.clone().into())]),
        &ui(),
    );
    let err = assert_err(&response, "FILE_CHANGED_ON_DISK");
    assert_eq!(err.get("retryable").and_then(JsonValue::as_bool), Some(true));

    // Audit trail records open/save operations for the UI principal.
    let audit = call_ok(&mut t, "get_audit_log", obj(vec![("limit", 50.into())]));
    let records = audit.get("records").unwrap().as_array().unwrap();
    let ops: Vec<&str> = records
        .iter()
        .filter_map(|r| r.get("operation").and_then(JsonValue::as_str))
        .collect();
    assert!(ops.contains(&"open_document"));
    assert!(ops.contains(&"save_document"));
    assert!(!audit
        .to_json_string()
        .contains(&ws.root().to_string_lossy().to_string()));
}

#[test]
fn save_detects_external_changes_and_cleans_up_on_close() {
    let (mut t, ws) = setup();
    let (doc, layer, _frame) = create_rgba(&mut t.app, 4, 4);
    draw(&mut t, &doc, &layer, None, 0, 0, "#FF0000");
    let saved = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "work.pixora".into()),
        ]),
    );
    assert_eq!(s(&saved, "path"), "work.pixora");

    // External modification of the source file blocks overwrite on save.
    let mut disk = ws.read("work.pixora");
    let last = disk.len() - 1;
    disk[last] ^= 0xFF;
    ws.write("work.pixora", &disk);
    draw(&mut t, &doc, &layer, None, 1, 1, "#00FF00");
    let response = call(
        &mut t.app,
        "save_document",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    let err = assert_err(&response, "FILE_CHANGED_ON_DISK");
    assert_eq!(err.get("retryable").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(s(err, "details.path"), "work.pixora");

    // Close with unsaved changes requires discard or save.
    call_err(
        &mut t,
        "close_document",
        obj(vec![("document_id", doc.clone().into())]),
        "UNSAVED_CHANGES",
    );
    // Saving on close fails while the on-disk file is stale.
    call_err(
        &mut t,
        "close_document",
        obj(vec![("document_id", doc.clone().into()), ("save", true.into())]),
        "FILE_CHANGED_ON_DISK",
    );

    // A new unsaved document cannot be saved on close (no path).
    let (doc2, layer2, _) = create_rgba(&mut t.app, 4, 4);
    draw(&mut t, &doc2, &layer2, None, 0, 0, "#FFFFFF");
    call_err(
        &mut t,
        "close_document",
        obj(vec![("document_id", doc2.clone().into()), ("save", true.into())]),
        "SAVE_PATH_REQUIRED",
    );
    let closed = call_ok(
        &mut t,
        "close_document",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("discard", true.into()),
        ]),
    );
    assert_eq!(b(&closed, "closed"), true);
    assert_eq!(b(&closed, "saved"), false);
    assert_eq!(s(&closed, "document_id"), doc2);
    call_err(
        &mut t,
        "get_document_info",
        obj(vec![("document_id", doc2.into())]),
        "DOCUMENT_NOT_FOUND",
    );

    // Saving an unmodified document on close works with save=true.
    let (doc3, _layer3, _) = create_rgba(&mut t.app, 4, 4);
    let saved3 = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("path", "third.pixora".into()),
        ]),
    );
    assert_eq!(s(&saved3, "path"), "third.pixora");
    let closed3 = call_ok(
        &mut t,
        "close_document",
        obj(vec![("document_id", doc3.clone().into())]),
    );
    assert_eq!(b(&closed3, "closed"), true);

    // Saved doc with stale disk file can still be closed with discard=true.
    let closed_discard = call_ok(
        &mut t,
        "close_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("discard", true.into()),
        ]),
    );
    assert_eq!(b(&closed_discard, "closed"), true);
    assert_eq!(b(&closed_discard, "saved"), false);
}

// ======================================================================
// Path security and open errors
// ======================================================================

#[test]
fn open_and_save_path_security_and_errors() {
    let (mut t, ws) = setup();
    ws.write("text.txt", b"hello world");
    let (doc, _, _) = create_rgba(&mut t.app, 4, 4);

    for bad in [
        "../escape.pixora",
        "..",
        "a/../../b.pixora",
        "/absolute.pixora",
        "C:/temp/x.pixora",
        "a/./b.pixora",
        "a//b.pixora",
        "dir./x.pixora",
        "dir /x.pixora",
        "",
    ] {
        call_err(
            &mut t,
            "open_document",
            obj(vec![("path", bad.into())]),
            "PATH_NOT_ALLOWED",
        );
        call_err(
            &mut t,
            "save_document",
            obj(vec![("document_id", doc.clone().into()), ("path", bad.into())]),
            "PATH_NOT_ALLOWED",
        );
    }

    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "missing.pixora".into())]),
        "FILE_NOT_FOUND",
    );
    // Unsupported extension/data.
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "text.txt".into())]),
        "FORMAT_UNSUPPORTED",
    );
    // Known extension with invalid signature -> FORMAT_CORRUPT.
    ws.write("bad.pixora", b"not a pixora file");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "bad.pixora".into())]),
        "FORMAT_CORRUPT",
    );
    ws.write("bad.png", b"\x89PNG\r\n\x1a\nbroken");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "bad.png".into())]),
        "FORMAT_CORRUPT",
    );
    ws.write("bad.aseprite", b"broken ase data");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "bad.aseprite".into())]),
        "FORMAT_CORRUPT",
    );
    ws.write("anim.gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "anim.gif".into())]),
        "FORMAT_UNSUPPORTED",
    );
    ws.write("pal.gpl", b"GIMP Palette\n0 0 0\n");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "pal.gpl".into())]),
        "FORMAT_UNSUPPORTED",
    );

    // Explicit format probes content independent of extension.
    let rgba = vec![
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let png = encode_png_rgba(2, 2, &rgba, 0).unwrap();
    ws.write("data.bin", &png);
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "data.bin".into()), ("format", "png".into())]),
    );
    assert_eq!(s(&opened, "format"), "png");
    assert_eq!(s(&opened, "title"), "data");
    assert_eq!(n(&opened, "canvas.width"), 2);

    // An explicit unsupported format fails before any import attempt.
    ws.write("data2.bin", &png);
    call_err(
        &mut t,
        "open_document",
        obj(vec![
            ("path", "data2.bin".into()),
            ("format", "tga".into()),
            ("bind_context", false.into()),
        ]),
        "FORMAT_UNSUPPORTED",
    );

    // File size limit (Policy::for_tests max_file_bytes = 1 MiB).
    ws.write("big.pixora", &vec![0u8; 1024 * 1024 + 1]);
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "big.pixora".into())]),
        "LIMIT_EXCEEDED",
    );

    // Read-only / no-export principals.
    let reader = read_only();
    let denied_open = call(
        &mut t.app,
        "open_document",
        obj(vec![("path", "data.bin".into()), ("format", "png".into())]),
        &reader,
    );
    assert_err(&denied_open, "READ_ONLY_PRINCIPAL");
    let denied_save = call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "x.pixora".into()),
        ]),
        &reader,
    );
    assert_err(&denied_save, "READ_ONLY_PRINCIPAL");
    let writer = Principal::ui("u").with_scopes([scope::EXPORT]);
    let denied_save2 = call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "x.pixora".into()),
        ]),
        &writer,
    );
    assert_err(&denied_save2, "PERMISSION_DENIED");

    // Symlink escaping the workspace root (skipped when the OS denies symlinks).
    let outside = TempWorkspace::new("p6_files_outside");
    outside.write("secret.pixora", b"outside");
    let link_path = ws.path("link.pixora");
    if try_symlink_file(&outside.path("secret.pixora"), &link_path) {
        call_err(
            &mut t,
            "open_document",
            obj(vec![("path", "link.pixora".into())]),
            "PATH_NOT_ALLOWED",
        );
    }
}

// ======================================================================
// PNG and ASE imports via open_document
// ======================================================================

fn export_png_and_decode(
    t: &mut TestApp,
    ws: &TempWorkspace,
    doc: &str,
    rel: &str,
    color_mode: Option<&str>,
) -> pixora_core::formats::png::PngDecoded {
    let mut params = obj(vec![("document_id", doc.into()), ("path", rel.into())]);
    if let Some(mode) = color_mode {
        params.insert("color_mode".to_string(), JsonValue::String(mode.to_string()));
    }
    let res = call(&mut t.app, "export_png", params, &ui());
    assert_ok(&res);
    let bytes = std::fs::read(ws.path(rel)).unwrap();
    decode_png(&bytes, 1_000_000).unwrap()
}

#[test]
fn open_png_variants_and_roundtrip_export() {
    let (mut t, ws) = setup();

    // RGBA PNG with transparency.
    let mut rgba = Vec::new();
    for y in 0..2u8 {
        for x in 0..3u8 {
            if x == 1 && y == 0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba.extend_from_slice(&[x * 80, y * 100, 50, 255]);
            }
        }
    }
    ws.write("rgba.png", &encode_png_rgba(3, 2, &rgba, 0).unwrap());
    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "rgba.png".into())]));
    let doc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "format"), "png");
    assert_eq!(s(&opened, "title"), "rgba");
    assert_eq!(s(&opened, "color_mode"), "rgba");
    assert_eq!(n(&opened, "canvas.width"), 3);
    assert_eq!(n(&opened, "canvas.height"), 2);
    assert_eq!(opened.get("warnings").unwrap().as_array().unwrap().len(), 0);
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(structure.get("layers").unwrap().as_array().unwrap().len(), 1);
    assert_eq!(s(&structure, "layers.0.name"), "Layer 1");
    assert_eq!(n(&structure, "frames.items.0.duration_ms"), 100);
    let decoded = export_png_and_decode(&mut t, &ws, &doc, "rgba_check.png", None);
    assert_eq!(decoded.rgba, rgba);

    // Indexed PNG with tRNS transparent index.
    let palette = vec![
        Rgba8::TRANSPARENT,
        Rgba8::opaque(255, 0, 0),
        Rgba8::opaque(0, 255, 0),
    ];
    let indices = vec![0u8, 1, 2, 1];
    ws.write(
        "indexed.png",
        &encode_png_indexed(2, 2, &indices, &palette, Some(0), 0).unwrap(),
    );
    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "indexed.png".into())]));
    let idoc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "color_mode"), "indexed");
    assert_eq!(n(&opened, "canvas.width"), 2);
    let palettes = call_ok(
        &mut t,
        "get_palettes",
        obj(vec![("document_id", idoc.clone().into())]),
    );
    assert_eq!(n(&palettes, "palettes.0.entry_count"), 3);
    assert_eq!(n(&palettes, "palettes.0.transparent_index"), 0);
    let decoded = export_png_and_decode(&mut t, &ws, &idoc, "indexed_check.png", Some("indexed"));
    let indexed = decoded.indexed.unwrap();
    assert_eq!(indexed.indices, indices);
    assert_eq!(indexed.transparent_index, Some(0));

    // preserve_indexed=false converts to RGBA with the same pixels.
    ws.write(
        "indexed2.png",
        &encode_png_indexed(2, 2, &indices, &palette, Some(0), 0).unwrap(),
    );
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![
            ("path", "indexed2.png".into()),
            ("options", obj(vec![("preserve_indexed", false.into())])),
        ]),
    );
    assert_eq!(s(&opened, "color_mode"), "rgba");
    let rdoc = s(&opened, "document_id").to_string();
    let decoded = export_png_and_decode(&mut t, &ws, &rdoc, "indexed2_check.png", None);
    assert_eq!(decoded.color_type, 6);
    assert_eq!(&decoded.rgba[0..4], &[0, 0, 0, 0]);
    assert_eq!(&decoded.rgba[4..8], &[255, 0, 0, 255]);

    // Grayscale PNG (type 0).
    ws.write(
        "gray.png",
        &encode_png_gray(2, 2, &[0, 64, 128, 255], None, 0).unwrap(),
    );
    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "gray.png".into())]));
    let gdoc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "color_mode"), "grayscale");
    let decoded = export_png_and_decode(&mut t, &ws, &gdoc, "gray_check.png", None);
    assert_eq!(decoded.color_type, 6); // auto mode always writes RGBA8
    assert_eq!(&decoded.rgba[0..4], &[0, 0, 0, 255]);
    assert_eq!(&decoded.rgba[12..16], &[255, 255, 255, 255]);
}

#[test]
fn open_aseprite_sample_and_pixora_recovery() {
    let (mut t, ws) = setup();
    let sample_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("pixora-core")
        .join("tests")
        .join("fixtures")
        .join("sample.aseprite");
    ws.write("sample.aseprite", &std::fs::read(sample_path).unwrap());
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "sample.aseprite".into())]),
    );
    let doc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "format"), "aseprite");
    assert_eq!(s(&opened, "title"), "sample");
    assert_eq!(s(&opened, "color_mode"), "rgba");
    assert_eq!(n(&opened, "canvas.width"), 64);
    assert_eq!(n(&opened, "canvas.height"), 64);
    assert_eq!(opened.get("warnings").unwrap().as_array().unwrap().len(), 0);
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "sections",
                JsonValue::array(
                    ["layers", "frames", "tags", "palettes"]
                        .into_iter()
                        .map(|s| JsonValue::String(s.to_string())),
                ),
            ),
        ]),
    );
    let layers = structure.get("layers").unwrap().as_array().unwrap();
    assert_eq!(layers.len(), 3);
    assert_eq!(s(&layers[0], "name"), "Background");
    assert_eq!(s(&layers[1], "name"), "Hero");
    assert_eq!(s(&layers[2], "name"), "FX");
    assert_eq!(n(&layers[2], "opacity"), 200);
    let frames = structure
        .get("frames")
        .unwrap()
        .get("items")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(frames.len(), 4);
    let durations: Vec<i64> = frames.iter().map(|f| n(f, "duration_ms")).collect();
    assert_eq!(durations, vec![120, 100, 160, 100]);
    let tags = structure.get("tags").unwrap().as_array().unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(s(&tags[0], "name"), "bounce");
    assert_eq!(s(&tags[0], "direction"), "ping_pong");
    let palettes = structure.get("palettes").unwrap().as_array().unwrap();
    assert_eq!(palettes.len(), 1);
    assert_eq!(n(&palettes[0], "entry_count"), 16);

    // Export the imported document to PNG and check pixels render.
    let decoded = export_png_and_decode(&mut t, &ws, &doc, "sample_frame.png", None);
    assert_eq!((decoded.width, decoded.height), (64, 64));

    // Corrupt a saved .pixora file and recover with allow_partial.
    let (src, layer, _) = create_rgba(&mut t.app, 4, 4);
    draw(&mut t, &src, &layer, None, 1, 1, "#FF0000");
    call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", src.clone().into()),
            ("path", "recover.pixora".into()),
        ]),
    );
    // Close the source document so the saved path can be re-opened.
    call_ok(
        &mut t,
        "close_document",
        obj(vec![("document_id", src.clone().into())]),
    );
    let mut bytes = ws.read("recover.pixora");
    let len = bytes.len();
    bytes[len - 1] = b'X'; // corrupt footer magic
    ws.write("recover.pixora", &bytes);
    // Strict open fails; default recovery of corrupted file is not automatic.
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "recover.pixora".into())]),
        "FORMAT_CORRUPT",
    );
    let recovered = call_ok(
        &mut t,
        "open_document",
        obj(vec![
            ("path", "recover.pixora".into()),
            ("options", obj(vec![("allow_partial", true.into())])),
        ]),
    );
    let rdoc = s(&recovered, "document_id").to_string();
    let warnings = recovered.get("warnings").unwrap().as_array().unwrap();
    let codes: Vec<&str> = warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str))
        .collect();
    assert!(codes.contains(&"RECOVERY_PARTIAL"), "{codes:?}");
    assert_eq!(n(&recovered, "canvas.width"), 4);
    let decoded = export_png_and_decode(&mut t, &ws, &rdoc, "recovered_check.png", None);
    let offset = (4 + 1) * 4;
    assert_eq!(&decoded.rgba[offset..offset + 4], &[255, 0, 0, 255]);

    // A recovery-mode open of a garbage file fails as corrupt.
    ws.write("garbage.pixora", b"PIXORA\r\nnot-real-data");
    call_err(
        &mut t,
        "open_document",
        obj(vec![
            ("path", "garbage.pixora".into()),
            ("options", obj(vec![("allow_partial", true.into())])),
        ]),
        "FORMAT_CORRUPT",
    );
}

#[test]
fn open_document_respects_limits_and_bind_context() {
    let (mut t, ws) = setup();
    // PNG exceeding max canvas side (for_tests = 256).
    let width = 300u32;
    let rgba = vec![0u8; 4];
    let _ = rgba;
    let mut raw = Vec::new();
    for _ in 0..width {
        raw.extend_from_slice(&[0, 0, 0, 255]);
    }
    ws.write("wide.png", &encode_png_rgba(width, 1, &raw, 0).unwrap());
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "wide.png".into())]),
        "LIMIT_EXCEEDED",
    );

    // Valid small PNG with bind_context=false returns no context_id.
    ws.write("small.png", &encode_png_rgba(1, 1, &[1, 2, 3, 255], 0).unwrap());
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "small.png".into()), ("bind_context", false.into())]),
    );
    assert!(opened.get("context_id").is_none());

    // Custom policy file byte limit for open.
    let (mut tiny, tiny_ws) = setup_with_policy(|policy| {
        policy.limits.max_file_bytes = 32;
    });
    tiny_ws.write("small.png", &encode_png_rgba(4, 4, &[0u8; 64], 0).unwrap());
    call_err(
        &mut tiny,
        "open_document",
        obj(vec![("path", "small.png".into())]),
        "LIMIT_EXCEEDED",
    );
}

// ======================================================================
// Palettes: import_palette / export_palette
// ======================================================================

fn palette_doc(t: &mut TestApp) -> (String, String, String, String) {
    let created = call_ok(
        t,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
            ("name", "Pal Hero".into()),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    let frame1 = s(&created, "frame_id").to_string();
    let created_frame = call_ok(
        t,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 100.into()),
        ]),
    );
    let frame2 = s(&created_frame, "frame_id").to_string();
    (doc, frame1, frame2, String::new())
}

#[test]
fn import_export_palette_roundtrip_and_modes() {
    let (mut t, ws) = setup();
    let (doc, frame1, frame2, _) = palette_doc(&mut t);
    let gpl = "GIMP Palette\nName: Test\nColumns: 4\n#\n255 0 0 Red\n0 255 0 Green\n0 0 255 Blue\n";
    ws.write("pal.gpl", gpl.as_bytes());
    ws.write(
        "pal2.gpl",
        b"GIMP Palette\nName: Two\n#\n10 20 30 Dark\n40 50 60 Gray\n",
    );
    ws.write("bad.gpl", b"not a gimp palette");
    ws.write("jasc.pal", b"JASC-PAL\n0100\n2\n1 2 3\n4 5 6\n");
    ws.write("unknown.dat", b"\x01\x02\x03\x04");

    // Import new palette on a free frame.
    let imported = call_ok(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "pal.gpl".into()),
            ("mode", "new".into()),
            ("frame_index", 1.into()),
            ("name", "Imported".into()),
        ]),
    );
    let palette_id = s(&imported, "palette_id").to_string();
    assert_eq!(s(&imported, "frame_id"), frame2);
    assert_eq!(n(&imported, "entry_count"), 3);
    assert!(n(&imported, "revision") >= 1);
    assert!(imported
        .get("undo_entry_id")
        .and_then(JsonValue::as_str)
        .is_some());
    assert_eq!(imported.get("warnings").unwrap().as_array().unwrap().len(), 0);
    let palettes = call_ok(
        &mut t,
        "get_palettes",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let list = palettes.get("palettes").unwrap().as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(s(&list[0], "palette_id"), palette_id);
    assert_eq!(s(&list[0], "name"), "Imported");
    assert_eq!(n(&list[0], "entry_count"), 3);

    // A second new palette auto-picks the remaining free frame (frame1).
    let imported2 = call_ok(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "pal2.gpl".into()),
            ("mode", "new".into()),
        ]),
    );
    let palette2_id = s(&imported2, "palette_id").to_string();
    assert_eq!(s(&imported2, "frame_id"), frame1);
    assert_eq!(n(&imported2, "entry_count"), 2);

    // With palettes on every frame, a third `new` import has no free frame.
    let no_free = call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "pal2.gpl".into()),
            ("mode", "new".into()),
        ]),
        "CONFLICT",
    );
    assert_eq!(s(&no_free, "details.reason"), "no_free_frame");

    // replace_active changes the explicitly selected palette (RGBA allows count change).
    let replaced = call_ok(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "pal2.gpl".into()),
            ("mode", "replace_active".into()),
            ("palette_id", palette_id.clone().into()),
        ]),
    );
    assert_eq!(s(&replaced, "palette_id"), palette_id);
    assert_eq!(n(&replaced, "entry_count"), 2);

    // JASC-PAL auto-probe by content magic; replaces palette2.
    let replaced2 = call_ok(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "jasc.pal".into()),
            ("mode", "replace_active".into()),
            ("palette_id", palette2_id.clone().into()),
        ]),
    );
    assert_eq!(s(&replaced2, "palette_id"), palette2_id);
    assert_eq!(n(&replaced2, "entry_count"), 2);

    // Errors.
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "missing.gpl".into()),
            ("mode", "new".into()),
        ]),
        "FILE_NOT_FOUND",
    );
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "../pal.gpl".into()),
            ("mode", "new".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "bad.gpl".into()),
            ("mode", "new".into()),
        ]),
        "FORMAT_CORRUPT",
    );
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "unknown.dat".into()),
            ("mode", "new".into()),
        ]),
        "FORMAT_UNSUPPORTED",
    );
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "pal.gpl".into()),
            ("mode", "weird".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", "doc_999999".into()),
            ("path", "pal.gpl".into()),
            ("mode", "new".into()),
        ]),
        "DOCUMENT_NOT_FOUND",
    );

    // Export active palette to GPL file.
    let exported = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("format", "gpl".into()),
            ("path", "out/palette.gpl".into()),
        ]),
    );
    assert_eq!(s(&exported, "output.kind"), "file");
    assert_eq!(s(&exported, "output.path"), "out/palette.gpl");
    assert_eq!(s(&exported, "output.media_type"), "text/plain");
    assert_eq!(s(&exported, "format"), "gpl");
    assert_eq!(n(&exported, "entry_count"), 2);
    let exported_text = String::from_utf8(ws.read("out/palette.gpl")).unwrap();
    assert!(exported_text.starts_with("GIMP Palette\n"));
    assert!(exported_text.contains("Dark"));
    let decoded = decode_palette(PaletteFormat::Gpl, exported_text.as_bytes()).unwrap();
    assert_eq!(decoded.entries.len(), 2);
    assert_eq!(decoded.entries[0].color, Rgba8::opaque(10, 20, 30));
    assert_eq!(decoded.entries[0].name.as_deref(), Some("Dark"));

    // Overwrite policy.
    call_err(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "gpl".into()),
            ("path", "out/palette.gpl".into()),
        ]),
        "FILE_EXISTS",
    );
    let overwritten = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "gpl".into()),
            ("path", "out/palette.gpl".into()),
            ("overwrite", true.into()),
        ]),
    );
    assert_eq!(s(&overwritten, "output.kind"), "file");

    // Export as artifact (default active palette, no path).
    let artifact = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "hex".into()),
        ]),
    );
    assert_eq!(s(&artifact, "output.kind"), "artifact");
    let artifact_id = s(&artifact, "output.artifact_id").to_string();
    assert!(artifact_id.starts_with("art_"));
    assert!(s(&artifact, "output.resource_uri").starts_with("pixora://artifacts/"));
    assert_eq!(s(&artifact, "output.media_type"), "text/plain");
    let fetched = call_ok(
        &mut t,
        "get_artifact",
        obj(vec![
            ("artifact_id", artifact_id.into()),
            ("include_bytes", true.into()),
        ]),
    );
    let encoded = s(&fetched, "bytes_base64");
    let bytes = pixora_app::base64_decode(encoded).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 2);

    // ACT binary export decodes with transparent index support.
    let act_artifact = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "act".into()),
            ("path", "out/pal.act".into()),
        ]),
    );
    assert_eq!(s(&act_artifact, "output.media_type"), "application/octet-stream");
    let act_bytes = ws.read("out/pal.act");
    let act = decode_palette(PaletteFormat::Act, &act_bytes).unwrap();
    assert_eq!(act.entries.len(), 2);

    // Errors: bad format, bad path, missing palette, document without palettes.
    call_err(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "bmp".into()),
        ]),
        "FORMAT_UNSUPPORTED",
    );
    call_err(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "gpl".into()),
            ("path", "../escape.gpl".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );
    call_err(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", "pal_999999".into()),
            ("format", "gpl".into()),
        ]),
        "PALETTE_NOT_FOUND",
    );
    let (empty_doc, _, _) = create_rgba(&mut t.app, 2, 2);
    call_err(
        &mut t,
        "export_palette",
        obj(vec![("document_id", empty_doc.into()), ("format", "gpl".into())]),
        "PALETTE_NOT_FOUND",
    );
}

#[test]
fn import_export_palette_indexed_remap_and_alpha_warnings() {
    let (mut t, ws) = setup();
    let created = call_ok(
        &mut t,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "indexed".into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([
                            color("#00000000"),
                            color("#FF0000"),
                            color("#00FF00"),
                            color("#0000FF"),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                    ("name", "Base".into()),
                ]),
            ),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    ws.write("four.gpl", b"GIMP Palette\n#\n1 1 1\n2 2 2\n3 3 3\n4 4 4\n");
    ws.write("three.gpl", b"GIMP Palette\n#\n1 1 1\n2 2 2\n3 3 3\n");

    // Indexed replace_active requires the same number of entries.
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "three.gpl".into()),
            ("mode", "replace_active".into()),
        ]),
        "PALETTE_INDEX_REMAP_REQUIRED",
    );
    let same_count = call_ok(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "four.gpl".into()),
            ("mode", "replace_active".into()),
        ]),
    );
    assert_eq!(n(&same_count, "entry_count"), 4);

    // Indexed export warnings: GPL names dropped for unnamed? Names not present.
    // Export indexed palette (transparent entry alpha 0) to GPL -> ALPHA_DROPPED.
    let exported = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "gpl".into()),
            ("path", "indexed.gpl".into()),
        ]),
    );
    let warnings = exported.get("warnings").unwrap().as_array().unwrap();
    let codes: Vec<&str> = warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str))
        .collect();
    assert!(codes.contains(&"ALPHA_DROPPED"), "{codes:?}");

    // Export ACT binary and decode entries; transparent index recognized.
    let act = call_ok(
        &mut t,
        "export_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("format", "act".into()),
            ("path", "indexed.act".into()),
        ]),
    );
    assert_eq!(n(&act, "entry_count"), 4);
    let act_bytes = ws.read("indexed.act");
    assert_eq!(act_bytes.len(), 772);
    let decoded = decode_palette(PaletteFormat::Act, &act_bytes).unwrap();
    assert_eq!(decoded.entries[0].color.a, 0);
    assert_eq!(decoded.entries[1].color, Rgba8::opaque(2, 2, 2));

    // import into indexed with mode=new when no free frame (1 frame only) -> CONFLICT.
    call_err(
        &mut t,
        "import_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "four.gpl".into()),
            ("mode", "new".into()),
        ]),
        "CONFLICT",
    );
}
