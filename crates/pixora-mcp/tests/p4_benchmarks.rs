//! P4 smoke benchmark B16 (MCP adapter overhead vs direct Application API),
//! manual run only. No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-mcp --test p4_benchmarks -- --ignored --nocapture`

mod common;

use std::hint::black_box;
use std::sync::Arc;

use common::*;
use pixora_app::{CallOptions, JsonValue, PixoraApp, Policy};
use pixora_mcp::{McpServer, ServerConfig};
use pixora_observability::{LogLevel, Logger, MemoryLogSink};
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

fn benchmark_policy() -> Policy {
    let mut policy = Policy::for_tests();
    policy.history.max_entries = 50_000;
    policy.history.soft_bytes = 1 << 30;
    policy.history.hard_bytes = 2 << 30;
    policy.history.checkpoint_every = 100_000;
    policy.history.max_branch_entries = 100_000;
    policy
}

fn new_server() -> McpServer {
    let policy = benchmark_policy();
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy.clone(), Arc::new(clock), ids, 65_536);
    let config = ServerConfig::new(policy);
    McpServer::with_secret_and_logger(
        config,
        app,
        [7u8; 32],
        Logger::new(MemoryLogSink::new(), LogLevel::Error),
    )
}

fn setup() -> (McpServer, String, String, CallOptions) {
    let mut server = new_server();
    let options = CallOptions::new(server.principal().clone());
    let created = server.app_mut().execute(
        "create_document",
        obj(vec![
            ("width", 64.into()),
            ("height", 64.into()),
            ("color_mode", "rgba".into()),
        ]),
        &options,
    );
    assert_eq!(created.get("ok").and_then(JsonValue::as_bool), Some(true));
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    (server, doc, layer, options)
}
fn pixel_args(doc: &str, layer: &str, x: i64, y: i64) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        ("layer_id", layer.into()),
        ("x", x.into()),
        ("y", y.into()),
        ("color", obj(vec![("hex", "#FF8040".into())])),
    ])
}

fn line_args(doc: &str, layer: &str, offset: i64) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        ("layer_id", layer.into()),
        ("from", point(offset, 0)),
        ("to", point(63, (offset + 31).min(63))),
        ("color", obj(vec![("hex", "#40A0FF".into())])),
    ])
}

#[test]
#[ignore = "manual P4 smoke benchmark run (B16)"]
fn p4_smoke_benchmarks() {
    let workspace = TempWorkspace::new("p4-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();

    // B16 baseline: direct Application API draw_pixel on a 64x64 document.
    let (mut server, doc, layer, options) = setup();
    let mut step = 0u32;
    record(
        &harness,
        &mut results,
        "p4_b16_direct_api_draw_pixel_64x64",
        80,
        5,
        || {
            step = step.wrapping_add(1);
            let x = (step % 64) as i64;
            let y = ((step / 64) % 64) as i64;
            let envelope = server
                .app_mut()
                .execute("draw_pixel", pixel_args(&doc, &layer, x, y), &options);
            black_box(envelope.get("ok").and_then(JsonValue::as_bool) == Some(true));
        },
    );

    // B16: MCP tools/call in-memory through `handle_value` (no serialization).
    let (mut server, doc, layer, _options) = setup();
    let client_caps = caps(false, false);
    let mut step = 0u32;
    let mut id = 100i64;
    record(
        &harness,
        &mut results,
        "p4_b16_mcp_handle_value_draw_pixel_64x64",
        80,
        5,
        || {
            step = step.wrapping_add(1);
            id += 1;
            let x = (step % 64) as i64;
            let y = ((step / 64) % 64) as i64;
            let request = tools_call_request(
                id,
                "draw_pixel",
                pixel_args(&doc, &layer, x, y),
                client_caps.clone(),
                Vec::new(),
            );
            let output = server.handle_value(request);
            black_box(output.len() == 1);
        },
    );

    // B16: full newline-delimited JSON round-trip through `handle_line`.
    let (mut server, doc, layer, _options) = setup();
    let client_caps = caps(false, false);
    let mut step = 0u32;
    let mut id = 1_000i64;
    record(
        &harness,
        &mut results,
        "p4_b16_mcp_handle_line_draw_pixel_64x64",
        80,
        5,
        || {
            step = step.wrapping_add(1);
            id += 1;
            let x = (step % 64) as i64;
            let y = ((step / 64) % 64) as i64;
            let request = tools_call_request(
                id,
                "draw_pixel",
                pixel_args(&doc, &layer, x, y),
                client_caps.clone(),
                Vec::new(),
            );
            let output = server.handle_line(&request.to_json_string());
            black_box(output.len() == 1);
        },
    );

    let (mut server, doc, layer, _options) = setup();
    let client_caps = caps(false, false);
    let mut step = 0u32;
    let mut id = 2_000i64;
    record(
        &harness,
        &mut results,
        "p4_b16_mcp_handle_line_draw_line_64x64",
        60,
        5,
        || {
            step = step.wrapping_add(1);
            id += 1;
            let offset = (step % 32) as i64;
            let request = tools_call_request(
                id,
                "draw_line",
                line_args(&doc, &layer, offset),
                client_caps.clone(),
                Vec::new(),
            );
            let output = server.handle_line(&request.to_json_string());
            black_box(output.len() == 1);
        },
    );

    println!("P4 smoke benchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<48} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert_eq!(results.len(), 4);
    assert!(results.iter().all(|r| r.median_ns >= r.min_ns));
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
}
