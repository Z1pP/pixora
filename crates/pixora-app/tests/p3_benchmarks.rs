//! P3 smoke benchmarks B4 (auto-tx drawing) and B6 (`apply_operations` plan
//! scaling), manual run only. No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-app --test p3_benchmarks -- --ignored --nocapture`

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

fn benchmark_policy() -> Policy {
    let mut policy = Policy::for_tests();
    policy.limits.max_plan_operations = 2048;
    policy.limits.max_canvas_side = 512;
    policy.limits.max_canvas_pixels = 262_144;
    policy.transactions.max_staging_bytes = 1 << 30;
    policy.transactions.max_staging_commands = 100_000;
    policy.history.max_entries = 50_000;
    policy.history.soft_bytes = 1 << 30;
    policy.history.hard_bytes = 2 << 30;
    policy.history.checkpoint_every = 100_000;
    policy.history.max_branch_entries = 100_000;
    policy
}

fn new_app() -> PixoraApp {
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    PixoraApp::with_event_log_capacity(benchmark_policy(), Arc::new(clock), ids, 65_536)
}

fn create_document(app: &mut PixoraApp, width: i64, height: i64, principal: &Principal) -> String {
    let result = app.execute(
        "create_document",
        obj(vec![
            ("width", width.into()),
            ("height", height.into()),
            ("color_mode", "rgba".into()),
        ]),
        &CallOptions::new(principal.clone()),
    );
    assert_eq!(result.get("ok").and_then(JsonValue::as_bool), Some(true));
    result
        .get("data")
        .and_then(|d| d.get("document_id"))
        .and_then(JsonValue::as_str)
        .expect("document id")
        .to_string()
}

fn plan_operations(doc: &str, count: usize) -> JsonValue {
    let operations: Vec<JsonValue> = (0..count)
        .map(|index| {
            let x = (index % 64) as i64;
            let y = ((index / 64) % 64) as i64;
            let shade = ((index * 37) % 256) as u8;
            let hex = format!("#{shade:02X}{:02X}{:02X}", 255 - shade, (index % 256) as u8);
            obj(vec![
                ("op", "draw_pixel".into()),
                (
                    "params",
                    obj(vec![("x", x.into()), ("y", y.into()), ("color", color(&hex))]),
                ),
            ])
        })
        .collect();
    obj(vec![
        ("document_id", doc.into()),
        ("atomic", true.into()),
        ("operations", JsonValue::Array(operations)),
    ])
}

#[test]
#[ignore = "manual P3 smoke benchmark run (B4/B6)"]
fn p3_smoke_benchmarks() {
    let workspace = TempWorkspace::new("p3-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();
    let principal = Principal::ui("bench-user");
    let options = CallOptions::new(principal.clone());

    // B4: auto-transaction draw_pixel / draw_line on a 64x64 document.
    {
        let mut app = new_app();
        let doc = create_document(&mut app, 64, 64, &principal);
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p3_b4_draw_pixel_auto_tx_64x64",
            80,
            5,
            || {
                step = step.wrapping_add(1);
                let x = (step % 64) as i64;
                let y = ((step / 64) % 64) as i64;
                let envelope = app.execute(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color("#FF8040")),
                    ]),
                    &options,
                );
                black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
            },
        );
        let mut step = 0u32;
        record(
            &harness,
            &mut results,
            "p3_b4_draw_line_auto_tx_64x64",
            60,
            5,
            || {
                step = step.wrapping_add(1);
                let offset = (step % 32) as i64;
                let envelope = app.execute(
                    "draw_line",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("from", obj(vec![("x", offset.into()), ("y", 0.into())])),
                        (
                            "to",
                            obj(vec![("x", 63.into()), ("y", (offset + 31).min(63).into())]),
                        ),
                        ("color", color("#40A0FF")),
                    ]),
                    &options,
                );
                black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
            },
        );
    }

    // B6: apply_operations plan scaling (atomic, own transaction per plan).
    for count in [100usize, 500, 1000, 2000] {
        let mut app = new_app();
        let doc = create_document(&mut app, 64, 64, &principal);
        let plan = plan_operations(&doc, count);
        let iterations = if count >= 1000 { 3 } else { 5 };
        let name = format!("p3_b6_apply_operations_{count}");
        record(&harness, &mut results, &name, iterations, 1, || {
            let envelope = app.execute("apply_operations", plan.clone(), &options);
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        });
    }

    // B6: background=true (in-process execution recorded as a task).
    {
        let mut app = new_app();
        let doc = create_document(&mut app, 64, 64, &principal);
        let mut plan = plan_operations(&doc, 500);
        if let Some(map) = plan.as_object_mut() {
            map.insert("background".to_string(), JsonValue::Bool(true));
        }
        record(
            &harness,
            &mut results,
            "p3_b6_apply_operations_background_500",
            3,
            1,
            || {
                let envelope = app.execute("apply_operations", plan.clone(), &options);
                black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
            },
        );
    }

    println!("P3 smoke benchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<44} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert_eq!(results.len(), 7);
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
}
