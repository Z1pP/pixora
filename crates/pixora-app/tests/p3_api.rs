//! P3 integration tests: headless Application API scenarios, transactions,
//! leases, idempotency, apply_operations, previews, queries, events and tasks.

mod common;

use common::*;
use pixora_app::{base64_decode, CallOptions, PixoraApp};
use pixora_core::util::JsonValue;

fn pixel_hex(
    app: &mut PixoraApp,
    doc: &str,
    x: i64,
    y: i64,
    layer: Option<&str>,
    frame: Option<&str>,
) -> String {
    let mut params = obj(vec![
        ("document_id", doc.into()),
        ("x", x.into()),
        ("y", y.into()),
    ]);
    if let Some(layer) = layer {
        params.insert("layer_id", layer.to_string());
    }
    if let Some(frame) = frame {
        params.insert("frame_id", frame.to_string());
    }
    let result = call(app, "get_pixel", params, &ui());
    let data = assert_ok(&result);
    let empty = b(data, "pixel.empty");
    if empty {
        "#00000000".to_string()
    } else {
        s(data, "pixel.color.hex").to_string()
    }
}

#[test]
fn headless_scenario_draw_frames_tags_preview_undo_redo() {
    let mut t = test_app();
    let created = call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
            ("name", "Demo".into()),
            ("duration_ms", 120.into()),
        ]),
        &ui(),
    );
    let data = assert_ok(&created).clone();
    let doc = s(&data, "document_id").to_string();
    let layer1 = s(&data, "layer_id").to_string();
    let frame1 = s(&data, "frame_id").to_string();
    assert_eq!(n(&data, "revision"), 1);
    assert_eq!(s(&data, "color_mode"), "rgba");
    assert!(s(&data, "context_id").starts_with("ctx_"));

    // Draw a filled rectangle.
    let res = call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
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
        &ui(),
    );
    let data = assert_ok(&res);
    assert_eq!(n(data, "revision"), 2);
    assert!(!b(data, "no_change"));
    assert_eq!(n(data, "changed.pixels_changed"), 16);
    assert!(s(data, "undo_entry_id").starts_with("undo_"));
    assert_eq!(s(data, "color_used.hex"), "#FF0000");

    // Line with clipping.
    let res = call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from", point(0, 15)),
            ("to", point(15, 0)),
            ("color", color("#00FF00")),
        ]),
        &ui(),
    );
    let data = assert_ok(&res);
    assert_eq!(n(data, "revision"), 3);
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 15, None, None), "#00FF00");

    // Second layer + pixel.
    let created_layer = call(
        &mut t.app,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
        &ui(),
    );
    let layer_data = assert_ok(&created_layer).clone();
    let layer2 = s(&layer_data, "layer_id").to_string();
    assert_eq!(n(&layer_data, "order"), 1);
    assert_eq!(n(&layer_data, "revision"), 4);
    let res = call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("x", 10.into()),
            ("y", 2.into()),
            ("color", color("#0000FF")),
        ]),
        &ui(),
    );
    assert_eq!(n(assert_ok(&res), "revision"), 5);
    let res = call(
        &mut t.app,
        "set_layer_opacity",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("opacity", 128.into()),
        ]),
        &ui(),
    );
    assert_eq!(n(assert_ok(&res), "revision"), 6);

    // Second frame.
    let res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 120.into()),
        ]),
        &ui(),
    );
    let frame_data = assert_ok(&res).clone();
    let frame2 = s(&frame_data, "frame_id").to_string();
    assert_eq!(n(&frame_data, "index"), 1);
    assert_eq!(n(&frame_data, "revision"), 7);
    let res = call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", frame2.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FFFF00")),
        ]),
        &ui(),
    );
    assert_eq!(n(assert_ok(&res), "revision"), 8);

    // Duplicate frame 2 (copy) and durations.
    let res = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame2.clone().into())])),
            ("mode", "copy".into()),
        ]),
        &ui(),
    );
    let dup = assert_ok(&res).clone();
    assert_eq!(n(&dup, "index"), 2);
    assert_eq!(n(&dup, "copied_cels"), 1);
    assert_eq!(n(&dup, "linked_cels"), 0);
    assert_eq!(n(&dup, "revision"), 9);
    let frame3 = s(&dup, "frame_id").to_string();
    let res = call(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("duration_ms", 80.into()),
        ]),
        &ui(),
    );
    let dur = assert_ok(&res).clone();
    assert_eq!(n(&dur, "revision"), 10);
    assert_eq!(n(&dur, "animation.frame_count"), 3);
    assert_eq!(n(&dur, "animation.total_duration_ms"), 320);

    // Tag + timeline + animation info.
    let res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "walk".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
            ("color", "#FF8800".into()),
        ]),
        &ui(),
    );
    let tag = assert_ok(&res).clone();
    assert_eq!(n(&tag, "revision"), 11);
    assert_eq!(n(&tag, "tag.start_frame_index"), 0);
    assert_eq!(n(&tag, "tag.end_frame_index"), 1);
    assert_eq!(s(&tag, "tag.direction"), "forward");
    let timeline = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    let tl = assert_ok(&timeline).clone();
    assert_eq!(tl.get("frames").and_then(JsonValue::as_array).unwrap().len(), 3);
    assert_eq!(tl.get("tags").and_then(JsonValue::as_array).unwrap().len(), 1);
    assert_eq!(n(&tl, "frames.0.start_ms"), 0);
    assert_eq!(n(&tl, "frames.1.start_ms"), 80);
    assert_eq!(n(&tl, "frames.2.start_ms"), 200);
    let info = call(
        &mut t.app,
        "get_animation_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", s(&tag, "tag_id").into()),
        ]),
        &ui(),
    );
    let ai = assert_ok(&info).clone();
    assert_eq!(n(&ai, "frame_count"), 3);
    assert_eq!(n(&ai, "total_duration_ms"), 320);
    assert_eq!(n(&ai, "tags.0.frame_count"), 2);
    assert_eq!(n(&ai, "tags.0.duration_ms"), 200);
    assert_eq!(
        ai.get("tag")
            .and_then(|v| v.get("frame_ids"))
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        2
    );

    // Previews (deterministic PNG, scale + checker background).
    let preview_params = obj(vec![
        ("document_id", doc.clone().into()),
        ("target", "frame".into()),
        ("frame_id", frame1.clone().into()),
        ("scale", 2.into()),
        ("background", "checker".into()),
    ]);
    let p1 = call(&mut t.app, "get_document_preview", preview_params.clone(), &ui());
    let p1 = assert_ok(&p1).clone();
    let p2 = call(&mut t.app, "get_document_preview", preview_params, &ui());
    let p2 = assert_ok(&p2).clone();
    assert_eq!(n(&p1, "width"), 32);
    assert_eq!(n(&p1, "height"), 32);
    assert_eq!(n(&p1, "source_size.width"), 16);
    assert_eq!(p1.get("effective_scale").and_then(JsonValue::as_f64), Some(2.0));
    assert!(!b(&p1, "truncated"));
    assert_eq!(s(&p1, "preview.media_type"), "image/png");
    assert_eq!(s(&p1, "preview.bytes_base64"), s(&p2, "preview.bytes_base64"));
    let bytes = base64_decode(s(&p1, "preview.bytes_base64")).expect("valid base64");
    assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    // Checker background + PNG chunk sanity.
    assert!(!b(&p1, "staged"));
    assert!(s(&p1, "artifact_id").starts_with("art_"));

    // Compose + sample color.
    let res = call(
        &mut t.app,
        "sample_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("frame_id", frame1.clone().into()),
        ]),
        &ui(),
    );
    let sampled = assert_ok(&res).clone();
    assert_eq!(s(&sampled, "picked.color.hex"), "#FF0000");
    assert_eq!(s(&sampled, "picked.source"), "composite");

    // Undo/redo (tag creation is the last entry).
    let undo = call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    let undo_data = assert_ok(&undo).clone();
    assert_eq!(n(&undo_data, "revision"), 12);
    assert_eq!(s(&undo_data, "direction"), "undo");
    assert!(b(&undo_data, "can_redo"));
    let tl = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    assert_eq!(
        assert_ok(&tl)
            .get("tags")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        0
    );
    let redo = call(
        &mut t.app,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    assert_eq!(n(assert_ok(&redo), "revision"), 13);
    let tl = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    assert_eq!(
        assert_ok(&tl)
            .get("tags")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        1
    );

    // Frames are stable ids even after undo/redo.
    let info = call(
        &mut t.app,
        "get_frame_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame3.clone().into()),
        ]),
        &ui(),
    );
    let fi = assert_ok(&info).clone();
    assert_eq!(n(&fi, "frame.index"), 2);
    assert_eq!(s(&fi, "cels.0.layer_id"), layer1);
}

#[test]
fn transactions_lease_ttl_idempotency_and_revoke() {
    let mut t = test_app();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let ui_p = ui();
    let mcp_p = mcp();

    // Begin explicit transaction as MCP.
    let begin = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "agent stroke".into()),
        ]),
        &mcp_p,
    );
    let begin_data = assert_ok(&begin).clone();
    let tx = s(&begin_data, "transaction_id").to_string();
    assert!(tx.starts_with("tx_"));
    assert_eq!(n(&begin_data, "base_revision"), 1);
    assert_eq!(n(&begin_data, "expires_at"), 1_700_000_000_000 + 5_000);

    // A second writer is blocked with a retryable WRITE_LEASE_HELD.
    let blocked = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let err = assert_err(&blocked, "WRITE_LEASE_HELD");
    assert!(b(err, "retryable"));
    assert_eq!(s(err, "details.holder.transaction_id"), tx);

    // Staged draw: visible to the owner via transaction_id, invisible to others.
    let opts_tx = CallOptions::new(mcp_p.clone())
        .with_transaction(pixora_core::util::TransactionId::parse(&tx).unwrap());
    let staged = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 4.into()),
            ("color", color("#112233")),
        ]),
        &opts_tx,
    );
    let staged_data = assert_ok(&staged).clone();
    assert_eq!(n(&staged_data, "revision"), 1);
    assert_eq!(staged_data.get("undo_entry_id"), Some(&JsonValue::Null));
    let staged_pixel = call_opts(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 4.into()),
        ]),
        &opts_tx,
    );
    let sp = assert_ok(&staged_pixel).clone();
    assert!(!b(&sp, "pixel.empty"));
    assert_eq!(s(&sp, "pixel.color.hex"), "#112233");
    let committed_pixel = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 4.into()),
        ]),
        &ui_p,
    );
    assert!(b(assert_ok(&committed_pixel), "pixel.empty"));

    // Auto-write while an explicit transaction is active.
    let own_auto = call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FFFFFF")),
        ]),
        &mcp_p,
    );
    assert_err(&own_auto, "TRANSACTION_ACTIVE");
    let foreign_auto = call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    );
    assert_eq!(
        assert_err(&foreign_auto, "WRITE_LEASE_HELD")
            .get("retryable")
            .and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_err(
        &call(
            &mut t.app,
            "undo",
            obj(vec![("document_id", doc.clone().into())]),
            &mcp_p,
        ),
        "TRANSACTION_ACTIVE",
    );
    assert_err(
        &call(
            &mut t.app,
            "undo",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        ),
        "WRITE_LEASE_HELD",
    );
    // Foreign principal cannot stage into someone else's transaction.
    let foreign_stage = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FFFFFF")),
        ]),
        &CallOptions::new(ui_p.clone())
            .with_transaction(pixora_core::util::TransactionId::parse(&tx).unwrap()),
    );
    assert_err(&foreign_stage, "TRANSACTION_NOT_OWNER");

    // Staged preview is owner-only and differs from the committed preview.
    let preview_committed = call(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let preview_committed = assert_ok(&preview_committed).clone();
    let preview_staged = call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", doc.clone().into())]),
        &opts_tx,
    );
    let preview_staged = assert_ok(&preview_staged).clone();
    assert!(b(&preview_staged, "staged"));
    assert_ne!(
        s(&preview_committed, "preview.bytes_base64"),
        s(&preview_staged, "preview.bytes_base64")
    );
    let foreign_preview = call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", doc.clone().into())]),
        &CallOptions::new(ui_p.clone())
            .with_transaction(pixora_core::util::TransactionId::parse(&tx).unwrap()),
    );
    assert_err(&foreign_preview, "TRANSACTION_NOT_OWNER");

    // Commit with expected revision -> one revision, one undo entry.
    let commit = call_opts(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
        &CallOptions::new(mcp_p.clone()).with_expected_revision(1),
    );
    let commit_data = assert_ok(&commit).clone();
    assert_eq!(n(&commit_data, "revision"), 2);
    assert!(b(&commit_data, "committed"));
    assert!(!b(&commit_data, "no_change"));
    assert!(s(&commit_data, "undo_entry_id").starts_with("undo_"));
    assert_eq!(n(&commit_data, "summary.changes"), 1); // AddCel carries the content for a new cel

    // Idempotent commit replay returns the same result.
    let replay = call(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
        &mcp_p,
    );
    assert_eq!(assert_ok(&replay), &commit_data);
    // Rollback after commit -> CONFLICT.
    let rollback_after_commit = call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
        &mcp_p,
    );
    let err = assert_err(&rollback_after_commit, "CONFLICT");
    assert_eq!(s(err, "details.state"), "committed");
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), 2);

    // Undo / redo.
    let undo = call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    assert_eq!(n(assert_ok(&undo), "revision"), 3);
    let redo = call(
        &mut t.app,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    assert_eq!(n(assert_ok(&redo), "revision"), 4);

    // Idempotency keyed auto operation returns the stored envelope.
    let first_opts = CallOptions::new(mcp_p.clone()).with_idempotency_key("draw-once");
    let first = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
            ("color", color("#00FF00")),
        ]),
        &first_opts,
    );
    let first_data = assert_ok(&first).clone();
    assert_eq!(n(&first_data, "revision"), 5);
    let second = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
            ("color", color("#00FF00")),
        ]),
        &first_opts,
    );
    assert_eq!(first, second, "idempotent replay returns the stored envelope");
    // Same key with different params -> IDEMPOTENCY_CONFLICT.
    let conflict = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 3.into()),
            ("color", color("#00FF00")),
        ]),
        &first_opts,
    );
    assert_err(&conflict, "IDEMPOTENCY_CONFLICT");

    // Idempotent begin_transaction returns the same transaction.
    let begin_opts = CallOptions::new(mcp_p.clone()).with_idempotency_key("tx-once");
    let tx_a = assert_ok(&call_opts(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &begin_opts,
    ))
    .clone();
    let tx_b = assert_ok(&call_opts(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &begin_opts,
    ))
    .clone();
    assert_eq!(s(&tx_a, "transaction_id"), s(&tx_b, "transaction_id"));
    let tx2 = s(&tx_a, "transaction_id").to_string();
    let rolled = call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx2.clone().into())]),
        &mcp_p,
    );
    let rolled_data = assert_ok(&rolled).clone();
    assert!(b(&rolled_data, "rolled_back"));
    // Repeated rollback is an idempotent success.
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx2.clone().into())]),
        &mcp_p,
    ));
    // Commit after rollback is a conflict.
    let commit_after_rollback = call(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx2.clone().into())]),
        &mcp_p,
    );
    let err = assert_err(&commit_after_rollback, "CONFLICT");
    assert_eq!(s(err, "details.state"), "rolled_back");

    // expected_revision checks.
    let bad_begin = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("expected_revision", 99.into()),
        ]),
        &mcp_p,
    );
    let err = assert_err(&bad_begin, "REVISION_CONFLICT");
    assert!(b(err, "retryable"));
    assert_eq!(n(err, "details.current_revision"), 5);
    assert_err(
        &call_opts(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                ("color", color("#FFFFFF")),
            ]),
            &CallOptions::new(mcp_p.clone()).with_expected_revision(1),
        ),
        "REVISION_CONFLICT",
    );

    // TTL expiration frees the lease and reports TRANSACTION_EXPIRED.
    let begin_exp = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("ttl_ms", 1_000.into()),
        ]),
        &mcp_p,
    );
    let tx3 = s(assert_ok(&begin_exp), "transaction_id").to_string();
    t.clock.advance_ms(1_001);
    let expired = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &CallOptions::new(mcp_p.clone())
            .with_transaction(pixora_core::util::TransactionId::parse(&tx3).unwrap()),
    );
    assert_err(&expired, "TRANSACTION_EXPIRED");
    let status = call(
        &mut t.app,
        "get_transaction_status",
        obj(vec![("transaction_id", tx3.clone().into())]),
        &mcp_p,
    );
    assert_eq!(s(assert_ok(&status), "state"), "expired");
    // Commit expired -> TRANSACTION_EXPIRED.
    assert_err(
        &call(
            &mut t.app,
            "commit_transaction",
            obj(vec![("transaction_id", tx3.clone().into())]),
            &mcp_p,
        ),
        "TRANSACTION_EXPIRED",
    );

    // Takeover: MCP cannot revoke; UI can.
    let begin_rev = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    let tx4 = s(assert_ok(&begin_rev), "transaction_id").to_string();
    assert_err(
        &call(
            &mut t.app,
            "revoke_write_lease",
            obj(vec![("document_id", doc.clone().into())]),
            &mcp_p,
        ),
        "PERMISSION_DENIED",
    );
    let revoke = call(
        &mut t.app,
        "revoke_write_lease",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("reason", "user takeover".into()),
        ]),
        &ui_p,
    );
    let revoke_data = assert_ok(&revoke).clone();
    assert!(b(&revoke_data, "revoked"));
    assert_eq!(s(&revoke_data, "transaction_id"), tx4);
    let revoked_call = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &CallOptions::new(mcp_p.clone())
            .with_transaction(pixora_core::util::TransactionId::parse(&tx4).unwrap()),
    );
    assert_err(&revoked_call, "LEASE_REVOKED");
    // Lease is free again; a new transaction succeeds.
    let begin_after = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    let tx5 = s(assert_ok(&begin_after), "transaction_id").to_string();
    let renew = call(
        &mut t.app,
        "renew_transaction",
        obj(vec![
            ("transaction_id", tx5.clone().into()),
            ("ttl_ms", 2_000.into()),
        ]),
        &mcp_p,
    );
    assert_ok(&renew);
    let status = call(
        &mut t.app,
        "get_transaction_status",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let st = assert_ok(&status).clone();
    assert_eq!(s(&st, "state"), "open");
    assert!(st.get("staged").is_none(), "staged details are owner-only");
    let status_owner = call(
        &mut t.app,
        "get_transaction_status",
        obj(vec![("document_id", doc.clone().into())]),
        &mcp_p,
    );
    assert!(assert_ok(&status_owner).get("staged").is_some());
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx5.into())]),
        &mcp_p,
    ));

    // Scopes: read-only principal.
    let ro_draw = call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &read_only(),
    );
    assert_err(&ro_draw, "READ_ONLY_PRINCIPAL");
    assert_err(
        &call(
            &mut t.app,
            "create_document",
            obj(vec![("width", 4.into()), ("height", 4.into())]),
            &read_only(),
        ),
        "READ_ONLY_PRINCIPAL",
    );
    let ro_info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &read_only(),
    );
    assert_ok(&ro_info);
}

#[test]
fn apply_operations_atomic_partial_and_background() {
    let mut t = test_app();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let ui_p = ui();

    // Atomic plan success: one revision, one undo entry.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 0.into()),
                                ("y", 0.into()),
                                ("color", color("#FF0000")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 1.into()),
                                ("y", 0.into()),
                                ("color", color("#00FF00")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_rectangle".into()),
                        (
                            "params",
                            obj(vec![
                                (
                                    "rect",
                                    obj(vec![
                                        ("x", 4.into()),
                                        ("y", 4.into()),
                                        ("width", 2.into()),
                                        ("height", 2.into()),
                                    ]),
                                ),
                                ("filled", true.into()),
                                ("color", color("#0000FF")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let data = assert_ok(&res).clone();
    assert_eq!(n(&data, "revision"), 2);
    assert_eq!(n(&data, "completed"), 3);
    assert_eq!(n(&data, "failed_count"), 0);
    assert!(b(&data, "atomic"));
    assert!(s(&data, "undo_entry_id").starts_with("undo_"));
    assert_eq!(
        data.get("results").and_then(JsonValue::as_array).unwrap().len(),
        3
    );
    let history = call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    assert_eq!(
        assert_ok(&history)
            .get("entries")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 0, None, None), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 5, 5, None, None), "#0000FF");

    // Atomic plan failure: everything rolls back, details carry operation_index.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 2.into()),
                                ("y", 2.into()),
                                ("color", color("#FFFFFF")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 99.into()),
                                ("y", 0.into()),
                                ("color", color("#FFFFFF")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 3.into()),
                                ("y", 3.into()),
                                ("color", color("#FFFFFF")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let err = assert_err(&res, "OUT_OF_BOUNDS").clone();
    assert_eq!(n(&err, "operation_index"), 1);
    assert_eq!(n(&err, "completed_count"), 1);
    assert!(b(&err, "rolled_back"));
    assert_eq!(n(&err, "details.operation_index"), 1);
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), 2);
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 2, None, None), "#00000000");
    let history = call(
        &mut t.app,
        "get_history",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    assert_eq!(
        assert_ok(&history)
            .get("entries")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        1
    );

    // Forbidden nested operations and nested control parameters.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", JsonValue::array([obj(vec![("op", "undo".into())])])),
        ]),
        &ui_p,
    );
    let err = assert_err(&res, "UNSUPPORTED_OPERATION");
    assert_eq!(n(err, "operation_index"), 0);
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("document_id", doc.clone().into()),
                            ("x", 0.into()),
                            ("y", 0.into()),
                            ("color", color("#FFFFFF")),
                        ]),
                    ),
                ])]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&res, "INVALID_ARGUMENT");
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", JsonValue::Array(Vec::new())),
        ]),
        &ui_p,
    );
    assert_err(&res, "INVALID_ARGUMENT");

    // Non-atomic plan: partial results, per-op revisions, stop_on_error.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("atomic", false.into()),
            ("stop_on_error", false.into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 6.into()),
                                ("y", 0.into()),
                                ("color", color("#111111")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 99.into()),
                                ("y", 0.into()),
                                ("color", color("#111111")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 7.into()),
                                ("y", 0.into()),
                                ("color", color("#222222")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let data = assert_ok(&res).clone();
    assert!(!b(&data, "atomic"));
    assert_eq!(n(&data, "completed"), 2);
    assert_eq!(n(&data, "failed_count"), 1);
    assert_eq!(n(&data, "revision"), 4);
    let results = data.get("results").and_then(JsonValue::as_array).unwrap();
    assert_eq!(results.len(), 3);
    assert!(b(&results[0], "ok"));
    assert!(!b(&results[1], "ok"));
    assert_eq!(s(&results[1], "error.code"), "OUT_OF_BOUNDS");
    assert!(b(&results[2], "ok"));
    assert_eq!(pixel_hex(&mut t.app, &doc, 6, 0, None, None), "#111111");
    assert_eq!(pixel_hex(&mut t.app, &doc, 7, 0, None, None), "#222222");

    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("atomic", false.into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 0.into()),
                                ("y", 6.into()),
                                ("color", color("#333333")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 99.into()),
                                ("y", 0.into()),
                                ("color", color("#333333")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 1.into()),
                                ("y", 6.into()),
                                ("color", color("#333333")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let data = assert_ok(&res).clone();
    assert_eq!(n(&data, "completed"), 1);
    assert_eq!(n(&data, "failed_count"), 1);
    assert_eq!(
        data.get("results").and_then(JsonValue::as_array).unwrap().len(),
        2
    );
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 6, None, None), "#00000000");

    // atomic=false with an explicit transaction is invalid.
    let begin = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tx = s(assert_ok(&begin), "transaction_id").to_string();
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("atomic", false.into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 0.into()),
                            ("y", 0.into()),
                            ("color", color("#FFFFFF")),
                        ]),
                    ),
                ])]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&res, "INVALID_ARGUMENT");
    // Join the explicit transaction atomically: no commit yet, one entry after commit.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 4.into()),
                                ("y", 0.into()),
                                ("color", color("#ABCDEF")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 5.into()),
                                ("y", 0.into()),
                                ("color", color("#ABCDEF")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let data = assert_ok(&res).clone();
    assert_eq!(n(&data, "completed"), 2);
    assert_eq!(n(&data, "revision"), 5);
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 0, None, None), "#00000000");
    let commit = call(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
        &ui_p,
    );
    let commit_data = assert_ok(&commit).clone();
    assert_eq!(n(&commit_data, "revision"), 6);
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 0, None, None), "#ABCDEF");

    // Background task execution.
    let res = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("background", true.into()),
            ("label", "background batch".into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 0.into()),
                            ("y", 7.into()),
                            ("color", color("#777777")),
                        ]),
                    ),
                ])]),
            ),
        ]),
        &ui_p,
    );
    let data = assert_ok(&res).clone();
    assert!(b(&data, "accepted"));
    assert_eq!(s(&data, "status"), "completed");
    let task_id = s(&data, "task_id").to_string();
    assert!(task_id.starts_with("task_"));
    let task = call(
        &mut t.app,
        "get_task_status",
        obj(vec![("task_id", task_id.clone().into())]),
        &ui_p,
    );
    let task_data = assert_ok(&task).clone();
    assert_eq!(s(&task_data, "status"), "completed");
    assert!(!b(&task_data, "cancellable"));
    assert_eq!(n(&task_data, "result.revision"), 7);
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 7, None, None), "#777777");
    assert_err(
        &call(
            &mut t.app,
            "cancel_task",
            obj(vec![("task_id", task_id.clone().into())]),
            &ui_p,
        ),
        "TASK_NOT_CANCELLABLE",
    );
    let list = call(
        &mut t.app,
        "list_tasks",
        obj(vec![("status", "completed".into())]),
        &ui_p,
    );
    assert!(!assert_ok(&list)
        .get("tasks")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());
    // Tasks are owner/admin visible.
    assert_err(
        &call(
            &mut t.app,
            "get_task_status",
            obj(vec![("task_id", task_id.into())]),
            &mcp(),
        ),
        "PERMISSION_DENIED",
    );
}

#[test]
fn previews_targets_limits_layers_and_artifacts() {
    let mut t = test_app();
    let ui_p = ui();
    // Build a 16x16 document with 3 frames and a hidden layer.
    let created = call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 32.into()),
            ("height", 32.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui_p,
    );
    let data = assert_ok(&created).clone();
    let doc = s(&data, "document_id").to_string();
    let _layer1 = s(&data, "layer_id").to_string();
    let frame1 = s(&data, "frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 32.into()),
                    ("height", 32.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    // Add frames 2 and 3 with different pixels.
    assert_ok(&call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let frames = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let frames = assert_ok(&frames).clone();
    let frame2 = s(&frames, "frames.1.frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 32.into()),
                    ("height", 32.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    // Hidden layer with pixels drawn before hiding.
    let hidden_layer = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Hidden".into()),
        ]),
        &ui_p,
    ))
    .get("layer_id")
    .and_then(JsonValue::as_str)
    .unwrap()
    .to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", hidden_layer.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "set_layer_visibility",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", hidden_layer.clone().into()),
            ("visible", false.into()),
        ]),
        &ui_p,
    ));

    // Document preview vs frame preview are identical for the same frame.
    let doc_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let frame_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame1.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&doc_prev, "width"), 32);
    assert_eq!(n(&doc_prev, "height"), 32);
    assert_eq!(
        s(&doc_prev, "preview.bytes_base64"),
        s(&frame_prev, "preview.bytes_base64")
    );

    // Frame 2 differs.
    let frame2_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame2.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_ne!(
        s(&doc_prev, "preview.bytes_base64"),
        s(&frame2_prev, "preview.bytes_base64")
    );

    // Regions are clipped to the canvas.
    let region_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "region".into()),
            (
                "region",
                obj(vec![
                    ("x", 10.into()),
                    ("y", (-2i64).into()),
                    ("width", 20.into()),
                    ("height", 8.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&region_prev, "width"), 20);
    assert_eq!(n(&region_prev, "height"), 6);
    assert_eq!(n(&region_prev, "rendered_region.x"), 10);
    assert_eq!(n(&region_prev, "rendered_region.y"), 0);
    // Region completely outside the canvas -> OUT_OF_BOUNDS.
    assert_err(
        &call(
            &mut t.app,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "region".into()),
                (
                    "region",
                    obj(vec![
                        ("x", 100.into()),
                        ("y", 100.into()),
                        ("width", 4.into()),
                        ("height", 4.into()),
                    ]),
                ),
            ]),
            &ui_p,
        ),
        "OUT_OF_BOUNDS",
    );

    // Scale + downscale to max_width/max_height.
    let scaled = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("scale", 2.into()),
            ("max_width", 64.into()),
            ("max_height", 64.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&scaled, "width"), 64);
    assert_eq!(
        scaled.get("effective_scale").and_then(JsonValue::as_f64),
        Some(2.0)
    );
    let down = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("max_width", 16.into()),
            ("max_height", 16.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&down, "width"), 16);
    assert_eq!(down.get("effective_scale").and_then(JsonValue::as_f64), Some(0.5));
    assert!(b(&down, "truncated"));

    // Layer preview renders the requested hidden layer even though it is hidden.
    let hidden_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "layer".into()),
            ("layer_id", hidden_layer.clone().into()),
            ("frame_id", frame1.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    let empty_layer = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Empty".into()),
        ]),
        &ui_p,
    ))
    .get("layer_id")
    .and_then(JsonValue::as_str)
    .unwrap()
    .to_string();
    let empty_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "layer".into()),
            ("layer_id", empty_layer.into()),
            ("frame_id", frame1.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_ne!(
        s(&hidden_prev, "preview.bytes_base64"),
        s(&empty_prev, "preview.bytes_base64")
    );
    // Layer target + current_layer_only onion is valid (scope layer = preview layer).
    let layer_onion = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "layer".into()),
            ("layer_id", hidden_layer.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "onion_skin",
                obj(vec![
                    ("prev_frames", 1.into()),
                    ("next_frames", 1.into()),
                    ("current_layer_only", true.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&layer_onion, "staged"));
    assert_err(
        &call(
            &mut t.app,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "layer".into()),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    assert_err(
        &call(
            &mut t.app,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "layer".into()),
                ("layer_id", "lyr_missing".into()),
            ]),
            &ui_p,
        ),
        "LAYER_NOT_FOUND",
    );

    // Spritesheet preview: horizontal row of 3 frames (16x48), vertical column.
    let sheet = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "spritesheet".into()),
            ("sheet", obj(vec![("type", "horizontal".into())])),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&sheet, "width"), 96);
    assert_eq!(n(&sheet, "height"), 32);
    assert_eq!(n(&sheet, "source_size.width"), 96);
    let sheet_v = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "spritesheet".into()),
            (
                "sheet",
                obj(vec![
                    ("type", "vertical".into()),
                    ("inner_padding", 2.into()),
                    ("border_padding", 1.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&sheet_v, "width"), 34);
    assert_eq!(n(&sheet_v, "height"), 102);
    // Onion skin on spritesheet is invalid; ghost limits are enforced.
    assert_err(
        &call(
            &mut t.app,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "spritesheet".into()),
                ("onion_skin", obj(vec![("enabled", true.into())])),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    assert_err(
        &call(
            &mut t.app,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("frame_id", frame2.clone().into()),
                (
                    "onion_skin",
                    obj(vec![("prev_frames", 4.into()), ("next_frames", 4.into())]),
                ),
            ]),
            &ui_p,
        ),
        "LIMIT_EXCEEDED",
    );
    // Onion preview renders ghosts for adjacent frames and differs from plain.
    let onion_prev = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "onion_skin",
                obj(vec![
                    ("prev_frames", 1.into()),
                    ("next_frames", 1.into()),
                    ("position", "in_front".into()),
                    ("type", "red_blue_tint".into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert_ne!(
        s(&onion_prev, "preview.bytes_base64"),
        s(&frame2_prev, "preview.bytes_base64")
    );

    // Staged preview via transaction.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let tx = s(&begin, "transaction_id").to_string();
    let tx_options = CallOptions::new(ui_p.clone())
        .with_transaction(pixora_core::util::TransactionId::parse(&tx).unwrap());
    assert_ok(&call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
            ("x", 8.into()),
            ("y", 8.into()),
            ("color", color("#FFFFFF")),
        ]),
        &tx_options,
    ));
    let staged_prev = assert_ok(&call_opts(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
        ]),
        &tx_options,
    ))
    .clone();
    assert!(b(&staged_prev, "staged"));
    assert_ne!(
        s(&staged_prev, "preview.bytes_base64"),
        s(&frame2_prev, "preview.bytes_base64")
    );
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx.clone().into())]),
        &ui_p,
    ));
    let after_rollback = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        s(&after_rollback, "preview.bytes_base64"),
        s(&frame2_prev, "preview.bytes_base64")
    );

    // Artifact retrieval & deletion.
    let artifact_id = s(&doc_prev, "artifact_id").to_string();
    let fetched = assert_ok(&call(
        &mut t.app,
        "get_artifact",
        obj(vec![
            ("artifact_id", artifact_id.clone().into()),
            ("include_bytes", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&fetched, "bytes_base64"), s(&doc_prev, "preview.bytes_base64"));
    assert_eq!(s(&fetched, "artifact.media_type"), "image/png");
    assert_eq!(
        s(&fetched, "artifact.resource_uri"),
        format!("pixora://artifacts/{artifact_id}")
    );
    assert_err(
        &call(
            &mut t.app,
            "get_artifact",
            obj(vec![("artifact_id", artifact_id.clone().into())]),
            &mcp(),
        ),
        "PERMISSION_DENIED",
    );
    let listed = assert_ok(&call(&mut t.app, "list_artifacts", obj(vec![]), &ui_p)).clone();
    assert!(!listed
        .get("artifacts")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());
    assert_ok(&call(
        &mut t.app,
        "delete_artifact",
        obj(vec![("artifact_id", artifact_id.clone().into())]),
        &ui_p,
    ));
    assert_err(
        &call(
            &mut t.app,
            "get_artifact",
            obj(vec![("artifact_id", artifact_id.clone().into())]),
            &ui_p,
        ),
        "ARTIFACT_NOT_FOUND",
    );
}

#[test]
fn layers_queries_selection_contexts_and_close() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, layer1, frame1) = create_rgba(&mut t.app, 16, 12);
    // Rename frame: draw something.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    // Create group + child with index.
    let group = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Group".into()),
            ("kind", "group".into()),
        ]),
        &ui_p,
    ))
    .get("layer_id")
    .and_then(JsonValue::as_str)
    .unwrap()
    .to_string();
    let child = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Child".into()),
            ("parent_id", group.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    let child_id = s(&child, "layer_id").to_string();
    assert_eq!(n(&child, "order"), 0);
    let sibling = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Child2".into()),
            ("parent_id", group.clone().into()),
            ("index", 0.into()),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let sibling_id = s(&sibling, "layer_id").to_string();
    assert_eq!(n(&sibling, "order"), 0);
    // Rename, visibility, opacity, blend mode, properties.
    assert_ok(&call(
        &mut t.app,
        "rename_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            ("name", "Renamed".into()),
        ]),
        &ui_p,
    ));
    let ro_opacity = call(
        &mut t.app,
        "set_layer_opacity",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            ("opacity", 64.into()),
        ]),
        &read_only(),
    );
    let err = assert_err(&ro_opacity, "READ_ONLY_PRINCIPAL");
    let _ = err;
    assert_ok(&call(
        &mut t.app,
        "set_layer_blend_mode",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            ("blend_mode", "multiply".into()),
        ]),
        &ui_p,
    ));
    let renamed_noop = assert_ok(&call(
        &mut t.app,
        "rename_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            ("name", "Renamed".into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&renamed_noop, "no_change"));
    // move_layer: move child to root index 0 -> CONFLICT (below nothing? background absent; index 0 allowed) —
    // first test cycle error.
    assert_err(
        &call(
            &mut t.app,
            "move_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", group.clone().into()),
                ("parent_id", group.clone().into()),
            ]),
            &ui_p,
        ),
        "GRAPH_CYCLE",
    );
    // get_layers tree/flat ordering.
    let layers = assert_ok(&call(
        &mut t.app,
        "get_layers",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let items = layers.get("layers").and_then(JsonValue::as_array).unwrap();
    assert_eq!(n(&layers, "total"), 4);
    assert_eq!(items.len(), 4);
    // Bottom-up DFS: layer1, group, sibling (order 0), child (order 1).
    assert_eq!(s(&items[0], "id"), layer1);
    assert_eq!(s(&items[1], "id"), group);
    assert_eq!(s(&items[2], "id"), sibling_id);
    assert_eq!(s(&items[3], "id"), child_id);
    let page = assert_ok(&call(
        &mut t.app,
        "get_layers",
        obj(vec![("document_id", doc.clone().into()), ("limit", 2.into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(page.get("layers").and_then(JsonValue::as_array).unwrap().len(), 2);
    let cursor = s(&page, "next_cursor").to_string();
    let page2 = assert_ok(&call(
        &mut t.app,
        "get_layers",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("limit", 2.into()),
            ("cursor", cursor.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&page2, "layers.0.id"), sibling_id);
    // Children of a group + depth.
    let children = assert_ok(&call(
        &mut t.app,
        "get_layers",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("parent_id", group.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&children, "total"), 2);
    assert_eq!(n(&children, "layers.0.order"), 0);
    // Properties: lock a layer, then unlock only as UI.
    let locked = assert_ok(&call(
        &mut t.app,
        "set_layer_properties",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            (
                "patch",
                obj(vec![("locked", true.into()), ("collapsed", true.into())]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&locked, "no_change"));
    assert_err(
        &call(
            &mut t.app,
            "set_layer_opacity",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", child_id.clone().into()),
                ("opacity", 100.into()),
            ]),
            &ui_p,
        ),
        "LAYER_LOCKED",
    );
    // MCP cannot unlock.
    assert_err(
        &call(
            &mut t.app,
            "set_layer_properties",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", child_id.clone().into()),
                ("patch", obj(vec![("locked", false.into())])),
            ]),
            &mcp(),
        ),
        "PERMISSION_DENIED",
    );
    assert_ok(&call(
        &mut t.app,
        "set_layer_properties",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", child_id.clone().into()),
            ("patch", obj(vec![("locked", false.into())])),
        ]),
        &ui_p,
    ));
    // get_layer_info.
    let info = assert_ok(&call(
        &mut t.app,
        "get_layer_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("include_cels", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&info, "layer.id"), layer1);
    assert_eq!(n(&info, "layer.cel_count"), 1);
    assert_eq!(s(&info, "cels.items.0.frame_id"), frame1);
    assert_eq!(s(&info, "cels.items.0.content_id"), "cnt_000001");
    // delete_layer rules.
    assert_err(
        &call(
            &mut t.app,
            "delete_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", group.clone().into()),
            ]),
            &ui_p,
        ),
        "NEEDS_CONFIRMATION",
    );
    let deleted = assert_ok(&call(
        &mut t.app,
        "delete_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", group.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&deleted, "removed.layers"), 3);
    let last = assert_ok(&call(
        &mut t.app,
        "get_layers",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&last, "total"), 1);
    assert_err(
        &call(
            &mut t.app,
            "delete_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer1.clone().into()),
                ("confirm", true.into()),
            ]),
            &ui_p,
        ),
        "LAST_LAYER",
    );

    // Canvas info & document structure.
    let canvas = assert_ok(&call(
        &mut t.app,
        "get_canvas_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&canvas, "width"), 16);
    assert_eq!(n(&canvas, "height"), 12);
    assert_eq!(n(&canvas, "total_pixels"), 192);
    assert_eq!(n(&canvas, "tile_size"), 64);
    let structure = assert_ok(&call(
        &mut t.app,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "sections",
                JsonValue::array(["canvas".into(), "layers".into(), "frames".into(), "cels".into()]),
            ),
            ("include_cels", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&structure, "canvas.width"), 16);
    assert_eq!(
        structure
            .get("layers")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(s(&structure, "cels.items.0.layer_id"), layer1);
    assert_eq!(n(&structure, "frames.total"), 1);
    // Stale/invalid cursor.
    assert_err(
        &call(
            &mut t.app,
            "get_document_structure",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("cursor", "cs:999:0".into()),
            ]),
            &ui_p,
        ),
        "CONFLICT",
    );

    // Selection: create rectangle, get, invert, clear, drawing outside selection is a no-op.
    let sel = assert_ok(&call(
        &mut t.app,
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
            ("operation", "replace".into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&sel, "selection.non_empty"));
    assert_eq!(n(&sel, "selection.bounds.width"), 3);
    assert_eq!(n(&sel, "selection.mask_revision"), 1);
    let got = assert_ok(&call(
        &mut t.app,
        "get_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("include_mask", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&got, "selection.mask.encoding"), "bits_base64");
    assert_eq!(n(&got, "selection.mask.width"), 16);
    // Pixel outside selection -> no change.
    let outside = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 8.into()),
            ("y", 8.into()),
            ("color", color("#000000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&outside, "no_change"));
    assert_eq!(n(&outside, "changed.pixels_changed"), 0);
    // Pixel inside selection draws.
    let inside = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#000000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&inside, "no_change"));
    // Invert twice; empty invert gives full canvas.
    let inv = assert_ok(&call(
        &mut t.app,
        "invert_selection",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&inv, "selection.mask_revision"), 2);
    assert_ok(&call(
        &mut t.app,
        "clear_selection",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let inv_full = assert_ok(&call(
        &mut t.app,
        "invert_selection",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&inv_full, "selection.non_empty"));
    assert_eq!(n(&inv_full, "selection.bounds.width"), 16);
    assert_eq!(n(&inv_full, "selection.bounds.height"), 12);
    // Invalid shapes.
    assert_err(
        &call(
            &mut t.app,
            "create_selection",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("shape", obj(vec![("type", "triangle".into())])),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );

    // Contexts.
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&ctx, "is_default"));
    let ctx_id = s(&ctx, "context_id").to_string();
    assert_eq!(s(&ctx, "context.foreground.hex"), "#000000");
    assert_eq!(s(&ctx, "context.background.hex"), "#FFFFFF");
    assert_eq!(s(&ctx, "context.active_layer_id"), layer1);
    assert_eq!(s(&ctx, "context.active_frame_id"), frame1);
    let updated = assert_ok(&call(
        &mut t.app,
        "update_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("context_id", ctx_id.clone().into()),
            ("foreground", color("#123456")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&updated, "context.foreground.hex"), "#123456");
    let created_ctx = assert_ok(&call(
        &mut t.app,
        "create_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("foreground", color("#ABCDEF80")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(s(&created_ctx, "context_id").starts_with("ctx_"));
    assert!(!b(&created_ctx, "is_default"));
    assert_err(
        &call(
            &mut t.app,
            "create_context",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("active_layer_id", "lyr_missing".into()),
            ]),
            &ui_p,
        ),
        "LAYER_NOT_FOUND",
    );
    // Contexts are private to the principal.
    assert_err(
        &call(
            &mut t.app,
            "update_context",
            obj(vec![
                ("context_id", ctx_id.clone().into()),
                ("foreground", color("#000000")),
            ]),
            &mcp(),
        ),
        "PERMISSION_DENIED",
    );
    let set_bg = assert_ok(&call(
        &mut t.app,
        "set_background_color",
        obj(vec![
            ("context_id", ctx_id.clone().into()),
            ("color", color("#FF00FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&set_bg, "background.hex"), "#FF00FF");
    // Document info/structure reflect changes.
    let info = assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&info, "document_id"), doc);
    assert_eq!(s(&info, "title"), "");
    assert!(b(&info, "saved.is_modified"));
    assert_eq!(n(&info, "counts.layers"), 1);

    // Palettes (reference palette on RGBA document).
    let palette = assert_ok(&call(
        &mut t.app,
        "create_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "P".into()),
            ("entries", JsonValue::array([color("#FF0000"), color("#00FF00")])),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&palette, "entry_count"), 2);
    let palette_id = s(&palette, "palette_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "add_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    let colors = assert_ok(&call(
        &mut t.app,
        "set_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("index", 0.into()),
            ("color", color("#112233")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&colors, "entry.color.hex"), "#112233");
    assert_ok(&call(
        &mut t.app,
        "remove_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("index", 2.into()),
        ]),
        &ui_p,
    ));
    let got_pal = assert_ok(&call(
        &mut t.app,
        "get_palette",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&got_pal, "entry_count"), 2);
    assert_eq!(s(&got_pal, "entries.0.color.hex"), "#112233");
    assert!(b(&got_pal, "active"));
    let pals = assert_ok(&call(
        &mut t.app,
        "get_palettes",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(
        pals.get("palettes").and_then(JsonValue::as_array).unwrap().len(),
        1
    );

    // Capabilities & roots.
    let caps = assert_ok(&call(&mut t.app, "get_capabilities", obj(vec![]), &ui_p)).clone();
    assert_eq!(s(&caps, "api_version"), "1.0");
    assert_eq!(
        caps.get("tools")
            .and_then(|t| t.get("tools"))
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        12
    );
    let roots = assert_ok(&call(&mut t.app, "list_roots", obj(vec![]), &ui_p)).clone();
    assert_eq!(roots.get("roots").and_then(JsonValue::as_array).unwrap().len(), 0);
    let ws = assert_ok(&call(&mut t.app, "get_workspace_state", obj(vec![]), &ui_p)).clone();
    assert_eq!(s(&ws, "active_document_id"), doc);
    assert_eq!(
        ws.get("documents").and_then(JsonValue::as_array).unwrap().len(),
        1
    );

    // Close document rules.
    let modified = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let _ = modified;
    assert_err(
        &call(
            &mut t.app,
            "close_document",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        ),
        "UNSAVED_CHANGES",
    );
    let closed = assert_ok(&call(
        &mut t.app,
        "close_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("discard", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&closed, "closed"));
    assert_err(
        &call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        ),
        "DOCUMENT_NOT_FOUND",
    );
    // Contexts are released on close.
    assert_err(
        &call(
            &mut t.app,
            "get_context",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        ),
        "DOCUMENT_NOT_FOUND",
    );
    // Unknown operation.
    assert_err(
        &call(&mut t.app, "does_not_exist", obj(vec![]), &ui_p),
        "UNSUPPORTED_OPERATION",
    );
}

#[test]
fn events_subscriptions_filters_and_resync() {
    let mut t = test_app_with_capacity(6);
    let ui_p = ui();
    let mcp_p = mcp();
    // Subscribe before any event; only future events are delivered.
    let sub = assert_ok(&call(
        &mut t.app,
        "subscribe",
        obj(vec![("filter", obj(vec![("include_tasks", false.into())]))]),
        &ui_p,
    ))
    .clone();
    let sub_id = s(&sub, "subscription_id").to_string();
    assert!(sub_id.starts_with("sub_"));

    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let batch = assert_ok(&call(
        &mut t.app,
        "poll_events",
        obj(vec![
            ("subscription_id", sub_id.clone().into()),
            ("limit", 50.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let events = batch.get("events").and_then(JsonValue::as_array).unwrap();
    assert!(!events.is_empty());
    assert!(events.iter().any(|e| s(e, "type") == "DocumentCommitted"));
    let committed_event = events
        .iter()
        .find(|e| s(e, "type") == "DocumentCommitted")
        .expect("committed event");
    assert!(s(committed_event, "data.undo_entry_id").starts_with("undo_"));
    let dirty = committed_event
        .get("data")
        .and_then(|d| d.get("dirty"))
        .expect("DocumentCommitted carries dirty summary");
    assert!(!dirty
        .get("layers")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());
    assert!(dirty.get("frames").and_then(JsonValue::as_array).is_some());
    assert!(events.iter().any(|e| s(e, "type") == "UndoRedoApplied"));
    // Sequence numbers are strictly increasing.
    let mut last_seq = 0;
    for event in events {
        let seq = n(event, "seq");
        assert!(seq > last_seq);
        last_seq = seq;
    }
    // Polling again with no new events returns an empty batch.
    let empty = assert_ok(&call(
        &mut t.app,
        "poll_events",
        obj(vec![("subscription_id", sub_id.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(empty
        .get("events")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());

    // Filter by event type and document.
    let filtered_sub = assert_ok(&call(
        &mut t.app,
        "subscribe",
        obj(vec![(
            "filter",
            obj(vec![
                ("event_types", JsonValue::array(["UndoRedoApplied".into()])),
                ("document_ids", JsonValue::array([doc.clone().into()])),
            ]),
        )]),
        &ui_p,
    ))
    .clone();
    let filtered_id = s(&filtered_sub, "subscription_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 0.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    let batch = assert_ok(&call(
        &mut t.app,
        "poll_events",
        obj(vec![("subscription_id", filtered_id.clone().into())]),
        &ui_p,
    ))
    .clone();
    let events = batch.get("events").and_then(JsonValue::as_array).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(s(&events[0], "type"), "UndoRedoApplied");
    assert_eq!(s(&events[0], "document_id"), doc);

    // Foreign principal cannot poll someone else's subscription.
    assert_err(
        &call(
            &mut t.app,
            "poll_events",
            obj(vec![("subscription_id", sub_id.clone().into())]),
            &mcp_p,
        ),
        "PERMISSION_DENIED",
    );
    // Unsubscribe.
    assert_ok(&call(
        &mut t.app,
        "unsubscribe",
        obj(vec![("subscription_id", filtered_id.clone().into())]),
        &ui_p,
    ));
    let poll_removed = call(
        &mut t.app,
        "poll_events",
        obj(vec![("subscription_id", filtered_id.clone().into())]),
        &ui_p,
    );
    assert_err(&poll_removed, "NOT_FOUND");

    // Resync: overflow the 6-event log and subscribe with an old cursor.
    for i in 0..6 {
        assert_ok(&call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", i.into()),
                ("y", 2.into()),
                ("color", color("#0000FF")),
            ]),
            &ui_p,
        ));
    }
    let stale = assert_ok(&call(
        &mut t.app,
        "subscribe",
        obj(vec![("cursor", 1.into())]),
        &ui_p,
    ))
    .clone();
    let stale_id = s(&stale, "subscription_id").to_string();
    let batch = assert_ok(&call(
        &mut t.app,
        "poll_events",
        obj(vec![("subscription_id", stale_id.into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&batch, "resync_required"));

    // Audit log records operations, read-only principals see only their own.
    let audit = assert_ok(&call(
        &mut t.app,
        "get_audit_log",
        obj(vec![("limit", 50.into())]),
        &ui_p,
    ))
    .clone();
    assert!(!audit
        .get("records")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());
    // `audit:read` is never granted to MCP principals: get_audit_log is denied
    // and the denial itself is audited.
    let denied_audit = call(&mut t.app, "get_audit_log", obj(vec![]), &read_only());
    assert_err(&denied_audit, "PERMISSION_DENIED");
    assert_ok(&call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &read_only(),
    ));
    let audit = assert_ok(&call(
        &mut t.app,
        "get_audit_log",
        obj(vec![("limit", 50.into())]),
        &ui_p,
    ))
    .clone();
    let records = audit.get("records").and_then(JsonValue::as_array).unwrap();
    assert!(records.iter().any(|record| {
        record.get("operation").and_then(JsonValue::as_str) == Some("get_document_info")
            && record.get("principal_kind").and_then(JsonValue::as_str) == Some("mcp")
    }));
    assert!(records.iter().any(|record| {
        record.get("operation").and_then(JsonValue::as_str) == Some("get_audit_log")
            && record.get("outcome").and_then(JsonValue::as_str) == Some("error")
            && record.get("error_code").and_then(JsonValue::as_str) == Some("PERMISSION_DENIED")
    }));
}
