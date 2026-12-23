//! Stage 13 app-level format tests: importing a 16-bit Adam7 PNG through the
//! Application API and GIF export with dithering + diff-frame optimization.

mod common;

use common::*;
use pixora_core::formats::compression::{crc32_ieee, zlib_compress};
use pixora_core::formats::gif::parse_gif;
use pixora_core::formats::png::PNG_SIGNATURE;
use pixora_core::util::JsonValue;
use pixora_testkit::TempWorkspace;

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

fn interlaced_16bit_rgba_png() -> Vec<u8> {
    const WIDTH: u32 = 3;
    const HEIGHT: u32 = 2;
    const ADAM7: [(u32, u32, u32, u32); 7] = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let pixel = |x: u32, y: u32| -> [u16; 4] {
        match (x, y) {
            (0, 0) => [0xFFFF, 0x0000, 0x0000, 0xFFFF],
            (1, 0) => [0x0000, 0xFFFF, 0x0000, 0xFFFF],
            (2, 0) => [0x0000, 0x0000, 0xFFFF, 0xFFFF],
            (0, 1) => [0x0000, 0x0000, 0x0000, 0x0000],
            (1, 1) => [0x8000, 0x8000, 0x8000, 0x8000],
            _ => [0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF],
        }
    };
    let mut raw = Vec::new();
    for (x0, y0, dx, dy) in ADAM7 {
        let pw = if WIDTH <= x0 { 0 } else { (WIDTH - x0).div_ceil(dx) };
        let ph = if HEIGHT <= y0 {
            0
        } else {
            (HEIGHT - y0).div_ceil(dy)
        };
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
    let mut out = PNG_SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&WIDTH.to_be_bytes());
    ihdr.extend_from_slice(&HEIGHT.to_be_bytes());
    ihdr.extend_from_slice(&[16, 6, 0, 0, 1]);
    out.extend(png_chunk(b"IHDR", &ihdr));
    out.extend(png_chunk(b"IDAT", &zlib_compress(&raw)));
    out.extend(png_chunk(b"IEND", &[]));
    out
}

fn call_ok(t: &mut TestApp, op: &str, params: JsonValue) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_ok(&response).clone()
}

fn call_err(t: &mut TestApp, op: &str, params: JsonValue, code: &str) {
    let response = call(&mut t.app, op, params, &ui());
    assert_err(&response, code);
}

fn draw_rect(t: &mut TestApp, doc: &str, layer: &str, frame: &str, rect: [i64; 4], hex: &str) {
    call_ok(
        t,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.into()),
            ("layer_id", layer.into()),
            ("frame_id", frame.into()),
            (
                "rect",
                obj(vec![
                    ("x", rect[0].into()),
                    ("y", rect[1].into()),
                    ("width", rect[2].into()),
                    ("height", rect[3].into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color(hex)),
        ]),
    );
}

#[test]
fn open_document_imports_16bit_adam7_png_with_expected_pixels() {
    let mut t = test_app();
    let ws = TempWorkspace::new("stage13-png");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    let png = interlaced_16bit_rgba_png();
    std::fs::write(ws.path("interlaced16.png"), &png).expect("write png fixture");

    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "interlaced16.png".into())]),
    );
    let doc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "format"), "png");
    assert_eq!(n(&opened, "canvas.width"), 3);
    assert_eq!(n(&opened, "canvas.height"), 2);

    let expected = [
        (0, 0, "#FF0000"),
        (1, 0, "#00FF00"),
        (2, 0, "#0000FF"),
        (0, 1, "#00000000"),
        (1, 1, "#80808080"),
        (2, 1, "#FFFFFF"),
    ];
    for (x, y, hex) in expected {
        let pixel = call_ok(
            &mut t,
            "get_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", i64::from(x).into()),
                ("y", i64::from(y).into()),
            ]),
        );
        assert_eq!(
            s(&pixel, "pixel.color.hex"),
            hex,
            "pixel ({x},{y}) mismatch: {}",
            pixel.to_json_string()
        );
    }
}

#[test]
fn export_gif_dither_and_diff_frames_roundtrip() {
    let mut t = test_app();
    let ws = TempWorkspace::new("stage13-gif");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    let created = call_ok(
        &mut t,
        "create_document",
        obj(vec![
            ("width", 24.into()),
            ("height", 24.into()),
            ("color_mode", "rgba".into()),
            ("name", "Stage13 GIF".into()),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    let frame0 = s(&created, "frame_id").to_string();
    draw_rect(&mut t, &doc, &layer, &frame0, [0, 0, 24, 24], "#101820FF");
    draw_rect(&mut t, &doc, &layer, &frame0, [2, 2, 4, 4], "#FF0000FF");
    let frame1 = call_ok(
        &mut t,
        "create_frame",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let frame1 = s(&frame1, "frame_id").to_string();
    draw_rect(&mut t, &doc, &layer, &frame1, [0, 0, 24, 24], "#101820FF");
    draw_rect(&mut t, &doc, &layer, &frame1, [10, 6, 4, 4], "#FF0000FF");

    // Dither + diff-frame optimization.
    let exported = call_ok(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "anim.gif".into()),
            ("palette", "global".into()),
            ("dither", "bayer".into()),
            ("optimize_frames", true.into()),
        ]),
    );
    assert_eq!(s(&exported, "color_handling.dither"), "bayer");
    assert!(b(&exported, "color_handling.optimized_frames"));
    let bytes = ws.read("anim.gif");
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(gif.frames.len(), 2);
    assert_eq!((gif.frames[0].width, gif.frames[0].height), (24, 24));
    assert!(
        gif.frames[1].width < 24 && gif.frames[1].height < 24,
        "expected changed-rectangle diff frame, got {}x{}",
        gif.frames[1].width,
        gif.frames[1].height
    );
    assert_eq!(gif.frames[0].disposal, 1);
    assert_eq!(gif.frames[1].disposal, 1);
    let f0 = gif.frame_rgba(0);
    let f1 = gif.frame_rgba(1);
    let pixel = |rgba: &[u8], x: u32, y: u32| -> [u8; 4] {
        let offset = ((y * 24 + x) * 4) as usize;
        [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
    };
    assert_eq!(pixel(&f0, 0, 0), [0x10, 0x18, 0x20, 255]);
    assert_eq!(pixel(&f0, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&f1, 0, 0), [0x10, 0x18, 0x20, 255]);
    assert_eq!(pixel(&f1, 2, 2), [0x10, 0x18, 0x20, 255]);
    assert_eq!(pixel(&f1, 10, 6), [255, 0, 0, 255]);

    // Floyd–Steinberg without optimization emits full frames and reports it.
    let full = call_ok(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "full.gif".into()),
            ("dither", "floyd_steinberg".into()),
            ("optimize_frames", false.into()),
        ]),
    );
    assert_eq!(s(&full, "color_handling.dither"), "floyd_steinberg");
    assert!(!b(&full, "color_handling.optimized_frames"));
    let full_gif = parse_gif(&ws.read("full.gif"), 1_000_000).unwrap();
    assert_eq!(full_gif.frames.len(), 2);
    assert_eq!((full_gif.frames[0].width, full_gif.frames[0].height), (24, 24));
    assert_eq!((full_gif.frames[1].width, full_gif.frames[1].height), (24, 24));

    // Invalid dither / option types are rejected.
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("dither", "threshold".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", doc.into()),
            ("optimize_frames", "yes".into()),
        ]),
        "INVALID_ARGUMENT",
    );
}
