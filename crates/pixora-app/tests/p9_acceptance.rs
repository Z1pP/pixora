//! P9 acceptance tests covering key end-to-end scenarios from
//! `19_TESTING_ARCHITECTURE.md` §8 (S01, S02, S06, S22, S25, S26) through the
//! public Application API. Other scenarios are mapped to existing suites in
//! `Documentation/Implementation/P9_ACCEPTANCE_MATRIX.md`.

mod common;

use common::*;
use pixora_app::{CallOptions, OriginMeta, PixoraApp, TransactionId};
use pixora_core::util::JsonValue;
use pixora_testkit::TempWorkspace;

fn preview_png(app: &mut PixoraApp, doc: &str, principal: &pixora_app::Principal) -> Vec<u8> {
    let result = call(
        app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.into()),
            ("target", "document".into()),
            ("scale", 1.into()),
        ]),
        principal,
    );
    let data = assert_ok(&result);
    pixora_app::base64_decode(s(data, "preview.bytes_base64")).expect("preview PNG base64")
}

fn pixel_hex(app: &mut PixoraApp, doc: &str, x: i64, y: i64, principal: &pixora_app::Principal) -> String {
    let result = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        principal,
    );
    s(assert_ok(&result), "pixel.color.hex").to_string()
}

fn pixel_alpha(app: &mut PixoraApp, doc: &str, x: i64, y: i64, principal: &pixora_app::Principal) -> i64 {
    let result = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        principal,
    );
    n(assert_ok(&result), "pixel.alpha")
}

#[test]
fn s01_create_draw_history_save_reopen_matches() {
    let ws = TempWorkspace::new("p9-s01");
    let mut t = test_app();
    t.app.set_workspace_root(ws.root()).expect("root");
    let ui_p = ui();
    let (doc, layer, _frame) = create_rgba(&mut t.app, 16, 16);

    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    let layer2 = s(
        assert_ok(&call(
            &mut t.app,
            "create_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "Detail".into()),
            ]),
            &ui_p,
        )),
        "layer_id",
    )
    .to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("from", point(0, 12)),
            ("to", point(10, 12)),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    // Undo then redo the line on the detail layer; composite preview shows it.
    let with_line = preview_png(&mut t.app, &doc, &ui_p);
    let with_line_image = pixora_testkit::RgbaImage::decode_png(&with_line).expect("PNG");
    assert_eq!(with_line_image.get_pixel(5, 12), Some([0, 255, 0, 255]));
    assert_eq!(with_line_image.get_pixel(2, 2), Some([255, 0, 0, 255]));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let undone = preview_png(&mut t.app, &doc, &ui_p);
    let undone_image = pixora_testkit::RgbaImage::decode_png(&undone).expect("PNG");
    assert_eq!(undone_image.get_pixel(5, 12), Some([0, 0, 0, 0]));
    assert_eq!(undone_image.get_pixel(2, 2), Some([255, 0, 0, 255]));
    assert_ok(&call(
        &mut t.app,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let before_save = preview_png(&mut t.app, &doc, &ui_p);
    assert_eq!(before_save, with_line);

    let saved = call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "s01/hero.pixora".into()),
        ]),
        &ui_p,
    );
    assert_ok(&saved);
    assert_ok(&call(
        &mut t.app,
        "close_document",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let opened = assert_ok(&call(
        &mut t.app,
        "open_document",
        obj(vec![("path", "s01/hero.pixora".into())]),
        &ui_p,
    ))
    .clone();
    let reopened = s(&opened, "document_id").to_string();
    assert_ne!(reopened, doc);
    assert_eq!(n(&opened, "revision"), 1);
    assert!(!b(&opened, "already_open"));
    let after_reopen = preview_png(&mut t.app, &reopened, &ui_p);
    assert_eq!(before_save, after_reopen, "render matches across save/reopen");
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", reopened.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&info, "saved.is_modified"));
    assert_eq!(n(&info, "counts.layers"), 2);
    let history = assert_ok(&call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", reopened.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&history, "state.can_undo"), "fresh history after reopen");
    assert!(!b(&history, "state.can_redo"));
    let reopened_image = pixora_testkit::RgbaImage::decode_png(&after_reopen).expect("PNG");
    assert_eq!(reopened_image.get_pixel(2, 2), Some([255, 0, 0, 255]));
    assert_eq!(reopened_image.get_pixel(5, 12), Some([0, 255, 0, 255]));
}

#[test]
fn s02_ai_task_many_ops_one_revision_one_undo_with_staged_preview() {
    let mut t = test_app();
    let ui_p = ui();
    let mcp_p = mcp();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 32, 32);
    let committed_before = preview_png(&mut t.app, &doc, &ui_p);

    let mut mcp_options = CallOptions::new(mcp_p.clone());
    mcp_options.origin = OriginMeta {
        agent: Some("agent-s02".into()),
        task_id: Some("task-s02".into()),
        correlation_id: Some("s02".into()),
    };
    let begin = call_opts(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "agent batch 60 ops".into()),
        ]),
        &mcp_options,
    );
    let begin = assert_ok(&begin).clone();
    let tx_id = s(&begin, "transaction_id").to_string();
    let base_revision = n(&begin, "base_revision");
    let mut tx_options = mcp_options.clone();
    tx_options.transaction_id = Some(TransactionId::parse(&tx_id).expect("tx id"));

    // 60 staged pixel operations + layer/rectangle/frame/tag operations.
    for index in 0..60i64 {
        let x = index % 10;
        let y = index / 10;
        let hex = if index % 2 == 0 { "#FF0000" } else { "#0000FF" };
        assert_ok(&call_opts(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color(hex)),
            ]),
            &tx_options,
        ));
    }
    let batch_layer = s(
        assert_ok(&call_opts(
            &mut t.app,
            "create_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "Batch Layer".into()),
            ]),
            &tx_options,
        )),
        "layer_id",
    )
    .to_string();
    assert_ok(&call_opts(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", batch_layer.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 12.into()),
                    ("y", 12.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#00FF00")),
        ]),
        &tx_options,
    ));
    let frame2 = s(
        assert_ok(&call_opts(
            &mut t.app,
            "create_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("at_index", 1.into()),
                ("duration_ms", 90.into()),
            ]),
            &tx_options,
        )),
        "frame_id",
    )
    .to_string();
    assert_ok(&call_opts(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
            ("duration_ms", 80.into()),
        ]),
        &tx_options,
    ));
    assert_ok(&call_opts(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "agent-tag".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
            ("direction", "forward".into()),
            ("repeat", 0.into()),
        ]),
        &tx_options,
    ));

    // Readers still see the committed revision; the owner sees staged state.
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&info, "revision"), base_revision);
    assert_eq!(preview_png(&mut t.app, &doc, &ui_p), committed_before);
    let staged = assert_ok(&call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("scale", 1.into()),
        ]),
        &tx_options,
    ))
    .clone();
    assert!(b(&staged, "staged"));
    assert_ne!(
        s(&staged, "preview.bytes_base64"),
        pixora_app::base64_encode(&committed_before),
        "staged preview reflects uncommitted work"
    );

    let commit = assert_ok(&call_opts(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx_id.clone().into())]),
        &mcp_options,
    ))
    .clone();
    assert!(b(&commit, "committed"));
    assert_eq!(
        n(&commit, "revision"),
        base_revision + 1,
        "one revision for the whole AI task"
    );
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&info, "counts.layers"), 2);
    assert_eq!(n(&info, "counts.frames"), 2);
    assert_eq!(n(&info, "counts.tags"), 1);
    let history = assert_ok(&call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let entries = history.get("entries").and_then(JsonValue::as_array).unwrap();
    assert_eq!(entries.len(), 1, "one undo entry for the AI transaction");
    assert_eq!(s(&entries[0], "origin.kind"), "mcp");
    assert_eq!(s(&entries[0], "origin.agent"), "agent-s02");
    assert_eq!(s(&entries[0], "origin.task_id"), "task-s02");
    assert!(n(&entries[0], "change_count") >= 4);
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0, &ui_p), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 0, &ui_p), "#0000FF");

    // Undo removes the whole task in one step.
    let undo = assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&undo, "revision"), base_revision + 2);
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&info, "counts.layers"), 1);
    assert_eq!(n(&info, "counts.frames"), 1);
    assert_eq!(n(&info, "counts.tags"), 0);
    assert_eq!(pixel_alpha(&mut t.app, &doc, 0, 0, &ui_p), 0);
}

#[test]
fn s06_saved_state_tracks_edit_undo_selection_and_saved_revision() {
    let ws = TempWorkspace::new("p9-s06");
    let mut t = test_app();
    t.app.set_workspace_root(ws.root()).expect("root");
    let ui_p = ui();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 12, 12);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    let saved = assert_ok(&call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "s06.pixora".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let saved_revision = n(&saved, "saved_revision");
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&info, "saved.is_modified"));
    assert_eq!(n(&info, "saved.saved_revision"), saved_revision);

    // Edit -> modified; undo back to saved baseline -> clean.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&info, "saved.is_modified"));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&info, "saved.is_modified"), "undo back to saved");

    // Selection-only change does not mark the document modified.
    assert_ok(&call(
        &mut t.app,
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(
        !b(&info, "saved.is_modified"),
        "selection-only is not a file modification"
    );
    assert_eq!(n(&info, "saved.saved_revision"), saved_revision);

    // Edit again inside the 3x3 selection -> modified; undo -> clean again.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&info, "saved.is_modified"));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&info, "saved.is_modified"));
    assert_eq!(n(&info, "saved.saved_revision"), saved_revision);
    assert_eq!(
        n(&info, "selection.bounds.width"),
        3,
        "selection survived the undo"
    );
}

#[test]
fn s22_transaction_isolation_reader_owner_and_foreign_preview() {
    let mut t = test_app();
    let ui_p = ui();
    let mcp_p = mcp();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let mcp_options = CallOptions::new(mcp_p.clone());
    let begin = assert_ok(&call_opts(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "isolation".into()),
        ]),
        &mcp_options,
    ))
    .clone();
    let tx_id = s(&begin, "transaction_id").to_string();
    let tx_options =
        CallOptions::new(mcp_p.clone()).with_transaction(TransactionId::parse(&tx_id).expect("tx id"));
    assert_ok(&call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#123456")),
        ]),
        &tx_options,
    ));
    // Reader (UI) sees only the committed revision.
    assert_eq!(pixel_alpha(&mut t.app, &doc, 3, 3, &ui_p), 0);
    let committed = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("scale", 1.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&committed, "staged"));
    // Owner sees read-your-writes via the transaction id.
    let owner_pixel = assert_ok(&call_opts(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
        ]),
        &tx_options,
    ))
    .clone();
    assert_eq!(s(&owner_pixel, "pixel.color.hex"), "#123456");
    let staged = assert_ok(&call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("scale", 1.into()),
        ]),
        &tx_options,
    ))
    .clone();
    assert!(b(&staged, "staged"));
    // Foreign principal using the transaction id is rejected.
    let foreign = call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("scale", 1.into()),
        ]),
        &CallOptions::new(ui_p.clone()).with_transaction(TransactionId::parse(&tx_id).unwrap()),
    );
    assert_err(&foreign, "TRANSACTION_NOT_OWNER");
    assert_ok(&call_opts(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx_id.into())]),
        &mcp_options,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 3, 3, &ui_p), "#123456");
}

#[test]
fn s25_history_pagination_branching_explicit_redo_and_stale_cursor() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let mut entry_ids = Vec::new();
    for (index, hex) in ["#FF0000", "#00FF00", "#0000FF"].iter().enumerate() {
        let result = assert_ok(&call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 1.into()),
                ("y", 1.into()),
                ("color", color(hex)),
            ]),
            &ui_p,
        ))
        .clone();
        entry_ids.push(s(&result, "undo_entry_id").to_string());
        let _ = index;
    }
    let page1 = assert_ok(&call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", doc.clone().into()), ("limit", 2.into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        page1.get("entries").and_then(JsonValue::as_array).unwrap().len(),
        2
    );
    let cursor = s(&page1, "next_cursor").to_string();
    let page2 = assert_ok(&call(
        &mut t.app,
        "get_history",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("limit", 2.into()),
            ("cursor", cursor.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        page2.get("entries").and_then(JsonValue::as_array).unwrap().len(),
        1
    );
    assert_eq!(s(&page2, "entries.0.id"), entry_ids[0]);

    // Undo twice -> current entry is the first pixel; a new edit branches.
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, &ui_p), "#FF0000");
    // The old cursor is stale after the current entry moved.
    let stale = call(
        &mut t.app,
        "get_history",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("limit", 2.into()),
            ("cursor", cursor.into()),
        ]),
        &ui_p,
    );
    assert_err(&stale, "CONFLICT");
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FFFF00")),
        ]),
        &ui_p,
    ));
    let branch = assert_ok(&call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        branch.get("entries").and_then(JsonValue::as_array).unwrap().len(),
        2
    );
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 2, &ui_p), "#FFFF00");
    // Undo the branch edit (current = first pixel) and walk the preferred
    // redo chain by explicit direct-child ids: green entry, then blue entry.
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    assert_eq!(pixel_alpha(&mut t.app, &doc, 2, 2, &ui_p), 0);
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, &ui_p), "#FF0000");
    assert_ok(&call(
        &mut t.app,
        "redo",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("entry_id", entry_ids[1].clone().into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, &ui_p), "#00FF00");
    assert_ok(&call(
        &mut t.app,
        "redo",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("entry_id", entry_ids[2].clone().into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, &ui_p), "#0000FF");
    assert_eq!(pixel_alpha(&mut t.app, &doc, 2, 2, &ui_p), 0);
}

#[test]
fn s26_frame_deletion_updates_tags_undo_restores_and_last_frame_is_protected() {
    let ui_p = ui();
    let mut t = test_app();
    let (doc, _layer, frame1) = create_rgba(&mut t.app, 8, 8);
    let mut frame_ids = vec![frame1];
    for index in 1..3i64 {
        let created = assert_ok(&call(
            &mut t.app,
            "create_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("at_index", index.into()),
                ("duration_ms", 100.into()),
            ]),
            &ui_p,
        ))
        .clone();
        frame_ids.push(s(&created, "frame_id").to_string());
    }
    let tag = assert_ok(&call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "full".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 2.into()),
            ("direction", "forward".into()),
            ("repeat", 0.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let tag_id = s(&tag, "tag_id").to_string();
    // Deleting the middle frame narrows the tag range.
    let deleted = assert_ok(&call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&deleted, "revision"), 5);
    let timeline = assert_ok(&call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        timeline
            .get("frames")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        2
    );
    let tags = timeline.get("tags").and_then(JsonValue::as_array).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(s(&tags[0], "tag_id"), tag_id);
    assert_eq!(n(&tags[0], "end_frame_index"), 1);
    // Undo restores the deleted frame and the original tag range.
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let timeline = assert_ok(&call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        timeline
            .get("frames")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        3
    );
    let tags = timeline.get("tags").and_then(JsonValue::as_array).unwrap();
    assert_eq!(n(&tags[0], "end_frame_index"), 2);
    // Deleting the tag does not touch frames; deleting down to the last frame is blocked.
    assert_ok(&call(
        &mut t.app,
        "delete_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag_id.into()),
        ]),
        &ui_p,
    ));
    for frame_id in [frame_ids[2].clone(), frame_ids[1].clone()] {
        assert_ok(&call(
            &mut t.app,
            "delete_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("frame_id", frame_id.into()),
                ("confirm", true.into()),
            ]),
            &ui_p,
        ));
    }
    let last = call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[0].clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    );
    assert_err(&last, "LAST_FRAME");
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&info, "counts.frames"), 1);
}
