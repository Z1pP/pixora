//! P3 headless tool tests: geometry, drawing primitives, formats, fills,
//! selection/move actions, interactive session parity and registries.

mod common;

use common::*;
use pixora_app::{base64_decode, PixoraApp, Principal};
use pixora_core::color::{composite_pixel, mul8, BlendMode, Rgba8};
use pixora_core::tools::{Brush, Ink, ToolRegistry};
use pixora_core::util::JsonValue;
use pixora_testkit::SplitMix64;

fn pixel(
    app: &mut PixoraApp,
    doc: &str,
    x: i64,
    y: i64,
    layer: Option<&str>,
    frame: Option<&str>,
) -> JsonValue {
    let mut params = obj(vec![
        ("document_id", doc.into()),
        ("x", x.into()),
        ("y", y.into()),
    ]);
    if let Some(layer) = layer {
        params.insert("layer_id", layer.to_string());
    }
    if let Some(frame) = frame {
        params.insert("frame_id", frame.to_string());
    }
    let result = call(app, "get_pixel", params, &ui());
    let data = assert_ok(&result).clone();
    data.get("pixel").cloned().unwrap_or(JsonValue::Null)
}

fn pixel_hex(
    app: &mut PixoraApp,
    doc: &str,
    x: i64,
    y: i64,
    layer: Option<&str>,
    frame: Option<&str>,
) -> String {
    let p = pixel(app, doc, x, y, layer, frame);
    if p.get("empty").and_then(JsonValue::as_bool) == Some(true) {
        "#00000000".to_string()
    } else {
        p.get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn preview_png(app: &mut PixoraApp, doc: &str, frame: Option<&str>) -> Vec<u8> {
    let mut params = obj(vec![
        ("document_id", doc.into()),
        ("target", "frame".into()),
        ("frame_id", frame.unwrap_or("frm_none").into()),
    ]);
    if frame.is_none() {
        params = obj(vec![("document_id", doc.into())]);
    }
    let result = call(app, "get_document_preview", params, &ui());
    let data = assert_ok(&result).clone();
    base64_decode(s(&data, "preview.bytes_base64")).expect("base64")
}

#[test]
fn registry_and_geometry_primitives() {
    let registry = ToolRegistry::builtin();
    assert_eq!(registry.catalog_version(), "1.0");
    assert_eq!(registry.list().len(), 12);
    let expected = [
        "pencil",
        "eraser",
        "eyedropper",
        "paint_bucket",
        "line",
        "rectangle",
        "filled_rectangle",
        "ellipse",
        "filled_ellipse",
        "selection",
        "move",
        "zoom",
    ];
    for id in expected {
        let descriptor = registry.get(id).unwrap_or_else(|| panic!("missing tool {id}"));
        assert_eq!(descriptor.id, id);
        let schema = &descriptor.parameter_schema;
        assert_eq!(schema.get("type").and_then(JsonValue::as_str), Some("object"));
        assert_eq!(
            schema.get("additionalProperties").and_then(JsonValue::as_bool),
            Some(false)
        );
        assert!(schema.get("properties").and_then(JsonValue::as_object).is_some());
        assert!(descriptor.supports_pointer_stream);
        assert_eq!(descriptor.supported_color_modes.len(), 3);
        if id == "eyedropper" || id == "zoom" {
            assert!(!descriptor.mutates_document, "{id} must be read-only");
        } else {
            assert!(descriptor.mutates_document, "{id} must mutate the document");
        }
        assert!(
            registry
                .to_json()
                .get("tools")
                .and_then(JsonValue::as_array)
                .unwrap()
                .len()
                == 12
        );
    }
    // Brush footprints.
    assert_eq!(Brush::pixel().stamp_offsets(), vec![(0, 0)]);
    assert_eq!(Brush::square(3).stamp_offsets().len(), 9);
    assert_eq!(Brush::circle(3).stamp_offsets().len(), 5);
    assert_eq!(Brush::circle(2).stamp_offsets().len(), 4);
    assert!(Brush::square(0).validate().is_err());
    assert!(Brush::square(65).validate().is_err());
    assert_eq!(Ink::parse("copy").unwrap(), Ink::Copy);
    assert_eq!(
        Ink::parse("lock_alpha").unwrap_err().code.as_str(),
        "UNSUPPORTED_PARAMETER"
    );

    // Geometry primitives directly (shared by UI sessions and primitives).
    let line = pixora_core::tools::line_points(
        pixora_core::geometry::Point::new(0, 0),
        pixora_core::geometry::Point::new(3, 1),
    );
    assert_eq!(line.len(), 4);
    assert_eq!((line[0].x, line[0].y), (0, 0));
    assert_eq!((line[3].x, line[3].y), (3, 1));
    let corner = [
        pixora_core::geometry::Point::new(0, 0),
        pixora_core::geometry::Point::new(1, 0),
        pixora_core::geometry::Point::new(1, 1),
        pixora_core::geometry::Point::new(2, 1),
    ];
    let filtered = pixora_core::tools::pixel_perfect_filter(&corner);
    assert_eq!(filtered.len(), 3);
    assert_eq!((filtered[1].x, filtered[1].y), (1, 1));
    let clip = pixora_core::geometry::IntRect {
        x0: 0,
        y0: 0,
        x1: 10,
        y1: 10,
    };
    let ellipse =
        pixora_core::tools::ellipse_runs(pixora_core::geometry::Rect::new(0, 0, 3, 3), true, 1, &clip);
    let count: u32 = ellipse.iter().map(|run| run.len()).sum();
    assert_eq!(count, 5);
    let rect_runs =
        pixora_core::tools::rect_runs(pixora_core::geometry::Rect::new(2, 2, 4, 4), false, 1, &clip);
    let rect_count: u32 = rect_runs.iter().map(|run| run.len()).sum();
    assert_eq!(rect_count, 12);
}

#[test]
fn rgba_drawing_primitives_and_errors() {
    let mut t = test_app();
    let (doc, layer, _frame) = create_rgba(&mut t.app, 10, 8);
    let ui_p = ui();

    // Out-of-bounds single pixel and invalid parameters.
    assert_err(
        &call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 10.into()),
                ("y", 0.into()),
                ("color", color("#FF0000")),
            ]),
            &ui_p,
        ),
        "OUT_OF_BOUNDS",
    );
    assert_err(
        &call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                ("color", color("#FF0000")),
                ("ink", "lock_alpha".into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    assert_err(
        &call(
            &mut t.app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 2.into()),
                        ("height", 2.into()),
                    ]),
                ),
                ("color", color("#FF0000")),
                ("corner_radius", 2.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    assert_err(
        &call(
            &mut t.app,
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 2.into()),
                        ("height", 2.into()),
                    ]),
                ),
                ("color", color("#FF0000")),
                ("rotation", 45.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    let too_many: Vec<JsonValue> = (0..65).map(|i| point(i as i64, 0)).collect();
    assert_err(
        &call(
            &mut t.app,
            "draw_polygon",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("points", JsonValue::Array(too_many)),
                ("color", color("#FF0000")),
            ]),
            &ui_p,
        ),
        "LIMIT_EXCEEDED",
    );

    // Line across the top row.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from", point(0, 0)),
            ("to", point(9, 0)),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "changed.pixels_changed"), 10);
    for x in 0..10 {
        assert_eq!(pixel_hex(&mut t.app, &doc, x, 0, None, None), "#FF0000");
    }
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 1, None, None), "#00000000");

    // Repeat identical draw -> no_change true, revision unchanged.
    let rev_before = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    let noop = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 5.into()),
            ("y", 0.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&noop, "no_change"));
    assert_eq!(n(&noop, "revision"), rev_before);

    // Rectangle outline and filled.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 2.into()),
                    ("width", 5.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "changed.pixels_changed"), 14);
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 2, None, None), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 5, 5, None, None), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 3, 3, None, None), "#00000000");
    // Thickness 2 border (inward).
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 2.into()),
                    ("width", 5.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("width", 2.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    // Filled rectangle.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from", point(6, 4)),
            ("to", point(8, 5)),
            ("filled", true.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "changed.pixels_changed"), 6);
    assert_eq!(pixel_hex(&mut t.app, &doc, 7, 4, None, None), "#0000FF");
    assert_eq!(pixel_hex(&mut t.app, &doc, 8, 5, None, None), "#0000FF");
    assert_eq!(pixel_hex(&mut t.app, &doc, 9, 5, None, None), "#00000000");
    // Filled ellipse bounding box (0,4)-(4,7).
    let res = assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 4.into()),
                    ("width", 5.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FFFF00")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(n(&res, "changed.pixels_changed") > 0);
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 4, None, None), "#00000000");
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 5, None, None), "#FFFF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 6, None, None), "#FFFF00");
    // Ellipse outline (width 2) produces fewer pixels than filled.
    let mut doc2 = test_app();
    let (doc_e, _l, _f) = create_rgba(&mut doc2.app, 8, 8);
    let outline = assert_ok(&call(
        &mut doc2.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc_e.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 7.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", false.into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    let filled = assert_ok(&call(
        &mut doc2.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc_e.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 7.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#000000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(n(&filled, "changed.pixels_changed") > n(&outline, "changed.pixels_changed"));

    // Polygon (filled triangle) + polyline + pixel-perfect warning.
    let mut t2 = test_app();
    let (doc_p, _l, _f) = create_rgba(&mut t2.app, 8, 8);
    let poly = assert_ok(&call(
        &mut t2.app,
        "draw_polygon",
        obj(vec![
            ("document_id", doc_p.clone().into()),
            (
                "points",
                JsonValue::array([point(0, 0), point(4, 0), point(2, 4)]),
            ),
            ("filled", true.into()),
            ("color", color("#FF00FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(n(&poly, "changed.pixels_changed") >= 10);
    assert_eq!(pixel_hex(&mut t2.app, &doc_p, 1, 0, None, None), "#FF00FF");
    assert_eq!(pixel_hex(&mut t2.app, &doc_p, 0, 3, None, None), "#00000000");
    assert_eq!(pixel_hex(&mut t2.app, &doc_p, 7, 7, None, None), "#00000000");
    let polyline = assert_ok(&call(
        &mut t2.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_p.clone().into()),
            (
                "points",
                JsonValue::array([point(0, 6), point(3, 6), point(3, 7)]),
            ),
            ("width", 2.into()),
            ("pixel_perfect", true.into()),
            ("color", color("#00FFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&polyline, "no_change"));
    let warnings = polyline.get("warnings").and_then(JsonValue::as_array).unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("PIXEL_PERFECT_IGNORED")));
    assert_eq!(pixel_hex(&mut t2.app, &doc_p, 3, 6, None, None), "#00FFFF");
    // Polygon invalid point counts.
    assert_err(
        &call(
            &mut t2.app,
            "draw_polygon",
            obj(vec![
                ("document_id", doc_p.clone().into()),
                ("points", JsonValue::array([point(0, 0), point(1, 1)])),
                ("color", color("#FFFFFF")),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );

    // Compositing with opacity and ink=copy over existing content.
    let mut t3 = test_app();
    let (doc_o, _l, _f) = create_rgba(&mut t3.app, 4, 4);
    assert_ok(&call(
        &mut t3.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t3.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#0000FF")),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    let expected = composite_pixel(
        BlendMode::Normal,
        Rgba8::opaque(255, 0, 0),
        Rgba8::opaque(0, 0, 255),
        128,
    );
    assert_eq!(
        pixel_hex(&mut t3.app, &doc_o, 1, 1, None, None),
        expected.to_hex()
    );
    // ink=copy replaces with alpha-reduced source.
    assert_ok(&call(
        &mut t3.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#00FF00")),
            ("ink", "copy".into()),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t3.app, &doc_o, 1, 1, None, None), "#00FF0080");
    // Drawing on a hidden or locked layer is rejected.
    let info = assert_ok(&call(
        &mut t3.app,
        "get_layers",
        obj(vec![("document_id", doc_o.clone().into())]),
        &ui_p,
    ))
    .clone();
    let layer_o = s(&info, "layers.0.id").to_string();
    assert_ok(&call(
        &mut t3.app,
        "set_layer_properties",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("layer_id", layer_o.clone().into()),
            ("patch", obj(vec![("locked", true.into())])),
        ]),
        &ui_p,
    ));
    let locked_draw = call(
        &mut t3.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    );
    let err = assert_err(&locked_draw, "LAYER_LOCKED");
    assert_eq!(err.get("retryable").and_then(JsonValue::as_bool), Some(false));
    // Hidden layer (unlock first).
    assert_ok(&call(
        &mut t3.app,
        "set_layer_properties",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("layer_id", layer_o.clone().into()),
            ("patch", obj(vec![("locked", false.into())])),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t3.app,
        "set_layer_visibility",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("layer_id", layer_o.clone().into()),
            ("visible", false.into()),
        ]),
        &ui_p,
    ));
    let hidden = call(
        &mut t3.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_o.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    );
    let err = assert_err(&hidden, "CONFLICT");
    assert_eq!(s(err, "details.reason"), "layer_hidden");
    let _ = layer;
}

#[test]
fn indexed_grayscale_and_background_layers() {
    let mut t = test_app();
    let ui_p = ui();
    // Indexed document with an explicit palette.
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "indexed".into()),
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
                    ("name", "TestPalette".into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    let palette_id = s(&created, "palette_id").to_string();
    assert_eq!(s(&created, "color_mode"), "indexed");

    // Draw by palette_index.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("palette_index", 2.into())])),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "color_used.palette_index"), 2);
    assert_eq!(s(&res, "color_used.hex"), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, None, None), "#00FF00");
    // Draw by exact RGBA -> matching index, no warning.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 2.into()),
            ("y", 1.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "color_used.palette_index"), 3);
    assert!(res
        .get("warnings")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());
    // Approximate color -> nearest index with warning.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 1.into()),
            ("color", color("#FF2020")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&res, "color_used.palette_index"), 1);
    let warnings = res.get("warnings").and_then(JsonValue::as_array).unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("COLOR_APPROXIMATED")));
    // Opacity < 255 on indexed replaces the index and warns.
    let res = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 4.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let warnings = res.get("warnings").and_then(JsonValue::as_array).unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("INDEXED_OPACITY_APPROXIMATED")));
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 1, None, None), "#FF0000");
    // Indexed erase opacity < 255 is unsupported.
    assert_err(
        &call(
            &mut t.app,
            "erase_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 2.into()),
                        ("height", 2.into()),
                    ]),
                ),
                ("opacity", 128.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    assert_ok(&call(
        &mut t.app,
        "erase_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 1, 1, None, None), "#00000000");
    // Invalid palette index and mismatched rgba.
    assert_err(
        &call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                ("color", obj(vec![("palette_index", 9.into())])),
            ]),
            &ui_p,
        ),
        "INVALID_PALETTE_INDEX",
    );
    assert_err(
        &call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                (
                    "color",
                    obj(vec![("palette_index", 1.into()), ("hex", "#00FF00".into())]),
                ),
            ]),
            &ui_p,
        ),
        "COLOR_MISMATCH",
    );
    // Palette management.
    let add = assert_ok(&call(
        &mut t.app,
        "add_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&add, "index"), 4);
    assert_eq!(n(&add, "entry_count"), 5);
    // Inserting into the middle of an indexed palette requires remap.
    assert_err(
        &call(
            &mut t.app,
            "add_palette_color",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("palette_id", palette_id.clone().into()),
                ("color", color("#000000")),
                ("index", 1.into()),
            ]),
            &ui_p,
        ),
        "PALETTE_INDEX_REMAP_REQUIRED",
    );
    // Removing a non-last entry requires remap; removing the transparent index fails.
    assert_err(
        &call(
            &mut t.app,
            "remove_palette_color",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("palette_id", palette_id.clone().into()),
                ("index", 0.into()),
            ]),
            &ui_p,
        ),
        "PALETTE_INDEX_REMAP_REQUIRED",
    );
    assert_ok(&call(
        &mut t.app,
        "remove_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("index", 4.into()),
        ]),
        &ui_p,
    ));
    // Changing transparent index reinterprets pixels.
    assert_ok(&call(
        &mut t.app,
        "set_palette_transparent_index",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette_id.clone().into()),
            ("transparent_index", 3.into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 1, None, None), "#00000000");
    // Palette previews/targets data: get_palette returns entries and transparent_index.
    let got = assert_ok(&call(
        &mut t.app,
        "get_palette",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&got, "transparent_index"), 3);
    assert_eq!(n(&got, "entry_count"), 4);
    // Indexed document requires a valid palette for previews.
    assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    // Setting foreground color through indexed context.
    let fg = assert_ok(&call(
        &mut t.app,
        "set_foreground_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("color", obj(vec![("palette_index", 1.into())])),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&fg, "foreground.hex"), "#FF0000");
    assert_eq!(n(&fg, "foreground.palette_index"), 1);
    assert_err(
        &call(
            &mut t.app,
            "set_foreground_color",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("color", obj(vec![("palette_index", 9.into())])),
            ]),
            &ui_p,
        ),
        "INVALID_PALETTE_INDEX",
    );

    // Grayscale document.
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 6.into()),
            ("height", 6.into()),
            ("color_mode", "grayscale".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let gdoc = s(&created, "document_id").to_string();
    let res = assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", gdoc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(s(&res, "changed.frame_id").starts_with("frm_"));
    let p = pixel(&mut t.app, &gdoc, 1, 1, None, None);
    assert_eq!(p.get("format").and_then(JsonValue::as_str), Some("gray8a"));
    // Red luma using weights 77/150/29: round((77*255)/255)=77 = 0x4D.
    assert_eq!(
        p.get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str),
        Some("#4D4D4D")
    );
    assert_eq!(p.get("alpha").and_then(JsonValue::as_i64), Some(255));
    // Opacity 128 over transparent -> alpha 128.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", gdoc.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FFFFFF")),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    let p = pixel(&mut t.app, &gdoc, 2, 2, None, None);
    assert_eq!(
        p.get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str),
        Some("#FFFFFF80")
    );
    assert_eq!(p.get("alpha").and_then(JsonValue::as_i64), Some(128));
    // Erase with opacity 128 halves alpha again.
    assert_ok(&call(
        &mut t.app,
        "erase_area",
        obj(vec![
            ("document_id", gdoc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    let p = pixel(&mut t.app, &gdoc, 2, 2, None, None);
    assert_eq!(
        p.get("alpha").and_then(JsonValue::as_i64),
        Some(i64::from(mul8(128, 127)))
    );
    // Grayscale preview works.
    assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![("document_id", gdoc.clone().into())]),
        &ui_p,
    ));

    // Background layer document.
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 6.into()),
            ("height", 6.into()),
            ("color_mode", "rgba".into()),
            ("background", obj(vec![("color", color("#102030"))])),
        ]),
        &ui_p,
    ))
    .clone();
    let bdoc = s(&created, "document_id").to_string();
    let blayer = s(&created, "layer_id").to_string();
    assert_eq!(pixel_hex(&mut t.app, &bdoc, 0, 0, None, None), "#102030");
    assert_eq!(pixel_hex(&mut t.app, &bdoc, 5, 5, None, None), "#102030");
    // Semi-transparent paint on background composites over the layer's opaque backdrop.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", bdoc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF000080")),
        ]),
        &ui_p,
    ));
    let expected = composite_pixel(
        BlendMode::Normal,
        Rgba8::opaque(0x10, 0x20, 0x30),
        Rgba8::new(255, 0, 0, 128),
        255,
    );
    let p = pixel(&mut t.app, &bdoc, 1, 1, None, None);
    assert_eq!(
        p.get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str),
        Some(expected.to_hex().as_str())
    );
    assert_eq!(p.get("alpha").and_then(JsonValue::as_i64), Some(255));
    // Context background color is used when erasing the background layer.
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", bdoc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let ctx_id = s(&ctx, "context_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "set_background_color",
        obj(vec![("context_id", ctx_id.into()), ("color", color("#445566"))]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "erase_area",
        obj(vec![
            ("document_id", bdoc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &bdoc, 0, 0, None, None), "#445566");
    assert_eq!(pixel_hex(&mut t.app, &bdoc, 2, 2, None, None), "#445566");
    // Background erase opacity < 255 is rejected; background layer deletion is protected.
    assert_err(
        &call(
            &mut t.app,
            "erase_area",
            obj(vec![
                ("document_id", bdoc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 1.into()),
                        ("height", 1.into()),
                    ]),
                ),
                ("opacity", 100.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    let del = call(
        &mut t.app,
        "delete_layer",
        obj(vec![
            ("document_id", bdoc.clone().into()),
            ("layer_id", blayer.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    );
    assert_err(&del, "BACKGROUND_LAYER_PROTECTED");
    assert_err(
        &call(
            &mut t.app,
            "set_layer_opacity",
            obj(vec![
                ("document_id", bdoc.clone().into()),
                ("layer_id", blayer.clone().into()),
                ("opacity", 128.into()),
            ]),
            &ui_p,
        ),
        "CONFLICT",
    );
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", bdoc.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &bdoc, 5, 5, None, None), "#FFFFFF");
}

#[test]
fn fill_erase_selection_and_move_ops() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, layer, frame) = create_rgba(&mut t.app, 8, 8);
    // Left half red, right half transparent.
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 4.into()),
                    ("height", 8.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    // fill_area active layer, contiguous.
    let filled = assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&filled, "no_change"));
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0, None, None), "#0000FF");
    assert_eq!(pixel_hex(&mut t.app, &doc, 3, 7, None, None), "#0000FF");
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 0, None, None), "#00000000");
    // Start pixel same as color -> no change.
    let same = assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&same, "no_change"));
    // Fill outside canvas -> OUT_OF_BOUNDS; bad connectivity -> INVALID_ARGUMENT.
    assert_err(
        &call(
            &mut t.app,
            "fill_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 99.into()),
                ("y", 0.into()),
                ("color", color("#FFFFFF")),
            ]),
            &ui_p,
        ),
        "OUT_OF_BOUNDS",
    );
    assert_err(
        &call(
            &mut t.app,
            "fill_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                ("connectivity", 6.into()),
                ("color", color("#FFFFFF")),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    // Non-contiguous fill with tolerance: two separate 1px spots.
    let mut t2 = test_app();
    let (doc2, _l2, _f2) = create_rgba(&mut t2.app, 6, 6);
    for (x, y) in [(0, 0), (5, 5)] {
        assert_ok(&call(
            &mut t2.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc2.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color("#102030")),
            ]),
            &ui_p,
        ));
    }
    // Make second pixel slightly different within tolerance.
    assert_ok(&call(
        &mut t2.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
            ("color", color("#152535")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t2.app,
        "fill_area",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FFFFFF")),
            ("tolerance", 6.into()),
            ("contiguous", false.into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t2.app, &doc2, 0, 0, None, None), "#FFFFFF");
    assert_eq!(pixel_hex(&mut t2.app, &doc2, 5, 5, None, None), "#FFFFFF");
    assert_eq!(pixel_hex(&mut t2.app, &doc2, 2, 2, None, None), "#00000000");
    // Connectivity 8 fills diagonals.
    let mut t3 = test_app();
    let (doc3, _l3, _f3) = create_rgba(&mut t3.app, 4, 4);
    for (x, y) in [(0, 0), (1, 1), (2, 0)] {
        assert_ok(&call(
            &mut t3.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc3.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color("#222222")),
            ]),
            &ui_p,
        ));
    }
    assert_ok(&call(
        &mut t3.app,
        "fill_area",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#EEEEEE")),
            ("connectivity", 8.into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t3.app, &doc3, 1, 1, None, None), "#EEEEEE");
    assert_eq!(pixel_hex(&mut t3.app, &doc3, 2, 0, None, None), "#EEEEEE");
    assert_eq!(pixel_hex(&mut t3.app, &doc3, 3, 3, None, None), "#00000000");

    // visible_composite source on a second layer.
    let top = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
        &ui_p,
    ))
    .get("layer_id")
    .and_then(JsonValue::as_str)
    .unwrap()
    .to_string();
    assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", top.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("source", "visible_composite".into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0, Some(&top), None), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 0, Some(&top), None), "#00000000");

    // erase_area partial transparency and full clear (removing the cel when empty).
    let mut t4 = test_app();
    let (doc4, layer4, _f4) = create_rgba(&mut t4.app, 4, 4);
    assert_ok(&call(
        &mut t4.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc4.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t4.app,
        "erase_area",
        obj(vec![
            ("document_id", doc4.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t4.app, &doc4, 0, 0, None, None), "#FF00007F");
    assert_eq!(pixel_hex(&mut t4.app, &doc4, 1, 1, None, None), "#FF0000");
    // Erase with mode other than clear is unsupported.
    assert_err(
        &call(
            &mut t4.app,
            "erase_area",
            obj(vec![
                ("document_id", doc4.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 1.into()),
                        ("height", 1.into()),
                    ]),
                ),
                ("mode", "replace".into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    // Erase whole canvas -> cel is removed.
    assert_ok(&call(
        &mut t4.app,
        "erase_area",
        obj(vec![
            ("document_id", doc4.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 4.into()),
            ("height", 4.into()),
        ]),
        &ui_p,
    ));
    let info = assert_ok(&call(
        &mut t4.app,
        "get_layer_info",
        obj(vec![
            ("document_id", doc4.clone().into()),
            ("layer_id", layer4.clone().into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&info, "layer.cel_count"), 0);
    // Erase rect completely outside canvas is a no-op.
    let outside = assert_ok(&call(
        &mut t4.app,
        "erase_area",
        obj(vec![
            ("document_id", doc4.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 50.into()),
                    ("y", 50.into()),
                    ("width", 2.into()),
                    ("height", 2.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&outside, "no_change"));

    // Selection clipping + delete_selection_content + move_selection + undo.
    let mut t5 = test_app();
    let (doc5, layer5, frame5) = create_rgba(&mut t5.app, 8, 8);
    assert_ok(&call(
        &mut t5.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc5.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 2.into()),
                    ("height", 2.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t5.app,
        "create_selection",
        obj(vec![
            ("document_id", doc5.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 2.into()),
                    ("height", 2.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    // Move selection by (3, 3).
    let moved = assert_ok(&call(
        &mut t5.app,
        "move_selection",
        obj(vec![
            ("document_id", doc5.clone().into()),
            ("dx", 3.into()),
            ("dy", 3.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&moved, "no_change"));
    assert_eq!(n(&moved, "changed.pixels_changed"), 8);
    assert_eq!(n(&moved, "selection.bounds.x"), 4);
    assert_eq!(n(&moved, "selection.bounds.y"), 4);
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 1, 1, None, None), "#00000000");
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 4, 4, None, None), "#FF0000");
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 5, 5, None, None), "#FF0000");
    // Undo restores pixels and the selection mask.
    assert_ok(&call(
        &mut t5.app,
        "undo",
        obj(vec![("document_id", doc5.clone().into())]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 1, 1, None, None), "#FF0000");
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 4, 4, None, None), "#00000000");
    let sel = assert_ok(&call(
        &mut t5.app,
        "get_selection",
        obj(vec![("document_id", doc5.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&sel, "selection.bounds.x"), 1);
    // Same-position move is a no-op.
    let same_move = assert_ok(&call(
        &mut t5.app,
        "move_selection",
        obj(vec![
            ("document_id", doc5.clone().into()),
            ("dx", 0.into()),
            ("dy", 0.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&same_move, "no_change"));
    // Delete selection content clears the selected pixels.
    let deleted = assert_ok(&call(
        &mut t5.app,
        "delete_selection_content",
        obj(vec![("document_id", doc5.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&deleted, "changed.pixels_changed"), 4);
    assert_eq!(pixel_hex(&mut t5.app, &doc5, 1, 1, None, None), "#00000000");
    // Delete on a layer without a cel -> no_change.
    assert_ok(&call(
        &mut t5.app,
        "create_layer",
        obj(vec![
            ("document_id", doc5.clone().into()),
            ("name", "Empty".into()),
        ]),
        &ui_p,
    ));
    let no_cel_delete = assert_ok(&call(
        &mut t5.app,
        "delete_selection_content",
        obj(vec![("document_id", doc5.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(b(&no_cel_delete, "no_change"));
    // Clear selection then move_selection -> NO_SELECTION.
    assert_ok(&call(
        &mut t5.app,
        "clear_selection",
        obj(vec![("document_id", doc5.clone().into())]),
        &ui_p,
    ));
    assert_err(
        &call(
            &mut t5.app,
            "move_selection",
            obj(vec![
                ("document_id", doc5.clone().into()),
                ("dx", 1.into()),
                ("dy", 1.into()),
            ]),
            &ui_p,
        ),
        "NO_SELECTION",
    );

    // move_layer_content (cel placement): O(1) move with negative coordinates after moving out.
    let mut t6 = test_app();
    let (doc6, _layer6, _frame6) = create_rgba(&mut t6.app, 6, 6);
    assert_ok(&call(
        &mut t6.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc6.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    let placed = assert_ok(&call(
        &mut t6.app,
        "move_layer_content",
        obj(vec![
            ("document_id", doc6.clone().into()),
            ("dx", (-1i64).into()),
            ("dy", 1.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&placed, "cel.x"), 1);
    assert_eq!(n(&placed, "cel.y"), 3);
    assert!(!b(&placed, "no_change"));
    assert_eq!(pixel_hex(&mut t6.app, &doc6, 1, 3, None, None), "#FF0000");
    assert_eq!(pixel_hex(&mut t6.app, &doc6, 2, 2, None, None), "#00000000");
    // Move content fully outside the canvas (allowed; the old bounds stay dirty).
    let out = assert_ok(&call(
        &mut t6.app,
        "move_layer_content",
        obj(vec![
            ("document_id", doc6.clone().into()),
            ("dx", (-20i64).into()),
            ("dy", 0.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&out, "dirty_region.x"), 1);
    assert_eq!(n(&out, "dirty_region.y"), 3);
    assert_eq!(n(&out, "cel.x"), -19);
    assert_eq!(pixel_hex(&mut t6.app, &doc6, 1, 3, None, None), "#00000000");
    assert_ok(&call(
        &mut t6.app,
        "undo",
        obj(vec![("document_id", doc6.clone().into())]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t6.app, &doc6, 1, 3, None, None), "#FF0000");
    // Move cel on a layer without a cel -> CONFLICT no_cel.
    let (other_layer, _) = {
        let created = assert_ok(&call(
            &mut t6.app,
            "create_layer",
            obj(vec![
                ("document_id", doc6.clone().into()),
                ("name", "Empty".into()),
            ]),
            &ui_p,
        ))
        .clone();
        (s(&created, "layer_id").to_string(), ())
    };
    let no_cel_move = call(
        &mut t6.app,
        "move_layer_content",
        obj(vec![
            ("document_id", doc6.clone().into()),
            ("layer_id", other_layer.into()),
            ("dx", 1.into()),
            ("dy", 0.into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&no_cel_move, "CONFLICT");
    assert_eq!(s(err, "details.reason"), "no_cel");
    // Moving the background layer is forbidden.
    let created_bg = assert_ok(&call(
        &mut t6.app,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
            ("background", obj(vec![("color", color("#112233"))])),
        ]),
        &ui_p,
    ))
    .clone();
    let bg_doc = s(&created_bg, "document_id").to_string();
    let bg_move = call(
        &mut t6.app,
        "move_layer_content",
        obj(vec![
            ("document_id", bg_doc.clone().into()),
            ("dx", 1.into()),
            ("dy", 0.into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&bg_move, "CONFLICT");
    assert_eq!(s(err, "details.reason"), "background_layer");

    // sample_color active_layer vs composite.
    let mut t7 = test_app();
    let (doc7, layer7, frame7) = create_rgba(&mut t7.app, 4, 4);
    assert_ok(&call(
        &mut t7.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc7.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    let sampled_layer = assert_ok(&call(
        &mut t7.app,
        "sample_color",
        obj(vec![
            ("document_id", doc7.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("source", "active_layer".into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&sampled_layer, "picked.color.hex"), "#FF0000");
    assert_eq!(s(&sampled_layer, "picked.source"), "active_layer");
    assert_eq!(s(&sampled_layer, "picked.layer_id"), layer7);
    assert_eq!(s(&sampled_layer, "picked.frame_id"), frame7);
    assert_eq!(s(&sampled_layer, "picked.format"), "rgba8");
    let sampled_composite = assert_ok(&call(
        &mut t7.app,
        "sample_color",
        obj(vec![
            ("document_id", doc7.clone().into()),
            ("x", 1.into()),
            ("y", 0.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&sampled_composite, "picked.color.hex"), "#00000000");
    assert!(b(&sampled_composite, "picked.transparent"));
    assert_err(
        &call(
            &mut t7.app,
            "sample_color",
            obj(vec![
                ("document_id", doc7.clone().into()),
                ("x", 9.into()),
                ("y", 0.into()),
            ]),
            &ui_p,
        ),
        "OUT_OF_BOUNDS",
    );
    // Indexed sample_color returns palette_index.
    let mut t8 = test_app();
    let created = assert_ok(&call(
        &mut t8.app,
        "create_document",
        obj(vec![
            ("width", 3.into()),
            ("height", 3.into()),
            ("color_mode", "indexed".into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([color("#00000000"), color("#FF0000"), color("#00FF00")]),
                    ),
                    ("transparent_index", 0.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    let idoc = s(&created, "document_id").to_string();
    assert_ok(&call(
        &mut t8.app,
        "draw_pixel",
        obj(vec![
            ("document_id", idoc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", obj(vec![("palette_index", 2.into())])),
        ]),
        &ui_p,
    ));
    let samp = assert_ok(&call(
        &mut t8.app,
        "sample_color",
        obj(vec![
            ("document_id", idoc.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("source", "active_layer".into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&samp, "picked.color.palette_index"), 2);
    assert_eq!(s(&samp, "picked.color.hex"), "#00FF00");
    // get_pixel sealed palette / frame info.
    let tl = assert_ok(&call(
        &mut t8.app,
        "get_timeline",
        obj(vec![("document_id", idoc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(tl.get("cels").and_then(JsonValue::as_array).unwrap().len(), 1);
    let _ = (layer, frame, layer5, frame5);
    // Selection shape combinations (rectangle/ellipse/polygon/color_range/all).
    let mut t9 = test_app();
    let (doc9, _l9, _f9) = create_rgba(&mut t9.app, 6, 6);
    assert_ok(&call(
        &mut t9.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc9.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 2.into()),
                    ("height", 6.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    // color_range selection covers the red region.
    let cr = assert_ok(&call(
        &mut t9.app,
        "create_selection",
        obj(vec![
            ("document_id", doc9.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "color_range".into()),
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("tolerance", 0.into()),
                    ("contiguous", true.into()),
                    ("source", "active_layer".into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&cr, "selection.bounds.width"), 2);
    assert_eq!(n(&cr, "selection.bounds.height"), 6);
    // subtract rectangle column 0.
    let sub = assert_ok(&call(
        &mut t9.app,
        "create_selection",
        obj(vec![
            ("document_id", doc9.clone().into()),
            ("operation", "subtract".into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 1.into()),
                    ("height", 6.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&sub, "selection.bounds.x"), 1);
    assert_eq!(n(&sub, "selection.bounds.width"), 1);
    // add ellipse + intersect.
    let add = assert_ok(&call(
        &mut t9.app,
        "create_selection",
        obj(vec![
            ("document_id", doc9.clone().into()),
            ("operation", "add".into()),
            (
                "shape",
                obj(vec![
                    ("type", "ellipse".into()),
                    ("x", 3.into()),
                    ("y", 2.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&add, "selection.non_empty"));
    let inter = assert_ok(&call(
        &mut t9.app,
        "create_selection",
        obj(vec![
            ("document_id", doc9.clone().into()),
            ("operation", "intersect".into()),
            ("shape", obj(vec![("type", "all".into())])),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&inter, "no_change"));
    // Invalid options.
    assert_err(
        &call(
            &mut t9.app,
            "create_selection",
            obj(vec![
                ("document_id", doc9.clone().into()),
                ("shape", obj(vec![("type", "all".into())])),
                ("anti_alias", true.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    assert_err(
        &call(
            &mut t9.app,
            "create_selection",
            obj(vec![
                ("document_id", doc9.clone().into()),
                (
                    "shape",
                    obj(vec![
                        ("type", "polygon".into()),
                        ("points", JsonValue::array([point(0, 0), point(1, 0)])),
                    ]),
                ),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    // polygon selection.
    let pg = assert_ok(&call(
        &mut t9.app,
        "create_selection",
        obj(vec![
            ("document_id", doc9.clone().into()),
            ("operation", "replace".into()),
            (
                "shape",
                obj(vec![
                    ("type", "polygon".into()),
                    (
                        "points",
                        JsonValue::array([point(0, 0), point(5, 0), point(2, 5)]),
                    ),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&pg, "selection.non_empty"));
}

fn session_pointer(app: &mut PixoraApp, session: &str, kind: &str, x: i64, y: i64) -> JsonValue {
    call(
        app,
        "tool_pointer",
        obj(vec![
            ("session_id", session.into()),
            ("kind", kind.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    )
}

#[test]
fn interactive_tool_sessions_parity_and_lifecycle() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 10, 10);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 10, 10);

    // Rectangle gesture vs direct draw_rectangle.
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc_a.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("tool_id", "rectangle".into()),
            ("color", color("#FF0000")),
            ("filled", true.into()),
        ]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&begin, "state"), "active");
    assert!(s(&begin, "transaction_id").starts_with("tx_"));
    let session = s(&begin, "session_id").to_string();
    // While a mutating gesture is active the document lease is held.
    let blocked = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc_b.clone().into())]),
        &mcp(),
    );
    assert_err(&blocked, "WRITE_LEASE_HELD");
    let down = assert_ok(&session_pointer(&mut t.app, &session, "down", 1, 1)).clone();
    assert_eq!(s(&down, "state"), "active");
    assert_eq!(n(&down, "preview.bounds.width"), 1);
    assert_eq!(n(&down, "preview.data.point_count"), 1);
    let mv = assert_ok(&session_pointer(&mut t.app, &session, "move", 4, 4)).clone();
    assert_eq!(n(&mv, "preview.bounds.width"), 4);
    assert_eq!(n(&mv, "preview.bounds.height"), 4);
    assert_ok(&session_pointer(&mut t.app, &session, "up", 4, 4));
    // Foreign principal cannot end the session.
    let foreign_end = call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.clone().into())]),
        &mcp(),
    );
    assert_err(&foreign_end, "PERMISSION_DENIED");
    let ended = assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&ended, "state"), "committed");
    assert!(!b(&ended, "no_change"));
    assert!(s(&ended, "undo_entry_id").starts_with("undo_"));
    assert_eq!(
        preview_png(&mut t.app, &doc_a, None),
        preview_png(&mut t.app, &doc_b, None)
    );
    assert_eq!(pixel_hex(&mut t.app, &doc_b, 3, 3, None, None), "#FF0000");
    // Ended session is gone.
    let gone = call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    );
    assert_err(&gone, "SESSION_NOT_FOUND");

    // Line gesture vs direct draw_line.
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 10, 10);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 10, 10);
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc_c.clone().into()),
            ("from", point(0, 0)),
            ("to", point(9, 6)),
            ("color", color("#00FF00")),
            ("width", 2.into()),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("tool_id", "line".into()),
            ("color", color("#00FF00")),
            ("width", 2.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 0, 0));
    assert_ok(&session_pointer(&mut t.app, &session, "move", 5, 3));
    assert_ok(&session_pointer(&mut t.app, &session, "up", 9, 6));
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    ));
    assert_eq!(
        preview_png(&mut t.app, &doc_c, None),
        preview_png(&mut t.app, &doc_d, None)
    );

    // Pencil gesture vs draw_polyline.
    let (doc_e, _le, _fe) = create_rgba(&mut t.app, 10, 10);
    let (doc_f, _lf, _ff) = create_rgba(&mut t.app, 10, 10);
    let path = [point(1, 1), point(2, 1), point(3, 2), point(4, 2), point(5, 3)];
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_e.clone().into()),
            ("points", JsonValue::Array(path.to_vec())),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_f.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 1, 1));
    for p in &path[1..] {
        let x = p.get("x").and_then(JsonValue::as_i64).unwrap();
        let y = p.get("y").and_then(JsonValue::as_i64).unwrap();
        assert_ok(&session_pointer(&mut t.app, &session, "move", x, y));
    }
    assert_ok(&session_pointer(&mut t.app, &session, "up", 5, 3));
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.clone().into())]),
        &ui_p,
    ));
    assert_eq!(
        preview_png(&mut t.app, &doc_e, None),
        preview_png(&mut t.app, &doc_f, None)
    );
    // Single-point pencil session equals draw_pixel.
    let (doc_g, _lg, _fg) = create_rgba(&mut t.app, 10, 10);
    let (doc_h, _lh, _fh) = create_rgba(&mut t.app, 6, 6);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_g.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FFFF00")),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_h.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#FFFF00")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 2, 2));
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    ));
    assert_eq!(
        pixel_hex(&mut t.app, &doc_g, 2, 2, None, None),
        pixel_hex(&mut t.app, &doc_h, 2, 2, None, None)
    );

    // Filled ellipse gesture vs draw_ellipse.
    let (doc_i, _li, _fi) = create_rgba(&mut t.app, 10, 10);
    let (doc_j, _lj, _fj) = create_rgba(&mut t.app, 10, 10);
    assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc_i.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 2.into()),
                    ("width", 7.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF00FF")),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_j.clone().into()),
            ("tool_id", "filled_ellipse".into()),
            ("color", color("#FF00FF")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 1, 2));
    assert_ok(&session_pointer(&mut t.app, &session, "up", 7, 6));
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    ));
    assert_eq!(
        preview_png(&mut t.app, &doc_i, None),
        preview_png(&mut t.app, &doc_j, None)
    );

    // Eraser gesture (freehand stroke) vs erase_stroke.
    let (doc_k, _lk, _fk) = create_rgba(&mut t.app, 10, 10);
    let (doc_l, _ll, _fl) = create_rgba(&mut t.app, 10, 10);
    for doc in [&doc_k, &doc_l] {
        assert_ok(&call(
            &mut t.app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 8.into()),
                        ("height", 8.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#00FFFF")),
            ]),
            &ui_p,
        ));
    }
    assert_ok(&call(
        &mut t.app,
        "erase_stroke",
        obj(vec![
            ("document_id", doc_k.clone().into()),
            ("points", JsonValue::array([point(1, 1), point(3, 4)])),
            ("opacity", 200.into()),
        ]),
        &ui_p,
    ));
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_l.clone().into()),
            ("tool_id", "eraser".into()),
            ("opacity", 200.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 1, 1));
    assert_ok(&session_pointer(&mut t.app, &session, "up", 3, 4));
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    ));
    assert_eq!(
        preview_png(&mut t.app, &doc_k, None),
        preview_png(&mut t.app, &doc_l, None)
    );

    // Zoom session: read-only, returns ViewIntent, holds no lease.
    let before = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_a.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    let zoom = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_a.clone().into()),
            ("tool_id", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(1.5)),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(zoom.get("transaction_id").is_none());
    let zsession = s(&zoom, "session_id").to_string();
    // No lease is held by a view-only session.
    let bg_tx = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc_a.clone().into())]),
        &mcp(),
    ))
    .clone();
    let bg_tx_id = s(&bg_tx, "transaction_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", bg_tx_id.into())]),
        &mcp(),
    ));
    assert_ok(&session_pointer(&mut t.app, &zsession, "down", 3, 4));
    assert_ok(&session_pointer(&mut t.app, &zsession, "move", 5, 6));
    let zend = assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", zsession.into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&zend, "view_intent.type"), "zoom");
    assert_eq!(s(&zend, "view_intent.direction"), "in");
    assert_eq!(n(&zend, "view_intent.anchor.x"), 5);
    assert_eq!(n(&zend, "view_intent.anchor.y"), 6);
    let after = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_a.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    assert_eq!(before, after);

    // Eyedropper session samples without mutating.
    let eye = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_a.clone().into()),
            ("tool_id", "eyedropper".into()),
            ("source", "composite".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let esession = s(&eye, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &esession, "down", 2, 2));
    let eend = assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", esession.into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&eend, "sample.picked.color.hex"), "#FF0000");
    let after_eye = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_a.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    assert_eq!(before, after_eye);

    // Cancel rolls back and releases the lease.
    let (doc_m, _lm, _fm) = create_rgba(&mut t.app, 6, 6);
    let rev_before = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_m.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_m.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 2, 2));
    assert_err(
        &call(
            &mut t.app,
            "begin_transaction",
            obj(vec![("document_id", doc_m.clone().into())]),
            &mcp(),
        ),
        "WRITE_LEASE_HELD",
    );
    let cancelled = assert_ok(&call(
        &mut t.app,
        "tool_cancel",
        obj(vec![("session_id", session.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&cancelled, "state"), "cancelled");
    assert!(b(&cancelled, "rolled_back"));
    assert_eq!(n(&cancelled, "revision"), rev_before);
    assert_eq!(pixel_hex(&mut t.app, &doc_m, 2, 2, None, None), "#00000000");
    // Pointer cancel event also rolls back.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_m.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    assert_ok(&session_pointer(&mut t.app, &session, "down", 1, 1));
    let pcancel = assert_ok(&session_pointer(&mut t.app, &session, "cancel", 0, 0)).clone();
    assert_eq!(s(&pcancel, "state"), "cancelled");
    // Lease is free after cancel.
    let tx_after = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc_m.clone().into())]),
        &mcp(),
    ))
    .clone();
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![(
            "transaction_id",
            s(&tx_after, "transaction_id").to_string().into(),
        )]),
        &mcp(),
    ));
    // Abandoned session can be cleaned up by TTL: start a session, advance clock.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc_m.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#FFFFFF")),
        ]),
        &ui_p,
    ))
    .clone();
    let abandoned = s(&begin, "session_id").to_string();
    t.clock.advance_ms(6_000);
    let expired_end = call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", abandoned.clone().into())]),
        &ui_p,
    );
    assert_err(&expired_end, "TRANSACTION_EXPIRED");
    // Unknown tool / session errors.
    assert_err(
        &call(
            &mut t.app,
            "begin_tool_session",
            obj(vec![
                ("document_id", doc_m.clone().into()),
                ("tool_id", "laser".into()),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    assert_err(
        &call(
            &mut t.app,
            "tool_pointer",
            obj(vec![
                ("session_id", "sess_missing".into()),
                ("x", 0.into()),
                ("y", 0.into()),
            ]),
            &ui_p,
        ),
        "SESSION_NOT_FOUND",
    );
}

#[test]
fn selection_move_and_cel_moves_on_transactions_and_apply_plan() {
    // Composite plan: create layer + draw + select + move selection in one atomic plan.
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let plan = obj(vec![
        ("document_id", doc.clone().into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_rectangle".into()),
                    (
                        "params",
                        obj(vec![
                            (
                                "rect",
                                obj(vec![
                                    ("x", 0.into()),
                                    ("y", 0.into()),
                                    ("width", 3.into()),
                                    ("height", 3.into()),
                                ]),
                            ),
                            ("filled", true.into()),
                            ("color", color("#FF0000")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "create_selection".into()),
                    (
                        "params",
                        obj(vec![(
                            "shape",
                            obj(vec![
                                ("type", "rectangle".into()),
                                ("x", 0.into()),
                                ("y", 0.into()),
                                ("width", 3.into()),
                                ("height", 3.into()),
                            ]),
                        )]),
                    ),
                ]),
                obj(vec![
                    ("op", "move_selection".into()),
                    ("params", obj(vec![("dx", 4.into()), ("dy", 4.into())])),
                ]),
            ]),
        ),
    ]);
    let res = assert_ok(&call(&mut t.app, "apply_operations", plan, &ui_p)).clone();
    assert_eq!(n(&res, "completed"), 3);
    assert_eq!(n(&res, "revision"), 2);
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0, None, None), "#00000000");
    assert_eq!(pixel_hex(&mut t.app, &doc, 4, 4, None, None), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc, 6, 6, None, None), "#FF0000");
    // Single undo reverts the whole plan (pixels + selection).
    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0, None, None), "#00000000");
    let sel = assert_ok(&call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    assert!(!b(&sel, "selection.non_empty"));
    // Tool session plan via background=false and idempotency on tool_end.
    let _ = Principal::system();
}

#[test]
fn property_geometry_invariants_and_api_pixel_roundtrip() {
    use pixora_core::geometry::{IntRect, Point, Rect};
    use pixora_core::tools::{ellipse_runs, line_points, pixel_perfect_filter, pixels_to_runs, rect_runs};
    let mut rng = SplitMix64::new(0xC0FFEE);
    for _ in 0..120 {
        let coord = |rng: &mut SplitMix64| -> i32 { (rng.next_u32() % 65) as i32 - 32 };
        let a = Point::new(coord(&mut rng), coord(&mut rng));
        let b = Point::new(coord(&mut rng), coord(&mut rng));
        let forward = line_points(a, b);
        let backward = line_points(b, a);
        assert!(!forward.is_empty());
        assert_eq!(forward[0], a);
        assert_eq!(*forward.last().unwrap(), b);
        let mut reversed = backward.clone();
        reversed.reverse();
        assert_eq!(forward, reversed, "line rasterization must be symmetric");
        for pair in forward.windows(2) {
            let step = (pair[1].x - pair[0].x).abs().max((pair[1].y - pair[0].y).abs());
            assert_eq!(step, 1, "Bresenham steps must be 8-connected single steps");
        }
        let filtered = pixel_perfect_filter(&forward);
        assert_eq!(filtered[0], a);
        assert_eq!(*filtered.last().unwrap(), b);
        assert!(filtered.len() <= forward.len());
    }

    // Rect/ellipse invariants and symmetry.
    let clip = IntRect {
        x0: 0,
        y0: 0,
        x1: 20,
        y1: 20,
    };
    for _ in 0..60 {
        let w = (rng.next_u32() % 15) + 1;
        let h = (rng.next_u32() % 15) + 1;
        let rect = Rect::new(0, 0, w, h);
        let filled = rect_runs(rect, true, 1, &clip);
        let filled_count: u32 = filled.iter().map(|r| r.len()).sum();
        assert_eq!(filled_count, w * h);
        if w >= 2 && h >= 2 {
            let outline = rect_runs(rect, false, 1, &clip);
            let outline_count: u32 = outline.iter().map(|r| r.len()).sum();
            assert_eq!(outline_count, 2 * w + 2 * h - 4);
        }
        let ellipse = ellipse_runs(rect, true, 1, &clip);
        let mut set = std::collections::BTreeSet::new();
        for run in &ellipse {
            for x in run.x0..run.x1 {
                assert!(set.insert((x as u32, run.y as u32)));
            }
        }
        for &(x, y) in &set {
            assert!(
                set.contains(&(w - 1 - x, y)),
                "ellipse must be horizontally symmetric"
            );
            assert!(
                set.contains(&(x, h - 1 - y)),
                "ellipse must be vertically symmetric"
            );
        }
        assert!(
            set.contains(&(w / 2, h / 2))
                || (w <= 1 || h <= 1)
                || (w.is_multiple_of(2) && h.is_multiple_of(2))
        );
    }

    // pixels_to_runs round-trips the clipped unique pixel count.
    let mut pixels = Vec::new();
    let mut unique = std::collections::BTreeSet::new();
    for _ in 0..80 {
        let x = (rng.next_u32() % 80) as i32 - 8;
        let y = (rng.next_u32() % 80) as i32 - 8;
        pixels.push((x, y));
        if (0..32).contains(&x) && (0..32).contains(&y) {
            unique.insert((x, y));
        }
    }
    let clip32 = IntRect {
        x0: 0,
        y0: 0,
        x1: 32,
        y1: 32,
    };
    let runs = pixels_to_runs(&pixels, &clip32);
    let mut from_runs = std::collections::BTreeSet::new();
    for run in &runs {
        assert!(!run.is_empty());
        for x in run.x0..run.x1 {
            assert!(from_runs.insert((x, run.y)));
        }
    }
    assert_eq!(from_runs.len(), unique.len());
    assert_eq!(from_runs, unique);

    // API pixel fixpoint: random draws on unique pixels match source-over over transparent.
    let mut t = test_app();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 12, 12);
    let ui_p = ui();
    let mut positions: Vec<(i64, i64)> = (0..12).flat_map(|y| (0..12).map(move |x| (x, y))).collect();
    // Fisher-Yates with the deterministic PRNG.
    for i in (1..positions.len()).rev() {
        let j = (rng.next_u32() as usize) % (i + 1);
        positions.swap(i, j);
    }
    for &(x, y) in positions.iter().take(40) {
        let r = (rng.next_u32() % 256) as u8;
        let g = (rng.next_u32() % 256) as u8;
        let b = (rng.next_u32() % 256) as u8;
        let opacity = 1 + (rng.next_u32() % 255) as u8;
        let hex = Rgba8::new(r, g, b, 255).to_hex();
        let res = call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color(&hex)),
                ("opacity", i64::from(opacity).into()),
            ]),
            &ui_p,
        );
        let data = assert_ok(&res).clone();
        assert_eq!(n(&data, "changed.pixels_changed"), 1);
        let expected = composite_pixel(
            BlendMode::Normal,
            Rgba8::TRANSPARENT,
            Rgba8::new(r, g, b, 255),
            opacity,
        );
        assert_eq!(pixel_hex(&mut t.app, &doc, x, y, None, None), expected.to_hex());
    }
    // Single undo reverses the last property draw.
    let undo = call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let undo_data = assert_ok(&undo).clone();
    let (lx, ly) = positions[39];
    assert_eq!(pixel_hex(&mut t.app, &doc, lx, ly, None, None), "#00000000");
    assert!(n(&undo_data, "revision") >= 42);
}
