//! Stage 7 manual smoke benchmarks for the AI Context + planner operations on
//! a multi-layer/frame document. No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-app --test p16_ai_context_benchmarks -- --ignored --nocapture`

use std::hint::black_box;
use std::sync::Arc;

use pixora_app::{CallOptions, PixoraApp, Principal};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
use pixora_testkit::{BenchHarness, BenchResult, DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn color(hex: &str) -> JsonValue {
    obj(vec![("hex", hex.into())])
}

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

fn exec(app: &mut PixoraApp, op: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
    let envelope = app.execute(op, params, options);
    assert_eq!(
        envelope.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "{op} failed: {}",
        envelope.to_json_string()
    );
    envelope.get("data").cloned().unwrap_or(JsonValue::Null)
}

fn benchmark_policy() -> Policy {
    let mut policy = Policy::for_tests();
    policy.limits.max_canvas_side = 512;
    policy.limits.max_canvas_pixels = 262_144;
    policy.limits.max_layers = 64;
    policy.limits.max_frames = 128;
    policy.limits.max_tags = 32;
    policy.limits.max_plan_operations = 512;
    policy.transactions.max_staging_bytes = 64 * 1024 * 1024;
    policy.transactions.max_staging_commands = 10_000;
    policy.history.max_entries = 10_000;
    policy.history.soft_bytes = 64 * 1024 * 1024;
    policy.history.hard_bytes = 128 * 1024 * 1024;
    policy.ai_context.max_revision_history = 64;
    policy.ai_context.max_revision_history_bytes = 64 * 1024 * 1024;
    policy.artifacts.max_total_bytes = 64 * 1024 * 1024;
    policy.artifacts.ttl_ms = 600_000;
    policy
}

fn setup() -> (
    PixoraApp,
    String,
    String,
    String,
    i64,
    String,
    String,
    JsonValue,
    JsonValue,
) {
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let mut app = PixoraApp::with_ports(benchmark_policy(), Arc::new(clock), ids);
    let options = CallOptions::new(Principal::ui("bench-ui"));
    let created = exec(
        &mut app,
        "create_document",
        obj(vec![
            ("width", 128.into()),
            ("height", 128.into()),
            ("color_mode", "rgba".into()),
            ("name", "Bench 128".into()),
        ]),
        &options,
    );
    let doc = created
        .get("document_id")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    let layer = created
        .get("layer_id")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    let frame = created
        .get("frame_id")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    // Populate several layers/frames and a history of commits.
    for i in 0..3 {
        let extra = exec(
            &mut app,
            "create_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("name", format!("Layer {}", i + 2).into()),
            ]),
            &options,
        );
        let extra_layer = extra
            .get("layer_id")
            .and_then(JsonValue::as_str)
            .unwrap()
            .to_string();
        exec(
            &mut app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", extra_layer.clone().into()),
                ("frame_id", frame.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", (4 + i * 8).into()),
                        ("y", (4 + i * 8).into()),
                        ("width", 20.into()),
                        ("height", 20.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color(["#FF0000", "#00FF00", "#0000FF"][i as usize])),
            ]),
            &options,
        );
        let frame2 = exec(
            &mut app,
            "create_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("at_index", 1.into()),
                ("duration_ms", 90.into()),
            ]),
            &options,
        );
        let frame2_id = frame2
            .get("frame_id")
            .and_then(JsonValue::as_str)
            .unwrap()
            .to_string();
        exec(
            &mut app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", extra_layer.into()),
                ("frame_id", frame2_id.into()),
                ("x", (i * 3 + 1).into()),
                ("y", (i * 3 + 2).into()),
                ("color", color("#FFFFFF")),
            ]),
            &options,
        );
    }
    exec(
        &mut app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "idle".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
            ("direction", "forward".into()),
            ("repeat", 0.into()),
        ]),
        &options,
    );
    let base = exec(
        &mut app,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "standard".into()),
        ]),
        &options,
    );
    let epoch = base
        .get("revision_epoch")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    let hash = base
        .get("state_hash")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    let rev = base.get("revision").and_then(JsonValue::as_i64).unwrap();
    let operations = JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("name", "Bench Base".into()),
                ]),
            ),
        ]),
        obj(vec![
            ("op", "draw_rectangle".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("frame_id", frame.clone().into()),
                    (
                        "rect",
                        obj(vec![
                            ("x", 40.into()),
                            ("y", 40.into()),
                            ("width", 12.into()),
                            ("height", 12.into()),
                        ]),
                    ),
                    ("filled", true.into()),
                    ("color", color("#FFFF00")),
                ]),
            ),
        ]),
    ]);
    (app, doc, layer, frame, rev, epoch, hash, base, operations)
}

#[test]
#[ignore = "manual Stage 7 AI context/planner smoke benchmark"]
fn p16_ai_context_and_planner_benchmarks() {
    let workspace = TempWorkspace::new("p16-ai-context-bench");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();
    let options = CallOptions::new(Principal::ui("bench-ui"));
    let (mut app, doc, layer, frame, rev, epoch, hash, _base, operations) = setup();
    let _ = (&layer, &frame);

    // Baseline context snapshot at standard/full detail.
    record(
        &harness,
        &mut results,
        "stage7_context_standard_128_4layers_4frames",
        15,
        2,
        || {
            let envelope = app.execute(
                "get_document_context",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("detail", "standard".into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    record(
        &harness,
        &mut results,
        "stage7_context_full_128_4layers_4frames",
        10,
        2,
        || {
            let envelope = app.execute(
                "get_document_context",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("detail", "full".into()),
                    ("token_budget", 4000.into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    record(
        &harness,
        &mut results,
        "stage7_delta_no_change_128",
        30,
        3,
        || {
            let envelope = app.execute(
                "get_document_changes",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("since_revision", rev.into()),
                    ("revision_epoch", epoch.clone().into()),
                    ("since_state_hash", hash.clone().into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    record(
        &harness,
        &mut results,
        "stage7_plan_dry_run_2ops_no_preview_128",
        15,
        2,
        || {
            let envelope = app.execute(
                "plan_operations",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("operations", operations.clone()),
                    ("expected_revision", rev.into()),
                    ("expected_revision_epoch", epoch.clone().into()),
                    ("expected_state_hash", hash.clone().into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    record(
        &harness,
        &mut results,
        "stage7_plan_dry_run_2ops_with_preview_128",
        5,
        1,
        || {
            let envelope = app.execute(
                "plan_operations",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("operations", operations.clone()),
                    ("include_preview", true.into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    record(
        &harness,
        &mut results,
        "stage7_inspect_region_64x64_128",
        10,
        2,
        || {
            let envelope = app.execute(
                "inspect_region",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 64.into()),
                    ("height", 64.into()),
                    ("include_image", false.into()),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );
    // Commit one guarded plan and measure a historical image diff.
    let applied = app.execute(
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", operations),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
            ("label", "bench commit".into()),
        ]),
        &options,
    );
    assert_eq!(applied.get("ok").and_then(JsonValue::as_bool), Some(true));
    let after = exec(
        &mut app,
        "get_document_context",
        obj(vec![("document_id", doc.clone().into())]),
        &options,
    );
    let rev2 = after.get("revision").and_then(JsonValue::as_i64).unwrap();
    record(
        &harness,
        &mut results,
        "stage7_image_diff_historical_128",
        10,
        2,
        || {
            let envelope = app.execute(
                "get_image_diff",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    (
                        "base",
                        obj(vec![
                            ("revision", rev.into()),
                            ("revision_epoch", epoch.clone().into()),
                        ]),
                    ),
                    (
                        "target",
                        obj(vec![
                            ("revision", rev2.into()),
                            ("revision_epoch", epoch.clone().into()),
                        ]),
                    ),
                ]),
                &options,
            );
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );

    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
    println!("\nStage 7 AI context/planner smoke benchmarks:");
    for result in &results {
        println!(
            "{:<50} iterations={:<3} min={:<10} median={:<10} p95={:<10}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns
        );
    }
}
