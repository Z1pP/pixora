//! GIF import tests: animated GIF decoding through `open_document` (auto and
//! explicit format), frame durations, composited pixels, transparency/diff
//! frames, default delay warnings, limits and corrupt inputs.

mod common;

use std::sync::Arc;

use common::*;
use pixora_app::PixoraApp;
use pixora_core::formats::gif::{encode_gif, GifFrameInput, GifOptions};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn setup_with_policy(mutate: impl FnOnce(&mut Policy)) -> (TestApp, TempWorkspace) {
    let mut policy = Policy::for_tests();
    mutate(&mut policy);
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy, Arc::new(clock.clone()), ids.clone(), 4096);
    let mut t = TestApp { app, clock, ids };
    let ws = TempWorkspace::new("p24_gif_import");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    (t, ws)
}

fn setup() -> (TestApp, TempWorkspace) {
    setup_with_policy(|_| {})
}

fn call_ok(t: &mut TestApp, op: &str, params: JsonValue) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_ok(&response).clone()
}

fn call_err(t: &mut TestApp, op: &str, params: JsonValue, code: &str) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    let actual = response
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert_eq!(actual, code, "{}", response.to_json_string());
    response
}

fn solid_frame(width: usize, height: usize, color: [u8; 4], duration_ms: u16) -> GifFrameInput {
    GifFrameInput {
        duration_ms,
        rgba: color.repeat(width * height),
    }
}

#[test]
fn gif_import_decodes_animated_frames_durations_and_pixels() {
    let (mut t, ws) = setup();
    let frames = vec![
        solid_frame(4, 4, [255, 0, 0, 255], 50),
        solid_frame(4, 4, [0, 0, 255, 255], 120),
    ];
    let result = encode_gif(&frames, 4, 4, &GifOptions::default()).expect("encode gif");
    ws.write("anim.gif", &result.bytes);

    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "anim.gif".into())]));
    let doc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "format"), "gif");
    assert_eq!(s(&opened, "title"), "anim");
    assert_eq!(s(&opened, "color_mode"), "rgba");
    assert_eq!(n(&opened, "canvas.width"), 4);
    assert_eq!(n(&opened, "canvas.height"), 4);

    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let layers = structure.get("layers").unwrap().as_array().unwrap();
    assert_eq!(layers.len(), 1);
    assert_eq!(s(&layers[0], "name"), "GIF Layer");
    let frames_json = structure
        .get("frames")
        .unwrap()
        .get("items")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(frames_json.len(), 2);
    let durations: Vec<i64> = frames_json.iter().map(|frame| n(frame, "duration_ms")).collect();
    assert_eq!(durations, vec![50, 120]);
    let frame_ids: Vec<String> = frames_json
        .iter()
        .map(|frame| s(frame, "frame_id").to_string())
        .collect();

    let first_pixel = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[0].clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
        ]),
    );
    assert_eq!(s(&first_pixel, "pixel.color.hex"), "#FF0000");
    let second_pixel = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
        ]),
    );
    assert_eq!(s(&second_pixel, "pixel.color.hex"), "#0000FF");

    // Explicit format works even with a neutral extension.
    ws.write("payload.bin", &result.bytes);
    let explicit = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "payload.bin".into()), ("format", "gif".into())]),
    );
    assert_eq!(s(&explicit, "format"), "gif");
    assert_eq!(n(&explicit, "canvas.width"), 4);
}

#[test]
fn gif_import_handles_diff_frames_transparency_and_default_delay() {
    let (mut t, ws) = setup();
    // Diff-frame optimization: opaque red background, then unchanged left
    // (transparent skip in diff frame) + changed blue right.
    let mut frame2 = [255u8, 0, 0, 255].repeat(16);
    for y in 0..4 {
        for x in 2..4 {
            let offset = (y * 4 + x) * 4;
            frame2[offset..offset + 4].copy_from_slice(&[0, 0, 255, 255]);
        }
    }
    let diff_frames = vec![
        solid_frame(4, 4, [255, 0, 0, 255], 80),
        GifFrameInput {
            duration_ms: 80,
            rgba: frame2,
        },
    ];
    let options = GifOptions {
        optimize_frames: true,
        ..GifOptions::default()
    };
    let result = encode_gif(&diff_frames, 4, 4, &options).expect("encode optimized gif");
    ws.write("diff.gif", &result.bytes);
    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "diff.gif".into())]));
    let doc = s(&opened, "document_id").to_string();
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let frame_ids: Vec<String> = structure
        .get("frames")
        .unwrap()
        .get("items")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| s(frame, "frame_id").to_string())
        .collect();
    assert_eq!(frame_ids.len(), 2);
    let frame2_red = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
    );
    assert_eq!(s(&frame2_red, "pixel.color.hex"), "#FF0000");
    let frame2_blue = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
        ]),
    );
    assert_eq!(s(&frame2_blue, "pixel.color.hex"), "#0000FF");

    // Full frames with transparency and an opaque-to-transparent erasure:
    // disposal 2 clears the previous frame before the next one is shown.
    let mut transparent_frames = vec![
        GifFrameInput {
            duration_ms: 80,
            rgba: {
                let mut rgba = vec![0u8; 4 * 4 * 4];
                for y in 0..4 {
                    for x in 0..2 {
                        let offset = (y * 4 + x) * 4;
                        rgba[offset..offset + 4].copy_from_slice(&[255, 0, 0, 255]);
                    }
                }
                rgba
            },
        },
        GifFrameInput {
            duration_ms: 80,
            rgba: {
                let mut rgba = vec![0u8; 4 * 4 * 4];
                for y in 0..4 {
                    for x in 2..4 {
                        let offset = (y * 4 + x) * 4;
                        rgba[offset..offset + 4].copy_from_slice(&[0, 255, 0, 255]);
                    }
                }
                rgba
            },
        },
    ];
    transparent_frames.shrink_to_fit();
    let result =
        encode_gif(&transparent_frames, 4, 4, &GifOptions::default()).expect("encode transparent gif");
    ws.write("transparent.gif", &result.bytes);
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "transparent.gif".into())]),
    );
    let tdoc = s(&opened, "document_id").to_string();
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", tdoc.clone().into())]),
    );
    let frame_ids: Vec<String> = structure
        .get("frames")
        .unwrap()
        .get("items")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| s(frame, "frame_id").to_string())
        .collect();
    let frame1_left = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", tdoc.clone().into()),
            ("frame_id", frame_ids[0].clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
    );
    assert_eq!(s(&frame1_left, "pixel.color.hex"), "#FF0000");
    let frame1_right = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", tdoc.clone().into()),
            ("frame_id", frame_ids[0].clone().into()),
            ("x", 3.into()),
            ("y", 0.into()),
        ]),
    );
    assert_eq!(n(&frame1_right, "pixel.alpha"), 0);
    let frame2_left = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", tdoc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
    );
    assert_eq!(n(&frame2_left, "pixel.alpha"), 0);
    let frame2_right = call_ok(
        &mut t,
        "get_pixel",
        obj(vec![
            ("document_id", tdoc.clone().into()),
            ("frame_id", frame_ids[1].clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
        ]),
    );
    assert_eq!(s(&frame2_right, "pixel.color.hex"), "#00FF00");

    // A GIF frame with a zero delay emits a warning and uses 100 ms fallback.
    let mut zero_delay = {
        let single = vec![solid_frame(2, 2, [10, 20, 30, 255], 100)];
        encode_gif(&single, 2, 2, &GifOptions::default())
            .expect("encode single gif")
            .bytes
    };
    let gce_marker = zero_delay
        .windows(8)
        .position(|window| window[0] == 0x21 && window[1] == 0xF9 && window[2] == 0x04)
        .expect("GCE present");
    zero_delay[gce_marker + 4] = 0;
    zero_delay[gce_marker + 5] = 0;
    ws.write("zero.gif", &zero_delay);
    let opened = call_ok(&mut t, "open_document", obj(vec![("path", "zero.gif".into())]));
    let zero_doc = s(&opened, "document_id").to_string();
    assert!(opened
        .get("warnings")
        .and_then(JsonValue::as_array)
        .is_some_and(|items| items
            .iter()
            .any(|item| s(item, "code") == "GIF_FRAME_DELAY_DEFAULT")));
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![("document_id", zero_doc.into())]),
    );
    assert_eq!(n(&structure, "frames.items.0.duration_ms"), 100);
}

#[test]
fn gif_import_enforces_frame_limits_and_rejects_corrupt_files() {
    let (mut t, ws) = setup_with_policy(|policy| {
        policy.limits.max_gif_frames = 1;
    });
    let frames = vec![
        solid_frame(2, 2, [255, 0, 0, 255], 40),
        solid_frame(2, 2, [0, 255, 0, 255], 40),
    ];
    let result = encode_gif(&frames, 2, 2, &GifOptions::default()).expect("encode gif");
    ws.write("too_many.gif", &result.bytes);
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "too_many.gif".into())]),
        "LIMIT_EXCEEDED",
    );

    ws.write("bad.gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "bad.gif".into())]),
        "FORMAT_CORRUPT",
    );
    ws.write("bad_sig.gif", b"not a gif");
    call_err(
        &mut t,
        "open_document",
        obj(vec![("path", "bad_sig.gif".into())]),
        "FORMAT_CORRUPT",
    );
    // Wrong file content with explicit format is rejected before import.
    ws.write("wrong.bin", b"GIF89a");
    let response = call(
        &mut t.app,
        "open_document",
        obj(vec![("path", "wrong.bin".into()), ("format", "gif".into())]),
        &ui(),
    );
    assert_eq!(
        response
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(JsonValue::as_str),
        Some("FORMAT_CORRUPT")
    );
}
