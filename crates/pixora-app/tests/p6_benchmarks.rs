//! P6 smoke benchmarks B1 (open `.pixora`), B2 (save `.pixora`), B3 (import
//! PNG/ASE) and B13 (export PNG/GIF/Spritesheet/JSON/ASE), manual run only.
//! No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-app --test p6_benchmarks -- --ignored --nocapture`

use std::hint::black_box;
use std::sync::Arc;

use pixora_app::{CallOptions, PixoraApp, Principal};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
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
        .record(name, iterations, warmup, 250.0, f)
        .expect("benchmark record");
    results.push(report.result);
}

fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn color(hex: &str) -> JsonValue {
    JsonValue::object([("hex", hex.into())])
}

fn rect(x: i64, y: i64, width: i64, height: i64) -> JsonValue {
    obj(vec![
        ("x", x.into()),
        ("y", y.into()),
        ("width", width.into()),
        ("height", height.into()),
    ])
}

fn ok_true(envelope: &JsonValue) -> bool {
    envelope.get("ok").and_then(JsonValue::as_bool) == Some(true)
}

fn bench_ok(envelope: JsonValue) -> bool {
    let ok = ok_true(&envelope);
    assert!(ok, "benchmark operation failed: {}", envelope.to_json_string());
    black_box(ok)
}

fn exec_data(app: &mut PixoraApp, op: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
    let envelope = app.execute(op, params, options);
    assert!(
        ok_true(&envelope),
        "operation {op} failed: {}",
        envelope.to_json_string()
    );
    envelope.get("data").cloned().unwrap_or(JsonValue::Null)
}

fn benchmark_policy() -> Policy {
    let mut policy = Policy::for_tests();
    policy.limits.max_canvas_side = 1024;
    policy.limits.max_canvas_pixels = 1_048_576;
    policy.limits.max_layers = 64;
    policy.limits.max_frames = 256;
    policy.limits.max_tags = 64;
    policy.limits.max_plan_operations = 2048;
    policy.limits.max_page_size = 200;
    policy.limits.max_file_bytes = 64 * 1024 * 1024;
    policy.limits.max_uncompressed_bytes = 256 * 1024 * 1024;
    policy.limits.max_sprite_sheet_pixels = 64_000_000;
    policy.limits.max_gif_frames = 256;
    policy.transactions.max_staging_bytes = 1 << 30;
    policy.transactions.max_staging_commands = 100_000;
    policy.transactions.default_ttl_ms = 60_000;
    policy.transactions.max_ttl_ms = 600_000;
    policy.transactions.max_lifetime_ms = 600_000;
    policy.history.max_entries = 50_000;
    policy.history.soft_bytes = 1 << 30;
    policy.history.hard_bytes = 2 << 30;
    policy.history.checkpoint_every = 100_000;
    policy.history.max_branch_entries = 100_000;
    policy.preview.max_bytes = 16 * 1024 * 1024;
    policy.cache.scene_tile_bytes = 16 * 1024 * 1024;
    policy.cache.preview_tile_bytes = 8 * 1024 * 1024;
    policy.artifacts.max_total_bytes = 256 * 1024 * 1024;
    policy.artifacts.ttl_ms = 600_000;
    policy
}

struct BenchApp {
    app: PixoraApp,
    clock: VirtualClock,
}

fn new_app() -> BenchApp {
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(benchmark_policy(), Arc::new(clock.clone()), ids, 65_536);
    BenchApp { app, clock }
}

fn create_document(
    app: &mut PixoraApp,
    width: i64,
    height: i64,
    name: &str,
    options: &CallOptions,
) -> String {
    let data = exec_data(
        app,
        "create_document",
        obj(vec![
            ("width", width.into()),
            ("height", height.into()),
            ("color_mode", "rgba".into()),
            ("name", name.into()),
            ("duration_ms", 100.into()),
        ]),
        options,
    );
    data.get("document_id")
        .and_then(JsonValue::as_str)
        .expect("document_id")
        .to_string()
}

fn create_layer(app: &mut PixoraApp, doc: &str, name: &str, options: &CallOptions) -> String {
    let data = exec_data(
        app,
        "create_layer",
        obj(vec![("document_id", doc.into()), ("name", name.into())]),
        options,
    );
    data.get("layer_id")
        .and_then(JsonValue::as_str)
        .expect("layer_id")
        .to_string()
}

fn draw_rect(
    app: &mut PixoraApp,
    doc: &str,
    layer: &str,
    frame: Option<&str>,
    area: JsonValue,
    hex: &str,
    options: &CallOptions,
) {
    let mut pairs = vec![
        ("document_id", doc.into()),
        ("layer_id", layer.into()),
        ("rect", area),
        ("filled", true.into()),
        ("color", color(hex)),
    ];
    if let Some(frame) = frame {
        pairs.push(("frame_id", frame.into()));
    }
    exec_data(app, "draw_rectangle", obj(pairs), options);
}

fn create_frame(
    app: &mut PixoraApp,
    doc: &str,
    at_index: i64,
    duration_ms: i64,
    options: &CallOptions,
) -> String {
    let data = exec_data(
        app,
        "create_frame",
        obj(vec![
            ("document_id", doc.into()),
            ("at_index", at_index.into()),
            ("duration_ms", duration_ms.into()),
        ]),
        options,
    );
    data.get("frame_id")
        .and_then(JsonValue::as_str)
        .expect("frame_id")
        .to_string()
}

/// Builds a D2-like document: 128×128, 3 layers, 8 frames with content.
fn build_d2(app: &mut PixoraApp, options: &CallOptions) -> (String, Vec<String>, Vec<String>) {
    let doc = create_document(app, 128, 128, "bench", options);
    let context = exec_data(
        app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        options,
    );
    let l1 = context
        .get("context")
        .and_then(|c| c.get("active_layer_id"))
        .and_then(JsonValue::as_str)
        .expect("initial layer")
        .to_string();
    let first_frame = context
        .get("context")
        .and_then(|c| c.get("active_frame_id"))
        .and_then(JsonValue::as_str)
        .expect("initial frame")
        .to_string();
    let l2 = create_layer(app, &doc, "Character", options);
    let l3 = create_layer(app, &doc, "Effect", options);
    draw_rect(app, &doc, &l1, None, rect(0, 0, 128, 128), "#101820", options);
    draw_rect(app, &doc, &l2, None, rect(20, 20, 60, 60), "#FF004D", options);
    draw_rect(
        app,
        &doc,
        &l3,
        Some(&first_frame),
        rect(45, 40, 50, 50),
        "#29ADFF",
        options,
    );
    let mut frames = vec![first_frame];
    for index in 1..8 {
        let frame = create_frame(app, &doc, index, 100, options);
        if index % 2 == 0 {
            draw_rect(
                app,
                &doc,
                &l2,
                Some(&frame),
                rect(20 + index * 2, 20, 40, 40),
                "#00E436",
                options,
            );
        }
        frames.push(frame);
    }
    (doc, vec![l1, l2, l3], frames)
}

/// Builds a small multi-frame animation document (64×64, `frames` frames).
fn build_anim(app: &mut PixoraApp, frames: usize, options: &CallOptions) -> (String, Vec<String>) {
    let doc = create_document(app, 64, 64, "anim", options);
    let context = exec_data(
        app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        options,
    );
    let layer = context
        .get("context")
        .and_then(|c| c.get("active_layer_id"))
        .and_then(JsonValue::as_str)
        .expect("initial layer")
        .to_string();
    let first = context
        .get("context")
        .and_then(|c| c.get("active_frame_id"))
        .and_then(JsonValue::as_str)
        .expect("initial frame")
        .to_string();
    draw_rect(
        app,
        &doc,
        &layer,
        Some(&first),
        rect(4, 4, 16, 16),
        "#FF0000",
        options,
    );
    let mut frame_ids = vec![first];
    for index in 1..frames {
        let frame = create_frame(app, &doc, index as i64, 80 + (index as i64 % 3) * 10, options);
        let x = 4 + ((index * 5) % 40) as i64;
        let y = 4 + ((index * 7) % 40) as i64;
        draw_rect(
            app,
            &doc,
            &layer,
            Some(&frame),
            rect(x, y, 12, 12),
            "#00FF00",
            options,
        );
        frame_ids.push(frame);
    }
    (doc, frame_ids)
}

#[test]
#[ignore = "manual P6 smoke benchmark run (B1/B2/B3/B13)"]
fn p6_smoke_benchmarks() {
    let workspace = TempWorkspace::new("p6-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results: Vec<BenchResult> = Vec::new();
    let principal = Principal::ui("bench-user");
    let options = CallOptions::new(principal);
    let mut bench = new_app();
    bench
        .app
        .set_workspace_root(workspace.path("root"))
        .expect("workspace root");

    // --------------------------------------------------------------
    // B1 / B2: `.pixora` save and open
    // --------------------------------------------------------------
    let (d2_doc, _d2_layers, _d2_frames) = build_d2(&mut bench.app, &options);
    exec_data(
        &mut bench.app,
        "save_document",
        obj(vec![
            ("document_id", d2_doc.clone().into()),
            ("path", "d2.pixora".into()),
        ]),
        &options,
    );
    std::fs::copy(
        workspace.path("root/d2.pixora"),
        workspace.path("root/d2-open.pixora"),
    )
    .unwrap();
    let saved_bytes = std::fs::metadata(workspace.path("root/d2.pixora")).unwrap().len();

    record(&harness, &mut results, "p6_b1_open_pixora_d2_128", 12, 2, || {
        let opened = bench.app.execute(
            "open_document",
            obj(vec![("path", "d2-open.pixora".into())]),
            &options,
        );
        assert!(ok_true(&opened), "{}", opened.to_json_string());
        let doc_id = opened
            .get("data")
            .and_then(|d| d.get("document_id"))
            .and_then(JsonValue::as_str)
            .expect("doc id")
            .to_string();
        let closed = bench.app.execute(
            "close_document",
            obj(vec![("document_id", doc_id.into()), ("discard", true.into())]),
            &options,
        );
        bench_ok(closed);
    });

    record(
        &harness,
        &mut results,
        "p6_b2_save_pixora_d2_128_full",
        12,
        2,
        || {
            let envelope = bench.app.execute(
                "save_document",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "d2-out.pixora".into()),
                    ("overwrite", true.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );
    // Option variant: without thumbnails/preview.
    record(
        &harness,
        &mut results,
        "p6_b2_save_pixora_d2_128_no_thumbs",
        12,
        2,
        || {
            let envelope = bench.app.execute(
                "save_document",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "d2-out-lite.pixora".into()),
                    ("overwrite", true.into()),
                    (
                        "options",
                        obj(vec![
                            ("include_thumbnails", false.into()),
                            ("include_preview", false.into()),
                        ]),
                    ),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );
    let lite_bytes = std::fs::metadata(workspace.path("root/d2-out-lite.pixora"))
        .unwrap()
        .len();
    println!(
        "B2 sizes: full={saved_bytes} bytes, no_thumbs={lite_bytes} bytes (doc 128x128, 3 layers, 8 frames)"
    );

    // --------------------------------------------------------------
    // B3: import PNG / ASE
    // --------------------------------------------------------------
    exec_data(
        &mut bench.app,
        "export_png",
        obj(vec![
            ("document_id", d2_doc.clone().into()),
            ("path", "d2-frame.png".into()),
            ("overwrite", true.into()),
        ]),
        &options,
    );
    let png_bytes = std::fs::metadata(workspace.path("root/d2-frame.png"))
        .unwrap()
        .len();
    record(&harness, &mut results, "p6_b3_import_png_128", 12, 2, || {
        let opened = bench.app.execute(
            "open_document",
            obj(vec![("path", "d2-frame.png".into())]),
            &options,
        );
        assert!(ok_true(&opened), "{}", opened.to_json_string());
        let doc_id = opened
            .get("data")
            .and_then(|d| d.get("document_id"))
            .and_then(JsonValue::as_str)
            .expect("doc id")
            .to_string();
        let closed = bench.app.execute(
            "close_document",
            obj(vec![("document_id", doc_id.into()), ("discard", true.into())]),
            &options,
        );
        bench_ok(closed);
    });

    // ASE fixture (sample.aseprite, 64x64, 4 frames, 3 layers).
    let sample_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("pixora-core")
        .join("tests")
        .join("fixtures")
        .join("sample.aseprite");
    let sample_bytes = std::fs::read(&sample_path).expect("sample fixture");
    std::fs::write(workspace.path("root/sample.aseprite"), &sample_bytes).unwrap();
    record(
        &harness,
        &mut results,
        "p6_b3_import_ase_sample_64x4",
        12,
        2,
        || {
            let opened = bench.app.execute(
                "open_document",
                obj(vec![("path", "sample.aseprite".into())]),
                &options,
            );
            assert!(ok_true(&opened), "{}", opened.to_json_string());
            let doc_id = opened
                .get("data")
                .and_then(|d| d.get("document_id"))
                .and_then(JsonValue::as_str)
                .expect("doc id")
                .to_string();
            let closed = bench.app.execute(
                "close_document",
                obj(vec![("document_id", doc_id.into()), ("discard", true.into())]),
                &options,
            );
            bench_ok(closed);
        },
    );
    println!(
        "B3 sizes: png={png_bytes} bytes, ase_sample={} bytes",
        sample_bytes.len()
    );

    // --------------------------------------------------------------
    // B13: exports
    // --------------------------------------------------------------
    // PNG export (single frame of D2, RGBA8 + RGB8 + grayscale).
    record(
        &harness,
        &mut results,
        "p6_b13_export_png_128_rgba",
        10,
        2,
        || {
            let envelope = bench.app.execute(
                "export_png",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "export/frame.png".into()),
                    ("overwrite", true.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );
    record(&harness, &mut results, "p6_b13_export_png_128_rgb", 10, 2, || {
        let envelope = bench.app.execute(
            "export_png",
            obj(vec![
                ("document_id", d2_doc.clone().into()),
                ("path", "export/frame-rgb.png".into()),
                ("overwrite", true.into()),
                ("color_mode", "rgb".into()),
            ]),
            &options,
        );
        bench_ok(envelope);
    });
    record(
        &harness,
        &mut results,
        "p6_b13_export_png_128_gray",
        10,
        2,
        || {
            let envelope = bench.app.execute(
                "export_png",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "export/frame-gray.png".into()),
                    ("overwrite", true.into()),
                    ("color_mode", "grayscale".into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );

    // GIF exports: 8 and 24 frames at 64x64.
    let (anim8, _) = build_anim(&mut bench.app, 8, &options);
    let (anim24, _) = build_anim(&mut bench.app, 24, &options);
    record(&harness, &mut results, "p6_b13_export_gif_64_8f", 10, 2, || {
        let envelope = bench.app.execute(
            "export_gif",
            obj(vec![
                ("document_id", anim8.clone().into()),
                ("path", "export/anim8.gif".into()),
                ("overwrite", true.into()),
            ]),
            &options,
        );
        bench_ok(envelope);
    });
    record(&harness, &mut results, "p6_b13_export_gif_64_24f", 8, 1, || {
        let envelope = bench.app.execute(
            "export_gif",
            obj(vec![
                ("document_id", anim24.clone().into()),
                ("path", "export/anim24.gif".into()),
                ("overwrite", true.into()),
            ]),
            &options,
        );
        bench_ok(envelope);
    });
    // Sprite sheets: horizontal and packed + trim/extrude.
    record(
        &harness,
        &mut results,
        "p6_b13_export_spritesheet_d2_horizontal",
        10,
        2,
        || {
            let envelope = bench.app.execute(
                "export_spritesheet",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "export/d2-sheet.png".into()),
                    ("overwrite", true.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );
    record(
        &harness,
        &mut results,
        "p6_b13_export_spritesheet_d2_packed_trim_extrude",
        8,
        1,
        || {
            let envelope = bench.app.execute(
                "export_spritesheet",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "export/d2-packed.png".into()),
                    ("overwrite", true.into()),
                    ("type", "packed".into()),
                    ("trim", true.into()),
                    ("shape_padding", 2.into()),
                    ("extrude", 1.into()),
                    ("scale", 2.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );

    // JSON metadata.
    record(
        &harness,
        &mut results,
        "p6_b13_export_json_metadata_d2",
        12,
        2,
        || {
            let envelope = bench.app.execute(
                "export_json_metadata",
                obj(vec![
                    ("document_id", d2_doc.clone().into()),
                    ("path", "export/d2-meta.json".into()),
                    ("overwrite", true.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );

    // ASE export: D2 (128x128, 3 layers, 8 frames) and 64x64 24 frames.
    record(&harness, &mut results, "p6_b13_export_ase_d2_128", 10, 2, || {
        let envelope = bench.app.execute(
            "export_ase",
            obj(vec![
                ("document_id", d2_doc.clone().into()),
                ("path", "export/d2.aseprite".into()),
                ("overwrite", true.into()),
            ]),
            &options,
        );
        bench_ok(envelope);
    });
    record(
        &harness,
        &mut results,
        "p6_b13_export_ase_anim_64_24f",
        8,
        1,
        || {
            let envelope = bench.app.execute(
                "export_ase",
                obj(vec![
                    ("document_id", anim24.clone().into()),
                    ("path", "export/anim24.aseprite".into()),
                    ("overwrite", true.into()),
                ]),
                &options,
            );
            bench_ok(envelope);
        },
    );

    let _ = bench.clock;
    println!("P6 smoke benchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<54} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert!(results.len() >= 14);
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
}
