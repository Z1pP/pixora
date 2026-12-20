//! P2 history/transaction tests: changes, staging, undo/redo, branching,
//! coalescing, saved state, compaction and model-based history checks.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::color::{BlendMode, PaletteEntry, PixelValue, Rgba8};
use pixora_core::document::{
    compute_state_hash, prune_unreferenced_contents, DocumentSnapshot, DocumentStore, DocumentVersions,
};
use pixora_core::geometry::{BitMask, Rect, Region};
use pixora_core::history::{
    CelPlacement, Change, ChangeSet, CheckpointReason, CommitOptions, DocumentMutator, HistoryEngine,
    HistoryOrigin, HistoryOriginKind, TransactionState, UndoRedoDirection,
};
use pixora_core::model::{
    Cel, Document, Frame, FrameTag, Layer, LayerKind, RgbColor, Selection, TagDirection,
};
use pixora_core::pixel::CelContent;
use pixora_core::policy::Policy;
use pixora_core::util::{
    ContentId, ErrorCode, FrameId, HistoryEntryId, JsonValue, LayerId, PaletteId, TagId,
};
use support::p2::*;

fn lid(name: &str) -> LayerId {
    LayerId::parse(name).unwrap()
}
fn fid(name: &str) -> FrameId {
    FrameId::parse(name).unwrap()
}
fn cid(name: &str) -> ContentId {
    ContentId::parse(name).unwrap()
}
fn tid(name: &str) -> TagId {
    TagId::parse(name).unwrap()
}
fn pid(name: &str) -> PaletteId {
    PaletteId::parse(name).unwrap()
}

fn base_document() -> Document {
    let mut doc = empty_doc(pixora_core::color::ColorMode::Rgba, 8, 8);
    let buffer = rgba_solid(&doc.tile_arena, 8, 8, Rgba8::opaque(10, 20, 30));
    insert_content(&mut doc, "cnt_1", buffer);
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 0, 0, 255, 0);
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn engine_for(doc: Document) -> (HistoryEngine, FixedClock) {
    let clock = FixedClock::new(10_000);
    let engine = HistoryEngine::with_clock(
        Arc::new(DocumentSnapshot::new(doc)),
        Policy::for_tests(),
        Arc::new(clock.clone()),
    );
    (engine, clock)
}

fn edit_pixel(
    scope: &mut pixora_core::history::TransactionScope,
    ids: &FixedIds,
    x: u32,
    y: u32,
    color: Rgba8,
) -> pixora_core::CoreResult<bool> {
    let layer = lid("lyr_1");
    let frame = fid("frm_1");
    scope
        .mutator_mut()?
        .edit_cel_pixels(ids, &layer, &frame, |draft| {
            draft.set_pixel(x, y, PixelValue::Rgba(color))
        })
}

fn cel_pixel(document: &Document, x: u32, y: u32) -> Rgba8 {
    let cel = &document.sprite.cels[0];
    let content = document.contents.get(&cel.content_id).unwrap();
    content.buffer().get_pixel(x, y).unwrap().to_rgba(None)
}

fn ui_commit(label: &str) -> CommitOptions {
    CommitOptions::new(label, HistoryOrigin::ui())
}

#[test]
fn pixel_edit_commit_undo_redo_and_content_collapse() {
    let doc = base_document();
    let arena = Arc::clone(&doc.tile_arena);
    let (mut engine, _clock) = engine_for(doc);
    let ids = FixedIds::new();
    let color = Rgba8::new(200, 10, 20, 255);
    let mut scope = engine.begin_transaction();
    assert_eq!(scope.state(), TransactionState::Open);

    // Read-your-writes: staged pixel visible inside scope, mainline unchanged.
    assert!(edit_pixel(&mut scope, &ids, 2, 3, color).unwrap());
    assert_eq!(scope.state(), TransactionState::Staging);
    assert_eq!(cel_pixel(scope.document(), 2, 3), color);
    assert_eq!(
        cel_pixel(engine.snapshot().document(), 2, 3),
        Rgba8::opaque(10, 20, 30)
    );
    assert_eq!(engine.snapshot().revision(), 1);
    assert!(engine.history().is_empty());

    // Second edit in the same transaction collapses into the same final delta.
    assert!(edit_pixel(&mut scope, &ids, 3, 4, Rgba8::new(1, 2, 3, 255)).unwrap());
    let outcome = engine.commit(&mut scope, ui_commit("Draw pixels")).unwrap();
    assert!(outcome.committed);
    assert!(!outcome.no_change);
    assert_eq!(outcome.revision, 2);
    let entry_id = outcome.entry_id.clone().unwrap();
    assert_eq!(scope.state(), TransactionState::Committed);
    assert!(scope.mutator_mut().is_err());

    let snapshot = engine.snapshot();
    assert_eq!(snapshot.revision(), 2);
    assert_eq!(cel_pixel(snapshot.document(), 2, 3), color);
    assert_eq!(cel_pixel(snapshot.document(), 3, 4), Rgba8::new(1, 2, 3, 255));
    let final_content_id = snapshot.document().sprite.cels[0].content_id.clone();
    assert_ne!(final_content_id, cid("cnt_1"));
    // Old content is pruned from the snapshot but kept alive by the history entry.
    assert_eq!(snapshot.document().contents.len(), 1);
    assert!(snapshot.document().contents.contains(&final_content_id));

    let entry = engine.history().entry(&entry_id).unwrap();
    assert_eq!(entry.revision_after, 2);
    assert_eq!(entry.label, "Draw pixels");
    assert_eq!(entry.origin.kind, HistoryOriginKind::Ui);
    assert!(entry.contains_pixel_changes);
    assert!(entry.affects_content);
    assert_eq!(entry.changes.len(), 2);
    assert!(matches!(entry.changes[0], Change::PixelContentDelta(_)));
    assert!(matches!(entry.changes[1], Change::SetCelContent { .. }));
    if let Change::PixelContentDelta(delta) = &entry.changes[0] {
        assert_eq!(delta.base_content_id(), &cid("cnt_1"));
        assert_eq!(delta.new_content_id(), &final_content_id);
        assert_eq!(delta.width(), 8);
        assert_eq!(delta.height(), 8);
        assert_eq!(delta.dirty_region.bounds().unwrap().x0, 2);
        assert_eq!(delta.dirty_region.bounds().unwrap().y0, 3);
    } else {
        panic!("expected PixelContentDelta");
    }

    // Undo: revision increments, no new entry; content returns to base.
    let undo = engine.undo().unwrap();
    assert_eq!(undo.direction, UndoRedoDirection::Undo);
    assert_eq!(undo.entry_id, entry_id);
    assert_eq!(undo.revision, 3);
    assert_eq!(engine.snapshot().revision(), 3);
    assert_eq!(
        cel_pixel(engine.snapshot().document(), 2, 3),
        Rgba8::opaque(10, 20, 30)
    );
    assert_eq!(
        engine.snapshot().document().sprite.cels[0].content_id,
        cid("cnt_1")
    );
    assert_eq!(engine.snapshot().document().contents.len(), 1);
    assert_eq!(engine.history().len(), 1);
    assert_eq!(engine.history().current_entry_id(), None);
    assert!(!engine.can_undo());
    assert!(engine.can_redo());
    let err = engine.undo().unwrap_err();
    assert_eq!(err.code, ErrorCode::NothingToUndo);

    // Redo re-applies the same entry and same content.
    let redo = engine.redo().unwrap();
    assert_eq!(redo.direction, UndoRedoDirection::Redo);
    assert_eq!(redo.entry_id, entry_id);
    assert_eq!(redo.revision, 4);
    assert_eq!(cel_pixel(engine.snapshot().document(), 2, 3), color);
    assert_eq!(
        engine.snapshot().document().sprite.cels[0].content_id,
        final_content_id
    );
    assert_eq!(engine.history().len(), 1);
    let err = engine.redo().unwrap_err();
    assert_eq!(err.code, ErrorCode::NothingToRedo);

    // Dropping the engine/scope/snapshot releases all content/tile references.
    let retained_snapshot = engine.snapshot();
    drop(snapshot);
    drop(retained_snapshot);
    drop(engine);
    drop(scope);
    assert_eq!(arena.live_tiles(), 0);
    assert_eq!(arena.live_bytes(), 0);
}

#[test]
fn noop_commit_isolation_and_rollback() {
    let (mut engine, _clock) = engine_for(base_document());
    let ids = FixedIds::new();
    let rev_before = engine.snapshot().revision();

    // Empty transaction: committed=true, no_change=true, revision/history unchanged.
    let mut scope = engine.begin_transaction();
    let outcome = engine.commit(&mut scope, ui_commit("nothing")).unwrap();
    assert!(outcome.committed);
    assert!(outcome.no_change);
    assert_eq!(outcome.revision, rev_before);
    assert_eq!(outcome.entry_id, None);
    assert_eq!(engine.snapshot().revision(), rev_before);
    assert!(engine.history().is_empty());

    // Writing the same pixel value is also a no-op.
    let mut scope = engine.begin_transaction();
    assert!(!edit_pixel(&mut scope, &ids, 0, 0, Rgba8::opaque(10, 20, 30)).unwrap());
    let outcome = engine.commit(&mut scope, ui_commit("same")).unwrap();
    assert!(outcome.no_change);
    assert!(engine.history().is_empty());

    // Rollback discards overlay and leaves mainline/history untouched.
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 1, 1, Rgba8::new(9, 9, 9, 255)).unwrap());
    assert_eq!(cel_pixel(scope.document(), 1, 1), Rgba8::new(9, 9, 9, 255));
    assert!(engine.rollback(&mut scope));
    assert_eq!(scope.state(), TransactionState::RolledBack);
    assert_eq!(scope.document(), engine.snapshot().document());
    assert_eq!(engine.snapshot().revision(), rev_before);
    assert!(engine.history().is_empty());
    assert!(!engine.rollback(&mut scope));
}

#[test]
fn reset_staged_restores_base_and_clears_failed_overlay() {
    let doc = base_document();
    let (mut engine, _clock) = engine_for(doc.clone());
    let ids = FixedIds::new();
    let base_color = Rgba8::opaque(10, 20, 30);
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 2, 3, Rgba8::opaque(200, 10, 20)).unwrap());
    assert_eq!(scope.state(), TransactionState::Staging);

    // A failed overlay operation still resets to a usable base overlay.
    let err = scope
        .mutator_mut()
        .unwrap()
        .rename_layer(&lid("lyr_missing"), "x")
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::LayerNotFound);
    assert_eq!(scope.state(), TransactionState::Failed);
    scope.reset_staged().unwrap();
    assert_eq!(scope.state(), TransactionState::Open);
    assert_eq!(cel_pixel(scope.document(), 2, 3), base_color);
    let mutator = scope.mutator().unwrap();
    assert!(!mutator.has_changes());
    assert_eq!(mutator.command_count(), 0);
    assert_eq!(mutator.staging_bytes(), 0);
    assert!(mutator.dirty_summary().is_empty());
    assert_eq!(cel_pixel(engine.snapshot().document(), 2, 3), base_color);

    // A replacement preview commits only its final staged change, once.
    let color = Rgba8::new(1, 2, 3, 255);
    assert!(edit_pixel(&mut scope, &ids, 4, 5, color).unwrap());
    assert_eq!(scope.state(), TransactionState::Staging);
    let outcome = engine.commit(&mut scope, ui_commit("live preview")).unwrap();
    assert_eq!(outcome.revision, 2);
    assert_eq!(engine.history().len(), 1);
    assert_eq!(cel_pixel(engine.snapshot().document(), 2, 3), base_color);
    assert_eq!(cel_pixel(engine.snapshot().document(), 4, 5), color);

    // Terminal scopes reject further resets.
    let err = scope.reset_staged().unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
}

#[test]
fn commit_validation_failure_marks_scope_failed_without_mainline_change() {
    let (mut engine, _clock) = engine_for(base_document());
    let rev_before = engine.snapshot().revision();

    // Removing the only layer produces an invalid document.
    let mut scope = engine.begin_transaction();
    scope.mutator_mut().unwrap().remove_layer(&lid("lyr_1")).unwrap();
    // The overlay itself already sees the removal.
    assert!(scope.document().sprite.layers.is_empty());
    let err = engine.commit(&mut scope, ui_commit("invalid")).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert_eq!(scope.state(), TransactionState::Failed);
    assert_eq!(engine.snapshot().revision(), rev_before);
    assert!(engine.history().is_empty());
    // Failed scope cannot commit or be mutated further, but rollback works.
    let err = engine.commit(&mut scope, ui_commit("invalid")).unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(scope.mutator_mut().is_err());
    assert!(engine.rollback(&mut scope));
    assert_eq!(scope.state(), TransactionState::RolledBack);
    assert_eq!(engine.snapshot().revision(), rev_before);
}

#[test]
fn stale_and_expected_revision_conflicts() {
    let (mut engine, _clock) = engine_for(base_document());
    let ids = FixedIds::new();

    let mut first = engine.begin_transaction();
    let mut stale = engine.begin_transaction();
    assert!(edit_pixel(&mut first, &ids, 0, 0, Rgba8::new(1, 1, 1, 255)).unwrap());
    let outcome = engine.commit(&mut first, ui_commit("first")).unwrap();
    assert_eq!(outcome.revision, 2);

    // Stale scope loses optimistic concurrency protection.
    assert!(edit_pixel(&mut stale, &ids, 1, 0, Rgba8::new(2, 2, 2, 255)).unwrap());
    let err = engine.commit(&mut stale, ui_commit("stale")).unwrap_err();
    assert_eq!(err.code, ErrorCode::RevisionConflict);
    assert!(err.retryable);
    assert_eq!(stale.state(), TransactionState::Failed);
    assert_eq!(engine.snapshot().revision(), 2);

    // expected_revision mismatch does not consume the scope.
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 2, 0, Rgba8::new(3, 3, 3, 255)).unwrap());
    let err = engine
        .commit(&mut scope, ui_commit("wrong expected").with_expected_revision(99))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::RevisionConflict);
    assert_eq!(scope.state(), TransactionState::Staging);
    let outcome = engine
        .commit(&mut scope, ui_commit("right expected").with_expected_revision(2))
        .unwrap();
    assert_eq!(outcome.revision, 3);
    assert_eq!(engine.history().len(), 2);
}

#[test]
fn branching_and_redo_to_explicit_child() {
    let (mut engine, _clock) = engine_for(base_document());
    let ids = FixedIds::new();

    // e1: pixel (0,0)=A
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 0, 0, Rgba8::new(1, 1, 1, 255)).unwrap());
    let e1 = engine
        .commit(&mut scope, ui_commit("A"))
        .unwrap()
        .entry_id
        .unwrap();
    // e2: pixel (1,1)=B (branch 1)
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 1, 1, Rgba8::new(2, 2, 2, 255)).unwrap());
    let e2 = engine
        .commit(&mut scope, ui_commit("B"))
        .unwrap()
        .entry_id
        .unwrap();

    let state_e2 = engine.snapshot().state_hash().to_string();
    engine.undo().unwrap(); // back to e1
    assert_eq!(engine.history().current_entry_id(), Some(&e1));

    // e3: alternate branch from e1: pixel (2,2)=C
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 2, 2, Rgba8::new(3, 3, 3, 255)).unwrap());
    let e3 = engine
        .commit(&mut scope, ui_commit("C"))
        .unwrap()
        .entry_id
        .unwrap();
    assert_ne!(e2, e3);
    assert_eq!(engine.history().len(), 3);
    assert!(engine.history().validate());
    assert_eq!(engine.history().children_of(Some(&e1)).len(), 2);
    let state_e3 = engine.snapshot().state_hash().to_string();

    // Preferred child is the freshly created e3.
    engine.undo().unwrap();
    let redo = engine.redo().unwrap();
    assert_eq!(redo.entry_id, e3);
    assert_eq!(engine.snapshot().state_hash(), state_e3);

    // Explicitly redo the alternate branch e2.
    engine.undo().unwrap();
    let redo = engine.redo_to(&e2).unwrap();
    assert_eq!(redo.entry_id, e2);
    assert_eq!(engine.snapshot().state_hash(), state_e2);
    assert!(engine.history().preferred_child(Some(&e1)) == Some(&e2));
    assert_eq!(engine.snapshot().revision(), 9);
    let _ = e3;

    // redo_to rejects non-child entries.
    let err = engine.redo_to(&e1).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

fn check_single_op_roundtrip(
    base: &Document,
    ids: &FixedIds,
    op: impl FnOnce(&mut DocumentMutator, &FixedIds) -> pixora_core::CoreResult<()>,
) {
    let mut mutator = DocumentMutator::new(base, 16 * 1024 * 1024, 10_000);
    op(&mut mutator, ids).unwrap();
    let (working, changeset) = mutator.finish().unwrap();
    assert!(!changeset.no_op, "op produced no changes");
    assert!(!changeset.changes.is_empty());

    let mut doc = base.clone();
    for change in &changeset.changes {
        change.apply(&mut doc).unwrap();
    }
    prune_unreferenced_contents(&mut doc);
    assert_eq!(doc, working);

    for change in changeset.changes.iter().rev() {
        change.revert(&mut doc).unwrap();
    }
    prune_unreferenced_contents(&mut doc);
    assert_eq!(doc, *base);

    for change in &changeset.changes {
        change.apply(&mut doc).unwrap();
    }
    prune_unreferenced_contents(&mut doc);
    assert_eq!(doc, working);
}

fn structural_base() -> Document {
    let mut doc = base_document();
    // Add a group and a second image layer inside the group.
    let mut group = Layer::new(lid("lyr_group"), LayerKind::Group, "Group", 1);
    group.parent_id = None;
    let mut child = Layer::new(lid("lyr_2"), LayerKind::Image, "Child", 0);
    child.parent_id = Some(lid("lyr_group"));
    // Add a second frame and second content.
    doc.sprite.layers.push(group);
    doc.sprite.layers.push(child);
    let second_frame = Frame::new(fid("frm_2"), 120);
    doc.sprite.frames.push(second_frame);
    let buffer2 = rgba_solid(&doc.tile_arena, 4, 4, Rgba8::opaque(40, 50, 60));
    insert_content(&mut doc, "cnt_2", buffer2);
    push_cel(&mut doc, "lyr_2", "frm_1", "cnt_2", 1, 1, 200, 0);
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

#[test]
fn every_structural_change_applies_reverts_and_reapplies() {
    let base = structural_base();
    let ids = FixedIds::new();
    let layer1 = lid("lyr_1");
    let layer2 = lid("lyr_2");
    let group = lid("lyr_group");
    let frame1 = fid("frm_1");
    let frame2 = fid("frm_2");

    // Layer operations.
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.add_layer(Layer::new(lid("lyr_new"), LayerKind::Image, "New", 3), 3)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| m.remove_layer(&layer2));
    check_single_op_roundtrip(&base, &ids, |m, _| m.rename_layer(&layer1, "Renamed"));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        let mut flags = m.document().sprite.layer(&layer1).unwrap().flags;
        flags.visible = false;
        flags.collapsed = true;
        m.set_layer_flags(&layer1, flags)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| m.set_layer_opacity(&layer1, 123));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.set_layer_blend_mode(&layer1, BlendMode::Multiply)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.set_layer_user_data(&layer1, Some(JsonValue::object([("k", "v".into())])))
    });
    check_single_op_roundtrip(&base, &ids, |m, _| m.move_layer(&layer2, None, 0));
    check_single_op_roundtrip(&base, &ids, |m, _| m.move_layer(&layer1, Some(group.clone()), 0));
    check_single_op_roundtrip(&base, &ids, |m, _| m.set_layer_clipping(&layer2, true));
    // Clipping command itself (on an unvalidated working state is fine for the roundtrip).
    check_single_op_roundtrip(&base, &ids, |m, _| m.set_layer_clipping(&layer1, true));

    // Frame operations.
    check_single_op_roundtrip(&base, &ids, |m, _| m.add_frame(Frame::new(fid("frm_3"), 77), 2));
    check_single_op_roundtrip(&base, &ids, |m, _| m.remove_frame(&frame2));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.reorder_frames(vec![frame2.clone(), frame1.clone()])
    });
    check_single_op_roundtrip(&base, &ids, |m, _| m.set_frame_duration(&frame1, 42));

    // Cel operations.
    check_single_op_roundtrip(&base, &ids, |m, _| {
        let content = m.document().contents.get(&cid("cnt_2")).cloned();
        m.add_cel(
            Cel::new(layer2.clone(), frame2.clone(), cid("cnt_2"), -3, 2),
            content,
        )
    });
    check_single_op_roundtrip(&base, &ids, |m, _| m.remove_cel(&layer2, &frame1));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        let other = m.document().contents.get(&cid("cnt_2")).cloned().unwrap();
        m.set_cel_content(&layer1, &frame1, other)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.set_cel_placement(
            &layer1,
            &frame1,
            CelPlacement {
                x: 5,
                y: -2,
                opacity: 100,
                z_index: 3,
            },
        )
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.edit_cel_pixels(&ids, &layer1, &frame1, |draft| {
            draft.set_pixel(4, 4, PixelValue::Rgba(Rgba8::new(1, 2, 3, 255)))
        })?;
        Ok(())
    });

    // Tag operations.
    let tag = FrameTag {
        id: tid("tag_1"),
        name: "walk".into(),
        start_frame_id: frame1.clone(),
        end_frame_id: frame2.clone(),
        direction: TagDirection::Forward,
        repeat: 0,
        color: RgbColor::new(255, 136, 0),
        user_data: None,
    };
    check_single_op_roundtrip(&base, &ids, |m, _| m.add_tag(tag.clone(), 0));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        let mut tag = tag.clone();
        m.add_tag(tag.clone(), 0)?;
        tag.name = "run".into();
        tag.repeat = 3;
        m.update_tag(tag)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.add_tag(tag.clone(), 0)?;
        m.remove_tag(&tag.id)
    });

    // Palette operations (RGBA reference palette).
    let palette = pixora_core::color::Palette {
        id: pid("pal_1"),
        frame_id: frame1.clone(),
        entries: vec![PaletteEntry::new(Rgba8::opaque(1, 2, 3))],
        name: Some("P".into()),
        source: None,
        transparent_index: None,
    };
    check_single_op_roundtrip(&base, &ids, |m, _| m.add_palette(palette.clone(), 0));
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.add_palette(palette.clone(), 0)?;
        m.remove_palette(&palette.id)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.add_palette(palette.clone(), 0)?;
        let mut changed = palette.clone();
        changed.name = Some("P2".into());
        changed.entries.push(PaletteEntry::new(Rgba8::WHITE));
        m.set_palette(changed)
    });
    check_single_op_roundtrip(&base, &ids, |m, _| {
        m.add_palette(palette.clone(), 0)?;
        m.set_active_palette(Some(palette.id.clone()))
    });

    // Selection.
    check_single_op_roundtrip(&base, &ids, |m, _| {
        let mut mask = BitMask::new(8, 8);
        mask.set(1, 1, true);
        mask.set(2, 1, true);
        m.set_selection(Selection::from_mask(mask))
    });
}

#[test]
fn document_versions_state_hash_and_store() {
    use pixora_core::color::Palette;
    use pixora_core::history::advance_versions;
    use pixora_core::model::CelKey;

    let base = structural_base();
    let base_hash = compute_state_hash(&base);
    assert_eq!(base_hash, compute_state_hash(&base.clone()));

    // Selection and revision are ephemeral and excluded from the state hash.
    let mut with_selection = base.clone();
    let mut mask = BitMask::new(8, 8);
    mask.set(0, 0, true);
    with_selection.selection = Selection::from_mask(mask.clone());
    assert_eq!(compute_state_hash(&with_selection), base_hash);
    let mut bumped = base.clone();
    bumped.revision += 7;
    assert_eq!(compute_state_hash(&bumped), base_hash);

    // Pixel edits change the state hash and bump the cel stamp.
    let ids = FixedIds::new();
    let mut mutator = DocumentMutator::new(&base, 16 * 1024 * 1024, 10_000);
    mutator
        .edit_cel_pixels(&ids, &lid("lyr_1"), &fid("frm_1"), |draft| {
            draft.set_pixel(1, 1, PixelValue::Rgba(Rgba8::opaque(7, 8, 9)))
        })
        .unwrap();
    let (pixel_doc, pixel_changes) = mutator.finish().unwrap();
    assert!(pixel_changes.contains_pixel_changes);
    assert_ne!(compute_state_hash(&pixel_doc), base_hash);

    let mut versions = DocumentVersions::for_document(&base);
    advance_versions(&mut versions, &pixel_changes.changes, &pixel_doc);
    assert_eq!(versions.cel_version(&CelKey::new(lid("lyr_1"), fid("frm_1"))), 1);
    assert_eq!(versions.tree_version, 0);
    assert_eq!(versions.frame_order_version, 0);
    assert_eq!(versions.selection_version, 0);
    assert_eq!(versions.layer_version(&lid("lyr_1")), 0);

    // Combined structural/property/palette/selection changes bump their stamps.
    let palette = Palette {
        id: pid("pal_2"),
        frame_id: fid("frm_1"),
        entries: vec![PaletteEntry::new(Rgba8::opaque(1, 2, 3))],
        name: None,
        source: None,
        transparent_index: None,
    };
    let mut mutator = DocumentMutator::new(&base, 16 * 1024 * 1024, 10_000);
    mutator.add_palette(palette.clone(), 0).unwrap();
    mutator.set_active_palette(Some(palette.id.clone())).unwrap();
    mutator.set_layer_opacity(&lid("lyr_1"), 111).unwrap();
    mutator.add_frame(Frame::new(fid("frm_3"), 80), 2).unwrap();
    mutator.set_selection(Selection::from_mask(mask)).unwrap();
    let (mixed_doc, mixed_changes) = mutator.finish().unwrap();
    assert_ne!(compute_state_hash(&mixed_doc), base_hash);

    let mut versions = DocumentVersions::for_document(&base);
    advance_versions(&mut versions, &mixed_changes.changes, &mixed_doc);
    assert_eq!(versions.layer_version(&lid("lyr_1")), 1);
    assert_eq!(versions.layer_version(&lid("lyr_2")), 0);
    assert_eq!(versions.frame_order_version, 1);
    assert_eq!(versions.selection_version, 1);
    assert!(versions.palette_version(&fid("frm_1")) > 0);
    assert!(versions.palette_version(&fid("frm_2")) > 0);
    assert_eq!(versions.palette_version(&fid("frm_3")), 1);
    let palette_before = versions.palette_version(&fid("frm_1"));

    // Re-applying bumps stamps monotonically.
    advance_versions(&mut versions, &mixed_changes.changes, &mixed_doc);
    assert_eq!(versions.layer_version(&lid("lyr_1")), 2);
    assert_eq!(versions.frame_order_version, 2);
    assert_eq!(versions.selection_version, 2);
    assert!(versions.palette_version(&fid("frm_1")) > palette_before);

    // DocumentStore exposes and replaces immutable snapshots.
    let snap1 = Arc::new(DocumentSnapshot::new(base.clone()));
    let mut store = DocumentStore::from_snapshot(Arc::clone(&snap1));
    assert_eq!(store.revision(), 1);
    assert_eq!(store.snapshot().state_hash(), base_hash);
    let snap2 = Arc::new(DocumentSnapshot::new(pixel_doc));
    store.replace(Arc::clone(&snap2));
    assert_eq!(store.revision(), 1);
    assert_eq!(
        store.snapshot().state_hash(),
        compute_state_hash(store.document())
    );
    assert_ne!(store.snapshot().state_hash(), base_hash);
}

#[test]
fn mismatched_change_returns_history_state_mismatch_atomically() {
    let base = base_document();
    let mut doc = base.clone();
    let change = Change::RenameLayer {
        layer_id: lid("lyr_1"),
        old_name: "wrong old name".into(),
        new_name: "New".into(),
    };
    let err = change.apply(&mut doc).unwrap_err();
    assert_eq!(err.code, ErrorCode::HistoryStateMismatch);
    assert_eq!(doc, base, "failed change must not mutate the document");

    let change = Change::SetCelContent {
        layer_id: lid("lyr_1"),
        frame_id: fid("frm_1"),
        old_content_id: cid("cnt_wrong"),
        new_content_id: cid("cnt_1"),
        content: None,
        old_content: None,
    };
    assert_eq!(
        change.apply(&mut doc).unwrap_err().code,
        ErrorCode::HistoryStateMismatch
    );

    let mut changeset = ChangeSet::from_changes(vec![
        Change::RenameLayer {
            layer_id: lid("lyr_1"),
            old_name: "Layer 1".into(),
            new_name: "OK".into(),
        },
        Change::SetLayerOpacity {
            layer_id: lid("lyr_1"),
            old_opacity: 0, // wrong
            new_opacity: 10,
        },
    ]);
    assert!(!changeset.no_op);
    let err = changeset.apply(&mut doc).unwrap_err();
    assert_eq!(err.code, ErrorCode::HistoryStateMismatch);
    assert_eq!(doc, base, "ChangeSet::apply is atomic");
    changeset.no_op = false;

    // Single changes whose in-place path would mutate before failing are also atomic.
    let structural = structural_base();
    let mut doc = structural.clone();
    let remove_frame = Change::RemoveFrame {
        index: 1,
        frame: Frame::new(fid("frm_wrong"), 100),
        removed_cels: vec![pixora_core::history::RemovedCel {
            index: 1,
            cel: structural.sprite.cels[1].clone(),
            content: None,
        }],
    };
    let err = remove_frame.apply(&mut doc).unwrap_err();
    assert_eq!(err.code, ErrorCode::HistoryStateMismatch);
    assert_eq!(doc, structural, "RemoveFrame error must not drop cels");

    // A failing revert (frame inserted, then cel index out of range) is also rolled back.
    let bad_revert = Change::RemoveFrame {
        index: 1,
        frame: Frame::new(fid("frm_2"), 100),
        removed_cels: vec![pixora_core::history::RemovedCel {
            index: 99,
            cel: structural.sprite.cels[1].clone(),
            content: None,
        }],
    };
    let err = bad_revert.revert(&mut doc).unwrap_err();
    assert_eq!(err.code, ErrorCode::HistoryStateMismatch);
    assert_eq!(doc, structural, "revert error must not mutate the document");
}

#[test]
fn coalescing_merges_property_commits_with_boundaries() {
    let (mut engine, clock) = engine_for(base_document());
    let prefix = CommitOptions::new("Opacity", HistoryOrigin::ui()).with_coalesce_key("layer_opacity:lyr_1");

    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 200)
        .unwrap();
    let first = engine.commit(&mut scope, prefix.clone()).unwrap();
    let entry1 = first.entry_id.clone().unwrap();
    assert_eq!(first.revision, 2);

    // Within window: coalesces into the same history entry, revision still increments.
    clock.advance_ms(10);
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 100)
        .unwrap();
    let second = engine.commit(&mut scope, prefix.clone()).unwrap();
    assert_eq!(second.entry_id, Some(entry1.clone()));
    assert_eq!(second.revision, 3);
    assert_eq!(engine.history().len(), 1);
    let entry = engine.history().entry(&entry1).unwrap();
    assert_eq!(entry.revision_after, 3);
    assert_eq!(entry.changes.len(), 1);
    match &entry.changes[0] {
        Change::SetLayerOpacity {
            old_opacity,
            new_opacity,
            ..
        } => {
            assert_eq!((*old_opacity, *new_opacity), (255, 100));
        }
        other => panic!("unexpected change {other:?}"),
    }
    // One undo reverts the whole coalesced series.
    engine.undo().unwrap();
    assert_eq!(
        engine
            .snapshot()
            .document()
            .sprite
            .layer(&lid("lyr_1"))
            .unwrap()
            .opacity,
        255
    );
    engine.redo().unwrap();
    assert_eq!(
        engine
            .snapshot()
            .document()
            .sprite
            .layer(&lid("lyr_1"))
            .unwrap()
            .opacity,
        100
    );

    // Outside coalesce window -> new entry.
    clock.advance_ms(500); // window in Policy::for_tests is 50ms
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 90)
        .unwrap();
    let third = engine.commit(&mut scope, prefix.clone()).unwrap();
    let entry3 = third.entry_id.unwrap();
    assert_ne!(entry3, entry1);
    assert_eq!(engine.history().len(), 2);

    // Saving breaks coalescing even within the window.
    engine.mark_saved();
    clock.advance_ms(1);
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 80)
        .unwrap();
    let fourth = engine.commit(&mut scope, prefix.clone()).unwrap();
    assert_ne!(fourth.entry_id, Some(entry3.clone()));
    assert_eq!(engine.history().len(), 3);

    // Different origin does not coalesce.
    clock.advance_ms(1);
    let mcp_opts =
        CommitOptions::new("Opacity", HistoryOrigin::mcp()).with_coalesce_key("layer_opacity:lyr_1");
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 70)
        .unwrap();
    let fifth = engine.commit(&mut scope, mcp_opts).unwrap();
    assert_ne!(fifth.entry_id, fourth.entry_id);
    assert_eq!(engine.history().len(), 4);

    // Pixel commits are never coalesced automatically.
    let ids = FixedIds::new();
    let pixel_prefix = CommitOptions::new("Pixel", HistoryOrigin::ui()).with_coalesce_key("px");
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 0, 0, Rgba8::new(1, 1, 1, 255)).unwrap());
    let p1 = engine
        .commit(&mut scope, pixel_prefix.clone())
        .unwrap()
        .entry_id
        .unwrap();
    clock.advance_ms(1);
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 0, 0, Rgba8::new(2, 2, 2, 255)).unwrap());
    let p2 = engine.commit(&mut scope, pixel_prefix).unwrap().entry_id.unwrap();
    assert_ne!(p1, p2);
}

#[test]
fn saved_state_tracks_modified_and_ignores_selection_only() {
    let (mut engine, _clock) = engine_for(base_document());
    assert!(!engine.is_modified());
    assert_eq!(engine.saved_state().entry_id, None);

    let ids = FixedIds::new();
    // Commit 1: pixel change -> modified.
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 0, 0, Rgba8::new(9, 9, 9, 255)).unwrap());
    let e1 = engine
        .commit(&mut scope, ui_commit("pixel 1"))
        .unwrap()
        .entry_id
        .unwrap();
    assert!(engine.is_modified());

    engine.mark_saved();
    assert!(!engine.is_modified());
    assert_eq!(engine.saved_state().entry_id, Some(e1.clone()));
    assert!(engine.history().entry(&e1).unwrap().pinned_saved);

    // Selection-only commit does not modify the persistent state hash.
    let mut scope = engine.begin_transaction();
    let mut mask = BitMask::new(8, 8);
    mask.set(3, 3, true);
    scope
        .mutator_mut()
        .unwrap()
        .set_selection(Selection::from_mask(mask))
        .unwrap();
    let sel_outcome = engine.commit(&mut scope, ui_commit("select")).unwrap();
    assert!(sel_outcome.entry_id.is_some());
    assert!(!engine.is_modified());
    assert!(
        !engine
            .history()
            .entry(&sel_outcome.entry_id.unwrap())
            .unwrap()
            .affects_content
    );

    // Commit 2: pixel change -> modified; undo back to saved state -> clean; undo again -> modified.
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 1, 1, Rgba8::new(8, 8, 8, 255)).unwrap());
    engine.commit(&mut scope, ui_commit("pixel 2")).unwrap();
    assert!(engine.is_modified());
    engine.undo().unwrap(); // back to selection commit; hash equals saved
    assert!(!engine.is_modified());
    engine.undo().unwrap(); // back to e1? wait current was selection; parent e1 saved -> still clean
    assert!(!engine.is_modified());
    engine.undo().unwrap(); // back to initial -> modified
    assert!(engine.is_modified());
    engine.redo().unwrap();
    engine.redo().unwrap();
    assert!(!engine.is_modified());
    assert!(!engine.saved_state().lost);
}

#[test]
fn history_compaction_respects_entry_limit_creates_checkpoint_and_frees_memory() {
    let doc = base_document();
    let arena = Arc::clone(&doc.tile_arena);
    let mut policy = Policy::for_tests();
    policy.history.max_entries = 3;
    policy.history.soft_bytes = 1024 * 1024;
    policy.history.hard_bytes = 2 * 1024 * 1024;
    policy.history.checkpoint_every = 100;
    let clock = FixedClock::new(5000);
    let mut engine = HistoryEngine::with_clock(
        Arc::new(DocumentSnapshot::new(doc)),
        policy,
        Arc::new(clock.clone()),
    );
    let ids = FixedIds::new();
    let mut hashes = vec![engine.snapshot().state_hash().to_string()];
    for i in 0..5u32 {
        let mut scope = engine.begin_transaction();
        assert!(edit_pixel(
            &mut scope,
            &ids,
            i + 1,
            0,
            Rgba8::new((20 + i) as u8, 20, 30, 255)
        )
        .unwrap());
        engine.commit(&mut scope, ui_commit(&format!("p{i}"))).unwrap();
        hashes.push(engine.snapshot().state_hash().to_string());
        let stats = engine.stats();
        assert!(stats.entries <= 3, "entries: {}", stats.entries);
    }
    let stats = engine.stats();
    assert_eq!(stats.entries, 3);
    assert!(stats.truncated);
    assert_eq!(stats.current_depth, 3);
    let checkpoint_hash = {
        let checkpoint = engine
            .checkpoints()
            .iter()
            .filter(|(_, cp)| cp.reason == CheckpointReason::BeforeCompaction)
            .max_by_key(|(id, _)| (*id).clone())
            .map(|(_, cp)| cp)
            .unwrap();
        // After 5 commits with limit 3, oldest roots were cut; checkpoint state must match an earlier state.
        assert!(hashes.contains(&checkpoint.state_hash));
        assert_eq!(checkpoint.state_hash, checkpoint.snapshot.state_hash());
        assert_eq!(
            checkpoint.snapshot.revision(),
            checkpoint.snapshot.document().revision
        );
        checkpoint.state_hash.clone()
    };
    // Saved-state at initial becomes lost after compaction.
    assert_eq!(engine.saved_state().entry_id, None);
    assert!(engine.saved_state().lost);
    assert!(engine.is_modified());

    // Can undo through the remaining path, then nothing more.
    for _ in 0..3 {
        engine.undo().unwrap();
    }
    let err = engine.undo().unwrap_err();
    assert_eq!(err.code, ErrorCode::NothingToUndo);
    // Current state is the checkpoint base state (hash equals checkpoint hash).
    assert_eq!(engine.snapshot().state_hash(), checkpoint_hash);

    // Drop engine releases history/checkpoint/snapshot references.
    drop(engine);
    assert_eq!(arena.live_tiles(), 0);
    assert_eq!(arena.live_bytes(), 0);
}

#[test]
fn inactive_branch_eviction_limits_branch_entries() {
    let mut policy = Policy::for_tests();
    policy.history.max_entries = 100;
    policy.history.soft_bytes = 1024 * 1024;
    policy.history.hard_bytes = 2 * 1024 * 1024;
    policy.history.max_branch_entries = 1;
    policy.history.checkpoint_every = 100;
    let clock = FixedClock::new(0);
    let mut engine = HistoryEngine::with_clock(
        Arc::new(DocumentSnapshot::new(base_document())),
        policy,
        Arc::new(clock),
    );
    let ids = FixedIds::new();

    // Active line: e1, e2 (branch B). Then undo to e1 and create e3, e4 (branch C).
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 0, 0, Rgba8::new(1, 1, 1, 255)).unwrap());
    let e1 = engine
        .commit(&mut scope, ui_commit("e1"))
        .unwrap()
        .entry_id
        .unwrap();
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 1, 1, Rgba8::new(2, 2, 2, 255)).unwrap());
    let e2 = engine
        .commit(&mut scope, ui_commit("e2"))
        .unwrap()
        .entry_id
        .unwrap();
    engine.undo().unwrap(); // current e1
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 2, 2, Rgba8::new(3, 3, 3, 255)).unwrap());
    let e3 = engine
        .commit(&mut scope, ui_commit("e3"))
        .unwrap()
        .entry_id
        .unwrap();
    assert_eq!(engine.history().len(), 3); // inactive branch e2 (1 entry) allowed
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 3, 3, Rgba8::new(4, 4, 4, 255)).unwrap());
    let _e4 = engine
        .commit(&mut scope, ui_commit("e4"))
        .unwrap()
        .entry_id
        .unwrap();
    // e2 and e4 are both inactive leaves? e4 is current; only e2 inactive (1) -> still allowed.
    assert_eq!(engine.history().len(), 4);
    // Create a third branch from e3 to make two inactive leaves (e2 and e4).
    engine.undo().unwrap(); // current e3; e4 becomes inactive leaf
    let mut scope = engine.begin_transaction();
    assert!(edit_pixel(&mut scope, &ids, 4, 4, Rgba8::new(5, 5, 5, 255)).unwrap());
    let e5 = engine
        .commit(&mut scope, ui_commit("e5"))
        .unwrap()
        .entry_id
        .unwrap();
    // Now inactive entries: e2, e4 => 2 > max_branch_entries(1), so oldest inactive leaf evicted.
    assert!(engine.stats().truncated);
    assert!(
        engine.history().entry(&e2).is_none(),
        "oldest inactive leaf should be evicted"
    );
    assert!(engine.history().entry(&e1).is_some());
    assert!(engine.history().entry(&e3).is_some());
    assert!(
        engine.history().entry(&_e4).is_some(),
        "newer inactive branch kept"
    );
    assert!(engine.history().entry(&e5).is_some());
    assert!(engine.history().validate());
}

#[derive(Clone, Debug, PartialEq)]
struct ModelState {
    opacity: u8,
    name: String,
    blend: BlendMode,
    duration: u16,
    x: i32,
    y: i32,
    pixels: Vec<Rgba8>,
}

fn model_from_engine(engine: &HistoryEngine) -> ModelState {
    let snapshot = engine.snapshot();
    let doc = snapshot.document();
    let layer = doc.sprite.layer(&lid("lyr_1")).unwrap();
    let frame = &doc.sprite.frames[0];
    let cel = &doc.sprite.cels[0];
    let content = doc.contents.get(&cel.content_id).unwrap();
    let mut pixels = Vec::with_capacity(64);
    for y in 0..8u32 {
        for x in 0..8u32 {
            pixels.push(content.buffer().get_pixel(x, y).unwrap().to_rgba(None));
        }
    }
    ModelState {
        opacity: layer.opacity,
        name: layer.name.clone(),
        blend: layer.blend_mode,
        duration: frame.duration_ms,
        x: cel.x,
        y: cel.y,
        pixels,
    }
}

#[test]
fn model_based_random_history_matches_reference_tree() {
    let mut policy = Policy::for_tests();
    policy.history.max_entries = 1000;
    policy.history.soft_bytes = 1 << 30;
    policy.history.hard_bytes = 1 << 31;
    policy.history.max_branch_entries = 500;
    policy.history.checkpoint_every = 1000;
    let clock = FixedClock::new(10_000);
    let mut engine = HistoryEngine::with_clock(
        Arc::new(DocumentSnapshot::new(base_document())),
        policy,
        Arc::new(clock.clone()),
    );
    let ids = FixedIds::new();
    let initial = model_from_engine(&engine);

    // Reference tree model.
    let mut nodes: BTreeMap<usize, (Option<usize>, ModelState)> = BTreeMap::new();
    let mut preferred: BTreeMap<Option<usize>, usize> = BTreeMap::new();
    let mut children: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    let mut current: Option<usize> = None;
    let mut next_node = 0usize;
    let mut model = initial.clone();
    let mut expected_revision = 1u64;

    let mut rng: u64 = 0xC0DE_2026_1234_5678;
    let mut next = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (rng >> 33) as u32
    };

    let clone_for_commit = |state: &ModelState| state.clone();
    let apply_model_op = |op: u32, rng_val: u32, state: &mut ModelState| -> bool {
        match op % 6 {
            0 => {
                let new_opacity = (rng_val % 256) as u8;
                if state.opacity == new_opacity {
                    false
                } else {
                    state.opacity = new_opacity;
                    true
                }
            }
            1 => {
                let name = format!("L{}", rng_val % 1000);
                if state.name == name {
                    false
                } else {
                    state.name = name;
                    true
                }
            }
            2 => {
                let blend = [
                    BlendMode::Normal,
                    BlendMode::Multiply,
                    BlendMode::Screen,
                    BlendMode::Overlay,
                ][(rng_val % 4) as usize];
                if state.blend == blend {
                    false
                } else {
                    state.blend = blend;
                    true
                }
            }
            3 => {
                let duration = 1 + (rng_val % 65535) as u16;
                if state.duration == duration {
                    false
                } else {
                    state.duration = duration;
                    true
                }
            }
            4 => {
                let x = (rng_val % 11) as i32 - 5;
                let y = (rng_val % 11) as i32 - 5;
                if state.x == x && state.y == y {
                    false
                } else {
                    state.x = x;
                    state.y = y;
                    true
                }
            }
            _ => {
                let px = (rng_val % 8) as usize;
                let py = ((rng_val / 8) % 8) as usize;
                let r = ((rng_val / 64) % 256) as u8;
                let g = ((rng_val / 7) % 256) as u8;
                let b = ((rng_val / 13) % 256) as u8;
                let color = Rgba8::new(r, g, b, 255);
                let idx = py * 8 + px;
                if state.pixels[idx] == color {
                    false
                } else {
                    state.pixels[idx] = color;
                    true
                }
            }
        }
    };

    for step in 0..90 {
        let choice = next() % 100;
        if choice < 60 {
            // Commit a valid random mutation.
            let op = next();
            let rng_val = next();
            let mut candidate = model.clone();
            if !apply_model_op(op, rng_val, &mut candidate) {
                // Force a different value by flipping low bit for deterministic progress.
                let _ = apply_model_op(op, rng_val.wrapping_add(1), &mut candidate);
            }
            let old_model = model.clone();
            let mut scope = engine.begin_transaction();
            let set_result: pixora_core::CoreResult<()> = (|| {
                let mutator = scope.mutator_mut()?;
                match op % 6 {
                    0 => mutator.set_layer_opacity(&lid("lyr_1"), candidate.opacity),
                    1 => mutator.rename_layer(&lid("lyr_1"), candidate.name.clone()),
                    2 => mutator.set_layer_blend_mode(&lid("lyr_1"), candidate.blend),
                    3 => mutator.set_frame_duration(&fid("frm_1"), candidate.duration),
                    4 => mutator.set_cel_placement(
                        &lid("lyr_1"),
                        &fid("frm_1"),
                        CelPlacement {
                            x: candidate.x,
                            y: candidate.y,
                            opacity: 255,
                            z_index: 0,
                        },
                    ),
                    _ => {
                        // Find changed pixel in candidate model.
                        let mut changed = None;
                        for idx in 0..64usize {
                            if candidate.pixels[idx] != old_model.pixels[idx] {
                                changed = Some(((idx % 8) as u32, (idx / 8) as u32, candidate.pixels[idx]));
                                break;
                            }
                        }
                        if let Some((px, py, color)) = changed {
                            mutator.edit_cel_pixels(&ids, &lid("lyr_1"), &fid("frm_1"), |draft| {
                                draft.set_pixel(px, py, PixelValue::Rgba(color))
                            })?;
                        }
                        Ok(())
                    }
                }
            })();
            set_result.unwrap();
            let changed = candidate != old_model;
            clock.advance_ms(1);
            let outcome = engine
                .commit(&mut scope, ui_commit(&format!("step {step}")))
                .unwrap();
            if changed {
                assert!(!outcome.no_change, "step {step}");
                model = candidate;
                let id = next_node;
                next_node += 1;
                let parent = current;
                nodes.insert(id, (parent, model.clone()));
                children.entry(parent).or_default().push(id);
                preferred.insert(parent, id);
                current = Some(id);
                expected_revision += 1;
                assert_eq!(outcome.revision, expected_revision);
            } else {
                assert!(outcome.no_change, "step {step}");
            }
        } else if choice < 80 {
            // Undo.
            if let Some(node_id) = current {
                let parent = nodes.get(&node_id).unwrap().0;
                let outcome = engine.undo().unwrap();
                assert_eq!(outcome.direction, UndoRedoDirection::Undo);
                expected_revision += 1;
                assert_eq!(outcome.revision, expected_revision);
                current = parent;
                model = match current {
                    Some(id) => nodes.get(&id).unwrap().1.clone(),
                    None => initial.clone(),
                };
            } else {
                assert_eq!(engine.undo().unwrap_err().code, ErrorCode::NothingToUndo);
            }
        } else {
            // Redo preferred/latest child.
            let target = preferred
                .get(&current)
                .copied()
                .or_else(|| children.get(&current).and_then(|list| list.last().copied()));
            if let Some(target) = target {
                let outcome = engine.redo().unwrap();
                expected_revision += 1;
                assert_eq!(outcome.revision, expected_revision);
                current = Some(target);
                preferred.insert(nodes.get(&target).unwrap().0, target);
                model = nodes.get(&target).unwrap().1.clone();
            } else {
                assert_eq!(engine.redo().unwrap_err().code, ErrorCode::NothingToRedo);
            }
        }
        assert_eq!(engine.snapshot().revision(), expected_revision, "step {step}");
        assert_eq!(engine.history().len(), nodes.len(), "step {step}");
        assert_eq!(model_from_engine(&engine), model, "step {step}");
        assert_eq!(engine.can_undo(), current.is_some(), "step {step}");
        assert_eq!(
            engine.can_redo(),
            children.get(&current).is_some_and(|list| !list.is_empty()),
            "step {step}"
        );
        assert!(engine.history().validate(), "step {step}");
        let _ = clone_for_commit(&model);
    }
}

#[test]
fn history_origin_and_zero_duration_validation() {
    let origin = HistoryOrigin::mcp()
        .with_principal("agent-1")
        .with_agent("pixora-bot")
        .with_task("task_1");
    assert_eq!(origin.kind, HistoryOriginKind::Mcp);
    assert!(origin.coalesces_with(&HistoryOrigin::mcp().with_principal("agent-1")));
    assert!(!origin.coalesces_with(&HistoryOrigin::mcp().with_principal("agent-2")));
    let _ = (Rect::new(0, 0, 1, 1), Region::empty());

    let (engine, _clock) = engine_for(base_document());
    let mut scope = engine.begin_transaction();
    let err = scope
        .mutator_mut()
        .unwrap()
        .set_frame_duration(&fid("frm_1"), 0)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValueOutOfRange);
    assert!(engine.rollback(&mut scope));
}

#[test]
fn change_memory_sizes_are_positive_and_blocks_exceed_staging_budget() {
    let doc = base_document();
    let ids = FixedIds::new();
    let mut mutator = DocumentMutator::new(&doc, 100, 100);
    // Pixel edit needs much more than 100 bytes -> LIMIT_EXCEEDED and failed state.
    let err = mutator
        .edit_cel_pixels(&ids, &lid("lyr_1"), &fid("frm_1"), |draft| {
            draft.set_pixel(0, 0, PixelValue::Rgba(Rgba8::new(99, 0, 0, 255)))
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
    assert!(mutator.is_failed());
    // Further mutations rejected.
    let err = mutator.rename_layer(&lid("lyr_1"), "x").unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    // Overlay contains no committed pixel content (working document unchanged).
    assert_eq!(mutator.document().sprite.cels[0].content_id, cid("cnt_1"));

    let mut many = DocumentMutator::new(&doc, 1024 * 1024, 2);
    many.rename_layer(&lid("lyr_1"), "A").unwrap();
    many.set_layer_opacity(&lid("lyr_1"), 200).unwrap();
    let err = many.rename_layer(&lid("lyr_1"), "B").unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
    let _ = (
        CelContent::new,
        ContentId::parse("cnt_x").unwrap(),
        HistoryEntryId::from_generated_suffix("1"),
        Frame::new(fid("frm_x"), 1),
        LayerKind::Group,
        JsonValue::Null,
    );
}

#[test]
fn removing_middle_layer_compacts_sibling_orders_and_undo_restores_them() {
    let mut doc = base_document();
    let mut middle = Layer::new(lid("lyr_2"), LayerKind::Image, "Middle", 1);
    middle.parent_id = None;
    let mut top = Layer::new(lid("lyr_3"), LayerKind::Image, "Top", 2);
    top.parent_id = None;
    doc.sprite.layers.push(middle);
    doc.sprite.layers.push(top);
    doc.validate(&Policy::for_tests()).unwrap();
    let (mut engine, _clock) = engine_for(doc);

    let order_of = |document: &Document, id: &str| {
        document
            .sprite
            .layers
            .iter()
            .find(|layer| layer.id == lid(id))
            .map(|layer| layer.order)
    };
    let assert_orders = |document: &Document, expected: [Option<u32>; 3]| {
        assert_eq!(order_of(document, "lyr_1"), expected[0]);
        assert_eq!(order_of(document, "lyr_2"), expected[1]);
        assert_eq!(order_of(document, "lyr_3"), expected[2]);
        document.validate(&Policy::for_tests()).unwrap();
    };

    // Removing the middle sibling compacts the remaining sibling's order.
    let mut scope = engine.begin_transaction();
    scope.mutator_mut().unwrap().remove_layer(&lid("lyr_2")).unwrap();
    assert_orders(scope.document(), [Some(0), None, Some(1)]);
    let outcome = engine.commit(&mut scope, ui_commit("remove middle")).unwrap();
    assert_eq!(outcome.revision, 2);
    assert_orders(engine.snapshot().document(), [Some(0), None, Some(1)]);

    // Undo restores both the layer and the original contiguous orders.
    let undo = engine.undo().unwrap();
    assert_eq!(undo.revision, 3);
    assert_orders(engine.snapshot().document(), [Some(0), Some(1), Some(2)]);

    // Redo compacts the siblings again (revert path checks stored orders).
    let redo = engine.redo().unwrap();
    assert_eq!(redo.revision, 4);
    assert_orders(engine.snapshot().document(), [Some(0), None, Some(1)]);

    // A further committed edit validates against the compacted orders.
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .rename_layer(&lid("lyr_3"), "Renamed top")
        .unwrap();
    engine.commit(&mut scope, ui_commit("rename top")).unwrap();
    let snapshot = engine.snapshot();
    let doc = snapshot.document();
    assert_orders(doc, [Some(0), None, Some(1)]);
    assert_eq!(
        doc.sprite.layer(&lid("lyr_3")).map(|layer| layer.name.as_str()),
        Some("Renamed top")
    );
}
