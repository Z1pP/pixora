//! P8 smoke benchmarks: B10 (Canvas View pan/zoom latency) and B12 (preview /
//! export / staged preview). Regression guard with deliberately generous
//! absolute median budgets per profile ([`MEDIAN_BUDGET_MS_DEBUG`] and
//! [`MEDIAN_BUDGET_MS_RELEASE`]); both debug and release profiles run in CI on
//! Linux and are runnable manually on any platform.
//!
//! Run with:
//! `cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`
//! `cargo test --release -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`

mod common;

use std::hint::black_box;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_desktop::canvas::{compose_viewport, CanvasOverlays, CanvasRect, TileData};
use pixora_desktop::DesktopApp;
use pixora_testkit::{BenchHarness, BenchResult, TempWorkspace};

/// Median latency budgets in milliseconds for the debug test profile.
///
/// These budgets are intentionally loose (roughly 8–20x the reference debug
/// medians on a developer laptop) so shared CI runners and slower machines do
/// not cause flaky failures; they exist to catch order-of-magnitude regressions
/// and accidentally unbounded work in interactive canvas/preview paths.
const MEDIAN_BUDGET_MS_DEBUG: &[(&str, u64)] = &[
    ("p8_b10_compose_viewport_512_overlays", 500),
    ("p8_b10_pan_render_canvas_256_cached", 300),
    ("p8_b10_zoom_render_canvas_256_cached", 300),
    ("p8_b12_export_preview_png_256", 400),
    ("p8_b12_export_png_artifact_256", 400),
    ("p8_b12_staged_preview_png_256", 600),
];

/// Tighter release-profile budgets (roughly 4x tighter than debug): these are
/// still generous relative to reference release medians but guard the actual
/// optimized binaries shipped to users.
const MEDIAN_BUDGET_MS_RELEASE: &[(&str, u64)] = &[
    ("p8_b10_compose_viewport_512_overlays", 150),
    ("p8_b10_pan_render_canvas_256_cached", 100),
    ("p8_b10_zoom_render_canvas_256_cached", 100),
    ("p8_b12_export_preview_png_256", 150),
    ("p8_b12_export_png_artifact_256", 150),
    ("p8_b12_staged_preview_png_256", 200),
];

fn median_budget_ms(name: &str) -> u64 {
    let table = if cfg!(debug_assertions) {
        MEDIAN_BUDGET_MS_DEBUG
    } else {
        MEDIAN_BUDGET_MS_RELEASE
    };
    table
        .iter()
        .find(|(budget_name, _)| *budget_name == name)
        .map(|(_, budget)| *budget)
        .unwrap_or_else(|| panic!("missing median budget for {name}"))
}

fn benchmark_policy() -> Policy {
    let mut policy = Policy::for_tests();
    policy.limits.max_canvas_side = 1024;
    policy.limits.max_canvas_pixels = 1_048_576;
    policy.limits.max_page_size = 200;
    policy.preview.max_bytes = 16 * 1024 * 1024;
    policy.cache.scene_tile_bytes = 16 * 1024 * 1024;
    policy.cache.preview_tile_bytes = 8 * 1024 * 1024;
    policy.artifacts.max_total_bytes = 128 * 1024 * 1024;
    policy.transactions.default_ttl_ms = 600_000;
    policy.transactions.max_ttl_ms = 600_000;
    policy.transactions.max_lifetime_ms = 600_000;
    policy.transactions.max_staging_bytes = 1 << 30;
    policy.transactions.max_staging_commands = 100_000;
    policy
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

fn render_params(doc: &str, zoom: f64, pan_x: f64, pan_y: f64, viewport: i64) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        ("zoom", JsonValue::Float(zoom)),
        ("pan_x", JsonValue::Float(pan_x)),
        ("pan_y", JsonValue::Float(pan_y)),
        ("viewport_width", viewport.into()),
        ("viewport_height", viewport.into()),
    ])
}

#[test]
#[ignore = "manual benchmark (B10/B12); run with --ignored --nocapture"]
fn p8_b10_b12_canvas_and_preview_benchmarks() {
    let workspace = TempWorkspace::new("p8-bench");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results: Vec<BenchResult> = Vec::new();

    // ------------------------------------------------------------------
    // B10: Canvas View pan/zoom latency (cached tiles, CPU blit + overlays)
    // ------------------------------------------------------------------
    {
        // Direct compositor latency on a 512x512 viewport with overlays.
        let tiles: Vec<TileData> = (0..8)
            .flat_map(|ty| {
                (0..8).map(move |tx| TileData {
                    tx,
                    ty,
                    x: i64::from(tx) * 64,
                    y: i64::from(ty) * 64,
                    width: 64,
                    height: 64,
                    rgba: [0x33, 0x66, 0x99, 0xFF].repeat(64 * 64),
                    token: "bench".into(),
                })
            })
            .collect();
        let refs: Vec<&TileData> = tiles.iter().collect();
        let overlays = CanvasOverlays {
            grid_spacing: Some((16, 16)),
            selection_bounds: Some(CanvasRect {
                x: 40,
                y: 40,
                width: 120,
                height: 80,
            }),
            tool_preview_bounds: Some(CanvasRect {
                x: 70,
                y: 52,
                width: 48,
                height: 32,
            }),
            cursor: Some((80, 60, 2)),
            staged: true,
        };
        record(
            &harness,
            &mut results,
            "p8_b10_compose_viewport_512_overlays",
            40,
            4,
            || {
                let out = compose_viewport(512, 512, 512, 512, 1.0, 0.0, 0.0, &refs, &overlays);
                black_box(out.len());
            },
        );

        // Full render pipeline through DesktopApp with fully cached tiles.
        let mut ui = DesktopApp::new(benchmark_policy());
        let doc = ui
            .create_document(&obj(vec![
                ("width", 512.into()),
                ("height", 512.into()),
                ("color_mode", "rgba".into()),
                ("name", "B10".into()),
            ]))
            .expect("create doc");
        ui.api(
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 512.into()),
                        ("height", 512.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("hex", "#2B2D42".into())])),
            ]),
        )
        .expect("background");
        ui.poll().expect("poll");
        // Prime the cache with every tile of the 512x512 canvas (8x8 = 64 tiles).
        let primed = ui
            .render_canvas(&render_params(&doc, 0.5, 0.0, 0.0, 256))
            .expect("prime tiles");
        assert_eq!(n(&primed, "tiles"), 64, "all tiles primed");
        let baseline_requests = ui.state().counters.tile_requests;

        let mut step = 0i64;
        record(
            &harness,
            &mut results,
            "p8_b10_pan_render_canvas_256_cached",
            40,
            4,
            || {
                step = step.wrapping_add(1);
                let pan_x = -40.0 - ((step % 7) * 24) as f64;
                let pan_y = -40.0 - ((step % 5) * 24) as f64;
                let out = ui
                    .render_canvas(&render_params(&doc, 2.0, pan_x, pan_y, 256))
                    .expect("pan render");
                black_box(out.get("render_token").is_some());
            },
        );
        assert_eq!(
            ui.state().counters.tile_requests,
            baseline_requests,
            "pan over cached tiles must not query get_render_tiles"
        );

        let mut zoom_step = 0i64;
        record(
            &harness,
            &mut results,
            "p8_b10_zoom_render_canvas_256_cached",
            40,
            4,
            || {
                zoom_step = zoom_step.wrapping_add(1);
                let zoom = if zoom_step % 2 == 0 { 2.0 } else { 2.5 };
                let out = ui
                    .render_canvas(&render_params(&doc, zoom, -64.0, -64.0, 256))
                    .expect("zoom render");
                black_box(out.get("render_token").is_some());
            },
        );
        assert_eq!(
            ui.state().counters.tile_requests,
            baseline_requests,
            "zoom over cached tiles must not query get_render_tiles"
        );
        println!("B10 tile cache stats: {}", ui.cache().stats().to_json_string());
    }

    // ------------------------------------------------------------------
    // B12: Preview / export / staged preview
    // ------------------------------------------------------------------
    {
        let mut ui = DesktopApp::new(benchmark_policy());
        let doc = ui
            .create_document(&obj(vec![
                ("width", 256.into()),
                ("height", 256.into()),
                ("color_mode", "rgba".into()),
                ("name", "B12".into()),
            ]))
            .expect("create doc");
        ui.api(
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 16.into()),
                        ("y", 16.into()),
                        ("width", 224.into()),
                        ("height", 224.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("hex", "#4AA8FF".into())])),
            ]),
        )
        .expect("draw");
        ui.poll().expect("poll");

        // Warm the preview caches once.
        let warm = ui
            .export_preview(&doc, &obj(vec![("target", "frame".into()), ("scale", 1.into())]))
            .expect("preview warmup");
        assert!(s(&warm, "preview_png_base64").starts_with("iVBOR"));

        let mut step = 0i64;
        record(
            &harness,
            &mut results,
            "p8_b12_export_preview_png_256",
            25,
            3,
            || {
                step = step.wrapping_add(1);
                let out = ui
                    .export_preview(&doc, &obj(vec![("target", "frame".into()), ("scale", 1.into())]))
                    .expect("preview");
                black_box(out.get("preview_png_base64").is_some());
            },
        );

        let mut export_ok = true;
        record(
            &harness,
            &mut results,
            "p8_b12_export_png_artifact_256",
            15,
            2,
            || {
                let out = ui
                    .export_document(&doc, "export_png", &obj(vec![]))
                    .expect("export png");
                export_ok &= s(&out, "output.kind") == "artifact";
            },
        );
        assert!(export_ok, "export_png produced artifacts");

        // Staged preview inside a UI-owned transaction (agent transactions show
        // the same Preview API path with the trusted include_staged flag).
        let begin = ui
            .api(
                "begin_transaction",
                obj(vec![
                    ("document_id", doc.clone().into()),
                    ("label", "bench staged".into()),
                ]),
            )
            .expect("begin tx");
        let tx = s(&begin, "transaction_id").to_string();
        let mut staged_ok = true;
        record(
            &harness,
            &mut results,
            "p8_b12_staged_preview_png_256",
            15,
            2,
            || {
                step = step.wrapping_add(1);
                let _ = ui.api(
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("transaction_id", tx.clone().into()),
                        ("x", (step % 256).into()),
                        ("y", ((step * 7) % 256).into()),
                        ("color", obj(vec![("hex", "#FF3366".into())])),
                    ]),
                );
                let out = ui
                    .api(
                        "get_document_preview",
                        obj(vec![
                            ("document_id", doc.clone().into()),
                            ("transaction_id", tx.clone().into()),
                            ("target", "frame".into()),
                            ("scale", 1.into()),
                        ]),
                    )
                    .expect("staged preview");
                staged_ok &= out.get("staged").and_then(JsonValue::as_bool) == Some(true);
                black_box(out.get("revision").is_some());
            },
        );
        assert!(staged_ok, "staged previews report staged=true");
        let rolled = ui
            .api("rollback_transaction", obj(vec![("transaction_id", tx.into())]))
            .expect("rollback");
        assert!(rolled
            .get("rolled_back")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false));
    }

    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("P8 smoke benchmarks (ns, {profile} test profile, environment-dependent):");
    for result in &results {
        let budget_ms = median_budget_ms(&result.name);
        let median_ms = result.median_ns as f64 / 1_000_000.0;
        let within_budget = result.median_ns <= budget_ms * 1_000_000;
        println!(
            "{:<46} iterations={:<3} min={:<12} median={:<12} p95={:<12} mean={:<12} budget_ms={:<4} median_ms={:<7.2} {}",
            result.name,
            result.iterations,
            result.min_ns,
            result.median_ns,
            result.p95_ns,
            result.mean_ns,
            budget_ms,
            median_ms,
            if within_budget { "PASS" } else { "FAIL" }
        );
    }
    assert!(results.len() >= 6);
    assert!(results.iter().all(|r| r.median_ns <= r.p95_ns));
    for result in &results {
        let budget_ms = median_budget_ms(&result.name);
        assert!(
            result.median_ns <= budget_ms * 1_000_000,
            "{} median {:.2}ms exceeds {profile}-profile budget {}ms",
            result.name,
            result.median_ns as f64 / 1_000_000.0,
            budget_ms
        );
    }
}
