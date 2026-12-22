//! Stage 4 Core tests: bounded revision ledger, revision epoch, eviction caps
//! and Arc-sharing memory behavior.

mod support;

use std::sync::Arc;

use pixora_core::color::{PixelValue, Rgba8};
use pixora_core::document::DocumentSnapshot;
use pixora_core::history::{CommitOptions, HistoryEngine, HistoryOrigin, RevisionKind};
use pixora_core::model::Document;
use pixora_core::policy::Policy;
use pixora_core::ports::{IdGenerator, SystemIdGenerator};
use pixora_core::util::{ContentId, FrameId, HistoryEpochId, LayerId};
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

fn base_document() -> Document {
    let mut doc = empty_doc(pixora_core::color::ColorMode::Rgba, 8, 8);
    let buffer = rgba_solid(&doc.tile_arena, 8, 8, Rgba8::opaque(10, 20, 30));
    insert_content(&mut doc, "cnt_1", buffer);
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 0, 0, 255, 0);
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn engine_for(doc: Document, policy: Policy) -> (HistoryEngine, FixedClock) {
    let clock = FixedClock::new(10_000);
    let epoch = HistoryEpochId::parse("ep_testgen1").unwrap();
    let engine = HistoryEngine::with_clock_and_epoch(
        Arc::new(DocumentSnapshot::new(doc)),
        policy,
        Arc::new(clock.clone()),
        epoch,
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

fn commit_options(label: &str) -> CommitOptions {
    CommitOptions::new(label, HistoryOrigin::ui())
}

#[test]
fn revision_epoch_is_stable_across_history_and_ledger_records_states() {
    let doc = base_document();
    let (mut engine, _clock) = engine_for(doc, Policy::for_tests());
    let epoch = engine.revision_epoch().clone();
    assert_eq!(epoch.as_str(), "ep_testgen1");
    assert_eq!(engine.retained_revision_range(), Some((1, 1)));
    let initial = engine.snapshot_at_revision(1).expect("initial snapshot");
    assert_eq!(initial.revision(), 1);
    assert_eq!(initial.state_hash(), engine.snapshot().state_hash());
    assert_eq!(engine.ledger_stats().records, 1);
    assert!(engine.ledger_stats().estimated_bytes > 0);

    let ids = FixedIds::new();
    let mut scope = engine.begin_transaction();
    edit_pixel(&mut scope, &ids, 2, 3, Rgba8::new(200, 10, 20, 255)).unwrap();
    let outcome = engine.commit(&mut scope, commit_options("Draw pixels")).unwrap();
    assert_eq!(outcome.revision, 2);
    assert_eq!(engine.revision_epoch(), &epoch);
    let rev2 = engine.snapshot_at_revision(2).expect("commit snapshot");
    assert_eq!(rev2.revision(), 2);
    assert_eq!(
        engine.revision_ledger().record(2).unwrap().kind,
        RevisionKind::Commit
    );
    assert_eq!(
        engine.revision_ledger().record(2).unwrap().history_entry_id,
        outcome.entry_id
    );
    assert!(engine.revision_ledger().record(2).unwrap().dirty.is_some());

    let undo = engine.undo().unwrap();
    assert_eq!(undo.revision, 3);
    assert_eq!(engine.revision_epoch(), &epoch);
    assert_eq!(
        engine.revision_ledger().record(3).unwrap().kind,
        RevisionKind::Undo
    );
    let rev3 = engine.snapshot_at_revision(3).unwrap();
    assert_eq!(rev3.revision(), 3);
    assert_eq!(rev3.state_hash(), initial.state_hash());

    let redo = engine.redo().unwrap();
    assert_eq!(redo.revision, 4);
    assert_eq!(engine.revision_epoch(), &epoch);
    assert_eq!(
        engine.revision_ledger().record(4).unwrap().kind,
        RevisionKind::Redo
    );
    assert_eq!(engine.retained_revision_range(), Some((1, 4)));
    assert_eq!(
        engine.snapshot_at_revision(4).unwrap().state_hash(),
        rev2.state_hash()
    );

    // No-op commit does not add a revision record.
    let mut noop_scope = engine.begin_transaction();
    let no_change = engine.commit(&mut noop_scope, commit_options("Noop")).unwrap();
    assert!(no_change.no_change);
    assert!(engine.snapshot_at_revision(5).is_none());
    assert_eq!(engine.retained_revision_range(), Some((1, 4)));
}

#[test]
fn ledger_count_and_byte_caps_evict_oldest_and_keep_newest() {
    let mut policy = Policy::for_tests();
    policy.ai_context.max_revision_history = 3;
    policy.ai_context.max_revision_history_bytes = u64::MAX / 4;
    let doc = base_document();
    let (mut engine, _clock) = engine_for(doc, policy);
    let ids = FixedIds::new();
    for index in 0..4u32 {
        let mut scope = engine.begin_transaction();
        edit_pixel(
            &mut scope,
            &ids,
            index % 8,
            (index + 1) % 8,
            Rgba8::new(100 + index as u8, 0, 0, 255),
        )
        .unwrap();
        engine
            .commit(&mut scope, commit_options(&format!("Edit {index}")))
            .unwrap();
    }
    // Revisions: 1 (initial), 2..5 (commits); count cap 3 keeps 3,4,5.
    assert_eq!(engine.retained_revision_range(), Some((3, 5)));
    assert!(engine.snapshot_at_revision(1).is_none());
    assert!(engine.snapshot_at_revision(2).is_none());
    assert!(engine.snapshot_at_revision(3).is_some());
    assert!(engine.snapshot_at_revision(5).is_some());
    assert_eq!(engine.ledger_stats().records, 3);

    // Byte cap: tiny cap retains only the newest record.
    let mut policy = Policy::for_tests();
    policy.ai_context.max_revision_history = 32;
    policy.ai_context.max_revision_history_bytes = 1;
    let doc = base_document();
    let (mut engine, _clock) = engine_for(doc, policy);
    let ids = FixedIds::new();
    for index in 0..3u32 {
        let mut scope = engine.begin_transaction();
        edit_pixel(
            &mut scope,
            &ids,
            index,
            0,
            Rgba8::new(10 + index as u8, 1, 2, 255),
        )
        .unwrap();
        engine.commit(&mut scope, commit_options("edit")).unwrap();
    }
    let stats = engine.ledger_stats();
    assert_eq!(stats.records, 1);
    assert_eq!(stats.oldest, Some(4));
    assert_eq!(stats.current, Some(4));
    assert_eq!(engine.retained_revision_range(), Some((4, 4)));
    assert!(engine.snapshot_at_revision(4).is_some());
}

#[test]
fn ledger_shares_content_handles_for_structural_commits_and_has_deterministic_estimate() {
    let mut policy = Policy::for_tests();
    policy.ai_context.max_revision_history = 32;
    let doc = base_document();
    let (mut engine, _clock) = engine_for(doc, policy);
    let initial = engine.snapshot();
    let initial_content = initial
        .document()
        .contents
        .get(&cid("cnt_1"))
        .cloned()
        .expect("content handle");
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .rename_layer(&lid("lyr_1"), "Renamed")
        .unwrap();
    let outcome = engine.commit(&mut scope, commit_options("rename")).unwrap();
    assert_eq!(outcome.revision, 2);
    let next = engine.snapshot_at_revision(2).unwrap();
    let next_content = next
        .document()
        .contents
        .get(&cid("cnt_1"))
        .cloned()
        .expect("content handle");
    assert!(
        Arc::ptr_eq(&initial_content, &next_content),
        "structural-only commit must share CelContent Arc"
    );
    let rec1 = engine.revision_ledger().record(1).unwrap();
    let rec2 = engine.revision_ledger().record(2).unwrap();
    assert_eq!(
        rec1.estimated_bytes,
        pixora_core::history::estimate_record_bytes(&initial, rec1.dirty.as_ref())
    );
    assert_eq!(
        rec2.estimated_bytes,
        pixora_core::history::estimate_record_bytes(&next, rec2.dirty.as_ref())
    );
    assert!(rec1.estimated_bytes > 0 && rec2.estimated_bytes > 0);
    assert_eq!(
        engine.ledger_stats().estimated_bytes,
        rec1.estimated_bytes + rec2.estimated_bytes
    );
}

#[test]
fn history_epoch_ids_are_generated_and_policy_validates_ai_context() {
    let generator = SystemIdGenerator::new();
    let first = generator.next_history_epoch_id();
    let second = generator.next_history_epoch_id();
    assert!(first.as_str().starts_with("ep_"));
    assert_eq!(first.suffix().len(), 26);
    assert_ne!(first, second);
    assert!(HistoryEpochId::parse(first.as_str()).is_ok());

    let policy = Policy::default();
    assert_eq!(policy.ai_context.max_revision_history, 32);
    assert_eq!(policy.ai_context.max_revision_history_bytes, 64 * 1024 * 1024);
    assert_eq!(policy.ai_context.default_token_budget, 2000);
    assert_eq!(policy.ai_context.min_token_budget, 256);
    assert_eq!(policy.ai_context.max_token_budget, 16000);
    assert_eq!(policy.ai_context.default_delta_max_changes, 200);
    assert_eq!(policy.ai_context.max_delta_max_changes, 1000);
    assert_eq!(policy.ai_context.max_palette_entry_changes, 32);
    assert_eq!(policy.ai_context.default_region_colors, 64);
    assert_eq!(policy.ai_context.max_region_colors, 256);
    assert_eq!(policy.ai_context.max_region_pixels, 4_194_304);
    assert_eq!(policy.ai_context.max_diff_pixels, 4_194_304);
    assert_eq!(policy.ai_context.default_max_changed_regions, 16);
    assert_eq!(policy.ai_context.max_changed_regions, 64);
    policy.validate().unwrap();
    Policy::for_tests().validate().unwrap();

    let mut invalid = Policy::default();
    invalid.ai_context.min_token_budget = invalid.ai_context.default_token_budget + 1;
    assert!(invalid.validate().is_err());
    let mut invalid = Policy::default();
    invalid.ai_context.max_palette_entry_changes = invalid.ai_context.max_palette_entries + 1;
    assert!(invalid.validate().is_err());
    let mut invalid = Policy::default();
    invalid.ai_context.max_region_pixels = 0;
    assert!(invalid.validate().is_err());
    let json = Policy::for_tests().to_json();
    assert!(json.get("ai_context").is_some());
}
