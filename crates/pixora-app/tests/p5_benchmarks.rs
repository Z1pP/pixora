//! P5 smoke benchmarks B5 (interactive stroke), B7 (flood fill coverage),
//! B9 (scene tile rendering/cache) and B11 (playback + onion skin), manual
//! run only. No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-app --test p5_benchmarks -- --ignored --nocapture`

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

fn create_document(app: &mut PixoraApp, width: i64, height: i64, options: &CallOptions) -> String {
    let data = exec_data(
        app,
        "create_document",
        obj(vec![
            ("width", width.into()),
            ("height", height.into()),
            ("color_mode", "rgba".into()),
            ("duration_ms", 100.into()),
        ]),
        options,
    );
    data.get("document_id")
        .and_then(JsonValue::as_str)
        .expect("document_id")
        .to_string()
}

fn add_layer(app: &mut PixoraApp, doc: &str, name: &str, options: &CallOptions) -> String {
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

fn draw_ellipse(
    app: &mut PixoraApp,
    doc: &str,
    layer: &str,
    frame: &str,
    area: JsonValue,
    hex: &str,
    options: &CallOptions,
) {
    exec_data(
        app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc.into()),
            ("layer_id", layer.into()),
            ("frame_id", frame.into()),
            ("rect", area),
            ("filled", true.into()),
            ("color", color(hex)),
        ]),
        options,
    );
}

fn create_frame(app: &mut PixoraApp, doc: &str, at_index: i64, options: &CallOptions) -> String {
    let data = exec_data(
        app,
        "create_frame",
        obj(vec![
            ("document_id", doc.into()),
            ("at_index", at_index.into()),
            ("duration_ms", 100.into()),
        ]),
        options,
    );
    data.get("frame_id")
        .and_then(JsonValue::as_str)
        .expect("frame_id")
        .to_string()
}

/// Builds a D2-like document: 256×256, 3 layers, 8 frames with content.
fn build_d2(app: &mut PixoraApp, options: &CallOptions) -> (String, Vec<String>, Vec<String>) {
    let doc = create_document(app, 256, 256, options);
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
    let l2 = add_layer(app, &doc, "Character", options);
    let l3 = add_layer(app, &doc, "Effect", options);
    // Background fill on the first frame's base layer.
    draw_rect(app, &doc, &l1, None, rect(0, 0, 256, 256), "#101820", options);
    draw_rect(app, &doc, &l2, None, rect(40, 40, 120, 120), "#FF004D", options);
    draw_ellipse(
        app,
        &doc,
        &l3,
        &first_frame,
        rect(90, 80, 110, 110),
        "#29ADFF",
        options,
    );
    let mut frames = vec![first_frame];
    for index in 1..8 {
        frames.push(create_frame(app, &doc, index, options));
    }
    // Content on a few frames for onion skin / playback scenarios.
    draw_rect(
        app,
        &doc,
        &l2,
        Some(&frames[1]),
        rect(60, 60, 60, 60),
        "#00E436",
        options,
    );
    draw_ellipse(
        app,
        &doc,
        &l3,
        &frames[2],
        rect(70, 70, 70, 70),
        "#FFEC27",
        options,
    );
    (doc, vec![l1, l2, l3], frames)
}

/// Builds a D3-like document: 1024×1024, 10 layers, 24 frames.
fn build_d3(app: &mut PixoraApp, options: &CallOptions) -> (String, Vec<String>, Vec<String>) {
    let doc = create_document(app, 1024, 1024, options);
    let context = exec_data(
        app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        options,
    );
    let first_layer = context
        .get("context")
        .and_then(|c| c.get("active_layer_id"))
        .and_then(JsonValue::as_str)
        .expect("initial layer")
        .to_string();
    let mut layers = vec![first_layer];
    for index in 1..10 {
        let layer = add_layer(app, &doc, &format!("Layer {index}"), options);
        layers.push(layer);
    }
    let palette = [
        "#101820", "#FF004D", "#29ADFF", "#00E436", "#FFEC27", "#FFA300", "#7E2553", "#AB5236", "#008751",
        "#FFF1E8",
    ];
    let rects = [
        (0, 0, 1024, 1024),
        (100, 100, 300, 300),
        (500, 180, 240, 240),
        (200, 500, 320, 200),
        (700, 600, 200, 260),
        (40, 720, 180, 180),
        (380, 300, 160, 400),
        (820, 120, 150, 150),
        (520, 760, 260, 180),
        (300, 120, 120, 120),
    ];
    for (index, layer) in layers.iter().enumerate() {
        let (x, y, w, h) = rects[index];
        draw_rect(app, &doc, layer, None, rect(x, y, w, h), palette[index], options);
    }
    let context = exec_data(
        app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        options,
    );
    let first_frame = context
        .get("context")
        .and_then(|c| c.get("active_frame_id"))
        .and_then(JsonValue::as_str)
        .expect("initial frame")
        .to_string();
    let mut frames = vec![first_frame];
    for index in 1..24 {
        frames.push(create_frame(app, &doc, index, options));
    }
    (doc, layers, frames)
}

fn initial_layer(app: &mut PixoraApp, doc: &str, options: &CallOptions) -> String {
    let context = exec_data(
        app,
        "get_context",
        obj(vec![("document_id", doc.into())]),
        options,
    );
    context
        .get("context")
        .and_then(|c| c.get("active_layer_id"))
        .and_then(JsonValue::as_str)
        .expect("active layer")
        .to_string()
}

#[test]
#[ignore = "manual P5 smoke benchmark run (B5/B7/B9/B11)"]
fn p5_smoke_benchmarks() {
    let workspace = TempWorkspace::new("p5-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results: Vec<BenchResult> = Vec::new();
    let principal = Principal::ui("bench-user");
    let options = CallOptions::new(principal);

    // B5: interactive stroke on D2.
    {
        let mut bench = new_app();
        let (doc, _layers, _frames) = build_d2(&mut bench.app, &options);
        let begin = exec_data(
            &mut bench.app,
            "begin_tool_session",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("tool_id", "pencil".into()),
                ("color", color("#FF8040")),
                ("brush", obj(vec![("size", 3.into()), ("shape", "circle".into())])),
                ("pointer", obj(vec![("x", 20.into()), ("y", 20.into())])),
            ]),
            &options,
        );
        let move_session = begin
            .get("session_id")
            .and_then(JsonValue::as_str)
            .expect("session_id")
            .to_string();
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b5_pointer_move_preview_d2",
            40,
            5,
            || {
                step = step.wrapping_add(1);
                let x = 20 + i64::from(step % 180);
                let y = 20 + i64::from((step * 3) % 180);
                let envelope = bench.app.execute(
                    "tool_pointer",
                    obj(vec![
                        ("session_id", move_session.clone().into()),
                        ("kind", "move".into()),
                        ("x", x.into()),
                        ("y", y.into()),
                    ]),
                    &options,
                );
                black_box(ok_true(&envelope));
            },
        );
        let _ = bench.app.execute(
            "tool_cancel",
            obj(vec![("session_id", move_session.into())]),
            &options,
        );

        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b5_gesture_staging_10_events_d2",
            12,
            2,
            || {
                step = step.wrapping_add(1);
                let start_x = 20 + i64::from(step % 120);
                let start_y = 20 + i64::from((step * 5) % 120);
                let begin = bench.app.execute(
                    "begin_tool_session",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("tool_id", "pencil".into()),
                        ("color", color("#FF8040")),
                        ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
                    ]),
                    &options,
                );
                let session = begin
                    .get("data")
                    .and_then(|d| d.get("session_id"))
                    .and_then(JsonValue::as_str)
                    .expect("session_id")
                    .to_string();
                let mut ok = ok_true(&begin);
                for index in 0..10i64 {
                    let kind = if index == 0 {
                        "down"
                    } else if index == 9 {
                        "up"
                    } else {
                        "move"
                    };
                    let envelope = bench.app.execute(
                        "tool_pointer",
                        obj(vec![
                            ("session_id", session.clone().into()),
                            ("kind", kind.into()),
                            ("x", (start_x + index * 2).into()),
                            ("y", (start_y + index).into()),
                        ]),
                        &options,
                    );
                    ok &= ok_true(&envelope);
                }
                let cancel =
                    bench
                        .app
                        .execute("tool_cancel", obj(vec![("session_id", session.into())]), &options);
                ok &= ok_true(&cancel);
                black_box(ok);
            },
        );

        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b5_gesture_commit_10_events_d2",
            8,
            2,
            || {
                step = step.wrapping_add(1);
                let start_x = 20 + i64::from(step % 120);
                let start_y = 20 + i64::from((step * 7) % 120);
                let begin = bench.app.execute(
                    "begin_tool_session",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("tool_id", "pencil".into()),
                        ("color", color("#40A0FF")),
                        ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
                    ]),
                    &options,
                );
                let session = begin
                    .get("data")
                    .and_then(|d| d.get("session_id"))
                    .and_then(JsonValue::as_str)
                    .expect("session_id")
                    .to_string();
                let mut ok = ok_true(&begin);
                for index in 0..10i64 {
                    let kind = if index == 0 {
                        "down"
                    } else if index == 9 {
                        "up"
                    } else {
                        "move"
                    };
                    let envelope = bench.app.execute(
                        "tool_pointer",
                        obj(vec![
                            ("session_id", session.clone().into()),
                            ("kind", kind.into()),
                            ("x", (start_x + index * 2).into()),
                            ("y", (start_y + index).into()),
                        ]),
                        &options,
                    );
                    ok &= ok_true(&envelope);
                }
                let end = bench
                    .app
                    .execute("tool_end", obj(vec![("session_id", session.into())]), &options);
                ok &= ok_true(&end);
                black_box(ok);
            },
        );
    }

    // B7: flood fill coverage 25/50/100% on D2 and 100% on a 512x512 canvas.
    {
        let mut bench = new_app();
        let doc25 = create_document(&mut bench.app, 256, 256, &options);
        let layer25 = initial_layer(&mut bench.app, &doc25, &options);
        draw_rect(
            &mut bench.app,
            &doc25,
            &layer25,
            None,
            rect(0, 0, 128, 128),
            "#0000FF",
            &options,
        );
        let doc50 = create_document(&mut bench.app, 256, 256, &options);
        let layer50 = initial_layer(&mut bench.app, &doc50, &options);
        draw_rect(
            &mut bench.app,
            &doc50,
            &layer50,
            None,
            rect(0, 0, 256, 128),
            "#0000FF",
            &options,
        );
        let doc100 = create_document(&mut bench.app, 256, 256, &options);
        let doc100_big = create_document(&mut bench.app, 512, 512, &options);

        let run_fill = |bench: &mut BenchApp, doc: &str, x: i64, y: i64, step: &mut u32| {
            *step = step.wrapping_add(1);
            let hex = if (*step).is_multiple_of(2) {
                "#00FF00"
            } else {
                "#FF00FF"
            };
            let envelope = bench.app.execute(
                "fill_area",
                obj(vec![
                    ("document_id", doc.into()),
                    ("x", x.into()),
                    ("y", y.into()),
                    ("color", color(hex)),
                ]),
                &options,
            );
            black_box(ok_true(&envelope));
        };
        let mut step = 0u32;
        record(&harness, &mut results, "p5_b7_fill_area_25pct_256", 20, 3, || {
            run_fill(&mut bench, &doc25, 64, 64, &mut step)
        });
        let mut step = 0u32;
        record(&harness, &mut results, "p5_b7_fill_area_50pct_256", 20, 3, || {
            run_fill(&mut bench, &doc50, 128, 64, &mut step)
        });
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b7_fill_area_100pct_256",
            10,
            2,
            || run_fill(&mut bench, &doc100, 128, 128, &mut step),
        );
        let mut step = 0u32;
        record(&harness, &mut results, "p5_b7_fill_area_100pct_512", 4, 1, || {
            run_fill(&mut bench, &doc100_big, 256, 256, &mut step)
        });
    }

    // B9: scene tile rendering / cache on D2 and a cold tile on D3.
    {
        let mut bench = new_app();
        let (doc, layers, _frames) = build_d2(&mut bench.app, &options);
        let edit_layer = layers[1].clone();
        let tile0 = obj(vec![("tx", 0.into()), ("ty", 0.into())]);
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b9_edit_plus_cold_tile_d2",
            24,
            3,
            || {
                step = step.wrapping_add(1);
                let x = i64::from(step % 64);
                let y = i64::from((step * 3) % 64);
                let edit = bench.app.execute(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", edit_layer.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color("#80FF40")),
                    ]),
                    &options,
                );
                let envelope = bench.app.execute(
                    "get_render_tiles",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("tiles", JsonValue::array([tile0.clone()])),
                    ]),
                    &options,
                );
                black_box(ok_true(&edit) && ok_true(&envelope));
            },
        );
        record(&harness, &mut results, "p5_b9_hit_tile_d2", 60, 5, || {
            let envelope = bench.app.execute(
                "get_render_tiles",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("tiles", JsonValue::array([tile0.clone()])),
                ]),
                &options,
            );
            black_box(ok_true(&envelope));
        });
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b9_edit_plus_full_frame_tiles_d2",
            8,
            1,
            || {
                step = step.wrapping_add(1);
                let x = i64::from(step % 256);
                let y = i64::from((step * 5) % 256);
                let edit = bench.app.execute(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", edit_layer.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color("#40C0FF")),
                    ]),
                    &options,
                );
                let envelope = bench.app.execute(
                    "get_render_tiles",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("region", rect(0, 0, 256, 256)),
                    ]),
                    &options,
                );
                black_box(ok_true(&edit) && ok_true(&envelope));
            },
        );
        let stats = bench.app.render_cache_stats();
        let scene_stats = stats.get("scene").cloned().unwrap_or(JsonValue::Null);
        println!(
            "B9 D2 scene cache stats after run: {}",
            scene_stats.to_json_string()
        );
    }
    {
        let mut bench = new_app();
        let (doc, layers, _frames) = build_d3(&mut bench.app, &options);
        let edit_layer = layers[9].clone();
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b9_edit_plus_cold_tile_1024_d3",
            8,
            1,
            || {
                step = step.wrapping_add(1);
                let tx = i64::from(step % 16);
                let ty = i64::from((step * 5) % 16);
                let x = tx * 64 + i64::from(step % 64);
                let y = ty * 64 + i64::from((step * 7) % 64);
                let edit = bench.app.execute(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", edit_layer.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color("#FFFFFF")),
                    ]),
                    &options,
                );
                let envelope = bench.app.execute(
                    "get_render_tiles",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        (
                            "tiles",
                            JsonValue::array([obj(vec![("tx", tx.into()), ("ty", ty.into())])]),
                        ),
                    ]),
                    &options,
                );
                black_box(ok_true(&edit) && ok_true(&envelope));
            },
        );
        let stats = bench.app.render_cache_stats();
        let scene_stats = stats.get("scene").cloned().unwrap_or(JsonValue::Null);
        println!(
            "B9 D3 scene cache stats after run: {}",
            scene_stats.to_json_string()
        );
    }

    // B11: playback tick on D6 (64x64, 4 layers, 200 frames) and onion preview.
    {
        let mut bench = new_app();
        let doc = create_document(&mut bench.app, 64, 64, &options);
        let context = exec_data(
            &mut bench.app,
            "get_context",
            obj(vec![("document_id", doc.clone().into())]),
            &options,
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
        let l2 = add_layer(&mut bench.app, &doc, "Character", &options);
        let l3 = add_layer(&mut bench.app, &doc, "Effect", &options);
        let l4 = add_layer(&mut bench.app, &doc, "Overlay", &options);
        draw_rect(
            &mut bench.app,
            &doc,
            &l1,
            None,
            rect(0, 0, 64, 64),
            "#101820",
            &options,
        );
        draw_rect(
            &mut bench.app,
            &doc,
            &l2,
            None,
            rect(8, 8, 24, 24),
            "#FF004D",
            &options,
        );
        draw_ellipse(
            &mut bench.app,
            &doc,
            &l3,
            &first_frame,
            rect(20, 20, 24, 24),
            "#29ADFF",
            &options,
        );
        draw_rect(
            &mut bench.app,
            &doc,
            &l4,
            None,
            rect(4, 4, 8, 8),
            "#FFF1E8",
            &options,
        );
        for index in 1..200 {
            create_frame(&mut bench.app, &doc, index, &options);
        }
        let context = exec_data(
            &mut bench.app,
            "get_context",
            obj(vec![("document_id", doc.clone().into())]),
            &options,
        );
        let context_id = context
            .get("context_id")
            .and_then(JsonValue::as_str)
            .expect("context_id")
            .to_string();
        let play = exec_data(
            &mut bench.app,
            "playback_play",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("context_id", context_id.clone().into()),
                ("mode", "loop".into()),
            ]),
            &options,
        );
        assert_eq!(
            play.get("playback")
                .and_then(|p| p.get("status"))
                .and_then(JsonValue::as_str),
            Some("playing")
        );
        record(
            &harness,
            &mut results,
            "p5_b11_playback_tick_200_frames_d6",
            60,
            5,
            || {
                bench.clock.advance_ms(100);
                let envelope = bench.app.execute(
                    "get_playback_state",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("context_id", context_id.clone().into()),
                    ]),
                    &options,
                );
                black_box(ok_true(&envelope));
            },
        );
        let _ = bench.app.execute(
            "playback_stop",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("context_id", context_id.into()),
            ]),
            &options,
        );
    }
    {
        let mut bench = new_app();
        let (doc, layers, frames) = build_d2(&mut bench.app, &options);
        let target_frame = frames[1].clone();
        let ghost_frame = frames[2].clone();
        let ghost_layer = layers[1].clone();
        let preview_params = |onion: bool| {
            let mut pairs = vec![
                ("document_id", doc.clone().into()),
                ("target", "frame".into()),
                ("frame_id", target_frame.clone().into()),
                ("scale", 1.into()),
            ];
            if onion {
                pairs.push((
                    "onion_skin",
                    obj(vec![
                        ("enabled", true.into()),
                        ("type", "red_blue_tint".into()),
                        ("position", "behind".into()),
                        ("prev_frames", 1.into()),
                        ("next_frames", 1.into()),
                        ("opacity_base", 96.into()),
                        ("opacity_step", 28.into()),
                    ]),
                ));
            }
            obj(pairs)
        };
        // Warm both caches before timing.
        let _ = exec_data(
            &mut bench.app,
            "get_document_preview",
            preview_params(false),
            &options,
        );
        record(
            &harness,
            &mut results,
            "p5_b11_frame_preview_no_onion_d2",
            30,
            3,
            || {
                let envelope = bench
                    .app
                    .execute("get_document_preview", preview_params(false), &options);
                black_box(ok_true(&envelope));
            },
        );
        let _ = exec_data(
            &mut bench.app,
            "get_document_preview",
            preview_params(true),
            &options,
        );
        record(
            &harness,
            &mut results,
            "p5_b11_frame_preview_onion_warm_d2",
            30,
            3,
            || {
                let envelope = bench
                    .app
                    .execute("get_document_preview", preview_params(true), &options);
                black_box(ok_true(&envelope));
            },
        );
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p5_b11_onion_preview_after_ghost_edit_d2",
            10,
            1,
            || {
                step = step.wrapping_add(1);
                let x = 20 + i64::from(step % 60);
                let y = 20 + i64::from((step * 3) % 60);
                let edit = bench.app.execute(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("layer_id", ghost_layer.clone().into()),
                        ("frame_id", ghost_frame.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color("#FFEC27")),
                    ]),
                    &options,
                );
                let envelope = bench
                    .app
                    .execute("get_document_preview", preview_params(true), &options);
                black_box(ok_true(&edit) && ok_true(&envelope));
            },
        );
        let stats = bench.app.render_cache_stats();
        let preview_stats = stats.get("preview").cloned().unwrap_or(JsonValue::Null);
        println!(
            "B11 preview cache stats after onion run: {}",
            preview_stats.to_json_string()
        );
    }

    println!("P5 smoke benchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<48} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert!(results.len() >= 14);
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
}
