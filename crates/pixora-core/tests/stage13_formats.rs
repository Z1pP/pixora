//! Stage 13 format tests: PNG 16-bit + Adam7 decoder and GIF dithering +
//! changed-rectangle diff frames.

use pixora_core::formats::compression::{crc32_ieee, zlib_compress};
use pixora_core::formats::gif::{
    encode_gif, parse_gif, GifDitherMode, GifFrameInput, GifOptions, GifPaletteMode,
};
use pixora_core::formats::png::{decode_png, PNG_SIGNATURE};
use pixora_core::util::ErrorCode;

const ADAM7: [(u32, u32, u32, u32); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::new();
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
    out
}

fn build_png(
    width: u32,
    height: u32,
    depth: u8,
    color_type: u8,
    interlaced: bool,
    extra: &[(&[u8; 4], Vec<u8>)],
    raw_scanlines: &[u8],
) -> Vec<u8> {
    let mut out = PNG_SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color_type, 0, 0, u8::from(interlaced)]);
    out.extend(png_chunk(b"IHDR", &ihdr));
    for (kind, data) in extra {
        out.extend(png_chunk(kind, data));
    }
    let idat = zlib_compress(raw_scanlines);
    out.extend(png_chunk(b"IDAT", &idat));
    out.extend(png_chunk(b"IEND", &[]));
    out
}

fn pass_dims(width: u32, height: u32, x0: u32, y0: u32, dx: u32, dy: u32) -> (u32, u32) {
    let w = if width <= x0 { 0 } else { (width - x0).div_ceil(dx) };
    let h = if height <= y0 {
        0
    } else {
        (height - y0).div_ceil(dy)
    };
    (w, h)
}

fn adam7_raw_rgba8(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::new();
    for (x0, y0, dx, dy) in ADAM7 {
        let (pw, ph) = pass_dims(width, height, x0, y0, dx, dy);
        if pw == 0 || ph == 0 {
            continue;
        }
        for py in 0..ph {
            raw.push(0);
            for px in 0..pw {
                raw.extend_from_slice(&pixel(x0 + px * dx, y0 + py * dy));
            }
        }
    }
    raw
}

fn adam7_raw_rgba16(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u16; 4]) -> Vec<u8> {
    let mut raw = Vec::new();
    for (x0, y0, dx, dy) in ADAM7 {
        let (pw, ph) = pass_dims(width, height, x0, y0, dx, dy);
        if pw == 0 || ph == 0 {
            continue;
        }
        for py in 0..ph {
            raw.push(0);
            for px in 0..pw {
                for value in pixel(x0 + px * dx, y0 + py * dy) {
                    raw.extend_from_slice(&value.to_be_bytes());
                }
            }
        }
    }
    raw
}

fn adam7_raw_indexed4(width: u32, height: u32, index: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let mut raw = Vec::new();
    for (x0, y0, dx, dy) in ADAM7 {
        let (pw, ph) = pass_dims(width, height, x0, y0, dx, dy);
        if pw == 0 || ph == 0 {
            continue;
        }
        for py in 0..ph {
            raw.push(0);
            let row_bytes = ((pw * 4) as usize).div_ceil(8);
            let mut row = vec![0u8; row_bytes];
            for px in 0..pw {
                let bit = (px * 4) as usize;
                let value = index(x0 + px * dx, y0 + py * dy) & 0x0F;
                row[bit / 8] |= value << (8 - 4 - (bit % 8));
            }
            raw.extend_from_slice(&row);
        }
    }
    raw
}

fn c16(value: u16) -> u8 {
    ((u32::from(value) * 255 + 32_767) / 65_535) as u8
}

fn row_scanline(pixels: &[[u16; 4]]) -> Vec<u8> {
    let mut raw = vec![0u8];
    for pixel in pixels {
        for value in pixel {
            raw.extend_from_slice(&value.to_be_bytes());
        }
    }
    raw
}

#[test]
fn png_16bit_color_types_and_trns_decode_to_rgba8() {
    // Color type 6 (RGBA 16-bit).
    let pixels = [
        [0x0000u16, 0x0102, 0x8080, 0xFFFF],
        [0xFFFE, 0x1234, 0xABCD, 0x8080],
    ];
    let png = build_png(2, 1, 16, 6, false, &[], &row_scanline(&pixels));
    let decoded = decode_png(&png, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 6);
    assert_eq!(decoded.bit_depth, 16);
    let expected: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.map(c16).to_vec()).collect();
    assert_eq!(decoded.rgba, expected);
    assert!(decoded.gray.is_none());
    assert!(decoded.indexed.is_none());

    // Color type 2 (RGB 16-bit) with 16-bit tRNS match.
    let rgb_pixels = [[0xABCDu16, 0x1234, 0x8080], [0xABCD, 0x1234, 0x8081]];
    let mut raw = vec![0u8];
    for pixel in rgb_pixels {
        for value in pixel {
            raw.extend_from_slice(&value.to_be_bytes());
        }
    }
    let trns = vec![0xAB, 0xCD, 0x12, 0x34, 0x80, 0x80];
    let png = build_png(2, 1, 16, 2, false, &[(b"tRNS", trns)], &raw);
    let decoded = decode_png(&png, 1_000_000).unwrap();
    assert_eq!(decoded.bit_depth, 16);
    assert_eq!(
        decoded.rgba,
        vec![
            c16(0xABCD),
            c16(0x1234),
            c16(0x8080),
            0,
            c16(0xABCD),
            c16(0x1234),
            c16(0x8081),
            255
        ]
    );

    // Color type 0 (grayscale 16-bit) with tRNS compared at 16-bit precision.
    let gray = [0x1234u16, 0xFFFF, 0x0000, 0x8080];
    let mut raw = vec![0u8];
    for value in gray {
        raw.extend_from_slice(&value.to_be_bytes());
    }
    let png = build_png(4, 1, 16, 0, false, &[(b"tRNS", vec![0x12, 0x34])], &raw);
    let decoded = decode_png(&png, 1_000_000).unwrap();
    let (values, alphas) = decoded.gray.clone().unwrap();
    assert_eq!(values, gray.map(c16).to_vec());
    assert_eq!(alphas, vec![0, 255, 255, 255]);
    assert_eq!(&decoded.rgba[0..4], &[c16(0x1234), c16(0x1234), c16(0x1234), 0]);
    assert_eq!(&decoded.rgba[4..8], &[255, 255, 255, 255]);
    assert_eq!(&decoded.rgba[8..12], &[0, 0, 0, 255]);
    assert_eq!(&decoded.rgba[12..16], &[128, 128, 128, 255]);

    // Color type 4 (grayscale+alpha 16-bit).
    let ga = [[0xFFFFu16, 0xFFFF], [0x0000, 0x8080], [0x4000, 0x0000]];
    let mut raw = vec![0u8];
    for pixel in ga {
        for value in pixel {
            raw.extend_from_slice(&value.to_be_bytes());
        }
    }
    let png = build_png(3, 1, 16, 4, false, &[], &raw);
    let decoded = decode_png(&png, 1_000_000).unwrap();
    let (values, alphas) = decoded.gray.clone().unwrap();
    assert_eq!(values, vec![255, 0, c16(0x4000)]);
    assert_eq!(alphas, vec![255, c16(0x8080), 0]);
    assert_eq!(&decoded.rgba[8..12], &[c16(0x4000), c16(0x4000), c16(0x4000), 0]);

    // Indexed PNG cannot use 16-bit depth.
    let png = build_png(1, 1, 16, 3, false, &[(b"PLTE", vec![0, 0, 0])], &[0, 0, 0]);
    assert_eq!(
        decode_png(&png, 1_000_000).unwrap_err().code,
        ErrorCode::FormatUnsupported
    );

    // Filters operate on bytes with bpp = channels * 2 for 16-bit RGBA:
    // Sub filter on two 16-bit RGBA pixels (bpp = 8).
    let p0 = [0x11u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    let p1 = [0x99u8, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x10];
    let mut raw = vec![1u8];
    raw.extend_from_slice(&p0);
    raw.extend(
        p1.iter()
            .zip(p0.iter())
            .map(|(cur, left)| cur.wrapping_sub(*left)),
    );
    let png = build_png(2, 1, 16, 6, false, &[], &raw);
    let decoded = decode_png(&png, 1_000_000).unwrap();
    // RGBA ordering from the sample bytes: R,G,B,A each 16-bit big-endian.
    let mut rgba = Vec::new();
    for pixel in [p0, p1] {
        let r = u16::from_be_bytes([pixel[0], pixel[1]]);
        let g = u16::from_be_bytes([pixel[2], pixel[3]]);
        let b = u16::from_be_bytes([pixel[4], pixel[5]]);
        let a = u16::from_be_bytes([pixel[6], pixel[7]]);
        rgba.extend_from_slice(&[c16(r), c16(g), c16(b), c16(a)]);
    }
    assert_eq!(decoded.rgba, rgba);
}

#[test]
fn png_adam7_interlaces_rgba_indexed_subbyte_and_16bit() {
    // 8-bit RGBA 5x5 with transparency.
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        [
            (x * 40) as u8,
            (y * 50) as u8,
            ((x + y) * 20) as u8,
            if (x + y).is_multiple_of(3) { 0 } else { 200 },
        ]
    };
    let mut flat = Vec::new();
    for y in 0..5 {
        for x in 0..5 {
            flat.extend_from_slice(&pixel(x, y));
        }
    }
    let interlaced = build_png(5, 5, 8, 6, true, &[], &adam7_raw_rgba8(5, 5, pixel));
    let decoded = decode_png(&interlaced, 1_000_000).unwrap();
    assert_eq!((decoded.width, decoded.height), (5, 5));
    assert_eq!(decoded.color_type, 6);
    assert_eq!(decoded.bit_depth, 8);
    assert_eq!(decoded.rgba, flat);

    // 4-bit indexed Adam7 5x3 with PLTE (16 entries).
    let mut plte = Vec::new();
    for i in 0..16u8 {
        plte.extend_from_slice(&[i * 16, 255 - i * 16, i * 7]);
    }
    let index = |x: u32, y: u32| ((x + y * 5) % 16) as u8;
    let interlaced = build_png(
        5,
        3,
        4,
        3,
        true,
        &[(b"PLTE", plte)],
        &adam7_raw_indexed4(5, 3, index),
    );
    let decoded = decode_png(&interlaced, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 3);
    assert_eq!(decoded.bit_depth, 4);
    let indexed = decoded.indexed.clone().unwrap();
    let expected_indices: Vec<u8> = (0..3).flat_map(|y| (0..5).map(move |x| index(x, y))).collect();
    assert_eq!(indexed.indices, expected_indices);
    for y in 0..3 {
        for x in 0..5 {
            let idx = index(x, y) as usize;
            let offset = ((y * 5 + x) * 4) as usize;
            let color = indexed.palette[idx];
            assert_eq!(
                &decoded.rgba[offset..offset + 4],
                &[color.r, color.g, color.b, color.a]
            );
        }
    }

    // 16-bit RGBA Adam7 3x3 matches the non-interlaced decode.
    let pixel16 = |x: u32, y: u32| -> [u16; 4] {
        [
            (x * 0x4000 + 0x0100) as u16,
            (y * 0x7000 + 0x0200) as u16,
            ((x + y) * 0x2000 + 0x0033) as u16,
            if x == 1 && y == 1 { 0x8000 } else { 0xFFFF },
        ]
    };
    let interlaced = build_png(3, 3, 16, 6, true, &[], &adam7_raw_rgba16(3, 3, pixel16));
    let decoded = decode_png(&interlaced, 1_000_000).unwrap();
    assert_eq!(decoded.bit_depth, 16);
    let mut expected = Vec::new();
    for y in 0..3 {
        for x in 0..3 {
            expected.extend_from_slice(&pixel16(x, y).map(c16));
        }
    }
    assert_eq!(decoded.rgba, expected);

    // Declared Adam7 size respects max_uncompressed.
    let err = decode_png(&interlaced, 4).unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
}

#[test]
fn gif_dither_modes_produce_patterns_and_preserve_exact_palette() {
    // 16x16 gradient with >2 unique colors quantized to 2 colors.
    let mut rgba = Vec::new();
    for _y in 0..16u32 {
        for x in 0..16u32 {
            let v = 40 + (x * 10) as u8;
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let frames = vec![GifFrameInput {
        duration_ms: 100,
        rgba: rgba.clone(),
    }];
    let encode = |dither: GifDitherMode| {
        encode_gif(
            &frames,
            16,
            16,
            &GifOptions {
                loop_count: 0,
                max_colors: 2,
                palette_mode: GifPaletteMode::Global,
                dither,
                optimize_frames: false,
            },
        )
        .unwrap()
    };
    let transitions = |pixels: &[u8]| -> usize {
        let mut count = 0;
        for y in 0..16u32 {
            for x in 1..16u32 {
                let prev = ((y * 16 + x - 1) * 4) as usize;
                let cur = ((y * 16 + x) * 4) as usize;
                if pixels[prev..prev + 3] != pixels[cur..cur + 3] {
                    count += 1;
                }
            }
        }
        for y in 1..16u32 {
            for x in 0..16u32 {
                let prev = (((y - 1) * 16 + x) * 4) as usize;
                let cur = ((y * 16 + x) * 4) as usize;
                if pixels[prev..prev + 3] != pixels[cur..cur + 3] {
                    count += 1;
                }
            }
        }
        count
    };
    let none = encode(GifDitherMode::None);
    let bayer = encode(GifDitherMode::Bayer);
    let floyd = encode(GifDitherMode::FloydSteinberg);
    assert_eq!(none.dither, GifDitherMode::None);
    assert_eq!(bayer.dither, GifDitherMode::Bayer);
    assert_eq!(floyd.dither, GifDitherMode::FloydSteinberg);
    assert!(none.colors_reduced);
    assert!(!none.optimized_frames);
    assert_eq!(none.bytes, encode(GifDitherMode::None).bytes);
    assert_eq!(bayer.bytes, encode(GifDitherMode::Bayer).bytes);
    assert_eq!(floyd.bytes, encode(GifDitherMode::FloydSteinberg).bytes);
    assert_ne!(none.bytes, bayer.bytes);
    assert_ne!(none.bytes, floyd.bytes);
    assert_ne!(bayer.bytes, floyd.bytes);
    let none_rgba = parse_gif(&none.bytes, 1_000_000).unwrap().frame_rgba(0);
    let bayer_rgba = parse_gif(&bayer.bytes, 1_000_000).unwrap().frame_rgba(0);
    let floyd_rgba = parse_gif(&floyd.bytes, 1_000_000).unwrap().frame_rgba(0);
    let none_transitions = transitions(&none_rgba);
    assert!(
        transitions(&bayer_rgba) > none_transitions,
        "bayer transitions {} vs none {none_transitions}",
        transitions(&bayer_rgba)
    );
    assert!(
        transitions(&floyd_rgba) > none_transitions,
        "floyd transitions {} vs none {none_transitions}",
        transitions(&floyd_rgba)
    );
    assert_ne!(bayer_rgba, floyd_rgba);

    // Exact two-color palette is preserved by every dither mode.
    let mut exact = Vec::new();
    for y in 0..4u32 {
        for x in 0..4u32 {
            if (x + y) % 2 == 0 {
                exact.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                exact.extend_from_slice(&[0, 0, 255, 255]);
            }
        }
    }
    let frames = vec![GifFrameInput {
        duration_ms: 100,
        rgba: exact.clone(),
    }];
    for dither in [
        GifDitherMode::None,
        GifDitherMode::Bayer,
        GifDitherMode::FloydSteinberg,
    ] {
        let encoded = encode_gif(
            &frames,
            4,
            4,
            &GifOptions {
                loop_count: 0,
                max_colors: 256,
                palette_mode: GifPaletteMode::Auto,
                dither,
                optimize_frames: false,
            },
        )
        .unwrap();
        assert!(!encoded.colors_reduced);
        let parsed = parse_gif(&encoded.bytes, 100_000).unwrap();
        assert_eq!(parsed.frame_rgba(0), exact, "dither {dither:?}");
    }
    assert_eq!(
        GifDitherMode::parse("threshold").unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(GifDitherMode::parse("bayer").unwrap(), GifDitherMode::Bayer);
    assert_eq!(
        GifDitherMode::parse("floyd_steinberg").unwrap(),
        GifDitherMode::FloydSteinberg
    );
}

fn opaque_frame(width: u32, height: u32, background: [u8; 4]) -> Vec<u8> {
    background.repeat((width * height) as usize)
}

fn set_square(rgba: &mut [u8], width: u32, x0: u32, y0: u32, size: u32, color: [u8; 4]) {
    for y in y0..y0 + size {
        for x in x0..x0 + size {
            let offset = ((y * width + x) * 4) as usize;
            rgba[offset..offset + 4].copy_from_slice(&color);
        }
    }
}

#[test]
fn gif_diff_frames_roundtrip_size_and_fallback() {
    const W: u32 = 48;
    const H: u32 = 48;
    let background = [30, 40, 50, 255];
    let mut frame0 = opaque_frame(W, H, background);
    set_square(&mut frame0, W, 2, 2, 8, [255, 0, 0, 255]);
    let mut frame1 = opaque_frame(W, H, background);
    set_square(&mut frame1, W, 10, 6, 8, [255, 0, 0, 255]);
    let frame2 = frame1.clone();
    let mut frame3 = frame1.clone();
    set_square(&mut frame3, W, 30, 30, 5, [0, 0, 255, 255]);
    let frames = vec![
        GifFrameInput {
            duration_ms: 100,
            rgba: frame0.clone(),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: frame1.clone(),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: frame2.clone(),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: frame3.clone(),
        },
    ];
    let encode = |optimize_frames: bool, palette_mode: GifPaletteMode| {
        encode_gif(
            &frames,
            W,
            H,
            &GifOptions {
                loop_count: 0,
                max_colors: 256,
                palette_mode,
                dither: GifDitherMode::None,
                optimize_frames,
            },
        )
        .unwrap()
    };
    let expected = [frame0, frame1, frame2, frame3];
    let full = encode(false, GifPaletteMode::Global);
    let optimized = encode(true, GifPaletteMode::Global);
    assert!(!full.optimized_frames);
    assert!(optimized.optimized_frames);
    assert!(
        optimized.bytes.len() < full.bytes.len(),
        "optimized {} bytes must be smaller than full {} bytes",
        optimized.bytes.len(),
        full.bytes.len()
    );
    let full_gif = parse_gif(&full.bytes, 10_000_000).unwrap();
    let opt_gif = parse_gif(&optimized.bytes, 10_000_000).unwrap();
    assert_eq!(full_gif.frames.len(), 4);
    assert_eq!(opt_gif.frames.len(), 4);
    for (index, expected_frame) in expected.iter().enumerate() {
        assert_eq!(&full_gif.frame_rgba(index), expected_frame, "full frame {index}");
        assert_eq!(&opt_gif.frame_rgba(index), expected_frame, "diff frame {index}");
        assert_eq!(full_gif.frames[index].disposal, 1);
        assert_eq!(opt_gif.frames[index].disposal, 1);
        assert_eq!(
            (full_gif.frames[index].width, full_gif.frames[index].height),
            (W as u16, H as u16)
        );
    }
    // Frame 1 changes only x=2..17, y=2..13; frame 2 is identical (1x1 skip);
    // frame 3 adds the blue square at x=30..34, y=30..34.
    assert_eq!(
        (
            opt_gif.frames[1].left,
            opt_gif.frames[1].top,
            opt_gif.frames[1].width,
            opt_gif.frames[1].height
        ),
        (2, 2, 16, 12)
    );
    assert_eq!(
        (
            opt_gif.frames[2].left,
            opt_gif.frames[2].top,
            opt_gif.frames[2].width,
            opt_gif.frames[2].height
        ),
        (0, 0, 1, 1)
    );
    assert_eq!(
        (
            opt_gif.frames[3].left,
            opt_gif.frames[3].top,
            opt_gif.frames[3].width,
            opt_gif.frames[3].height
        ),
        (30, 30, 5, 5)
    );
    assert!(opt_gif.frames[0].transparent_index.is_some());

    // Per-frame palettes with diff frames also round-trip.
    let per_frame = encode(true, GifPaletteMode::PerFrame);
    assert!(per_frame.optimized_frames);
    let per_gif = parse_gif(&per_frame.bytes, 10_000_000).unwrap();
    for (index, expected_frame) in expected.iter().enumerate() {
        assert_eq!(&per_gif.frame_rgba(index), expected_frame, "per-frame {index}");
    }

    // Transparent frames without erasures can use diff overlays too.
    let mut t0 = vec![0u8; 8 * 4 * 4];
    let red = [255, 0, 0, 255];
    for i in [0usize, 4, 8, 12] {
        t0[i..i + 4].copy_from_slice(&red);
    }
    let mut t1 = t0.clone();
    let green = [0, 255, 0, 255];
    let offset = (8 + 2) * 4;
    t1[offset..offset + 4].copy_from_slice(&green);
    let transparent_frames = vec![
        GifFrameInput {
            duration_ms: 100,
            rgba: t0.clone(),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: t1.clone(),
        },
    ];
    let encoded = encode_gif(
        &transparent_frames,
        8,
        4,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: true,
        },
    )
    .unwrap();
    assert!(encoded.optimized_frames);
    let parsed = parse_gif(&encoded.bytes, 1_000_000).unwrap();
    assert_eq!(parsed.frames[0].disposal, 1);
    assert_eq!(parsed.frames[1].disposal, 1);
    assert_eq!(
        (
            parsed.frames[1].left,
            parsed.frames[1].top,
            parsed.frames[1].width,
            parsed.frames[1].height
        ),
        (2, 1, 1, 1)
    );
    assert_eq!(parsed.frame_rgba(0), t0);
    assert_eq!(parsed.frame_rgba(1), t1);

    // Erasing opaque pixels to transparent falls back to full frames.
    let erase0 = [255, 0, 0, 255].repeat(16);
    let mut erase1 = erase0.clone();
    erase1[0..4].copy_from_slice(&[0, 0, 0, 0]);
    let erase_frames = vec![
        GifFrameInput {
            duration_ms: 100,
            rgba: erase0.clone(),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: erase1.clone(),
        },
    ];
    let fallback = encode_gif(
        &erase_frames,
        4,
        4,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: true,
        },
    )
    .unwrap();
    assert!(!fallback.optimized_frames);
    let parsed = parse_gif(&fallback.bytes, 1_000_000).unwrap();
    for frame in &parsed.frames {
        assert_eq!((frame.width, frame.height), (4, 4));
    }
    assert_eq!(parsed.frame_rgba(0), erase0);
    assert_eq!(parsed.frame_rgba(1), erase1);

    // Single-frame sequences never claim diff optimization.
    let single = encode_gif(
        &frames[..1],
        W,
        H,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: true,
        },
    )
    .unwrap();
    assert!(!single.optimized_frames);
}
