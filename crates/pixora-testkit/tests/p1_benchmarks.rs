//! P1 micro-benchmark scaffold (manual run, no CI thresholds).
//!
//! Run with:
//! `cargo test -p pixora-testkit --test p1_benchmarks -- --ignored --nocapture`
//!
//! Results are written as JSON into a temporary workspace and only printed for
//! observation. Absolute numbers are environment-dependent and are not CI
//! promises; baselines are established after the first reference runs.

use std::hint::black_box;
use std::sync::Arc;

use pixora_core::color::{
    composite_pixel, median_cut, BlendMode, ColorMapper, Palette, PaletteEntry, PixelFormat, PixelValue,
    Rgba8,
};
use pixora_core::geometry::{IntRect, Region};
use pixora_core::pixel::{PixelBuffer, PixelDraft, TileArena};
use pixora_core::util::{FrameId, PaletteId};
use pixora_testkit::{BenchHarness, BenchResult, PixelGen, SplitMix64, TempWorkspace};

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

#[test]
#[ignore = "manual P1 benchmark run (see module docs)"]
fn p1_microbenchmarks() {
    let workspace = TempWorkspace::new("p1-benchmarks");
    let harness = BenchHarness::with_update_baselines(workspace.path("bench"), false);
    let mut results = Vec::new();

    // 1. PixelDraft: 1000 pixel writes inside a single 64x64 tile.
    {
        let arena = Arc::new(TileArena::new());
        let base = PixelBuffer::empty(PixelFormat::Rgba8, 64, 64, 0, arena).unwrap();
        record(&harness, &mut results, "pixel_draft_1000px_1tile", 30, 3, || {
            let mut draft = PixelDraft::new(&base);
            for i in 0..1000u32 {
                let value = PixelValue::Rgba(Rgba8::new((i & 0xFF) as u8, ((i * 7) & 0xFF) as u8, 200, 255));
                draft.set_pixel(i % 64, (i / 64) % 16, value).unwrap();
            }
            let result = draft.finish(true);
            black_box(result.no_op);
        });
    }

    // 2. PixelDraft: 1000 pixel writes touching 100 tiles (10x10 tiles = 640x640 buffer).
    {
        let arena = Arc::new(TileArena::new());
        let base = PixelBuffer::empty(PixelFormat::Rgba8, 640, 640, 0, arena).unwrap();
        record(
            &harness,
            &mut results,
            "pixel_draft_1000px_100tiles",
            10,
            2,
            || {
                let mut draft = PixelDraft::new(&base);
                for i in 0..1000u32 {
                    let tile = i % 100;
                    let tx = (tile % 10) * 64;
                    let ty = (tile / 10) * 64;
                    let value =
                        PixelValue::Rgba(Rgba8::new((i & 0xFF) as u8, ((i * 3) & 0xFF) as u8, 100, 255));
                    draft.set_pixel(tx + (i / 100), ty, value).unwrap();
                }
                let result = draft.finish(false);
                black_box(result.delta.len());
            },
        );
    }

    // 3. TileArena alloc/release of 1000 full 64x64 RGBA8 tiles.
    {
        let data = vec![7u8; 64 * 64 * 4];
        record(
            &harness,
            &mut results,
            "tile_arena_alloc_release_1000",
            20,
            2,
            || {
                let arena = TileArena::new();
                for _ in 0..1000 {
                    let tile_ref = arena.alloc_tile(PixelFormat::Rgba8, 64, 64, &data).unwrap();
                    let freed = arena.release(tile_ref);
                    black_box(freed);
                }
                black_box(arena.stats());
            },
        );
    }

    // 4. Region union/subtract over 64 deterministic rectangles.
    {
        let mut rng = SplitMix64::new(0x5EED_2026);
        let rects: Vec<IntRect> = (0..64)
            .map(|_| {
                let x0 = i64::from(rng.range_u32(0, 256));
                let y0 = i64::from(rng.range_u32(0, 256));
                let w = i64::from(rng.range_u32(1, 33));
                let h = i64::from(rng.range_u32(1, 33));
                IntRect::new(x0, y0, x0 + w, y0 + h).unwrap()
            })
            .collect();
        let cut = Region::from_int_rect(IntRect::new(64, 64, 192, 192).unwrap());
        record(
            &harness,
            &mut results,
            "region_union_subtract_64rects",
            50,
            3,
            || {
                let base = Region::from_int_rects(rects.iter().copied());
                let mut acc = Region::empty();
                for rect in &rects {
                    let sub = Region::from_int_rect(*rect);
                    let unioned = base.union(&Region::from_int_rect(*rect));
                    acc = acc.union(&unioned.subtract(&cut)).subtract(&sub);
                }
                black_box(acc.area());
            },
        );
    }

    // 5. Blend + source-over: all 19 modes over 64x64 pixels.
    {
        let modes = BlendMode::ALL;
        record(
            &harness,
            &mut results,
            "composite_pixel_64x64_all_19_modes",
            10,
            2,
            || {
                let mut acc = 0u64;
                for (mode_index, mode) in modes.iter().enumerate() {
                    for y in 0..64u32 {
                        for x in 0..64u32 {
                            let backdrop = Rgba8::new(
                                (x * 4) as u8,
                                (y * 4) as u8,
                                ((x + y) * 2) as u8,
                                if (x + y) % 5 == 0 { 128 } else { 255 },
                            );
                            let source = Rgba8::new(
                                ((x * 3 + mode_index as u32) & 0xFF) as u8,
                                ((y * 5) & 0xFF) as u8,
                                180,
                                if x % 7 == 0 { 64 } else { 255 },
                            );
                            let opacity = if y % 3 == 0 { 128 } else { 255 };
                            let out = composite_pixel(*mode, backdrop, source, opacity);
                            acc = acc.wrapping_add(u64::from(out.a) ^ u64::from(out.r));
                        }
                    }
                }
                black_box(acc);
            },
        );
    }

    // 6. ColorMapper LRU: 128 distinct colors repeated 16 times against a 64-color palette.
    {
        let palette = Palette {
            id: PaletteId::parse("pal_bench").unwrap(),
            frame_id: FrameId::parse("frm_bench").unwrap(),
            entries: PixelGen::new(11)
                .rgba_colors(64)
                .into_iter()
                .map(PaletteEntry::new)
                .collect(),
            name: None,
            source: None,
            transparent_index: None,
        };
        let colors = PixelGen::new(12).rgba_colors(128);
        record(
            &harness,
            &mut results,
            "color_mapper_lru_2048_lookups",
            30,
            3,
            || {
                let mut mapper = ColorMapper::new(palette.clone(), 96);
                let mut acc = 0u64;
                for _ in 0..16 {
                    for color in &colors {
                        let index = mapper.map(*color).unwrap();
                        acc = acc.wrapping_add(u64::from(index));
                    }
                }
                black_box((acc, mapper.hits(), mapper.misses()));
            },
        );
    }

    // 7. Median cut: 512 weighted unique colors down to 32.
    {
        let colors: Vec<(Rgba8, u32)> = PixelGen::new(21)
            .rgba_colors(512)
            .into_iter()
            .enumerate()
            .map(|(index, color)| (color, 1 + (index % 9) as u32))
            .collect();
        record(&harness, &mut results, "median_cut_512colors_to_32", 5, 1, || {
            let palette = median_cut(&colors, 32);
            black_box(palette.len());
        });
    }

    println!("P1 microbenchmarks (ns, debug test profile, environment-dependent):");
    for result in &results {
        println!(
            "{:<40} iterations={:<4} min={:<10} median={:<10} p95={:<10} mean={:<10}",
            result.name, result.iterations, result.min_ns, result.median_ns, result.p95_ns, result.mean_ns
        );
    }
    assert_eq!(results.len(), 7);
    assert!(results.iter().all(|result| result.median_ns <= result.p95_ns));
}
