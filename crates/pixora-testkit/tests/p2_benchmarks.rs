//! P2 micro-benchmark scaffold: history commit/undo and CPU rendering/caching
//! (manual run, no CI thresholds).
//!
//! Run with:
//! `cargo test -p pixora-testkit --test p2_benchmarks -- --ignored --nocapture`
//!
//! Absolute numbers are environment-dependent (debug test profile on the
//! authoring machine) and are printed only for observation; baseline files are
//! not committed.

use std::hint::black_box;
use std::sync::Arc;

use pixora_core::color::{BlendMode, ColorMode, PixelFormat, PixelValue, Rgba8};
use pixora_core::document::DocumentSnapshot;
use pixora_core::history::{CommitOptions, HistoryEngine, HistoryOrigin};
use pixora_core::model::{CanvasSpec, Cel, Document, Frame, Layer, LayerKind, Sprite};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::policy::Policy;
use pixora_core::render::{Compositor, RenderRequest, RenderService};
use pixora_core::util::{ContentId, DocumentId, FrameId, LayerId};
use pixora_testkit::{BenchHarness, BenchResult, DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn record(
    harness: &BenchHarness,
    results: &mut Vec<BenchResult>,
    name: &str,
    iterations: u32,
    warmup: u32,
    f: impl FnMut(),
) {
    let report = harness
        .record(name, iterations, warmup, 100.0, f)
        .expect("benchmark record");
    results.push(report.result);
}

fn solid_rgba(arena: &Arc<TileArena>, width: u32, height: u32, color: Rgba8) -> PixelBuffer {
    let mut raw = Vec::with_capacity(width as usize * height as usize * 4);
    for _ in 0..(width as usize * height as usize) {
        raw.extend_from_slice(&color.to_array());
    }
    PixelBuffer::from_raw(PixelFormat::Rgba8, width, height, 0, &raw, Arc::clone(arena)).unwrap()
}

fn insert_content(doc: &mut Document, id: &str, buffer: PixelBuffer) -> ContentId {
    let content_id = ContentId::parse(id).unwrap();
    doc.contents.insert(CelContent::new(content_id.clone(), buffer));
    content_id
}

/// One-layer document (`lyr_000001`, `frm_000001`) with a solid full-size cel.
fn single_layer_doc(width: u32, height: u32) -> (Document, LayerId, FrameId) {
    let arena = Arc::new(TileArena::new());
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), ColorMode::Rgba);
    let layer_id = LayerId::parse("lyr_000001").unwrap();
    let frame_id = FrameId::parse("frm_000001").unwrap();
    sprite.layers = vec![Layer::new(layer_id.clone(), LayerKind::Image, "Layer 1", 0)];
    sprite.frames = vec![Frame::new(frame_id.clone(), 100)];
    let mut doc = Document::new(
        DocumentId::parse("doc_000001").unwrap(),
        sprite,
        ContentStore::new(),
        arena,
    );
    let buffer = solid_rgba(&doc.tile_arena, width, height, Rgba8::opaque(30, 40, 50));
    let content = insert_content(&mut doc, "cnt_base-01", buffer);
    let cel = Cel::new(layer_id.clone(), frame_id.clone(), content, 0, 0);
    doc.sprite.cels = vec![cel];
    doc.validate(&Policy::for_tests()).unwrap();
    (doc, layer_id, frame_id)
}

/// Multi-layer 64x64 document: four full-size RGBA layers with different blend
/// modes (Normal, Multiply, Screen, Overlay).
fn layered_render_doc(width: u32, height: u32, layers: usize) -> Document {
    let arena = Arc::new(TileArena::new());
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), ColorMode::Rgba);
    sprite.frames = vec![Frame::new(FrameId::parse("frm_000001").unwrap(), 100)];
    let mut doc = Document::new(
        DocumentId::parse("doc_000002").unwrap(),
        sprite,
        ContentStore::new(),
        arena,
    );
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
    ];
    let mut layers_vec = Vec::new();
    let mut cels = Vec::new();
    for (index, mode) in modes.iter().enumerate().take(layers) {
        let layer_id = LayerId::parse(&format!("lyr_render-{index}")).unwrap();
        let mut layer = Layer::new(layer_id.clone(), LayerKind::Image, "Layer", index as u32);
        layer.blend_mode = *mode;
        layers_vec.push(layer);
        let color = Rgba8::new((40 + index * 50) as u8, 90, 140, 200);
        let buffer = solid_rgba(&doc.tile_arena, width, height, color);
        let content = insert_content(&mut doc, &format!("cnt_render-{index}"), buffer);
        cels.push(Cel::new(
            layer_id,
            FrameId::parse("frm_000001").unwrap(),
            content,
            0,
            0,
        ));
    }
    doc.sprite.layers = layers_vec;
    doc.sprite.cels = cels;
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

#[test]
#[ignore = "manual P2 benchmark run (see module docs)"]
fn p2_microbenchmarks() {
    let workspace = TempWorkspace::new("p2-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();
    let ids = DeterministicIdGenerator::new();

    // 1. History: begin tx + one pixel edit + commit on an 8x8 document.
    {
        let (doc, layer_id, frame_id) = single_layer_doc(8, 8);
        let mut policy = Policy::for_tests();
        policy.history.max_entries = 100_000;
        policy.history.soft_bytes = 1 << 30;
        policy.history.hard_bytes = 1 << 31;
        policy.history.max_branch_entries = 100_000;
        policy.history.checkpoint_every = 100_000;
        let clock = VirtualClock::new(1_700_000_000_000);
        let mut engine =
            HistoryEngine::with_clock(Arc::new(DocumentSnapshot::new(doc)), policy, Arc::new(clock));
        let mut step = 0u32;
        record(&harness, &mut results, "history_commit_pixel_8x8", 40, 3, || {
            step = step.wrapping_add(1);
            let x = step % 8;
            let y = (step / 8) % 8;
            let mut scope = engine.begin_transaction();
            scope
                .mutator_mut()
                .unwrap()
                .edit_cel_pixels(&ids, &layer_id, &frame_id, |draft| {
                    draft.set_pixel(x, y, PixelValue::Rgba(Rgba8::new(200, 10, 20, 255)))
                })
                .unwrap();
            let outcome = engine
                .commit(&mut scope, CommitOptions::new("px", HistoryOrigin::ui()))
                .unwrap();
            black_box(outcome.revision);
        });
    }

    // 2. History: undo + redo round-trip of one committed pixel edit (8x8).
    {
        let (doc, layer_id, frame_id) = single_layer_doc(8, 8);
        let mut policy = Policy::for_tests();
        policy.history.max_entries = 100_000;
        policy.history.soft_bytes = 1 << 30;
        policy.history.hard_bytes = 1 << 31;
        policy.history.max_branch_entries = 100_000;
        policy.history.checkpoint_every = 100_000;
        let clock = VirtualClock::new(1_700_000_000_000);
        let mut engine =
            HistoryEngine::with_clock(Arc::new(DocumentSnapshot::new(doc)), policy, Arc::new(clock));
        let mut scope = engine.begin_transaction();
        scope
            .mutator_mut()
            .unwrap()
            .edit_cel_pixels(&ids, &layer_id, &frame_id, |draft| {
                draft.set_pixel(3, 4, PixelValue::Rgba(Rgba8::new(200, 10, 20, 255)))
            })
            .unwrap();
        engine
            .commit(&mut scope, CommitOptions::new("px", HistoryOrigin::ui()))
            .unwrap();
        record(
            &harness,
            &mut results,
            "history_undo_redo_pixel_8x8",
            40,
            3,
            || {
                let undo = engine.undo().unwrap();
                black_box(undo.revision);
                let redo = engine.redo().unwrap();
                black_box(redo.revision);
            },
        );
    }

    // 3. Staging overlay: 100 sequential pixel edits of one cel collapse into a
    //    single content delta + SetCelContent at finalize (16x16 document).
    {
        let (doc, layer_id, frame_id) = single_layer_doc(16, 16);
        record(
            &harness,
            &mut results,
            "history_mutator_100_edits_collapsed_16x16",
            10,
            2,
            || {
                let mut mutator = pixora_core::history::DocumentMutator::new(&doc, 64 * 1024 * 1024, 5000);
                for i in 0..100u32 {
                    let x = i % 16;
                    let y = (i / 16) % 16;
                    mutator
                        .edit_cel_pixels(&ids, &layer_id, &frame_id, |draft| {
                            draft.set_pixel(x, y, PixelValue::Rgba(Rgba8::new((i & 0xFF) as u8, 7, 9, 255)))
                        })
                        .unwrap();
                }
                let (working, changeset) = mutator.finish().unwrap();
                black_box((working.revision, changeset.changes.len()));
            },
        );
    }

    // 4. Direct CPU render: 64x64 canvas, four full-size layers with different
    //    blend modes (uncached, tile-by-tile).
    {
        let doc = layered_render_doc(64, 64, 4);
        let request = RenderRequest::scene(FrameId::parse("frm_000001").unwrap());
        record(&harness, &mut results, "render_64x64_four_layers", 10, 2, || {
            let surface = Compositor::render(&doc, &request).unwrap();
            black_box(surface.get_pixel(0, 0));
        });
    }

    // 5. Cached render hit: 128x128 canvas (2x2 tiles), single layer; cache is
    //    warmed before measurement, each sample re-renders from cached tiles.
    {
        let (doc, ..) = single_layer_doc(128, 128);
        let snapshot = Arc::new(DocumentSnapshot::new(doc));
        let policy = Policy::for_tests();
        let mut service = RenderService::with_cache_bytes(policy, 1024 * 1024);
        let request = RenderRequest::scene(FrameId::parse("frm_000001").unwrap());
        // Warm the cache before the harness starts measuring.
        let warm = service.render(&snapshot, &request).unwrap();
        assert_eq!(warm.size(), (128, 128));
        record(
            &harness,
            &mut results,
            "render_cache_hit_128x128_4tiles",
            20,
            3,
            || {
                let surface = service.render(&snapshot, &request).unwrap();
                black_box(surface.get_pixel(64, 64));
            },
        );
        let stats = service.cache_stats();
        assert!(stats.hits >= 20, "hit benchmark unexpectedly missed cache");
    }

    // 6. Cached render miss: same 128x128 setup, cache cleared before each sample.
    {
        let (doc, ..) = single_layer_doc(128, 128);
        let snapshot = Arc::new(DocumentSnapshot::new(doc));
        let policy = Policy::for_tests();
        let mut service = RenderService::with_cache_bytes(policy, 1024 * 1024);
        let request = RenderRequest::scene(FrameId::parse("frm_000001").unwrap());
        record(
            &harness,
            &mut results,
            "render_cache_miss_128x128_4tiles",
            20,
            3,
            || {
                service.cache_mut().clear();
                let surface = service.render(&snapshot, &request).unwrap();
                black_box(surface.get_pixel(64, 64));
            },
        );
        let stats = service.cache_stats();
        assert!(stats.misses >= 20, "miss benchmark unexpectedly hit cache");
    }

    println!("P2 microbenchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<44} iterations={:<4} min={:<10} median={:<10} p95={:<10} mean={:<10}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert_eq!(results.len(), 6);
    assert!(results.iter().all(|result| result.median_ns <= result.p95_ns));
}
