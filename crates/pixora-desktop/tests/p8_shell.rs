//! P8 shell tests: UI store/reducer, settings/theme/l10n, command registry
//! and shortcuts, folder-tab lifecycle, panels data, layers/timeline/palette
//! commands, save/open/export/close flows.

mod common;

use common::*;
use pixora_app::JsonValue;

#[test]
fn create_document_populates_tabs_panels_and_status_snapshot() {
    let mut t = test_ui();
    let doc_id = create_doc(&mut t.ui, 32, 24, "rgba");
    let snap = t.ui.snapshot();
    assert_eq!(s(&snap, "active_document_id"), doc_id);
    assert_eq!(n(&snap, "document.info.canvas.width"), 32);
    assert_eq!(n(&snap, "document.info.canvas.height"), 24);
    assert_eq!(n(&snap, "document.info.revision"), 1);
    assert_eq!(s(&snap, "tabs.0.document_id"), doc_id);
    assert_eq!(s(&snap, "document.view.current_tool"), "pencil");
    assert!(at(&snap, "document.layers.layers")
        .and_then(JsonValue::as_array)
        .is_some_and(|l| !l.is_empty()));
    assert!(at(&snap, "document.timeline.frames")
        .and_then(JsonValue::as_array)
        .is_some_and(|f| !f.is_empty()));
    assert_eq!(s(&snap, "settings.theme"), "dark");
    assert_eq!(s(&snap, "settings.language"), "ru");
    assert_eq!(
        at(&snap, "settings.ui_scale").and_then(JsonValue::as_f64),
        Some(1.0)
    );
    assert_eq!(
        snap.get("recovery")
            .and_then(JsonValue::as_array)
            .map(|a| a.len()),
        Some(0)
    );

    // Second tab becomes active; first remains in the tab list.
    let doc2 =
        t.ui.create_document(&obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "indexed".into()),
            ("name", "Indexed".into()),
        ]))
        .expect("create second doc");
    let snap = t.ui.snapshot();
    assert_eq!(s(&snap, "active_document_id"), doc2);
    assert_eq!(
        snap.get("tabs").and_then(JsonValue::as_array).map(|t| t.len()),
        Some(2)
    );
    assert_eq!(s(&snap, "document.info.color_mode"), "indexed");
    assert!(at(&snap, "document.palette").is_some_and(|p| !p.is_null()));

    t.ui.set_active_document(&doc_id).expect("switch tab");
    assert_eq!(s(&t.ui.snapshot(), "active_document_id"), doc_id);
}

#[test]
fn settings_apply_validation_localization_and_themes() {
    let mut t = test_ui();
    let err =
        t.ui.update_settings(&obj(vec![("theme", "neon".into())]))
            .expect_err("invalid theme");
    assert_eq!(err.code, "INVALID_ARGUMENT");
    t.ui.update_settings(&obj(vec![
        ("theme", "light".into()),
        ("language", "en".into()),
        ("ui_scale", "1.25".into()),
        ("high_contrast", true.into()),
        ("reduce_motion", true.into()),
        ("large_targets", true.into()),
        ("autosave_enabled", false.into()),
        ("autosave_interval_secs", 45.into()),
        ("show_grid", true.into()),
    ]))
    .expect("valid settings");
    let snap = t.ui.snapshot();
    assert_eq!(s(&snap, "settings.theme"), "light");
    assert_eq!(s(&snap, "settings.language"), "en");
    assert!(b(&snap, "settings.high_contrast"));
    assert!(b(&snap, "settings.reduce_motion"));
    assert!(b(&snap, "settings.large_targets"));
    assert!(!b(&snap, "settings.autosave_enabled"));
    assert_eq!(n(&snap, "settings.autosave_interval_secs"), 45);
    assert!(b(&snap, "settings.show_grid"));
    assert_eq!(
        at(&snap, "strings")
            .and_then(|strings| strings.get("action.new"))
            .and_then(JsonValue::as_str),
        Some("New")
    );
    assert_eq!(
        at(&snap, "strings")
            .and_then(|strings| strings.get("error.unknown"))
            .and_then(JsonValue::as_str),
        Some("Unknown error")
    );
    // Localization is driven by error code, not by the English server message.
    let localized = pixora_desktop::i18n::localize_error("ru", "WRITE_LEASE_HELD", "server says busy");
    assert!(localized.contains("редактир"));
    let localized_en = pixora_desktop::i18n::localize_error("en", "WRITE_LEASE_HELD", "server says busy");
    assert!(localized_en.contains("being edited"));
    assert!(pixora_desktop::i18n::localize_error("ru", "FILE_EXISTS", "").contains("существует"));
    assert!(pixora_desktop::i18n::localize_error("ru", "NO_SELECTION", "server").contains("выделен"));
    assert!(pixora_desktop::i18n::localize_error("en", "NO_SELECTION", "server").contains("selection"));
    // All catalogued keys exist in both languages.
    for language in pixora_desktop::i18n::LANGUAGES {
        let strings = pixora_desktop::i18n::strings(language);
        assert!(strings.get("tool.pencil").is_some());
        assert!(strings.get("panel.ai").is_some());
        assert!(strings.get("panel.settings").is_some());
        assert!(strings
            .get("dialog.confirm_close_app")
            .and_then(JsonValue::as_str)
            .is_some_and(|text| !text.is_empty()));
        assert!(strings
            .get("action.close_without_saving")
            .and_then(JsonValue::as_str)
            .is_some_and(|text| !text.is_empty()));
    }
}

#[test]
fn commands_shortcuts_and_availability_follow_state() {
    let mut t = test_ui();
    // No document: tool commands disabled, file.new/settings available.
    let catalog = t.ui.command_catalog();
    let enabled = |id: &str| {
        catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c.get("id").and_then(JsonValue::as_str) == Some(id))
            .and_then(|c| c.get("enabled").and_then(JsonValue::as_bool))
            .unwrap_or(false)
    };
    assert!(enabled("file.new"));
    assert!(!enabled("tool.pencil"));
    assert!(!enabled("edit.undo"));
    // Keyboard shortcut opens the new-document dialog descriptor.
    // A shortcut only executes the command; the dialog is opened by the shell/descriptor.
    let res = t.ui.handle_shortcut("Ctrl+N").expect("Ctrl+N");
    assert_eq!(s(&res, "command"), "file.new");
    t.ui.execute_command("file.new", &JsonValue::empty_object())
        .expect("file.new command");
    assert_eq!(
        t.ui.state().dialog.as_ref().map(|d| d.kind.as_str()),
        Some("new_document")
    );
    t.ui.handle_shortcut("Escape").expect("escape closes dialog");
    assert!(t.ui.state().dialog.is_none());

    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    let catalog = t.ui.command_catalog();
    let find = |id: &str| {
        catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c.get("id").and_then(JsonValue::as_str) == Some(id))
            .cloned()
            .unwrap()
    };
    assert!(b(&find("tool.pencil"), "enabled"));
    assert!(!b(&find("edit.undo"), "enabled"));
    // Shortcut selects tool (B) and disables drawing undo until a stroke.
    let res = t.ui.handle_shortcut("e").expect("E");
    assert_eq!(s(&res, "command"), "tool.eraser");
    assert_eq!(s(&t.ui.snapshot(), "document.view.current_tool"), "eraser");
    // Draw a stroke through the tool facade to create an undo entry.
    let center = obj(vec![
        ("zoom", 4.0.into()),
        ("pan_x", 0.0.into()),
        ("pan_y", 0.0.into()),
    ]);
    t.ui.render_canvas(&obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", 4.0.into()),
        ("pan_x", 0.0.into()),
        ("pan_y", 0.0.into()),
        ("viewport_width", 128.into()),
        ("viewport_height", 128.into()),
    ]))
    .expect("canvas");
    let _ = center;
    t.ui.select_tool("pencil").expect("select pencil");
    t.ui.update_tool_options(&obj(vec![("size", 2.into()), ("opacity", 255.into())]))
        .expect("options");
    // pointer down at canvas pixel (2,2) => screen (8,8) at zoom 4
    t.ui.pointer_down(&doc, 8.0, 8.0, &JsonValue::empty_object())
        .expect("down");
    t.ui.pointer_move(&doc, 16.0, 8.0, &JsonValue::empty_object())
        .expect("move");
    let _ =
        t.ui.pointer_up(&doc, 24.0, 16.0, &JsonValue::empty_object())
            .expect("up");
    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "document.info.revision"), 2);
    let catalog = t.ui.command_catalog();
    let undo_enabled = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c.get("id").and_then(JsonValue::as_str) == Some("edit.undo"))
        .and_then(|c| c.get("enabled").and_then(JsonValue::as_bool));
    assert_eq!(undo_enabled, Some(true));
    // Ctrl+Z executes undo.
    let res = t.ui.handle_shortcut("Ctrl+Z").expect("undo shortcut");
    assert_eq!(s(&res, "command"), "edit.undo");
    assert_eq!(n(&t.ui.snapshot(), "document.info.revision"), 3);
}

#[test]
fn delete_shortcut_without_selection_is_a_quiet_noop() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    t.ui.api(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", obj(vec![("hex", "#FF0000FF".into())])),
        ]),
    )
    .expect("draw pixel");
    t.ui.poll().expect("poll draw");

    let find_command = |snap: &JsonValue, id: &str| -> JsonValue {
        snap.get("commands")
            .and_then(JsonValue::as_array)
            .unwrap()
            .iter()
            .find(|command| command.get("id").and_then(JsonValue::as_str) == Some(id))
            .cloned()
            .expect("command in catalog")
    };

    let snap = t.ui.snapshot();
    let delete_command = find_command(&snap, "selection.delete_content");
    assert!(!b(&delete_command, "enabled"));
    assert_eq!(s(&delete_command, "reason"), "NO_SELECTION");
    assert_eq!(
        snap.get("toasts")
            .and_then(JsonValue::as_array)
            .map(|toasts| toasts.len()),
        Some(0)
    );
    let before_revision = n(&snap, "document.info.revision");

    // Delete/Backspace without a selection is a quiet no-op, not an error toast.
    for shortcut in ["Delete", "Backspace"] {
        let res =
            t.ui.handle_shortcut(shortcut)
                .expect("shortcut without selection is a no-op");
        assert!(!b(&res, "handled"));
    }
    let direct =
        t.ui.web_command(
            "command",
            &obj(vec![
                ("command", "selection.delete_content".into()),
                ("args", JsonValue::empty_object()),
            ]),
        )
        .expect("command without selection is a no-op");
    assert!(b(&direct, "no_change"));
    let web_key =
        t.ui.web_command("key", &obj(vec![("key", "Delete".into())]))
            .expect("web key without selection is a no-op");
    assert!(!b(&web_key, "handled"));

    let snap = t.ui.snapshot();
    assert_eq!(n(&snap, "document.info.revision"), before_revision);
    assert_eq!(
        snap.get("toasts")
            .and_then(JsonValue::as_array)
            .map(|toasts| toasts.len()),
        Some(0)
    );

    // With a non-empty selection the command is enabled and deletes content.
    t.ui.api(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
        ]),
    )
    .expect("create selection");
    t.ui.poll().expect("poll selection");
    let snap = t.ui.snapshot();
    let delete_command = find_command(&snap, "selection.delete_content");
    assert!(b(&delete_command, "enabled"));
    assert!(at(&delete_command, "reason").is_none());
    let before_revision = n(&snap, "document.info.revision");
    let res =
        t.ui.handle_shortcut("Delete")
            .expect("delete shortcut with selection");
    assert!(b(&res, "handled"));
    assert_eq!(s(&res, "command"), "selection.delete_content");
    assert!(n(&t.ui.snapshot(), "document.info.revision") > before_revision);

    // Clearing the selection disables the command again and silences Backspace.
    t.ui.clear_selection(&doc).expect("clear selection");
    let snap = t.ui.snapshot();
    let delete_command = find_command(&snap, "selection.delete_content");
    assert!(!b(&delete_command, "enabled"));
    assert_eq!(s(&delete_command, "reason"), "NO_SELECTION");
    let res =
        t.ui.handle_shortcut("Backspace")
            .expect("Backspace after clear is a no-op");
    assert!(!b(&res, "handled"));
    let snap = t.ui.snapshot();
    assert_eq!(
        snap.get("toasts")
            .and_then(JsonValue::as_array)
            .map(|toasts| toasts.len()),
        Some(0)
    );
}

#[test]
fn layer_timeline_palette_and_selection_panels_commands_work() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");

    // Layers: add, rename, visibility, opacity, blend, lock, move, delete with confirmation.
    let created =
        t.ui.create_layer(&doc, &obj(vec![("name", "Ink".into())]))
            .expect("create layer");
    let layer_id = s(&created, "layer_id").to_string();
    t.ui.rename_layer(&doc, &layer_id, "Ink outline").expect("rename");
    t.ui.set_layer_opacity(&doc, &layer_id, 180).expect("opacity");
    t.ui.set_layer_blend_mode(&doc, &layer_id, "multiply")
        .expect("blend");
    t.ui.set_layer_visibility(&doc, &layer_id, false)
        .expect("visibility");
    t.ui.set_layer_visibility(&doc, &layer_id, true).expect("visible");
    t.ui.set_layer_properties(&doc, &layer_id, &obj(vec![("locked", true.into())]))
        .expect("lock");
    t.ui.set_layer_properties(&doc, &layer_id, &obj(vec![("locked", false.into())]))
        .expect("unlock");
    t.ui.move_layer(&doc, &layer_id, None, Some(0))
        .expect("move down");
    let snap = t.ui.snapshot();
    let layers = at(&snap, "document.layers.layers")
        .and_then(JsonValue::as_array)
        .unwrap();
    let ink = layers.iter().find(|l| s(l, "id") == layer_id).expect("ink layer");
    assert_eq!(s(ink, "name"), "Ink outline");
    assert_eq!(n(ink, "opacity"), 180);
    assert_eq!(s(ink, "blend_mode"), "multiply");
    let denied =
        t.ui.delete_layer(&doc, &layer_id, false)
            .expect_err("needs confirm");
    assert_eq!(denied.code, "NEEDS_CONFIRMATION");
    t.ui.delete_layer(&doc, &layer_id, true)
        .expect("delete confirmed");

    // Frames/tags/playback.
    let frame2 =
        t.ui.create_frame(&doc, &JsonValue::empty_object())
            .expect("frame");
    let frame2_id = s(&frame2, "frame_id").to_string();
    let dup =
        t.ui.duplicate_frame(
            &doc,
            &obj(vec![
                ("source_frame", obj(vec![("frame_id", frame2_id.clone().into())])),
                ("mode", "copy".into()),
            ]),
        )
        .expect("duplicate");
    let frame3_id = s(&dup, "frame_id").to_string();
    t.ui.set_frame_duration(&doc, Some(&frame3_id), None, 150)
        .expect("duration");
    let denied =
        t.ui.delete_frame(&doc, Some(&frame3_id), None, false)
            .expect_err("confirm");
    assert_eq!(denied.code, "NEEDS_CONFIRMATION");
    t.ui.delete_frame(&doc, Some(&frame3_id), None, true)
        .expect("delete frame");
    let tag =
        t.ui.create_tag(
            &doc,
            &obj(vec![
                ("name", "idle".into()),
                ("start_frame_index", 0.into()),
                ("end_frame_index", 1.into()),
                ("direction", "forward".into()),
                ("repeat", 0.into()),
                ("color", "#4A90E2".into()),
            ]),
        )
        .expect("tag");
    let tag_id = s(&tag, "tag_id").to_string();
    t.ui.update_tag(&doc, &tag_id, &obj(vec![("repeat", 2.into())]))
        .expect("update tag");
    let timeline = t.ui.snapshot();
    assert_eq!(
        at(&timeline, "document.timeline.tags")
            .and_then(JsonValue::as_array)
            .unwrap()[0]
            .get("repeat")
            .and_then(JsonValue::as_i64),
        Some(2)
    );
    // Select frame 0 and 1, playback controls.
    t.ui.select_frame(&doc, None, Some(1)).expect("select frame");
    t.ui.select_frame(&doc, None, Some(0)).expect("select frame");
    t.ui.playback_play(&doc).expect("play");
    t.clock.advance_ms(120);
    t.ui.poll().expect("poll playback");
    let pb = t.ui.snapshot();
    assert!(at(&pb, "document.playback").is_some_and(|p| !p.is_null()));
    t.ui.playback_pause(&doc).expect("pause");
    t.ui.playback_stop(&doc).expect("stop");
    t.ui.playback_set_speed(&doc, 2.0).expect("speed");
    t.ui.playback_set_mode(&doc, "loop").expect("mode");
    t.ui.delete_tag(&doc, &tag_id).expect("delete tag");

    // Palette: create reference palette on rgba doc, add/set/remove color, FG/BG.
    let palette =
        t.ui.create_palette(
            &doc,
            &obj(vec![
                ("name", "P8".into()),
                (
                    "entries",
                    JsonValue::Array(vec![
                        obj(vec![("hex", "#FF0000FF".into())]),
                        obj(vec![("hex", "#00FF00FF".into())]),
                    ]),
                ),
            ]),
        )
        .expect("palette");
    assert!(palette.get("palette_id").is_some());
    t.ui.add_palette_color(
        &doc,
        &obj(vec![
            ("color", obj(vec![("hex", "#0000FFFF".into())])),
            ("name", "blue".into()),
        ]),
    )
    .expect("add color");
    t.ui.set_palette_color(&doc, 1, "#FFFF00FF").expect("set color");
    t.ui.select_palette_color(&doc, 0, true).expect("fg palette");
    t.ui.set_color(&doc, false, "#11223344").expect("bg color");
    t.ui.swap_colors(&doc).expect("swap");
    let denied = t.ui.remove_palette_color(&doc, 2, false).expect_err("confirm");
    assert_eq!(denied.code, "NEEDS_CONFIRMATION");
    t.ui.remove_palette_color(&doc, 2, true).expect("remove color");
    let palette_snap = t.ui.snapshot();
    assert_eq!(
        at(&palette_snap, "document.palette.entries")
            .and_then(JsonValue::as_array)
            .map(|e| e.len()),
        Some(2)
    );

    // Selection commands via explicit selection creation through API then UI actions.
    let create_selection = t.ui.api(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 6.into()),
                    ("height", 6.into()),
                ]),
            ),
        ]),
    );
    assert!(create_selection.is_ok());
    t.ui.poll().expect("poll selection");
    let _ = t.ui.invert_selection(&doc).expect("invert");
    let _ = t.ui.clear_selection(&doc).expect("clear");
    let denied = t.ui.delete_selection_content(&doc, false).expect_err("confirm");
    assert_eq!(denied.code, "NEEDS_CONFIRMATION");
}

#[test]
fn workspace_save_open_export_and_close_flow() {
    let (mut t, ws) = test_ui_with_workspace();
    let doc = create_doc(&mut t.ui, 32, 32, "rgba");
    t.ui.set_color(&doc, true, "#FF8800FF").expect("fg");
    t.ui.select_tool("filled_rectangle").expect("tool");
    t.ui.render_canvas(&obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", 2.0.into()),
        ("pan_x", 0.0.into()),
        ("pan_y", 0.0.into()),
        ("viewport_width", 128.into()),
        ("viewport_height", 128.into()),
    ]))
    .expect("canvas");
    t.ui.pointer_down(&doc, 8.0, 8.0, &JsonValue::empty_object())
        .expect("down");
    t.ui.pointer_move(&doc, 40.0, 40.0, &JsonValue::empty_object())
        .expect("move");
    t.ui.pointer_up(&doc, 40.0, 40.0, &JsonValue::empty_object())
        .expect("up");

    // Save and export to workspace files.
    let saved =
        t.ui.save_document(&doc, Some("projects/hero.pixora"), false)
            .expect("save");
    assert_eq!(s(&saved, "path"), "projects/hero.pixora");
    assert!(ws.exists("projects/hero.pixora"));
    // Saving again to the same bound source path is a legal self-overwrite.
    let saved_again =
        t.ui.save_document(&doc, Some("projects/hero.pixora"), false)
            .expect("self-overwrite save");
    assert_eq!(s(&saved_again, "path"), "projects/hero.pixora");
    // Save, export, then modify the original and verify close requires discard.
    let exported =
        t.ui.export_document(
            &doc,
            "export_png",
            &obj(vec![("path", "exports/hero.png".into())]),
        )
        .expect("export png");
    assert_eq!(s(&exported, "output.kind"), "file");
    assert_eq!(s(&exported, "output.path"), "exports/hero.png");
    assert!(ws.exists("exports/hero.png"));
    let gif =
        t.ui.export_document(&doc, "export_gif", &JsonValue::empty_object())
            .expect("export gif artifact");
    assert_eq!(s(&gif, "output.kind"), "artifact");
    let preview =
        t.ui.export_preview(&doc, &obj(vec![("target", "frame".into()), ("scale", 2.into())]))
            .expect("export preview");
    assert!(s(&preview, "preview_png_base64").starts_with("iVBOR"));
    assert!(at(&preview, "data.preview.bytes_base64").is_none());

    // Touch the document after saving so closing without discard fails.
    t.ui.api(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("hex", "#112233FF".into())])),
        ]),
    )
    .expect("modify after save");
    t.ui.poll().expect("poll modification");
    let err =
        t.ui.close_document(&doc, false, false)
            .expect_err("unsaved changes");
    assert_eq!(err.code, "UNSAVED_CHANGES");
    assert_eq!(t.ui.state().tabs.len(), 1);
    t.ui.close_document(&doc, false, true).expect("discard close");
    assert!(t.ui.state().tabs.is_empty());

    // Open the saved file as a fresh tab and close it cleanly.
    let opened =
        t.ui.open_document(&obj(vec![("path", "projects/hero.pixora".into())]))
            .expect("open saved");
    assert_ne!(opened, doc);
    assert_eq!(t.ui.state().tabs.len(), 1);
    assert_eq!(s(&t.ui.snapshot(), "active_document_id"), opened);
    t.ui.close_document(&opened, false, false)
        .expect("close clean opened doc");
    assert!(t.ui.state().tabs.is_empty());

    // Workspace file browser: lists saved PNG/Pixora files and rejects traversal.
    let files = t.ui.list_workspace_entries(None, "").expect("list files");
    let entries = files.get("entries").and_then(JsonValue::as_array).unwrap();
    assert!(entries
        .iter()
        .any(|e| s(e, "path") == "exports" && b(e, "is_dir")));
    assert!(entries
        .iter()
        .any(|e| s(e, "path") == "projects" && b(e, "is_dir")));
    let exports =
        t.ui.list_workspace_entries(None, "exports")
            .expect("list exports");
    assert!(exports
        .get("entries")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .any(|e| s(e, "path") == "exports/hero.png"));
    let projects =
        t.ui.list_workspace_entries(None, "projects")
            .expect("list projects");
    assert!(projects
        .get("entries")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .any(|e| s(e, "path") == "projects/hero.pixora"));
    let escape =
        t.ui.list_workspace_entries(None, "../")
            .expect_err("traversal rejected");
    assert_eq!(escape.code, "PATH_NOT_ALLOWED");
}

#[test]
fn save_as_targets_specific_root_and_ctrl_s_remembers_it() {
    let mut t = test_ui();
    let ws_a = pixora_testkit::TempWorkspace::new("p8-save-root-a");
    let ws_b = pixora_testkit::TempWorkspace::new("p8-save-root-b");
    let root_a =
        t.ui.add_workspace_root(&ws_a.root().to_string_lossy(), Some("Root A"), true)
            .expect("root a");
    let root_b =
        t.ui.add_workspace_root(&ws_b.root().to_string_lossy(), Some("Root B"), true)
            .expect("root b");
    let root_a_id = s(&root_a, "root_id").to_string();
    let root_b_id = s(&root_b, "root_id").to_string();
    let doc = create_doc(&mut t.ui, 8, 8, "rgba");
    t.ui.api(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("hex", "#FF0000FF".into())])),
        ]),
    )
    .expect("draw pixel");
    t.ui.poll().expect("poll");

    // Save As into the second root, not the primary/first one.
    let saved =
        t.ui.save_document_in_root(&doc, Some("art/hero.pixora"), false, Some(&root_b_id))
            .expect("save as root b");
    assert_eq!(s(&saved, "path"), "art/hero.pixora");
    assert!(ws_b.exists("art/hero.pixora"));
    assert!(!ws_a.exists("art/hero.pixora"));
    assert_eq!(
        at(&t.ui.snapshot(), "document.source_root_id").and_then(JsonValue::as_str),
        Some(root_b_id.as_str())
    );

    // A later plain Save (Ctrl+S, no explicit root/path) reuses that root.
    t.ui.api(
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", obj(vec![("hex", "#00FF00FF".into())])),
        ]),
    )
    .expect("draw pixel 2");
    t.ui.poll().expect("poll 2");
    let resaved = t.ui.save_document(&doc, None, false).expect("resave");
    assert_eq!(s(&resaved, "path"), "art/hero.pixora");
    assert!(ws_b.exists("art/hero.pixora"));
    assert!(!ws_a.exists("art/hero.pixora"));

    // Switching back to the first root remembers that root as well.
    t.ui.save_document_in_root(&doc, Some("copy.pixora"), false, Some(&root_a_id))
        .expect("save root a");
    assert!(ws_a.exists("copy.pixora"));
    assert_eq!(
        at(&t.ui.snapshot(), "document.source_root_id").and_then(JsonValue::as_str),
        Some(root_a_id.as_str())
    );
}

#[test]
fn dialogs_settings_roots_and_recovery_are_wired() {
    let mut t = test_ui();
    t.ui.open_dialog("export", obj(vec![("format", "png".into())]))
        .expect("open export dialog");
    assert_eq!(
        t.ui.state().dialog.as_ref().map(|d| d.kind.as_str()),
        Some("export")
    );
    t.ui.close_dialog();
    assert!(t.ui.state().dialog.is_none());
    let bad =
        t.ui.open_dialog("bogus", JsonValue::empty_object())
            .expect_err("bad dialog");
    assert_eq!(bad.code, "INVALID_ARGUMENT");

    let ws = pixora_testkit::TempWorkspace::new("p8-roots");
    let added =
        t.ui.add_workspace_root(&ws.root().to_string_lossy(), Some("Root A"), true)
            .expect("add root");
    assert_eq!(s(&added, "root_id"), "root_1");
    assert_eq!(s(&added, "display_name"), "Root A");
    let ws2 = pixora_testkit::TempWorkspace::new("p8-roots-2");
    t.ui.add_workspace_root(&ws2.root().to_string_lossy(), Some("Root B"), false)
        .expect("add root 2");
    assert_eq!(t.ui.state().settings.workspace_roots.len(), 2);
    t.ui.remove_workspace_root("root_1").expect("remove root 1");
    assert_eq!(t.ui.state().settings.workspace_roots.len(), 1);
    // Missing directories are rejected without leaking absolute paths into toasts.
    let err =
        t.ui.add_workspace_root("Z:\\definitely\\missing\\p8", None, true)
            .expect_err("missing root");
    assert_eq!(err.code, "PATH_NOT_ALLOWED");
    // Recovery dialog is empty in v1.0 (no on-disk recovery journal).
    assert_eq!(t.ui.recovery_entries().as_array().map(|a| a.len()), Some(0));
    let snap = t.ui.snapshot();
    assert_eq!(s(&snap, "settings.workspace_roots.0.root_id"), "root_2");
}
