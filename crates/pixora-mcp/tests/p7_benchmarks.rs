//! P7 smoke benchmark B16 (MCP adapter overhead: stdio vs loopback HTTP vs
//! direct Application API), manual run only. No CI thresholds are enforced.
//!
//! Run with:
//! `cargo test -p pixora-mcp --test p7_benchmarks -- --ignored --nocapture`

mod common;

use std::hint::black_box;
use std::sync::Arc;

use common::*;
use pixora_app::{CallOptions, JsonValue, PixoraApp, Policy};
use pixora_mcp::{handle_http_request, HttpConfig, HttpRequest, McpServer, Profile, ServerConfig};
use pixora_observability::{LogLevel, Logger, MemoryLogSink};
use pixora_testkit::{BenchHarness, BenchResult, DeterministicIdGenerator, TempWorkspace, VirtualClock};

const BENCH_TOKEN: &str = "p7-bench-token-0123456789abcdef0123456789";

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
    policy.mcp.default_tools_page_size = 100;
    policy.mcp.max_tools_page_size = 100;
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
    let config = ServerConfig::new(policy)
        .with_profile(Profile::Artist)
        .with_max_line_bytes(1024 * 1024);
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

fn http_post(body: String) -> HttpRequest {
    HttpRequest::new(
        "POST",
        "/mcp",
        vec![
            ("Host".to_string(), "127.0.0.1:8765".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Authorization".to_string(), format!("Bearer {BENCH_TOKEN}")),
        ],
        body.into_bytes(),
    )
}

#[test]
#[ignore = "manual P7 smoke benchmark run (B16)"]
fn p7_smoke_benchmarks_stdio_http_and_catalog() {
    let workspace = TempWorkspace::new("p7-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();
    let http_config = HttpConfig::new(BENCH_TOKEN);
    let client_caps = caps(false, false);

    // B16 baseline: direct Application API draw_pixel on a 64x64 document.
    let (mut server, doc, layer, options) = setup();
    let mut step = 0u32;
    record(
        &harness,
        &mut results,
        "p7_b16_direct_api_draw_pixel_64x64",
        100,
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

    // Full stdio framing via `handle_line` (serialize + parse + dispatch).
    let (mut server, doc, layer, _options) = setup();
    let mut step = 0u32;
    let mut id = 1_000i64;
    record(
        &harness,
        &mut results,
        "p7_b16_stdio_handle_line_draw_pixel_64x64",
        100,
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

    // Pure HTTP handler (auth, header checks, body parse, response building).
    let (mut server, doc, layer, _options) = setup();
    let mut step = 0u32;
    let mut id = 2_000i64;
    record(
        &harness,
        &mut results,
        "p7_b16_http_handler_draw_pixel_64x64",
        100,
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
            let response =
                handle_http_request(&mut server, &http_config, &http_post(request.to_json_string()));
            black_box(response.status == 200 && !response.body.is_empty());
        },
    );

    // Full 67-tool catalog listing through stdio.
    let (mut server, _doc, _layer, _options) = setup();
    let mut id = 3_000i64;
    record(
        &harness,
        &mut results,
        "p7_b16_stdio_tools_list_59",
        60,
        5,
        || {
            id += 1;
            let request = request(
                4_000,
                "tools/list",
                JsonValue::empty_object(),
                client_caps.clone(),
            );
            let request = JsonValue::object([
                ("jsonrpc", "2.0".into()),
                ("id", id.into()),
                (
                    "method",
                    request.get("method").cloned().unwrap_or(JsonValue::Null),
                ),
                (
                    "params",
                    request.get("params").cloned().unwrap_or(JsonValue::Null),
                ),
            ]);
            let output = server.handle_line(&request.to_json_string());
            black_box(output.len() == 1);
        },
    );

    // Full 67-tool catalog listing through the HTTP handler.
    let (mut server, _doc, _layer, _options) = setup();
    let body = request(5_000, "tools/list", JsonValue::empty_object(), client_caps).to_json_string();
    record(&harness, &mut results, "p7_b16_http_tools_list_59", 60, 5, || {
        let response = handle_http_request(&mut server, &http_config, &http_post(body.clone()));
        black_box(response.status == 200 && !response.body.is_empty());
    });

    println!("P7 smoke benchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<48} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(|r| r.median_ns >= r.min_ns));
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
}
