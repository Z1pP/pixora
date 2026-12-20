//! P6 export tests: `export_png`, `export_gif`, `export_spritesheet`,
//! `export_json_metadata`, `export_ase`, scopes, snapshot isolation and audit.

#![allow(clippy::bool_assert_comparison)]

mod common;

use std::sync::Arc;

use common::*;
use pixora_app::{scope, CallOptions, PixoraApp, Principal};
use pixora_core::formats::ase::{read_ase, AseReadOptions};
use pixora_core::formats::gif::parse_gif;
use pixora_core::formats::png::decode_png;
use pixora_core::policy::Policy;
use pixora_core::util::{JsonValue, TransactionId};
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn setup() -> (TestApp, TempWorkspace) {
    let mut t = test_app();
    let ws = TempWorkspace::new("p6_export");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    (t, ws)
}

fn setup_with_policy(mutate: impl FnOnce(&mut Policy)) -> (TestApp, TempWorkspace) {
    let mut policy = Policy::for_tests();
    mutate(&mut policy);
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy, Arc::new(clock.clone()), ids.clone(), 4096);
    let mut t = TestApp { app, clock, ids };
    let ws = TempWorkspace::new("p6_export_policy");
    t.app.set_workspace_root(ws.root().to_path_buf()).unwrap();
    (t, ws)
}

fn call_ok(t: &mut TestApp, op: &str, params: JsonValue) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_ok(&response).clone()
}

fn call_err(t: &mut TestApp, op: &str, params: JsonValue, code: &str) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_err(&response, code).clone()
}

fn warning_codes(value: &JsonValue) -> Vec<String> {
    value
        .get("warnings")
        .and_then(JsonValue::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn artifact_bytes(t: &mut TestApp, artifact_id: &str) -> Vec<u8> {
    let fetched = call_ok(
        t,
        "get_artifact",
        obj(vec![
            ("artifact_id", artifact_id.into()),
            ("include_bytes", true.into()),
            ("max_bytes", 16_000_000.into()),
        ]),
    );
    let encoded = s(&fetched, "bytes_base64");
    pixora_app::base64_decode(encoded).unwrap()
}

fn export_png_to_artifact(t: &mut TestApp, doc: &str, extra: Vec<(&str, JsonValue)>) -> (JsonValue, Vec<u8>) {
    let mut pairs = vec![("document_id", JsonValue::String(doc.to_string()))];
    pairs.extend(extra);
    let data = call_ok(t, "export_png", obj(pairs));
    let artifact_id = s(&data, "output.artifact_id").to_string();
    let bytes = artifact_bytes(t, &artifact_id);
    (data, bytes)
}

struct Fixture {
    doc: String,
    layer: String,
    layer2: String,
    frames: Vec<String>,
    walk_tag: String,
    bounce_tag: String,
}

fn draw_px(t: &mut TestApp, doc: &str, layer: &str, frame: &str, x: i64, y: i64, hex: &str) {
    call_ok(
        t,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("layer_id", layer.into()),
            ("frame_id", frame.into()),
            ("x", x.into()),
            ("y", y.into()),
            ("color", color(hex)),
        ]),
    );
}

fn build_fixture(t: &mut TestApp) -> Fixture {
    let created = call_ok(
        t,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("name", "hero".into()),
            ("duration_ms", 123.into()),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    let frame1 = s(&created, "frame_id").to_string();

    let layer2_data = call_ok(
        t,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
    );
    let layer2 = s(&layer2_data, "layer_id").to_string();

    // Frame 1 (duration 123).
    draw_px(t, &doc, &layer, &frame1, 0, 0, "#FF0000");
    draw_px(t, &doc, &layer, &frame1, 1, 0, "#00FF00");
    draw_px(t, &doc, &layer, &frame1, 0, 1, "#0000FF");
    draw_px(t, &doc, &layer, &frame1, 7, 0, "#ABCDEF");
    draw_px(t, &doc, &layer2, &frame1, 5, 0, "#00FFFF");

    // Frame 2 (duration 100).
    let f2 = call_ok(
        t,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 100.into()),
        ]),
    );
    let frame2 = s(&f2, "frame_id").to_string();
    draw_px(t, &doc, &layer, &frame2, 2, 1, "#FFFF00");
    draw_px(t, &doc, &layer, &frame2, 0, 2, "#010203");

    // Frame 3 (duration 160).
    let f3 = call_ok(
        t,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 2.into()),
            ("duration_ms", 160.into()),
        ]),
    );
    let frame3 = s(&f3, "frame_id").to_string();
    draw_px(t, &doc, &layer, &frame3, 0, 0, "#112233");
    draw_px(t, &doc, &layer, &frame3, 3, 3, "#FFFFFF");

    // Tags.
    let walk = call_ok(
        t,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "walk".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
            ("direction", "forward".into()),
            ("repeat", 2.into()),
            ("color", "#FF8800".into()),
        ]),
    );
    let bounce = call_ok(
        t,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "bounce".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 2.into()),
            ("direction", "ping_pong".into()),
            ("repeat", 0.into()),
            ("color", "#A7F070".into()),
        ]),
    );
    Fixture {
        doc,
        layer,
        layer2,
        frames: vec![frame1, frame2, frame3],
        walk_tag: s(&walk, "tag_id").to_string(),
        bounce_tag: s(&bounce, "tag_id").to_string(),
    }
}

struct IndexedFixture {
    doc: String,
    layer: String,
    _frame: String,
}

fn build_indexed_fixture(t: &mut TestApp) -> IndexedFixture {
    let created = call_ok(
        t,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "indexed".into()),
            ("name", "palhero".into()),
            ("duration_ms", 100.into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([
                            color("#00000000"),
                            color("#FF0000"),
                            color("#00FF00"),
                            color("#0000FF"),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                    ("name", "Pal".into()),
                ]),
            ),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    let frame = s(&created, "frame_id").to_string();
    for (x, y, index) in [(0i64, 0i64, 1i64), (1, 0, 2), (0, 1, 3)] {
        call_ok(
            t,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", obj(vec![("palette_index", index.into())])),
            ]),
        );
    }
    IndexedFixture {
        doc,
        layer,
        _frame: frame,
    }
}

fn px(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

// ======================================================================
// export_png
// ======================================================================

#[test]
fn export_png_rgba_artifact_file_and_pixels() {
    let (mut t, ws) = setup();
    let fx = build_fixture(&mut t);
    let info = call_ok(
        &mut t,
        "get_document_info",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    let revision = n(&info, "revision");

    let data = call_ok(
        &mut t,
        "export_png",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    assert_eq!(s(&data, "output.kind"), "artifact");
    let artifact_id = s(&data, "output.artifact_id").to_string();
    assert!(artifact_id.starts_with("art_"));
    assert!(s(&data, "output.resource_uri").starts_with("pixora://artifacts/"));
    assert_eq!(s(&data, "output.media_type"), "image/png");
    assert!(n(&data, "output.bytes") > 0);
    assert_eq!(n(&data, "width"), 8);
    assert_eq!(n(&data, "height"), 8);
    assert_eq!(n(&data, "effective_scale"), 1);
    assert_eq!(s(&data, "frame_id"), fx.frames[0]);
    assert_eq!(n(&data, "frame_index"), 0);
    assert_eq!(s(&data, "color_mode_used"), "rgba");
    assert_eq!(n(&data, "revision"), revision);
    assert_eq!(warning_codes(&data).len(), 0);

    let artifact = artifact_bytes(&mut t, &artifact_id);
    assert_eq!(artifact.len() as i64, n(&data, "output.bytes"));
    let png = decode_png(&artifact, 1_000_000).unwrap();
    assert_eq!((png.width, png.height), (8, 8));
    assert_eq!(png.color_type, 6);
    assert_eq!(px(&png.rgba, 8, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&png.rgba, 8, 1, 0), [0, 255, 0, 255]);
    assert_eq!(px(&png.rgba, 8, 0, 1), [0, 0, 255, 255]);
    assert_eq!(px(&png.rgba, 8, 5, 0), [0, 255, 255, 255]);
    assert_eq!(px(&png.rgba, 8, 7, 0), [0xAB, 0xCD, 0xEF, 255]);
    assert_eq!(px(&png.rgba, 8, 5, 5), [0, 0, 0, 0]);

    // File export is deterministic with the artifact bytes.
    let file = call_ok(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/frame.png".into()),
        ]),
    );
    assert_eq!(s(&file, "output.kind"), "file");
    assert_eq!(s(&file, "output.path"), "out/frame.png");
    assert_eq!(s(&file, "output.media_type"), "image/png");
    assert!(file.get("output").unwrap().get("artifact_id").is_none());
    let file_bytes = ws.read("out/frame.png");
    assert_eq!(file_bytes, artifact);
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/frame.png".into()),
        ]),
        "FILE_EXISTS",
    );
    call_ok(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/frame.png".into()),
            ("overwrite", true.into()),
        ]),
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "../escape.png".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );

    // Frame selection by index and id.
    let (by_index, png_bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("frame_index", 1.into())]);
    assert_eq!(s(&by_index, "frame_id"), fx.frames[1]);
    assert_eq!(n(&by_index, "frame_index"), 1);
    let decoded = decode_png(&png_bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 8, 2, 1), [255, 255, 0, 255]);
    assert_eq!(px(&decoded.rgba, 8, 0, 2), [1, 2, 3, 255]);
    let (by_id, png_bytes) =
        export_png_to_artifact(&mut t, &fx.doc, vec![("frame_id", fx.frames[2].clone().into())]);
    assert_eq!(n(&by_id, "frame_index"), 2);
    let decoded = decode_png(&png_bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 8, 3, 3), [255, 255, 255, 255]);
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [17, 34, 51, 255]);
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frame_index", 99.into()),
        ]),
        "FRAME_NOT_FOUND",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frame_id", fx.frames[0].clone().into()),
            ("frame_index", 0.into()),
        ]),
        "INVALID_ARGUMENT",
    );
}

#[test]
fn export_png_region_scale_background_and_color_modes() {
    let (mut t, _ws) = setup();
    let fx = build_fixture(&mut t);

    // Region.
    let (data, bytes) = export_png_to_artifact(
        &mut t,
        &fx.doc,
        vec![(
            "region",
            obj(vec![
                ("x", 0.into()),
                ("y", 0.into()),
                ("width", 4.into()),
                ("height", 4.into()),
            ]),
        )],
    );
    assert_eq!(n(&data, "width"), 4);
    assert_eq!(n(&data, "height"), 4);
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!((decoded.width, decoded.height), (4, 4));
    assert_eq!(px(&decoded.rgba, 4, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&decoded.rgba, 4, 1, 1), [0, 0, 0, 0]);
    // Region clipped to the canvas.
    let (data, bytes) = export_png_to_artifact(
        &mut t,
        &fx.doc,
        vec![(
            "region",
            obj(vec![
                ("x", (-2i64).into()),
                ("y", (-1i64).into()),
                ("width", 4.into()),
                ("height", 3.into()),
            ]),
        )],
    );
    assert_eq!(n(&data, "width"), 2);
    assert_eq!(n(&data, "height"), 2);
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 2, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&decoded.rgba, 2, 1, 0), [0, 255, 0, 255]);
    assert_eq!(px(&decoded.rgba, 2, 0, 1), [0, 0, 255, 255]);
    assert_eq!(px(&decoded.rgba, 2, 1, 1), [0, 0, 0, 0]);
    // Region fully outside.
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "region",
                obj(vec![
                    ("x", 50.into()),
                    ("y", 50.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
        ]),
        "OUT_OF_BOUNDS",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "region",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 0.into()),
                    ("height", 4.into()),
                ]),
            ),
        ]),
        "INVALID_ARGUMENT",
    );

    // Scale (nearest).
    let (data, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("scale", 3.into())]);
    assert_eq!(n(&data, "width"), 24);
    assert_eq!(n(&data, "height"), 24);
    assert_eq!(n(&data, "effective_scale"), 3);
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 24, 4, 1), [0, 255, 0, 255]);
    assert_eq!(px(&decoded.rgba, 24, 22, 1), [0xAB, 0xCD, 0xEF, 255]);
    assert_eq!(px(&decoded.rgba, 24, 16, 16), [0, 0, 0, 0]);

    // Background color composites over transparency.
    let (_, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("background", "#112233".into())]);
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 8, 5, 5), [0x11, 0x22, 0x33, 255]);
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [255, 0, 0, 255]);

    // RGB mode drops alpha with a warning (or stays quiet when background is opaque).
    let (data, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("color_mode", "rgb".into())]);
    assert_eq!(s(&data, "color_mode_used"), "rgb");
    let codes = warning_codes(&data);
    assert!(codes.contains(&"TRANSPARENCY_DROPPED".to_string()), "{codes:?}");
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 2);
    assert_eq!(&decoded.rgba[0..4], &[255, 0, 0, 255]);
    assert_eq!(
        &decoded.rgba[(5 * 8 + 5) * 4..(5 * 8 + 5) * 4 + 4],
        &[0, 0, 0, 255]
    );
    let (data, _bytes) = export_png_to_artifact(
        &mut t,
        &fx.doc,
        vec![("color_mode", "rgb".into()), ("background", "#112233".into())],
    );
    assert!(!warning_codes(&data).contains(&"TRANSPARENCY_DROPPED".to_string()));

    // Grayscale: opaque background -> Gray (type 0), transparent -> Gray8A (type 4).
    let (data, bytes) = export_png_to_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("color_mode", "grayscale".into()),
            ("background", "#FFFFFF".into()),
        ],
    );
    assert_eq!(s(&data, "color_mode_used"), "grayscale");
    assert!(warning_codes(&data).contains(&"HUE_LOST".to_string()));
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 0);
    // Luma of red = (77*255 + 128) >> 8 = 77.
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [77, 77, 77, 255]);
    assert_eq!(px(&decoded.rgba, 8, 5, 5), [255, 255, 255, 255]);
    let (data, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("color_mode", "grayscale".into())]);
    assert!(warning_codes(&data).contains(&"HUE_LOST".to_string()));
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 4);
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [77, 77, 77, 255]);
    assert_eq!(px(&decoded.rgba, 8, 5, 5), [0, 0, 0, 0]);

    // Explicit indexed is rejected for an RGBA document.
    let err = call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("color_mode", "indexed".into()),
        ]),
        "UNSUPPORTED_COLOR_MODE",
    );
    assert_eq!(
        err.get("code").and_then(JsonValue::as_str),
        Some("UNSUPPORTED_COLOR_MODE")
    );

    // Invalid parameters.
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("color_mode", "cmyk".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![("document_id", fx.doc.clone().into()), ("scale", 17.into())]),
        "VALUE_OUT_OF_RANGE",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("compression_level", 10.into()),
        ]),
        "VALUE_OUT_OF_RANGE",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("background", "checker".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![("document_id", "doc_999999".into())]),
        "DOCUMENT_NOT_FOUND",
    );
}

#[test]
fn export_png_indexed_document_and_nonexact_fallback() {
    let (mut t, ws) = setup();
    let fx = build_indexed_fixture(&mut t);

    let data = call_ok(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("color_mode", "indexed".into()),
            ("path", "indexed.png".into()),
        ]),
    );
    assert_eq!(s(&data, "color_mode_used"), "indexed");
    assert_eq!(warning_codes(&data).len(), 0);
    let bytes = ws.read("indexed.png");
    let png = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(png.color_type, 3);
    let indexed = png.indexed.unwrap();
    assert_eq!(indexed.indices.len(), 16);
    assert_eq!(indexed.indices[0], 1);
    assert_eq!(indexed.indices[1], 2);
    assert_eq!(indexed.indices[4], 3);
    assert_eq!(indexed.indices[15], 0);
    assert_eq!(indexed.transparent_index, Some(0));
    assert_eq!(indexed.palette.len(), 4);
    assert_eq!(indexed.palette[1].to_array(), [255, 0, 0, 255]);

    // Scaled indexed export.
    let (data, bytes) = export_png_to_artifact(
        &mut t,
        &fx.doc,
        vec![("color_mode", "indexed".into()), ("scale", 2.into())],
    );
    assert_eq!(n(&data, "width"), 8);
    assert_eq!(s(&data, "color_mode_used"), "indexed");
    let png = decode_png(&bytes, 1_000_000).unwrap();
    let indexed = png.indexed.unwrap();
    assert_eq!(indexed.indices[0], 1);
    assert_eq!(indexed.indices[1], 1);
    assert_eq!(indexed.indices[2], 2);
    assert_eq!(indexed.indices[3], 2);
    assert_eq!(indexed.indices[8], 1);

    // Auto mode writes RGBA8 for indexed documents.
    let (data, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![]);
    assert_eq!(s(&data, "color_mode_used"), "rgba");
    let png = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(png.color_type, 6);
    assert_eq!(px(&png.rgba, 4, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&png.rgba, 4, 3, 3), [0, 0, 0, 0]);

    // Non-exact composite (layer opacity != 255) fails explicit indexed export.
    call_ok(
        &mut t,
        "set_layer_opacity",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("layer_id", fx.layer.clone().into()),
            ("opacity", 128.into()),
        ]),
    );
    call_err(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("color_mode", "indexed".into()),
        ]),
        "UNSUPPORTED_COLOR_MODE",
    );
    call_ok(
        &mut t,
        "set_layer_opacity",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("layer_id", fx.layer.clone().into()),
            ("opacity", 255.into()),
        ]),
    );
    let (data, bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![("color_mode", "indexed".into())]);
    assert_eq!(s(&data, "color_mode_used"), "indexed");
    assert!(decode_png(&bytes, 1_000_000).unwrap().indexed.is_some());
}

// ======================================================================
// export_gif
// ======================================================================

#[test]
fn export_gif_basic_pixels_delays_and_files() {
    let (mut t, ws) = setup();
    let fx = build_fixture(&mut t);
    let data = call_ok(
        &mut t,
        "export_gif",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    assert_eq!(s(&data, "output.kind"), "artifact");
    assert_eq!(s(&data, "output.media_type"), "image/gif");
    let artifact_id = s(&data, "output.artifact_id").to_string();
    assert!(artifact_id.starts_with("art_"));
    assert_eq!(n(&data, "frame_count"), 3);
    assert_eq!(n(&data, "width"), 8);
    assert_eq!(n(&data, "height"), 8);
    assert_eq!(n(&data, "loop"), 0);
    assert_eq!(n(&data, "total_duration_ms"), 383);
    assert_eq!(n(&data, "effective_scale"), 1);
    let used = data.get("frames_used").unwrap().as_array().unwrap();
    assert_eq!(used.len(), 3);
    assert_eq!(s(&used[0], "frame_id"), fx.frames[0]);
    assert_eq!(n(&used[0], "frame_index"), 0);
    assert_eq!(n(&used[0], "duration_ms"), 123);
    assert_eq!(n(&used[0], "delay_cs"), 12);
    assert_eq!(n(&used[1], "delay_cs"), 10);
    assert_eq!(n(&used[2], "delay_cs"), 16);
    assert_eq!(b(&data, "color_handling.global_palette"), true);
    assert_eq!(n(&data, "color_handling.per_frame_palettes"), 0);
    assert_eq!(b(&data, "color_handling.colors_reduced"), false);
    assert!(warning_codes(&data).contains(&"GIF_DELAY_ROUNDED".to_string()));
    assert!(!warning_codes(&data).contains(&"TAG_REPEAT_ZERO_AS_ONE".to_string()));

    let bytes = artifact_bytes(&mut t, &artifact_id);
    assert_eq!(bytes.len() as i64, n(&data, "output.bytes"));
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!((gif.width, gif.height), (8, 8));
    assert_eq!(gif.loop_count, Some(0));
    assert_eq!(gif.frames.len(), 3);
    assert_eq!(gif.frames[0].delay_cs, 12);
    assert_eq!(gif.frames[1].delay_cs, 10);
    assert_eq!(gif.frames[2].delay_cs, 16);
    for frame in &gif.frames {
        assert_eq!(frame.disposal, 2);
        assert!(frame.transparent_index.is_some());
    }
    let f0 = gif.frame_rgba(0);
    assert_eq!(px(&f0, 8, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&f0, 8, 5, 0), [0, 255, 255, 255]);
    assert_eq!(px(&f0, 8, 5, 5), [0, 0, 0, 0]);
    let f1 = gif.frame_rgba(1);
    assert_eq!(px(&f1, 8, 2, 1), [255, 255, 0, 255]);
    assert_eq!(px(&f1, 8, 0, 2), [1, 2, 3, 255]);
    let f2 = gif.frame_rgba(2);
    assert_eq!(px(&f2, 8, 3, 3), [255, 255, 255, 255]);
    assert_eq!(px(&f2, 8, 0, 0), [0x11, 0x22, 0x33, 255]);

    // File export, overwrite and traversal.
    let file = call_ok(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/anim.gif".into()),
        ]),
    );
    assert_eq!(s(&file, "output.kind"), "file");
    assert_eq!(s(&file, "output.path"), "out/anim.gif");
    assert_eq!(s(&file, "output.media_type"), "image/gif");
    assert_eq!(ws.read("out/anim.gif"), bytes);
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/anim.gif".into()),
        ]),
        "FILE_EXISTS",
    );
    call_ok(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/anim.gif".into()),
            ("overwrite", true.into()),
        ]),
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "../escape.gif".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );
}

#[test]
fn export_gif_selection_loop_scale_background_and_palettes() {
    let (mut t, _ws) = setup();
    let fx = build_fixture(&mut t);

    // Loop counts.
    let (data, bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("loop", 5.into())]);
    assert_eq!(n(&data, "loop"), 5);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(gif.loop_count, Some(5));
    let (data, bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("loop", 65535.into())]);
    assert_eq!(n(&data, "loop"), 65535);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(gif.loop_count, Some(65535));
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("loop", 70000.into()),
        ]),
        "VALUE_OUT_OF_RANGE",
    );

    // Tag selection and direction/repeat expansion.
    let (data, _bytes) =
        export_gif_to_artifact(&mut t, &fx.doc, vec![("tag_id", fx.walk_tag.clone().into())]);
    assert_eq!(n(&data, "frame_count"), 2);
    let indices: Vec<i64> = data
        .get("frames_used")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![0, 1]);
    let (data, bytes) = export_gif_to_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("tag_id", fx.walk_tag.clone().into()),
            ("use_tag_repeat", true.into()),
        ],
    );
    assert_eq!(n(&data, "frame_count"), 4);
    assert_eq!(n(&data, "total_duration_ms"), 446);
    let indices: Vec<i64> = data
        .get("frames_used")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![0, 1, 0, 1]);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(gif.frames.len(), 4);
    assert_eq!(gif.frames[2].delay_cs, 12);

    // ping_pong tag and repeat=0 warning when use_tag_repeat=true.
    let (data, _bytes) = export_gif_to_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("tag_id", fx.bounce_tag.clone().into()),
            ("use_tag_repeat", true.into()),
        ],
    );
    let codes = warning_codes(&data);
    assert!(codes.contains(&"TAG_REPEAT_ZERO_AS_ONE".to_string()), "{codes:?}");
    assert!(codes.contains(&"GIF_DELAY_ROUNDED".to_string()));
    let indices: Vec<i64> = data
        .get("frames_used")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![0, 1, 2, 1]);
    let (data, _bytes) =
        export_gif_to_artifact(&mut t, &fx.doc, vec![("tag_id", fx.bounce_tag.clone().into())]);
    assert!(!warning_codes(&data).contains(&"TAG_REPEAT_ZERO_AS_ONE".to_string()));
    assert_eq!(n(&data, "frame_count"), 4);

    // Explicit frame_ids / frame_indices preserve order.
    let (data, bytes) = export_gif_to_artifact(
        &mut t,
        &fx.doc,
        vec![(
            "frame_ids",
            JsonValue::array([
                JsonValue::String(fx.frames[2].clone()),
                JsonValue::String(fx.frames[0].clone()),
            ]),
        )],
    );
    let indices: Vec<i64> = data
        .get("frames_used")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![2, 0]);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(px(&gif.frame_rgba(0), 8, 3, 3), [255, 255, 255, 255]);
    assert_eq!(px(&gif.frame_rgba(1), 8, 0, 0), [255, 0, 0, 255]);
    let (data, _bytes) = export_gif_to_artifact(
        &mut t,
        &fx.doc,
        vec![("frame_indices", JsonValue::array([1i64.into()]))],
    );
    assert_eq!(n(&data, "frame_count"), 1);
    assert_eq!(n(&data, "frames_used.0.frame_index"), 1);

    // Selector conflicts and errors.
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("tag_id", fx.walk_tag.clone().into()),
            (
                "frame_ids",
                JsonValue::array([JsonValue::String(fx.frames[0].clone())]),
            ),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "frame_ids",
                JsonValue::array([JsonValue::String(fx.frames[0].clone())]),
            ),
            ("frame_indices", JsonValue::array([0i64.into()])),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frame_ids", JsonValue::array([])),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("tag_id", "tag_999999".into()),
        ]),
        "TAG_NOT_FOUND",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "frame_ids",
                JsonValue::array([JsonValue::String("frm_999999".into())]),
            ),
        ]),
        "FRAME_NOT_FOUND",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frame_indices", JsonValue::array([9i64.into()])),
        ]),
        "FRAME_NOT_FOUND",
    );

    // Scale.
    let (data, bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("scale", 2.into())]);
    assert_eq!(n(&data, "width"), 16);
    assert_eq!(n(&data, "height"), 16);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!((gif.width, gif.height), (16, 16));
    let f0 = gif.frame_rgba(0);
    assert_eq!(px(&f0, 16, 1, 1), [255, 0, 0, 255]);
    assert_eq!(px(&f0, 16, 11, 11), [0, 0, 0, 0]);

    // Opaque background removes transparency and uses disposal 1.
    let (data, bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("background", "#FFFFFF".into())]);
    assert_eq!(s(&data, "output.media_type"), "image/gif");
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    for frame in &gif.frames {
        assert_eq!(frame.transparent_index, None);
        assert_eq!(frame.disposal, 1);
    }
    assert_eq!(px(&gif.frame_rgba(0), 8, 5, 5), [255, 255, 255, 255]);
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("background", "#FFFFFF80".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("background", "red".into()),
        ]),
        "INVALID_ARGUMENT",
    );

    // Per-frame palettes.
    let (data, bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("palette", "per_frame".into())]);
    assert_eq!(b(&data, "color_handling.global_palette"), false);
    assert_eq!(n(&data, "color_handling.per_frame_palettes"), 3);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert_eq!(px(&gif.frame_rgba(0), 8, 0, 0), [255, 0, 0, 255]);

    // Global quantization with max_colors=2 reduces colors and warns.
    let (data, bytes) = export_gif_to_artifact(
        &mut t,
        &fx.doc,
        vec![("palette", "global".into()), ("max_colors", 2.into())],
    );
    assert!(warning_codes(&data).contains(&"COLORS_REDUCED".to_string()));
    assert_eq!(b(&data, "color_handling.colors_reduced"), true);
    assert_eq!(b(&data, "color_handling.global_palette"), true);
    assert_eq!(n(&data, "color_handling.per_frame_palettes"), 0);
    let gif = parse_gif(&bytes, 1_000_000).unwrap();
    assert!(gif.frames[0].palette.len() <= 2);

    // Auto with tight max_colors falls back to per-frame quantized palettes.
    let (data, _bytes) = export_gif_to_artifact(&mut t, &fx.doc, vec![("max_colors", 3.into())]);
    assert!(warning_codes(&data).contains(&"COLORS_REDUCED".to_string()));
    assert_eq!(b(&data, "color_handling.global_palette"), false);
    assert_eq!(n(&data, "color_handling.per_frame_palettes"), 3);

    // Validation errors.
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("dither", "bayer".into()),
        ]),
        "UNSUPPORTED_PARAMETER",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("max_colors", 1.into()),
        ]),
        "VALUE_OUT_OF_RANGE",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("max_colors", 300.into()),
        ]),
        "VALUE_OUT_OF_RANGE",
    );
    call_err(
        &mut t,
        "export_gif",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("palette", "weird".into()),
        ]),
        "INVALID_ARGUMENT",
    );

    // GIF frame-count limit.
    let (mut limited, _limited_ws) = setup_with_policy(|policy| {
        policy.limits.max_gif_frames = 2;
    });
    let limited_fx = build_fixture(&mut limited);
    call_err(
        &mut limited,
        "export_gif",
        obj(vec![("document_id", limited_fx.doc.clone().into())]),
        "LIMIT_EXCEEDED",
    );
}

fn export_gif_to_artifact(t: &mut TestApp, doc: &str, extra: Vec<(&str, JsonValue)>) -> (JsonValue, Vec<u8>) {
    let mut pairs = vec![("document_id", JsonValue::String(doc.to_string()))];
    pairs.extend(extra);
    let data = call_ok(t, "export_gif", obj(pairs));
    let artifact_id = s(&data, "output.artifact_id").to_string();
    let bytes = artifact_bytes(t, &artifact_id);
    (data, bytes)
}

// ======================================================================
// export_spritesheet
// ======================================================================

fn spritesheet_artifact(
    t: &mut TestApp,
    doc: &str,
    extra: Vec<(&str, JsonValue)>,
) -> (JsonValue, Vec<u8>, Vec<u8>) {
    let mut pairs = vec![("document_id", JsonValue::String(doc.to_string()))];
    pairs.extend(extra);
    let data = call_ok(t, "export_spritesheet", obj(pairs));
    let sheet_id = s(&data, "outputs.sheet.artifact_id").to_string();
    let data_id = s(&data, "outputs.data.artifact_id").to_string();
    let sheet = artifact_bytes(t, &sheet_id);
    let meta = artifact_bytes(t, &data_id);
    (data, sheet, meta)
}

#[test]
fn export_spritesheet_artifact_bundle_json_and_pixels() {
    let (mut t, _ws) = setup();
    let fx = build_fixture(&mut t);
    let (data, sheet_png, json_bytes) = spritesheet_artifact(&mut t, &fx.doc, vec![]);
    assert_eq!(s(&data, "outputs.sheet.kind"), "artifact");
    assert_eq!(s(&data, "outputs.sheet.media_type"), "image/png");
    assert_eq!(n(&data, "outputs.sheet.width"), 24);
    assert_eq!(n(&data, "outputs.sheet.height"), 8);
    assert_eq!(s(&data, "outputs.data.kind"), "artifact");
    assert_eq!(s(&data, "outputs.data.media_type"), "application/json");
    assert_eq!(n(&data, "frame_count"), 3);
    assert_eq!(s(&data, "sheet.format"), "RGBA8888");
    assert_eq!(warning_codes(&data).len(), 0);
    let frames = data.get("frames").unwrap().as_array().unwrap();
    assert_eq!(frames.len(), 3);
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(s(frame, "frame_id"), fx.frames[index]);
        assert_eq!(n(frame, "frame_index"), index as i64);
        assert_eq!(s(frame, "name"), format!("hero {index}.png"));
        assert_eq!(n(frame, "frame.x"), (index * 8) as i64);
        assert_eq!(n(frame, "frame.y"), 0);
        assert_eq!(n(frame, "frame.w"), 8);
        assert_eq!(n(frame, "frame.h"), 8);
        assert_eq!(b(frame, "trimmed"), false);
        assert_eq!(n(frame, "sprite_source_size.x"), 0);
        assert_eq!(n(frame, "sprite_source_size.w"), 8);
        assert_eq!(n(frame, "source_size.w"), 8);
    }
    assert_eq!(n(&frames[0], "duration_ms"), 123);
    assert_eq!(n(&frames[1], "duration_ms"), 100);

    // Sheet pixels.
    let png = decode_png(&sheet_png, 1_000_000).unwrap();
    assert_eq!((png.width, png.height), (24, 8));
    assert_eq!(px(&png.rgba, 24, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&png.rgba, 24, 5, 0), [0, 255, 255, 255]);
    assert_eq!(px(&png.rgba, 24, 8 + 2, 1), [255, 255, 0, 255]);
    assert_eq!(px(&png.rgba, 24, 16, 0), [0x11, 0x22, 0x33, 255]);
    assert_eq!(px(&png.rgba, 24, 16 + 3, 3), [255, 255, 255, 255]);
    assert_eq!(px(&png.rgba, 24, 16 + 7, 7), [0, 0, 0, 0]);

    // JSON metadata.
    let json = JsonValue::parse(std::str::from_utf8(&json_bytes).unwrap()).unwrap();
    let json_frames = json.get("frames").unwrap().as_object().unwrap();
    assert_eq!(json_frames.len(), 3);
    let frame0 = json_frames.get("hero 0.png").unwrap();
    assert_eq!(n(frame0, "frame.x"), 0);
    assert_eq!(n(frame0, "frame.w"), 8);
    assert_eq!(b(frame0, "rotated"), false);
    assert_eq!(b(frame0, "trimmed"), false);
    assert_eq!(n(frame0, "spriteSourceSize.w"), 8);
    assert_eq!(n(frame0, "sourceSize.h"), 8);
    assert_eq!(n(frame0, "duration"), 123);
    let meta = json.get("meta").unwrap();
    assert_eq!(s(meta, "app"), "Pixora");
    assert_eq!(s(meta, "version"), "1.0.0");
    assert_eq!(s(meta, "image"), "hero.png");
    assert_eq!(s(meta, "format"), "RGBA8888");
    assert_eq!(n(meta, "scale"), 1);
    assert_eq!(n(meta, "size.w"), 24);
    assert_eq!(n(meta, "size.h"), 8);
    let tags = meta.get("frameTags").unwrap().as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(s(&tags[0], "name"), "walk");
    assert_eq!(n(&tags[0], "from"), 0);
    assert_eq!(n(&tags[0], "to"), 1);
    assert_eq!(s(&tags[0], "direction"), "forward");
    assert_eq!(s(&tags[0], "color"), "#FF8800");
    assert_eq!(s(&tags[1], "name"), "bounce");
    assert_eq!(n(&tags[1], "to"), 2);
    assert_eq!(s(&tags[1], "direction"), "ping_pong");
    assert_eq!(s(&tags[1], "color"), "#A7F070");
    let layers = meta.get("layers").unwrap().as_array().unwrap();
    assert_eq!(layers.len(), 2);
    assert_eq!(s(&layers[0], "name"), "Layer 1");
    assert_eq!(n(&layers[0], "opacity"), 255);
    assert_eq!(s(&layers[0], "blendMode"), "normal");
    assert_eq!(s(&layers[1], "name"), "Top");
}

#[test]
fn export_spritesheet_layouts_padding_trim_scale_extrude() {
    let (mut t, _ws) = setup();
    let fx = build_fixture(&mut t);

    // Vertical.
    let (data, _, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("type", "vertical".into())]);
    assert_eq!(n(&data, "sheet.width"), 8);
    assert_eq!(n(&data, "sheet.height"), 24);
    assert_eq!(n(&data, "frames.1.frame.x"), 0);
    assert_eq!(n(&data, "frames.1.frame.y"), 8);
    assert_eq!(n(&data, "frames.2.frame.y"), 16);

    // Columns = 2.
    let (data, _, _) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![("type", "columns".into()), ("columns", 2.into())],
    );
    assert_eq!(n(&data, "sheet.width"), 16);
    assert_eq!(n(&data, "sheet.height"), 16);
    assert_eq!(n(&data, "frames.1.frame.x"), 8);
    assert_eq!(n(&data, "frames.2.frame.x"), 0);
    assert_eq!(n(&data, "frames.2.frame.y"), 8);

    // Rows = 2.
    let (data, _, _) =
        spritesheet_artifact(&mut t, &fx.doc, vec![("type", "rows".into()), ("rows", 2.into())]);
    assert_eq!(n(&data, "sheet.width"), 16);
    assert_eq!(n(&data, "sheet.height"), 16);

    // Packed deterministic layout.
    let (packed_a, _, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("type", "packed".into())]);
    let (packed_b, _, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("type", "packed".into())]);
    assert_eq!(packed_a.get("sheet"), packed_b.get("sheet"));
    assert_eq!(packed_a.get("frames"), packed_b.get("frames"));
    let sheet_w = n(&packed_a, "sheet.width");
    let sheet_h = n(&packed_a, "sheet.height");
    assert!(sheet_w > 0 && sheet_h > 0);

    // Padding.
    let (data, sheet, _) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("border_padding", 1.into()),
            ("shape_padding", 2.into()),
            ("inner_padding", 1.into()),
        ],
    );
    assert_eq!(n(&data, "sheet.width"), 36);
    assert_eq!(n(&data, "sheet.height"), 12);
    assert_eq!(n(&data, "frames.0.frame.x"), 2);
    assert_eq!(n(&data, "frames.0.frame.y"), 2);
    assert_eq!(n(&data, "frames.1.frame.x"), 14);
    assert_eq!(n(&data, "frames.2.frame.x"), 26);
    let png = decode_png(&sheet, 1_000_000).unwrap();
    assert_eq!((png.width, png.height), (36, 12));

    // Trim.
    let (data, _, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("trim", true.into())]);
    assert_eq!(n(&data, "sheet.width"), 15);
    assert_eq!(n(&data, "sheet.height"), 4);
    assert_eq!(b(&data, "frames.0.trimmed"), true);
    assert_eq!(n(&data, "frames.0.frame.x"), 0);
    assert_eq!(n(&data, "frames.0.frame.w"), 8);
    assert_eq!(n(&data, "frames.0.frame.h"), 2);
    assert_eq!(n(&data, "frames.0.sprite_source_size.w"), 8);
    assert_eq!(n(&data, "frames.0.sprite_source_size.h"), 2);
    assert_eq!(n(&data, "frames.0.source_size.w"), 8);
    assert_eq!(n(&data, "frames.0.source_size.h"), 8);
    assert_eq!(n(&data, "frames.1.frame.x"), 8);
    assert_eq!(n(&data, "frames.1.frame.w"), 3);
    assert_eq!(n(&data, "frames.1.frame.h"), 2);
    assert_eq!(n(&data, "frames.1.sprite_source_size.y"), 1);
    assert_eq!(n(&data, "frames.1.sprite_source_size.w"), 3);
    assert_eq!(n(&data, "frames.1.sprite_source_size.h"), 2);
    assert_eq!(n(&data, "frames.2.frame.x"), 11);
    assert_eq!(n(&data, "frames.2.frame.w"), 4);
    assert_eq!(n(&data, "frames.2.frame.h"), 4);

    // Scale.
    let (data, sheet, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("scale", 2.into())]);
    assert_eq!(n(&data, "sheet.width"), 48);
    assert_eq!(n(&data, "sheet.height"), 16);
    assert_eq!(n(&data, "frames.0.frame.w"), 16);
    assert_eq!(n(&data, "frames.0.source_size.w"), 16);
    let png = decode_png(&sheet, 1_000_000).unwrap();
    assert_eq!(px(&png.rgba, 48, 1, 1), [255, 0, 0, 255]);
    // Source pixel (1,0) green scales into x=2..4, y=0..2.
    assert_eq!(px(&png.rgba, 48, 2, 0), [0, 255, 0, 255]);
    assert_eq!(px(&png.rgba, 48, 3, 1), [0, 255, 0, 255]);
    // Source pixel (0,1) blue scales into x=0..2, y=2..4.
    assert_eq!(px(&png.rgba, 48, 1, 3), [0, 0, 255, 255]);
    assert_eq!(px(&png.rgba, 48, 2, 2), [0, 0, 0, 0]);

    // Power of two.
    let (data, _, _) = spritesheet_artifact(&mut t, &fx.doc, vec![("power_of_two", true.into())]);
    assert_eq!(n(&data, "sheet.width"), 32);
    assert_eq!(n(&data, "sheet.height"), 8);

    // Extrude into shape padding.
    let (data, sheet, _) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![("shape_padding", 2.into()), ("extrude", 1.into())],
    );
    assert_eq!(n(&data, "sheet.width"), 28);
    assert_eq!(n(&data, "frames.1.frame.x"), 10);
    assert_eq!(n(&data, "frames.2.frame.x"), 20);
    let png = decode_png(&sheet, 1_000_000).unwrap();
    assert_eq!(px(&png.rgba, 28, 8, 0), [0xAB, 0xCD, 0xEF, 255]);
    assert_eq!(px(&png.rgba, 28, 9, 2), [1, 2, 3, 255]);

    // Background color fills transparency and padding.
    let (_, sheet, _) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![("background", "#112233".into()), ("border_padding", 1.into())],
    );
    let png = decode_png(&sheet, 1_000_000).unwrap();
    assert_eq!(png.width, 26);
    assert!(png.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    assert_eq!(px(&png.rgba, 26, 0, 0), [0x11, 0x22, 0x33, 255]);
    assert_eq!(px(&png.rgba, 26, 1 + 5, 1 + 5), [0x11, 0x22, 0x33, 255]);
    assert_eq!(px(&png.rgba, 26, 1, 1), [255, 0, 0, 255]);
}

#[test]
fn export_spritesheet_paths_atomic_pair_and_json_formats() {
    let (mut t, ws) = setup();
    let fx = build_fixture(&mut t);

    // Path-based pair (JSON path derived from the sheet path).
    let data = call_ok(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "sheet/hero.png".into()),
        ]),
    );
    assert_eq!(s(&data, "outputs.sheet.kind"), "file");
    assert_eq!(s(&data, "outputs.sheet.path"), "sheet/hero.png");
    assert_eq!(n(&data, "outputs.sheet.width"), 24);
    assert_eq!(n(&data, "outputs.sheet.height"), 8);
    assert_eq!(s(&data, "outputs.data.kind"), "file");
    assert_eq!(s(&data, "outputs.data.path"), "sheet/hero.json");
    assert_eq!(s(&data, "outputs.data.media_type"), "application/json");
    assert!(ws.exists("sheet/hero.png"));
    assert!(ws.exists("sheet/hero.json"));
    let json = JsonValue::parse(std::str::from_utf8(&ws.read("sheet/hero.json")).unwrap()).unwrap();
    assert_eq!(s(json.get("meta").unwrap(), "image"), "hero.png");

    // Both files are protected against overwrite; no partial sheet is written.
    ws.write("atomic/pair.json", b"old-json");
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "atomic/pair.png".into()),
        ]),
        "FILE_EXISTS",
    );
    assert!(
        !ws.exists("atomic/pair.png"),
        "sheet must not be written on pair failure"
    );
    assert_eq!(ws.read("atomic/pair.json"), b"old-json".to_vec());
    let overwritten = call_ok(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "atomic/pair.png".into()),
            ("overwrite", true.into()),
        ]),
    );
    assert_eq!(s(&overwritten, "outputs.sheet.path"), "atomic/pair.png");
    assert!(ws.exists("atomic/pair.png"));
    assert_ne!(ws.read("atomic/pair.json"), b"old-json".to_vec());

    // Explicit sheet_path / data_path override path-derived names.
    let data = call_ok(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "base/ignored.png".into()),
            ("sheet_path", "img/atlas.png".into()),
            ("data_path", "meta/atlas.json".into()),
        ]),
    );
    assert_eq!(s(&data, "outputs.sheet.path"), "img/atlas.png");
    assert_eq!(s(&data, "outputs.data.path"), "meta/atlas.json");
    assert!(!ws.exists("base/ignored.png"));
    assert!(!ws.exists("base/ignored.json"));
    let json = JsonValue::parse(std::str::from_utf8(&ws.read("meta/atlas.json")).unwrap()).unwrap();
    assert_eq!(s(json.get("meta").unwrap(), "image"), "atlas.png");

    // Array JSON format and custom image_filename.
    let (data, _, meta_bytes) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("data_format", "array".into()),
            ("image_filename", "custom.png".into()),
        ],
    );
    let json = JsonValue::parse(std::str::from_utf8(&meta_bytes).unwrap()).unwrap();
    let frames = json.get("frames").unwrap().as_array().unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(s(&frames[0], "filename"), "hero 0.png");
    assert_eq!(s(json.get("meta").unwrap(), "image"), "custom.png");
    let _ = data;

    // Tag selection: repeat expansion and JSON frameTags.
    let (data, _, meta_bytes) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("tag_id", fx.walk_tag.clone().into()),
            ("use_tag_repeat", true.into()),
        ],
    );
    assert_eq!(n(&data, "frame_count"), 4);
    let indices: Vec<i64> = data
        .get("frames")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![0, 1, 0, 1]);
    let json = JsonValue::parse(std::str::from_utf8(&meta_bytes).unwrap()).unwrap();
    let keys: Vec<&str> = json
        .get("frames")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["hero 0.png", "hero 1.png", "hero 2.png", "hero 3.png"]);
    let tags = json
        .get("meta")
        .unwrap()
        .get("frameTags")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(s(&tags[0], "name"), "walk");
    assert_eq!(n(&tags[0], "from"), 0);
    assert_eq!(n(&tags[0], "to"), 3);
    assert_eq!(s(&data, "tag_filter.name"), "walk");
    assert_eq!(n(&data, "tag_filter.to"), 3);

    // bounce tag with repeat=0 and use_tag_repeat -> warning.
    let (data, _, meta_bytes) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("tag_id", fx.bounce_tag.clone().into()),
            ("use_tag_repeat", true.into()),
        ],
    );
    assert_eq!(n(&data, "frame_count"), 4);
    assert!(warning_codes(&data).contains(&"TAG_REPEAT_ZERO_AS_ONE".to_string()));
    let json = JsonValue::parse(std::str::from_utf8(&meta_bytes).unwrap()).unwrap();
    let tags = json
        .get("meta")
        .unwrap()
        .get("frameTags")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(s(&tags[0], "name"), "bounce");
    assert_eq!(s(&tags[0], "direction"), "ping_pong");
    assert_eq!(s(&tags[0], "color"), "#A7F070");

    // Explicit frames produce no frameTags.
    let (data, _, meta_bytes) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![(
            "frames",
            obj(vec![(
                "frame_ids",
                JsonValue::array([
                    JsonValue::String(fx.frames[2].clone()),
                    JsonValue::String(fx.frames[0].clone()),
                ]),
            )]),
        )],
    );
    let indices: Vec<i64> = data
        .get("frames")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|f| n(f, "frame_index"))
        .collect();
    assert_eq!(indices, vec![2, 0]);
    assert!(data.get("tag_filter").is_none());
    let json = JsonValue::parse(std::str::from_utf8(&meta_bytes).unwrap()).unwrap();
    assert_eq!(
        json.get("meta")
            .unwrap()
            .get("frameTags")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let (data, _, _) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![(
            "frames",
            obj(vec![(
                "frame_indices",
                JsonValue::array([1i64.into(), 1i64.into()]),
            )]),
        )],
    );
    assert_eq!(n(&data, "frame_count"), 2);
    assert_eq!(s(&data, "frames.0.name"), "hero 0.png");
    assert_eq!(s(&data, "frames.1.name"), "hero 1.png");

    // Layer filter: only the selected layer subtree renders; ignore_empty drops empty frames.
    let (data, sheet, meta_bytes) = spritesheet_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("layer_id", fx.layer2.clone().into()),
            ("ignore_empty", true.into()),
        ],
    );
    assert_eq!(n(&data, "frame_count"), 1);
    assert_eq!(n(&data, "frames.0.frame_index"), 0);
    assert_eq!(s(&data, "layer_id"), fx.layer2);
    let png = decode_png(&sheet, 1_000_000).unwrap();
    assert_eq!(px(&png.rgba, 8, 5, 0), [0, 255, 255, 255]);
    assert_eq!(px(&png.rgba, 8, 0, 0), [0, 0, 0, 0]);
    let json = JsonValue::parse(std::str::from_utf8(&meta_bytes).unwrap()).unwrap();
    assert_eq!(
        json.get("meta")
            .unwrap()
            .get("layers")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // ignore_empty on an all-empty document.
    let empty = call_ok(
        &mut t,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let empty_doc = s(&empty, "document_id").to_string();
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", empty_doc.clone().into()),
            ("ignore_empty", true.into()),
        ]),
        "INVALID_ARGUMENT",
    );
    let (data, _, _) = spritesheet_artifact(&mut t, &empty_doc, vec![]);
    assert_eq!(n(&data, "frame_count"), 1);

    // Errors.
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("columns", 2.into()),
            ("rows", 2.into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("type", "rows".into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("shape_padding", 1.into()),
            ("extrude", 3.into()),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![("document_id", fx.doc.clone().into()), ("scale", 17.into())]),
        "VALUE_OUT_OF_RANGE",
    );
    for flag in ["split_layers", "split_tags", "merge_duplicates", "trim_by_grid"] {
        call_err(
            &mut t,
            "export_spritesheet",
            obj(vec![("document_id", fx.doc.clone().into()), (flag, true.into())]),
            "UNSUPPORTED_PARAMETER",
        );
    }
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("tag_id", fx.walk_tag.clone().into()),
            (
                "frames",
                obj(vec![(
                    "frame_ids",
                    JsonValue::array([JsonValue::String(fx.frames[0].clone())]),
                )]),
            ),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "frames",
                obj(vec![
                    (
                        "frame_ids",
                        JsonValue::array([JsonValue::String(fx.frames[0].clone())]),
                    ),
                    ("frame_indices", JsonValue::array([0i64.into()])),
                ]),
            ),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frames", obj(vec![("frame_ids", JsonValue::array([]))])),
        ]),
        "INVALID_ARGUMENT",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("tag_id", "tag_999999".into()),
        ]),
        "TAG_NOT_FOUND",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("layer_id", "lyr_999999".into()),
        ]),
        "LAYER_NOT_FOUND",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "../escape.png".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );
    call_err(
        &mut t,
        "export_spritesheet",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("sheet_path", "out/same.png".into()),
            ("data_path", "out/same.png".into()),
        ]),
        "INVALID_ARGUMENT",
    );

    // Sheet pixel limit.
    let (mut limited, _ws) = setup_with_policy(|policy| {
        policy.limits.max_sprite_sheet_pixels = 100;
    });
    let limited_fx = build_fixture(&mut limited);
    call_err(
        &mut limited,
        "export_spritesheet",
        obj(vec![("document_id", limited_fx.doc.clone().into())]),
        "LIMIT_EXCEEDED",
    );
}

// ======================================================================
// export_json_metadata / export_ase
// ======================================================================

#[test]
fn export_json_metadata_schema_flags_and_files() {
    let (mut t, ws) = setup();
    let fx = build_fixture(&mut t);
    let info = call_ok(
        &mut t,
        "get_document_info",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    let revision = n(&info, "revision");
    let data = call_ok(
        &mut t,
        "export_json_metadata",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    assert_eq!(s(&data, "output.kind"), "artifact");
    assert_eq!(s(&data, "output.media_type"), "application/json");
    assert_eq!(s(&data, "schema_version"), "1.0");
    assert_eq!(n(&data, "revision"), revision);
    assert_eq!(n(&data, "counts.layers"), 2);
    assert_eq!(n(&data, "counts.frames"), 3);
    assert_eq!(n(&data, "counts.tags"), 2);
    assert_eq!(n(&data, "counts.cels"), 4);
    assert_eq!(n(&data, "counts.palettes"), 0);
    assert_eq!(n(&data, "counts.palette_entries"), 0);
    let artifact_id = s(&data, "output.artifact_id").to_string();
    let bytes = artifact_bytes(&mut t, &artifact_id);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("\n  \"app\""), "default pretty output expected");
    let json = JsonValue::parse(&text).unwrap();
    assert_eq!(s(json.get("app").unwrap(), "name"), "Pixora");
    assert_eq!(s(json.get("app").unwrap(), "version"), "1.0.0");
    assert_eq!(s(&json, "schema_version"), "1.0");
    let document = json.get("document").unwrap();
    assert_eq!(s(document, "title"), "hero");
    assert_eq!(n(document, "canvas.width"), 8);
    assert_eq!(n(document, "canvas.height"), 8);
    assert_eq!(n(document, "canvas.pixel_ratio.w"), 1);
    assert_eq!(s(document, "color_mode"), "rgba");
    assert_eq!(s(document, "color_space"), "sRGB");
    assert_eq!(n(document, "revision"), revision);
    let layers = json.get("layers").unwrap().as_array().unwrap();
    assert_eq!(layers.len(), 2);
    assert_eq!(s(&layers[0], "name"), "Layer 1");
    assert_eq!(s(&layers[0], "kind"), "image");
    assert_eq!(n(&layers[0], "order"), 0);
    assert_eq!(b(&layers[0], "visible"), true);
    assert_eq!(n(&layers[0], "opacity"), 255);
    assert_eq!(s(&layers[0], "blend_mode"), "normal");
    assert_eq!(s(&layers[1], "name"), "Top");
    let frames = json.get("frames").unwrap().as_array().unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(n(&frames[0], "duration_ms"), 123);
    assert_eq!(n(&frames[1], "duration_ms"), 100);
    assert_eq!(n(&frames[2], "duration_ms"), 160);
    let tags = json.get("tags").unwrap().as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(s(&tags[0], "name"), "walk");
    assert_eq!(s(&tags[0], "direction"), "forward");
    assert_eq!(n(&tags[0], "repeat"), 2);
    assert_eq!(s(&tags[0], "color"), "#FF8800");
    assert_eq!(s(&tags[1], "name"), "bounce");
    assert_eq!(s(&tags[1], "direction"), "ping_pong");
    let cels = json.get("cels").unwrap().as_array().unwrap();
    assert_eq!(cels.len(), 4);
    let keys: Vec<&str> = cels[0].as_object().unwrap().keys().map(String::as_str).collect();
    for key in [
        "layer_id",
        "frame_id",
        "content_id",
        "x",
        "y",
        "opacity",
        "z_index",
    ] {
        assert!(keys.contains(&key), "cel missing {key}");
    }
    assert_eq!(json.get("palettes").unwrap().as_array().unwrap().len(), 0);
    let settings = json.get("settings").unwrap();
    assert_eq!(b(settings, "snap_to_grid"), false);
    assert_eq!(s(settings, "background_preference"), "checker");
    assert!(n(settings, "grid.width") > 0);
    let metadata = json.get("metadata").unwrap();
    assert_eq!(s(metadata, "title"), "hero");

    // Flags: compact output, no cels/settings.
    let (data, _, _) = metadata_artifact(
        &mut t,
        &fx.doc,
        vec![
            ("pretty", false.into()),
            ("include_cels", false.into()),
            ("include_settings", false.into()),
            ("include_user_data", true.into()),
        ],
    );
    let text = String::from_utf8(data).unwrap();
    assert!(!text.contains('\n'));
    let json = JsonValue::parse(&text).unwrap();
    assert!(json.get("cels").is_none());
    assert!(json.get("settings").is_none());
    assert_eq!(s(json.get("document").unwrap(), "title"), "hero");
    let _ = artifact_bytes;

    // Path export + overwrite policy + traversal.
    let file = call_ok(
        &mut t,
        "export_json_metadata",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "meta/docs.json".into()),
        ]),
    );
    assert_eq!(s(&file, "output.kind"), "file");
    assert_eq!(s(&file, "output.path"), "meta/docs.json");
    assert!(ws.exists("meta/docs.json"));
    call_err(
        &mut t,
        "export_json_metadata",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "meta/docs.json".into()),
        ]),
        "FILE_EXISTS",
    );
    call_ok(
        &mut t,
        "export_json_metadata",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "meta/docs.json".into()),
            ("overwrite", true.into()),
        ]),
    );
    call_err(
        &mut t,
        "export_json_metadata",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "../meta.json".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );
    call_err(
        &mut t,
        "export_json_metadata",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("include_cels", "yes".into()),
        ]),
        "INVALID_ARGUMENT",
    );

    // Indexed palette metadata with/without entries.
    let ix = build_indexed_fixture(&mut t);
    let (bytes, _, _) = metadata_artifact(&mut t, &ix.doc, vec![]);
    let json = JsonValue::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let palettes = json.get("palettes").unwrap().as_array().unwrap();
    assert_eq!(palettes.len(), 1);
    let palette = &palettes[0];
    assert_eq!(s(palette, "name"), "Pal");
    assert_eq!(b(palette, "active"), true);
    assert_eq!(n(palette, "transparent_index"), 0);
    assert_eq!(n(palette, "entry_count"), 4);
    let entries = palette.get("entries").unwrap().as_array().unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(s(&entries[0], "color"), "#00000000");
    assert_eq!(s(&entries[1], "color"), "#FF0000");
    let (bytes, _, _) = metadata_artifact(&mut t, &ix.doc, vec![("include_palette_entries", false.into())]);
    let json = JsonValue::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert!(json.get("palettes").unwrap().as_array().unwrap()[0]
        .get("entries")
        .is_none());

    // JSON size limit.
    let (mut limited, _ws) = setup_with_policy(|policy| {
        policy.limits.max_file_bytes = 100;
    });
    let limited_fx = build_fixture(&mut limited);
    call_err(
        &mut limited,
        "export_json_metadata",
        obj(vec![("document_id", limited_fx.doc.clone().into())]),
        "LIMIT_EXCEEDED",
    );
}

fn metadata_artifact(
    t: &mut TestApp,
    doc: &str,
    extra: Vec<(&str, JsonValue)>,
) -> (Vec<u8>, JsonValue, String) {
    let mut pairs = vec![("document_id", JsonValue::String(doc.to_string()))];
    pairs.extend(extra);
    let data = call_ok(t, "export_json_metadata", obj(pairs));
    let artifact_id = s(&data, "output.artifact_id").to_string();
    let bytes = artifact_bytes(t, &artifact_id);
    (bytes, data.clone(), artifact_id)
}

#[test]
fn export_ase_artifact_file_and_roundtrip() {
    let (mut t, ws) = setup();
    let fx = build_fixture(&mut t);
    let info = call_ok(
        &mut t,
        "get_document_info",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    let revision = n(&info, "revision");
    let data = call_ok(
        &mut t,
        "export_ase",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    assert_eq!(s(&data, "output.kind"), "artifact");
    assert_eq!(s(&data, "output.media_type"), "application/x-aseprite");
    assert_eq!(n(&data, "frame_count"), 3);
    assert_eq!(n(&data, "layer_count"), 2);
    assert_eq!(n(&data, "cel_count"), 4);
    assert_eq!(n(&data, "written_chunks.layers"), 2);
    assert_eq!(n(&data, "written_chunks.cels"), 4);
    assert_eq!(n(&data, "written_chunks.tags"), 1);
    assert_eq!(n(&data, "written_chunks.palettes"), 0);
    assert_eq!(n(&data, "revision"), revision);
    assert_eq!(warning_codes(&data).len(), 0);
    let artifact_id = s(&data, "output.artifact_id").to_string();
    let bytes = artifact_bytes(&mut t, &artifact_id);
    let policy = Policy::for_tests();
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.model.frames.len(), 3);
    let durations: Vec<u16> = import.model.frames.iter().map(|f| f.duration_ms).collect();
    assert_eq!(durations, vec![123, 100, 160]);
    assert_eq!(import.model.layers.len(), 2);
    assert_eq!(import.model.layers[0].name, "Layer 1");
    assert_eq!(import.model.layers[1].name, "Top");
    assert_eq!(import.model.tags.len(), 2);
    assert_eq!(import.model.tags[0].name, "walk");
    assert_eq!(
        import.model.tags[0].direction,
        pixora_core::model::TagDirection::Forward
    );
    assert_eq!(import.model.tags[1].name, "bounce");
    assert_eq!(
        import.model.tags[1].direction,
        pixora_core::model::TagDirection::PingPong
    );
    assert_eq!(import.model.cels.len(), 4);

    // File export, overwrite policy, traversal.
    let file = call_ok(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/hero.aseprite".into()),
            ("skip_unsupported_layers", true.into()),
            ("compression_level", 0.into()),
        ]),
    );
    assert_eq!(s(&file, "output.kind"), "file");
    assert_eq!(s(&file, "output.path"), "out/hero.aseprite");
    assert_eq!(s(&file, "output.media_type"), "application/x-aseprite");
    assert_eq!(ws.read("out/hero.aseprite"), bytes);
    call_err(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/hero.aseprite".into()),
        ]),
        "FILE_EXISTS",
    );
    call_ok(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "out/hero.aseprite".into()),
            ("overwrite", true.into()),
        ]),
    );
    call_err(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("path", "../escape.aseprite".into()),
        ]),
        "PATH_NOT_ALLOWED",
    );

    // Reserved parameters and validation.
    call_err(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            (
                "frame_ids",
                JsonValue::array([JsonValue::String(fx.frames[0].clone())]),
            ),
        ]),
        "UNSUPPORTED_PARAMETER",
    );
    call_err(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("frame_indices", JsonValue::array([0i64.into()])),
        ]),
        "UNSUPPORTED_PARAMETER",
    );
    call_err(
        &mut t,
        "export_ase",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("compression_level", 10.into()),
        ]),
        "VALUE_OUT_OF_RANGE",
    );

    // Roundtrip through the workspace via open_document.
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "out/hero.aseprite".into())]),
    );
    let opened_doc = s(&opened, "document_id").to_string();
    assert_eq!(s(&opened, "format"), "aseprite");
    assert_eq!(s(&opened, "color_mode"), "rgba");
    assert_eq!(n(&opened, "canvas.width"), 8);
    let structure = call_ok(
        &mut t,
        "get_document_structure",
        obj(vec![
            ("document_id", opened_doc.clone().into()),
            (
                "sections",
                JsonValue::array(
                    ["layers", "frames", "tags"]
                        .into_iter()
                        .map(|s| JsonValue::String(s.to_string())),
                ),
            ),
        ]),
    );
    assert_eq!(structure.get("layers").unwrap().as_array().unwrap().len(), 2);
    assert_eq!(s(&structure, "layers.1.name"), "Top");
    let frames = structure
        .get("frames")
        .unwrap()
        .get("items")
        .unwrap()
        .as_array()
        .unwrap();
    let durations: Vec<i64> = frames.iter().map(|f| n(f, "duration_ms")).collect();
    assert_eq!(durations, vec![123, 100, 160]);
    let tags = structure.get("tags").unwrap().as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(s(&tags[0], "name"), "walk");
    assert_eq!(s(&tags[1], "name"), "bounce");
    // Rendering parity: PNG export of frame 0 from both documents matches.
    let (_, original_png) = export_png_to_artifact(&mut t, &fx.doc, vec![]);
    let (_, imported_png) = export_png_to_artifact(&mut t, &opened_doc, vec![]);
    assert_eq!(original_png, imported_png);

    // Indexed and grayscale documents export as ASE with matching depth.
    let ix = build_indexed_fixture(&mut t);
    let ix_data = call_ok(
        &mut t,
        "export_ase",
        obj(vec![("document_id", ix.doc.clone().into())]),
    );
    let ix_id = s(&ix_data, "output.artifact_id").to_string();
    let ix_bytes = artifact_bytes(&mut t, &ix_id);
    let ix_import = read_ase(&ix_bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(ix_import.model.color_mode, pixora_core::color::ColorMode::Indexed);
    assert_eq!(ix_import.model.palettes.len(), 1);
    assert_eq!(ix_import.model.palettes[0].entries.len(), 4);
    assert_eq!(ix_import.model.palettes[0].transparent_index, Some(0));

    let gray_created = call_ok(
        &mut t,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "grayscale".into()),
        ]),
    );
    let gray_doc = s(&gray_created, "document_id").to_string();
    let gray_layer = s(&gray_created, "layer_id").to_string();
    let gray_frame = s(&gray_created, "frame_id").to_string();
    draw_px(&mut t, &gray_doc, &gray_layer, &gray_frame, 0, 0, "#808080");
    let gray_data = call_ok(&mut t, "export_ase", obj(vec![("document_id", gray_doc.into())]));
    let gray_id = s(&gray_data, "output.artifact_id").to_string();
    let gray_bytes = artifact_bytes(&mut t, &gray_id);
    let gray_import = read_ase(&gray_bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(
        gray_import.model.color_mode,
        pixora_core::color::ColorMode::Grayscale
    );
    assert!(gray_import.model.cels.len() == 1);
}

// ======================================================================
// Scopes, snapshot isolation, audit
// ======================================================================

#[test]
fn export_scopes_snapshot_isolation_and_audit() {
    let (mut t, _ws) = setup();
    let fx = build_fixture(&mut t);
    let original_info = call_ok(
        &mut t,
        "get_document_info",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    let original_revision = n(&original_info, "revision");

    // Missing export scope -> PERMISSION_DENIED for all export operations.
    let no_export = Principal::mcp("no-export").with_scopes([scope::DOCUMENTS_READ]);
    for (op, params) in [
        ("export_png", obj(vec![("document_id", fx.doc.clone().into())])),
        ("export_gif", obj(vec![("document_id", fx.doc.clone().into())])),
        (
            "export_spritesheet",
            obj(vec![("document_id", fx.doc.clone().into())]),
        ),
        (
            "export_json_metadata",
            obj(vec![("document_id", fx.doc.clone().into())]),
        ),
        ("export_ase", obj(vec![("document_id", fx.doc.clone().into())])),
    ] {
        let response = call(&mut t.app, op, params, &no_export);
        assert_err(&response, "PERMISSION_DENIED");
    }
    // Read-only MCP principal has export scope and can export.
    let reader_response = call(
        &mut t.app,
        "export_png",
        obj(vec![("document_id", fx.doc.clone().into())]),
        &read_only(),
    );
    assert_ok(&reader_response);

    // Export reads only the committed snapshot; staging another transaction
    // does not leak into exports.
    let begun = call_ok(
        &mut t,
        "begin_transaction",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("label", "stage-export".into()),
        ]),
    );
    let tx_id = s(&begun, "transaction_id").to_string();
    let tx = TransactionId::parse(&tx_id).unwrap();
    let staged_opts = CallOptions::new(ui()).with_transaction(tx.clone());
    let staged = call_opts(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", fx.doc.clone().into()),
            ("layer_id", fx.layer.clone().into()),
            ("frame_id", fx.frames[0].clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &staged_opts,
    );
    assert_ok(&staged);

    let (data, png_bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![]);
    assert_eq!(n(&data, "revision"), original_revision);
    let decoded = decode_png(&png_bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [255, 0, 0, 255]);

    // Commit and verify the export now reflects the new pixel and revision.
    call_ok(
        &mut t,
        "commit_transaction",
        obj(vec![("transaction_id", tx_id.clone().into())]),
    );
    let (data, png_bytes) = export_png_to_artifact(&mut t, &fx.doc, vec![]);
    assert!(n(&data, "revision") > original_revision);
    let decoded = decode_png(&png_bytes, 1_000_000).unwrap();
    assert_eq!(px(&decoded.rgba, 8, 0, 0), [255, 255, 255, 255]);

    // Audit records include all export operations without absolute paths.
    call_ok(
        &mut t,
        "export_gif",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    call_ok(
        &mut t,
        "export_spritesheet",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    call_ok(
        &mut t,
        "export_json_metadata",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    call_ok(
        &mut t,
        "export_ase",
        obj(vec![("document_id", fx.doc.clone().into())]),
    );
    let audit = call_ok(&mut t, "get_audit_log", obj(vec![("limit", 50.into())]));
    let records = audit.get("records").unwrap().as_array().unwrap();
    let ops: Vec<&str> = records
        .iter()
        .filter_map(|r| r.get("operation").and_then(JsonValue::as_str))
        .collect();
    for op in [
        "export_png",
        "export_gif",
        "export_spritesheet",
        "export_json_metadata",
        "export_ase",
    ] {
        assert!(ops.contains(&op), "audit missing {op}");
    }
    assert!(records.iter().any(
        |r| r.get("operation").and_then(JsonValue::as_str) == Some("export_png")
            && r.get("outcome").and_then(JsonValue::as_str) == Some("error")
            && r.get("error_code").and_then(JsonValue::as_str) == Some("PERMISSION_DENIED")
    ));
    assert!(records.iter().any(
        |r| r.get("operation").and_then(JsonValue::as_str) == Some("draw_pixel")
            && r.get("transaction_id").and_then(JsonValue::as_str) == Some(tx_id.as_str())
    ));
}
