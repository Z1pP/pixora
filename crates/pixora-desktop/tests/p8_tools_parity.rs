//! P8 tool/input parity tests: synthetic pointer streams through `DesktopApp`
//! are compared against direct Application API primitives (pixels, selection,
//! undo depth), plus cancel/rollback and view/eyedropper interactive tools.

mod common;

use common::*;
use pixora_app::JsonValue;
use pixora_testkit::RgbaImage;

fn reset_view(ui: &mut pixora_desktop::DesktopApp, doc: &str) {
    ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(1.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 64.into()),
                    ("viewport_height", 64.into()),
                ]),
            ),
        ]),
    )
    .expect("view update");
}

fn prepare_tool(ui: &mut pixora_desktop::DesktopApp, doc: &str, tool: &str, options: JsonValue) {
    ui.set_active_document(doc).expect("activate doc");
    ui.select_tool(tool).expect("select tool");
    if options.as_object().is_some_and(|o| !o.is_empty()) {
        ui.update_tool_options(&options).expect("tool options");
    }
}

fn stroke(
    ui: &mut pixora_desktop::DesktopApp,
    doc: &str,
    pts: &[(f64, f64)],
) -> Result<JsonValue, pixora_desktop::UiError> {
    let first = pts[0];
    ui.pointer_down(doc, first.0, first.1, &JsonValue::empty_object())?;
    if pts.len() > 1 {
        for p in &pts[1..] {
            ui.pointer_move(doc, p.0, p.1, &JsonValue::empty_object())?;
        }
    }
    let last = pts[pts.len() - 1];
    ui.pointer_up(doc, last.0, last.1, &JsonValue::empty_object())
}

fn preview(ui: &mut pixora_desktop::DesktopApp, doc: &str) -> RgbaImage {
    let data = ui
        .api(
            "get_document_preview",
            obj(vec![
                ("document_id", doc.into()),
                ("target", "frame".into()),
                ("scale", 1.into()),
            ]),
        )
        .expect("preview");
    let bytes = pixora_app::base64_decode(s(&data, "preview.bytes_base64")).expect("base64");
    RgbaImage::decode_png(&bytes).expect("PNG decode")
}

fn assert_same_pixels(ui: &mut pixora_desktop::DesktopApp, a: &str, b: &str, label: &str) {
    let ia = preview(ui, a);
    let ib = preview(ui, b);
    assert_eq!(ia.width(), ib.width(), "{label}: width mismatch");
    assert_eq!(ia.height(), ib.height(), "{label}: height mismatch");
    if ia.pixels() != ib.pixels() {
        let mut diff = None;
        for y in 0..ia.height() {
            for x in 0..ia.width() {
                let pa = ia.get_pixel(x, y);
                let pb = ib.get_pixel(x, y);
                if pa != pb {
                    diff = Some((x, y, pa, pb));
                    break;
                }
            }
            if diff.is_some() {
                break;
            }
        }
        panic!("{label}: pixel mismatch at {diff:?}");
    }
}

fn undo_depth(ui: &mut pixora_desktop::DesktopApp, doc: &str) -> i64 {
    let data = ui
        .api("get_undo_redo_state", obj(vec![("document_id", doc.into())]))
        .expect("undo state");
    n(&data, "state.undo_depth")
}

fn selection_mask(ui: &mut pixora_desktop::DesktopApp, doc: &str) -> JsonValue {
    let data = ui
        .api(
            "get_selection",
            obj(vec![("document_id", doc.into()), ("include_mask", true.into())]),
        )
        .expect("selection");
    data.get("selection").cloned().unwrap_or(JsonValue::Null)
}

fn color(hex: &str) -> JsonValue {
    obj(vec![("hex", hex.into())])
}

fn point(x: i64, y: i64) -> JsonValue {
    obj(vec![("x", x.into()), ("y", y.into())])
}

fn direct(ui: &mut pixora_desktop::DesktopApp, op: &str, doc: &str, mut params: JsonValue) -> JsonValue {
    if let Some(map) = params.as_object_mut() {
        map.insert("document_id".to_string(), doc.to_string().into());
    }
    ui.api(op, params)
        .unwrap_or_else(|e| panic!("direct {op} failed: {e:?}"))
}

#[test]
fn drawing_tool_gestures_match_direct_api_primitives() {
    let mut t = test_ui();
    let doc_a = create_doc(&mut t.ui, 16, 16, "rgba");
    let doc_b = create_doc(&mut t.ui, 16, 16, "rgba");
    reset_view(&mut t.ui, &doc_a);
    reset_view(&mut t.ui, &doc_b);

    // Pencil: circle brush size 2, 3-point path.
    prepare_tool(
        &mut t.ui,
        &doc_a,
        "pencil",
        obj(vec![
            ("size", 2.into()),
            ("brush_shape", "circle".into()),
            ("opacity", 255.into()),
        ]),
    );
    t.ui.set_color(&doc_a, true, "#FF0000").expect("fg");
    let pts = [(3.0, 3.0), (5.0, 4.0), (7.0, 6.0)];
    stroke(&mut t.ui, &doc_a, &pts).expect("pencil stroke");
    direct(
        &mut t.ui,
        "draw_polyline",
        &doc_b,
        obj(vec![
            ("color", color("#FF0000")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
            (
                "points",
                JsonValue::Array(vec![point(3, 3), point(5, 4), point(7, 6)]),
            ),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "pencil");
    assert_eq!(undo_depth(&mut t.ui, &doc_a), 1);
    assert_eq!(undo_depth(&mut t.ui, &doc_b), 1);

    // Eraser: square brush size 2, opacity 200.
    prepare_tool(
        &mut t.ui,
        &doc_a,
        "eraser",
        obj(vec![
            ("size", 2.into()),
            ("brush_shape", "square".into()),
            ("opacity", 200.into()),
        ]),
    );
    stroke(&mut t.ui, &doc_a, &[(2.0, 2.0), (8.0, 3.0)]).expect("eraser stroke");
    direct(
        &mut t.ui,
        "erase_stroke",
        &doc_b,
        obj(vec![
            ("points", JsonValue::Array(vec![point(2, 2), point(8, 3)])),
            ("brush", obj(vec![("size", 2.into()), ("shape", "square".into())])),
            ("opacity", 200.into()),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "eraser");
    assert_eq!(undo_depth(&mut t.ui, &doc_a), 2);

    // Line primitive (default 1px brush; reset options left over from eraser settings).
    prepare_tool(
        &mut t.ui,
        &doc_a,
        "line",
        obj(vec![
            ("size", 1.into()),
            ("brush_shape", "square".into()),
            ("opacity", 255.into()),
            ("ink", "normal".into()),
        ]),
    );
    t.ui.set_color(&doc_a, true, "#00FF00").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(1.0, 12.0), (14.0, 8.0)]).expect("line stroke");
    direct(
        &mut t.ui,
        "draw_line",
        &doc_b,
        obj(vec![
            ("from", point(1, 12)),
            ("to", point(14, 8)),
            ("color", color("#00FF00")),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "line");

    // Rectangle outline.
    prepare_tool(&mut t.ui, &doc_a, "rectangle", JsonValue::empty_object());
    t.ui.set_color(&doc_a, true, "#0000FF").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(2.0, 2.0), (8.0, 7.0)]).expect("rect stroke");
    direct(
        &mut t.ui,
        "draw_rectangle",
        &doc_b,
        obj(vec![
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 7.into()),
                    ("height", 6.into()),
                ]),
            ),
            ("color", color("#0000FF")),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "rectangle");

    // Filled rectangle.
    prepare_tool(&mut t.ui, &doc_a, "filled_rectangle", JsonValue::empty_object());
    t.ui.set_color(&doc_a, true, "#FF00FF").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(10.0, 2.0), (14.0, 6.0)]).expect("filled rect stroke");
    direct(
        &mut t.ui,
        "draw_rectangle",
        &doc_b,
        obj(vec![
            (
                "rect",
                obj(vec![
                    ("x", 10.into()),
                    ("y", 2.into()),
                    ("width", 5.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("color", color("#FF00FF")),
            ("filled", true.into()),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "filled_rectangle");

    // Ellipse outline.
    prepare_tool(&mut t.ui, &doc_a, "ellipse", JsonValue::empty_object());
    t.ui.set_color(&doc_a, true, "#00FFFF").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(2.0, 8.0), (9.0, 14.0)]).expect("ellipse stroke");
    direct(
        &mut t.ui,
        "draw_ellipse",
        &doc_b,
        obj(vec![
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 8.into()),
                    ("width", 8.into()),
                    ("height", 7.into()),
                ]),
            ),
            ("color", color("#00FFFF")),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "ellipse");

    // Filled ellipse.
    prepare_tool(&mut t.ui, &doc_a, "filled_ellipse", JsonValue::empty_object());
    t.ui.set_color(&doc_a, true, "#FFFF00").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(8.0, 8.0), (14.0, 14.0)]).expect("filled ellipse stroke");
    direct(
        &mut t.ui,
        "draw_ellipse",
        &doc_b,
        obj(vec![
            (
                "rect",
                obj(vec![
                    ("x", 8.into()),
                    ("y", 8.into()),
                    ("width", 7.into()),
                    ("height", 7.into()),
                ]),
            ),
            ("color", color("#FFFF00")),
            ("filled", true.into()),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "filled_ellipse");

    // Paint bucket: click (3,3) with FG #00FF00.
    prepare_tool(&mut t.ui, &doc_a, "paint_bucket", JsonValue::empty_object());
    t.ui.set_color(&doc_a, true, "#00FF00").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(3.0, 3.0)]).expect("bucket click");
    direct(
        &mut t.ui,
        "fill_area",
        &doc_b,
        obj(vec![
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#00FF00")),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "paint_bucket");

    // Paint bucket with tolerance + non-contiguous options.
    prepare_tool(
        &mut t.ui,
        &doc_a,
        "paint_bucket",
        obj(vec![("tolerance", 64.into()), ("contiguous", false.into())]),
    );
    t.ui.set_color(&doc_a, true, "#112233").expect("fg");
    stroke(&mut t.ui, &doc_a, &[(13.0, 13.0)]).expect("bucket click 2");
    direct(
        &mut t.ui,
        "fill_area",
        &doc_b,
        obj(vec![
            ("x", 13.into()),
            ("y", 13.into()),
            ("color", color("#112233")),
            ("tolerance", 64.into()),
            ("contiguous", false.into()),
        ]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "paint_bucket options");

    // Undo via UI controller and direct API stay in lockstep.
    let depth = undo_depth(&mut t.ui, &doc_a);
    assert_eq!(depth, undo_depth(&mut t.ui, &doc_b));
    assert!(depth >= 9);
    let undo_a = t.ui.undo(&doc_a).expect("ui undo");
    assert!(b(&undo_a, "can_redo"));
    direct(&mut t.ui, "undo", &doc_b, JsonValue::empty_object());
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "after undo");
}

#[test]
fn selection_move_eyedropper_and_zoom_parity() {
    let mut t = test_ui();
    let doc_a = create_doc(&mut t.ui, 12, 12, "rgba");
    let doc_b = create_doc(&mut t.ui, 12, 12, "rgba");
    reset_view(&mut t.ui, &doc_a);
    reset_view(&mut t.ui, &doc_b);

    // Selection rectangle drag (2,2) -> (5,5) => bounds 4x4.
    prepare_tool(&mut t.ui, &doc_a, "selection", JsonValue::empty_object());
    stroke(&mut t.ui, &doc_a, &[(2.0, 2.0), (5.0, 5.0)]).expect("selection drag");
    direct(
        &mut t.ui,
        "create_selection",
        &doc_b,
        obj(vec![(
            "shape",
            obj(vec![
                ("type", "rectangle".into()),
                ("x", 2.into()),
                ("y", 2.into()),
                ("width", 4.into()),
                ("height", 4.into()),
            ]),
        )]),
    );
    let mask_a = selection_mask(&mut t.ui, &doc_a);
    let mask_b = selection_mask(&mut t.ui, &doc_b);
    assert_eq!(mask_a, mask_b, "selection mask/state parity");
    assert!(b(&mask_a, "non_empty"));
    assert_eq!(n(&mask_a, "bounds.x"), 2);
    assert_eq!(n(&mask_a, "bounds.width"), 4);

    // Seed identical painted content for move tests.
    for doc in [&doc_a, &doc_b] {
        direct(
            &mut t.ui,
            "draw_rectangle",
            doc,
            obj(vec![
                (
                    "rect",
                    obj(vec![
                        ("x", 2.into()),
                        ("y", 2.into()),
                        ("width", 4.into()),
                        ("height", 4.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#FF0000")),
            ]),
        );
    }
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "seed");

    // Move tool in pixels mode: drag (3,3)->(5,4) = dx 2, dy 1.
    prepare_tool(
        &mut t.ui,
        &doc_a,
        "move",
        obj(vec![("move_mode", "pixels".into())]),
    );
    stroke(&mut t.ui, &doc_a, &[(3.0, 3.0), (5.0, 4.0)]).expect("move pixels");
    direct(
        &mut t.ui,
        "move_selection",
        &doc_b,
        obj(vec![("dx", 2.into()), ("dy", 1.into())]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "move pixels");
    assert_eq!(
        selection_mask(&mut t.ui, &doc_a),
        selection_mask(&mut t.ui, &doc_b),
        "moved selection parity"
    );
    let moved = selection_mask(&mut t.ui, &doc_a);
    assert_eq!(n(&moved, "bounds.x"), 4);
    assert_eq!(n(&moved, "bounds.y"), 3);

    // Move tool in cel mode: drag (4,4)->(8,8) = dx 4, dy 4.
    prepare_tool(&mut t.ui, &doc_a, "move", obj(vec![("move_mode", "cel".into())]));
    stroke(&mut t.ui, &doc_a, &[(4.0, 4.0), (8.0, 8.0)]).expect("move cel");
    direct(
        &mut t.ui,
        "move_layer_content",
        &doc_b,
        obj(vec![("dx", 4.into()), ("dy", 4.into())]),
    );
    assert_same_pixels(&mut t.ui, &doc_a, &doc_b, "move cel");

    // Eyedropper: picks the composite colour and updates the UI context foreground.
    let eye_doc = create_doc(&mut t.ui, 8, 8, "rgba");
    reset_view(&mut t.ui, &eye_doc);
    direct(
        &mut t.ui,
        "draw_pixel",
        &eye_doc,
        obj(vec![
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#123456")),
        ]),
    );
    t.ui.set_color(&eye_doc, true, "#000000").expect("fg reset");
    t.ui.poll().expect("poll pixel commit");
    let rev_before = n(&t.ui.snapshot(), "document.info.revision");
    prepare_tool(&mut t.ui, &eye_doc, "eyedropper", JsonValue::empty_object());
    stroke(&mut t.ui, &eye_doc, &[(3.0, 3.0)]).expect("eyedropper click");
    let sampled = direct(
        &mut t.ui,
        "sample_color",
        &eye_doc,
        obj(vec![("x", 3.into()), ("y", 3.into())]),
    );
    let picked_hex = s(&sampled, "picked.color.hex").to_string();
    let snap = t.ui.snapshot();
    assert_eq!(
        at(&snap, "document.context.context.foreground.hex").and_then(JsonValue::as_str),
        Some(picked_hex.as_str()),
        "eyedropper updates FG to sampled colour"
    );
    assert_eq!(
        n(&t.ui.snapshot(), "document.info.revision"),
        rev_before,
        "eyedropper must not mutate the document"
    );

    // Zoom tool: click at screen (10,10) at zoom 1 => 1.25 around anchor.
    prepare_tool(&mut t.ui, &eye_doc, "zoom", JsonValue::empty_object());
    let up = stroke(&mut t.ui, &eye_doc, &[(10.0, 10.0)]).expect("zoom click");
    assert!(!b(&up, "committed"));
    let snap = t.ui.snapshot();
    let zoom = at(&snap, "document.view.zoom")
        .and_then(JsonValue::as_f64)
        .unwrap();
    let pan_x = at(&snap, "document.view.pan_x")
        .and_then(JsonValue::as_f64)
        .unwrap();
    let pan_y = at(&snap, "document.view.pan_y")
        .and_then(JsonValue::as_f64)
        .unwrap();
    assert!((zoom - 1.25).abs() < 1e-9, "zoom was {zoom}");
    // The canvas point under the anchor stays fixed: (10 - pan)/zoom == 10.
    assert!(((10.0 - pan_x) / zoom - 10.0).abs() < 1e-9);
    assert!(((10.0 - pan_y) / zoom - 10.0).abs() < 1e-9);

    // Zoom in again: click at (10,10) => 1.25 * 1.25 with the same canvas anchor.
    stroke(&mut t.ui, &eye_doc, &[(10.0, 10.0)]).expect("zoom click 2");
    let snap = t.ui.snapshot();
    let zoom = at(&snap, "document.view.zoom")
        .and_then(JsonValue::as_f64)
        .unwrap();
    let pan_x = at(&snap, "document.view.pan_x")
        .and_then(JsonValue::as_f64)
        .unwrap();
    let pan_y = at(&snap, "document.view.pan_y")
        .and_then(JsonValue::as_f64)
        .unwrap();
    assert!((zoom - 1.5625).abs() < 1e-9, "zoom after two clicks was {zoom}");
    assert!(((10.0 - pan_x) / zoom - 10.0).abs() < 1e-9);
    assert!(((10.0 - pan_y) / zoom - 10.0).abs() < 1e-9);
}

#[test]
fn pointer_cancel_rolls_back_and_invalid_transitions_are_rejected() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    reset_view(&mut t.ui, &doc);
    direct(
        &mut t.ui,
        "draw_rectangle",
        &doc,
        obj(vec![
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
    );
    // Apply the direct commit in the UI store.
    t.ui.poll().expect("poll");
    let before = preview(&mut t.ui, &doc);
    let rev_before = n(&t.ui.snapshot(), "document.info.revision");
    let depth_before = undo_depth(&mut t.ui, &doc);

    prepare_tool(&mut t.ui, &doc, "pencil", JsonValue::empty_object());
    t.ui.set_color(&doc, true, "#00FF00").expect("fg");

    // Pointer move without a gesture is rejected; no mutation.
    let err =
        t.ui.pointer_move(&doc, 5.0, 5.0, &JsonValue::empty_object())
            .expect_err("move without gesture");
    assert_eq!(err.code, "SESSION_NOT_FOUND");

    // Start a gesture, stage pixels, then cancel => rollback to prior state.
    t.ui.pointer_down(&doc, 2.0, 2.0, &JsonValue::empty_object())
        .expect("down");
    assert!(b(&t.ui.snapshot(), "document.gesture_active"));
    let again =
        t.ui.pointer_down(&doc, 4.0, 4.0, &JsonValue::empty_object())
            .expect_err("second down while gesture active");
    assert_eq!(again.code, "SESSION_NOT_FOUND");
    t.ui.pointer_move(&doc, 9.0, 9.0, &JsonValue::empty_object())
        .expect("move");
    // Staged preview updates the canvas overlay state but not the committed revision.
    assert!(at(&t.ui.snapshot(), "document.tool_preview").is_some_and(|v| !v.is_null()));
    let cancelled = t.ui.pointer_cancel(&doc).expect("cancel");
    assert_eq!(s(&cancelled, "state"), "cancelled");
    let snap = t.ui.snapshot();
    assert!(!b(&snap, "document.gesture_active"));
    assert!(at(&snap, "document.tool_preview").is_some_and(|v| v.is_null()));
    assert_eq!(n(&snap, "document.info.revision"), rev_before);
    assert_eq!(undo_depth(&mut t.ui, &doc), depth_before);
    let after = preview(&mut t.ui, &doc);
    assert_eq!(before.pixels(), after.pixels(), "cancel must restore pixels");

    // Cancel via Escape shortcut.
    t.ui.pointer_down(&doc, 3.0, 3.0, &JsonValue::empty_object())
        .expect("down 2");
    t.ui.pointer_move(&doc, 10.0, 10.0, &JsonValue::empty_object())
        .expect("move 2");
    let res = t.ui.handle_shortcut("Escape").expect("escape cancel");
    assert_eq!(s(&res, "command"), "gesture.cancel");
    assert!(!b(&t.ui.snapshot(), "document.gesture_active"));
    assert_eq!(n(&t.ui.snapshot(), "document.info.revision"), rev_before);

    // Pointer up with no gesture is a no-op, not an error.
    let up =
        t.ui.pointer_up(&doc, 1.0, 1.0, &JsonValue::empty_object())
            .expect("up without gesture");
    assert!(!b(&up, "gesture"));
}

fn canvas_image(ui: &mut pixora_desktop::DesktopApp, doc: &str) -> RgbaImage {
    let data = ui
        .web_command(
            "canvas",
            &obj(vec![
                ("document_id", doc.into()),
                ("zoom", JsonValue::Float(4.0)),
                ("pan_x", JsonValue::Float(0.0)),
                ("pan_y", JsonValue::Float(0.0)),
                ("viewport_width", 80.into()),
                ("viewport_height", 80.into()),
            ]),
        )
        .expect("canvas");
    let bytes = pixora_app::base64_decode(s(&data, "frame_png_base64")).expect("canvas base64");
    RgbaImage::decode_png(&bytes).expect("canvas PNG")
}

#[test]
fn pointer_drag_renders_live_preview_before_up() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 16, 16, "rgba");
    reset_view(&mut t.ui, &doc);
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(4.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 80.into()),
                    ("viewport_height", 80.into()),
                ]),
            ),
        ]),
    )
    .expect("view update");
    prepare_tool(
        &mut t.ui,
        &doc,
        "pencil",
        obj(vec![
            ("size", 1.into()),
            ("brush_shape", "square".into()),
            ("opacity", 255.into()),
        ]),
    );
    t.ui.set_color(&doc, true, "#FF0000").expect("fg");
    let rev_base = n(&t.ui.snapshot(), "document.info.revision");

    // Canvas pixel (3,2) center is screen (14,10) at zoom 4, pan 0.
    let blank = canvas_image(&mut t.ui, &doc);
    assert_ne!(blank.get_pixel(14, 10), Some([255, 0, 0, 255]));

    // Pointer down on canvas (2,2): preview appears from the initial point.
    t.ui.pointer_down(&doc, 10.0, 10.0, &JsonValue::empty_object())
        .expect("down");
    let staged_down = canvas_image(&mut t.ui, &doc);
    assert_eq!(staged_down.get_pixel(10, 10), Some([255, 0, 0, 255]));
    assert_ne!(
        preview(&mut t.ui, &doc).get_pixel(2, 2),
        Some([255, 0, 0, 255]),
        "commit must wait for pointer up"
    );

    // Move to canvas (6,2): pixels are already visible before pointer up.
    t.ui.pointer_move(&doc, 26.0, 10.0, &JsonValue::empty_object())
        .expect("move");
    let staged_move = canvas_image(&mut t.ui, &doc);
    assert_eq!(staged_move.get_pixel(14, 10), Some([255, 0, 0, 255]));
    assert_eq!(staged_move.get_pixel(22, 10), Some([255, 0, 0, 255]));
    assert_ne!(
        preview(&mut t.ui, &doc).get_pixel(3, 2),
        Some([255, 0, 0, 255]),
        "live preview must not be committed before pointer up"
    );

    // Pointer up commits the same stroke once and invalidates preview tiles.
    t.ui.pointer_up(&doc, 26.0, 10.0, &JsonValue::empty_object())
        .expect("up");
    let committed = preview(&mut t.ui, &doc);
    assert_eq!(committed.get_pixel(2, 2), Some([255, 0, 0, 255]));
    assert_eq!(committed.get_pixel(3, 2), Some([255, 0, 0, 255]));
    assert_eq!(committed.get_pixel(6, 2), Some([255, 0, 0, 255]));
    assert_eq!(n(&t.ui.snapshot(), "document.info.revision"), rev_base + 1);
    let after_up = canvas_image(&mut t.ui, &doc);
    assert_eq!(after_up.get_pixel(14, 10), Some([255, 0, 0, 255]));
    assert_eq!(undo_depth(&mut t.ui, &doc), 1);

    // Cancelling a live preview restores the committed canvas immediately.
    t.ui.set_color(&doc, true, "#00FF00").expect("fg2");
    t.ui.pointer_down(&doc, 10.0, 34.0, &JsonValue::empty_object())
        .expect("down 2");
    t.ui.pointer_move(&doc, 26.0, 34.0, &JsonValue::empty_object())
        .expect("move 2");
    let green_preview = canvas_image(&mut t.ui, &doc);
    assert_eq!(green_preview.get_pixel(14, 34), Some([0, 255, 0, 255]));
    t.ui.pointer_cancel(&doc).expect("cancel");
    let after_cancel = canvas_image(&mut t.ui, &doc);
    assert_ne!(after_cancel.get_pixel(14, 34), Some([0, 255, 0, 255]));
    assert_eq!(n(&t.ui.snapshot(), "document.info.revision"), rev_base + 1);
}

#[test]
fn shortcuts_cover_all_tools_and_modifier_variants() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 8, 8, "rgba");
    let cases = [
        ("b", "pencil"),
        ("e", "eraser"),
        ("i", "eyedropper"),
        ("g", "paint_bucket"),
        ("l", "line"),
        ("u", "rectangle"),
        ("Shift+U", "filled_rectangle"),
        ("o", "ellipse"),
        ("Shift+O", "filled_ellipse"),
        ("m", "selection"),
        ("v", "move"),
        ("z", "zoom"),
    ];
    for (shortcut, tool) in cases {
        let res = t.ui.handle_shortcut(shortcut).expect("shortcut");
        assert!(b(&res, "handled"), "shortcut {shortcut}");
        assert_eq!(s(&res, "command"), format!("tool.{tool}"));
        assert_eq!(
            at(&t.ui.snapshot(), "document.view.current_tool").and_then(JsonValue::as_str),
            Some(tool)
        );
    }
    // Unknown shortcut is ignored gracefully.
    let res = t.ui.handle_shortcut("Ctrl+Alt+Q").expect("unknown shortcut");
    assert!(!b(&res, "handled"));
    // Tool selection rejects unknown ids with structured error and keeps tool.
    let err = t.ui.select_tool("spray").expect_err("unknown tool");
    assert_eq!(err.code, "INVALID_ARGUMENT");
    let _ = doc;
}
