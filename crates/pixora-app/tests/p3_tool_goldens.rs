//! P3 golden tests: deterministic PNG previews produced through the
//! Application API after exercising the drawing primitives and interactive
//! tool sessions. Goldens live in `tests/goldens/p3_*.png`.

mod common;

use std::path::PathBuf;

use common::*;
use pixora_app::{base64_decode, PixoraApp, Principal};
use pixora_core::util::JsonValue;
use pixora_testkit::{GoldenStore, RgbaImage};

fn golden_store() -> GoldenStore {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens");
    GoldenStore::new(dir)
}

fn preview_image(app: &mut PixoraApp, params: JsonValue, principal: &Principal) -> (JsonValue, RgbaImage) {
    let result = call(app, "get_document_preview", params, principal);
    let data = assert_ok(&result).clone();
    let bytes = base64_decode(s(&data, "preview.bytes_base64")).expect("valid preview base64");
    let image = RgbaImage::decode_png(&bytes).expect("preview PNG must decode");
    assert_eq!(image.width(), n(&data, "width") as u32);
    assert_eq!(image.height(), n(&data, "height") as u32);
    (data, image)
}

fn assert_golden(store: &GoldenStore, name: &str, image: &RgbaImage) {
    let report = store.compare(name, image).expect("golden comparison failed");
    assert!(
        matches!(
            report.status,
            pixora_testkit::GoldenStatus::Matched
                | pixora_testkit::GoldenStatus::Created
                | pixora_testkit::GoldenStatus::Updated
        ),
        "unexpected golden status for {name}: {:?}",
        report.status
    );
}

#[test]
fn p3_rgba_primitives_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    let frame = s(&created, "frame_id").to_string();

    // Base fill, then geometric primitives in a fixed order.
    let ops: Vec<(&str, JsonValue)> = vec![
        (
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 0.into()),
                        ("y", 0.into()),
                        ("width", 16.into()),
                        ("height", 16.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#1D2B53")),
            ]),
        ),
        (
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 1.into()),
                        ("width", 14.into()),
                        ("height", 14.into()),
                    ]),
                ),
                ("filled", false.into()),
                ("width", 2.into()),
                ("color", color("#FFEC27")),
            ]),
        ),
        (
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 3.into()),
                        ("y", 3.into()),
                        ("width", 7.into()),
                        ("height", 6.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#29ADFF")),
            ]),
        ),
        (
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 4.into()),
                        ("y", 4.into()),
                        ("width", 5.into()),
                        ("height", 4.into()),
                    ]),
                ),
                ("filled", false.into()),
                ("color", color("#FFF1E8")),
            ]),
        ),
        (
            "draw_line",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("from", point(2, 13)),
                ("to", point(12, 6)),
                ("width", 2.into()),
                ("color", color("#FF004D")),
            ]),
        ),
        (
            "draw_polygon",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "points",
                    JsonValue::array([point(9, 9), point(14, 9), point(11, 14)]),
                ),
                ("filled", true.into()),
                ("color", color("#00E436")),
                ("opacity", 160.into()),
            ]),
        ),
        (
            "draw_polyline",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "points",
                    JsonValue::array([
                        point(2, 6),
                        point(3, 6),
                        point(3, 7),
                        point(4, 7),
                        point(4, 8),
                        point(5, 8),
                    ]),
                ),
                ("color", color("#FFA300")),
                ("pixel_perfect", true.into()),
            ]),
        ),
        (
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 13.into()),
                ("y", 3.into()),
                ("color", color("#7E2553")),
            ]),
        ),
        (
            "erase_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 5.into()),
                        ("y", 10.into()),
                        ("width", 3.into()),
                        ("height", 3.into()),
                    ]),
                ),
                ("opacity", 128.into()),
            ]),
        ),
    ];
    for (op, params) in ops {
        assert_ok(&call(&mut t.app, op, params, &ui_p));
    }

    // Fill a connected flat region (yellow border interior corner).
    assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 3.into()),
            ("y", 10.into()),
            ("color", color("#008751")),
        ]),
        &ui_p,
    ));

    let (data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", frame.into()),
            ("scale", 4.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!(n(&data, "width"), 64);
    assert_eq!(n(&data, "height"), 64);
    assert!(!b(&data, "truncated"));
    assert_golden(&golden_store(), "p3_rgba_primitives", &image);
}

#[test]
fn p3_indexed_primitives_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "indexed".into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([
                            color("#00000000"),
                            color("#1A1C2C"),
                            color("#5D275D"),
                            color("#B13E53"),
                            color("#EF7D57"),
                            color("#FFCD75"),
                            color("#A7F070"),
                            color("#38B764"),
                            color("#257179"),
                            color("#29366F"),
                            color("#3B5DC9"),
                            color("#41A6F6"),
                            color("#73EFF7"),
                            color("#F4F4F4"),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                    ("name", "PICO".into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    let palette = s(&created, "palette_id").to_string();

    let draws: Vec<(&str, JsonValue)> = vec![
        (
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 1.into()),
                        ("width", 14.into()),
                        ("height", 14.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("palette_index", 1.into())])),
            ]),
        ),
        (
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 3.into()),
                        ("y", 3.into()),
                        ("width", 10.into()),
                        ("height", 10.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("palette_index", 2.into())])),
            ]),
        ),
        (
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 4.into()),
                        ("y", 4.into()),
                        ("width", 8.into()),
                        ("height", 8.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("palette_index", 3.into())])),
            ]),
        ),
        (
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 5.into()),
                        ("y", 5.into()),
                        ("width", 6.into()),
                        ("height", 6.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#41A6F6")),
            ]),
        ),
        (
            "draw_polygon",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "points",
                    JsonValue::array([point(6, 10), point(8, 6), point(10, 10)]),
                ),
                ("filled", true.into()),
                ("color", obj(vec![("palette_index", 5.into())])),
            ]),
        ),
        (
            "draw_line",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("from", point(2, 13)),
                ("to", point(13, 2)),
                ("color", obj(vec![("palette_index", 12.into())])),
            ]),
        ),
        (
            "erase_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 8.into()),
                        ("y", 7.into()),
                        ("width", 1.into()),
                        ("height", 1.into()),
                    ]),
                ),
            ]),
        ),
    ];
    for (op, params) in draws {
        assert_ok(&call(&mut t.app, op, params, &ui_p));
    }
    // Palette color edit affects reinterpretation before next preview.
    assert_ok(&call(
        &mut t.app,
        "set_palette_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("palette_id", palette.clone().into()),
            ("index", 3.into()),
            ("color", color("#FF6B97")),
        ]),
        &ui_p,
    ));

    let (data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("scale", 4.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!(n(&data, "width"), 64);
    assert_eq!(n(&data, "height"), 64);
    assert_golden(&golden_store(), "p3_indexed_primitives", &image);
}

#[test]
fn p3_gray_primitives_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "grayscale".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();

    let steps: Vec<(&str, JsonValue)> = vec![
        (
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 1.into()),
                        ("width", 14.into()),
                        ("height", 14.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#202020")),
            ]),
        ),
        (
            "draw_line",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("from", point(2, 2)),
                ("to", point(13, 13)),
                ("width", 2.into()),
                ("color", color("#FFFFFF")),
                ("opacity", 200.into()),
            ]),
        ),
        (
            "draw_ellipse",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 5.into()),
                        ("y", 3.into()),
                        ("width", 8.into()),
                        ("height", 6.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#FF0000")),
            ]),
        ),
        (
            "erase_area",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 2.into()),
                        ("y", 10.into()),
                        ("width", 5.into()),
                        ("height", 4.into()),
                    ]),
                ),
                ("opacity", 128.into()),
            ]),
        ),
    ];
    for (op, params) in steps {
        assert_ok(&call(&mut t.app, op, params, &ui_p));
    }
    let (data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("scale", 4.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!(n(&data, "width"), 64);
    assert_eq!(n(&data, "height"), 64);
    assert_golden(&golden_store(), "p3_gray_primitives", &image);
}

#[test]
fn p3_spritesheet_and_sessions_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("duration_ms", 100.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    let frame1 = s(&created, "frame_id").to_string();

    // Frame 1: direct primitives.
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 6.into()),
                    ("height", 6.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#3B5DC9")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame1.clone().into()),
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
            ("color", color("#FFCD75")),
        ]),
        &ui_p,
    ));

    // Frame 2 via duplicate_frame, then interactive rectangle + line sessions.
    let dup = assert_ok(&call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame1.clone().into())])),
            ("mode", "copy".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let frame2 = s(&dup, "frame_id").to_string();
    run_session(
        &mut t.app,
        &doc,
        "rectangle",
        obj(vec![
            ("color", color("#EF7D57")),
            ("frame_id", frame2.clone().into()),
        ]),
        &[(1, 1), (6, 6)],
        &ui_p,
    );
    run_session(
        &mut t.app,
        &doc,
        "line",
        obj(vec![
            ("color", color("#FFFFFF")),
            ("width", 2.into()),
            ("frame_id", frame2.clone().into()),
        ]),
        &[(0, 7), (7, 0)],
        &ui_p,
    );

    // Frame 3 via interactive pencil stroke on an empty frame.
    let frame3 = assert_ok(&call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 2.into()),
            ("duration_ms", 150.into()),
        ]),
        &ui_p,
    ))
    .get("frame_id")
    .and_then(JsonValue::as_str)
    .unwrap()
    .to_string();
    // Create a fresh transaction context default active frame is first; pass explicit frame_id via begin params.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "pencil".into()),
            ("frame_id", frame3.clone().into()),
            ("color", color("#38B764")),
        ]),
        &ui_p,
    ))
    .clone();
    let session = s(&begin, "session_id").to_string();
    for (kind, x, y) in [
        ("down", 1, 1),
        ("move", 2, 2),
        ("move", 3, 2),
        ("move", 4, 3),
        ("move", 5, 4),
        ("up", 5, 4),
    ] {
        assert_ok(&call(
            &mut t.app,
            "tool_pointer",
            obj(vec![
                ("session_id", session.clone().into()),
                ("kind", kind.into()),
                ("x", x.into()),
                ("y", y.into()),
            ]),
            &ui_p,
        ));
    }
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        &ui_p,
    ));
    run_session(
        &mut t.app,
        &doc,
        "eraser",
        obj(vec![("frame_id", frame3.clone().into()), ("opacity", 160.into())]),
        &[(2, 2), (3, 3)],
        &ui_p,
    );

    assert_ok(&call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "run".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 2.into()),
            ("direction", "ping_pong".into()),
        ]),
        &ui_p,
    ));
    let _ = frame2;

    let (data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "spritesheet".into()),
            (
                "sheet",
                obj(vec![
                    ("type", "horizontal".into()),
                    ("inner_padding", 1.into()),
                    ("border_padding", 1.into()),
                    ("frame_indices", JsonValue::array([0.into(), 1.into(), 2.into()])),
                ]),
            ),
            ("scale", 3.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!(n(&data, "width"), 3 * (2 + 3 * 8 + 2));
    assert_eq!(n(&data, "height"), 3 * (2 + 8));
    assert_golden(&golden_store(), "p3_spritesheet_frames", &image);
}

#[test]
fn p3_rgba_sessions_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 16.into()),
            ("height", 16.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();

    run_session(
        &mut t.app,
        &doc,
        "pencil",
        obj(vec![("color", color("#FF004D"))]),
        &[(2, 2), (3, 2), (4, 3), (5, 3), (6, 4), (7, 4)],
        &ui_p,
    );
    run_session(
        &mut t.app,
        &doc,
        "filled_rectangle",
        obj(vec![("color", color("#00E436"))]),
        &[(9, 2), (13, 6)],
        &ui_p,
    );
    run_session(
        &mut t.app,
        &doc,
        "filled_ellipse",
        obj(vec![("color", color("#29ADFF"))]),
        &[(3, 8), (8, 13)],
        &ui_p,
    );
    run_session(
        &mut t.app,
        &doc,
        "line",
        obj(vec![("color", color("#FFEC27")), ("width", 2.into())]),
        &[(0, 15), (15, 0)],
        &ui_p,
    );
    // Selection gesture + move pixels session.
    let sel_begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "selection".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let sel = s(&sel_begin, "session_id").to_string();
    for (kind, x, y) in [("down", 9, 2), ("move", 13, 6), ("up", 13, 6)] {
        assert_ok(&call(
            &mut t.app,
            "tool_pointer",
            obj(vec![
                ("session_id", sel.clone().into()),
                ("kind", kind.into()),
                ("x", x.into()),
                ("y", y.into()),
            ]),
            &ui_p,
        ));
    }
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", sel.into())]),
        &ui_p,
    ));
    let move_begin = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "move".into()),
            ("mode", "pixels".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let mv = s(&move_begin, "session_id").to_string();
    for (kind, x, y) in [("down", 11, 4), ("move", 9, 8), ("up", 9, 8)] {
        assert_ok(&call(
            &mut t.app,
            "tool_pointer",
            obj(vec![
                ("session_id", mv.clone().into()),
                ("kind", kind.into()),
                ("x", x.into()),
                ("y", y.into()),
            ]),
            &ui_p,
        ));
    }
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", mv.into())]),
        &ui_p,
    ));
    run_session(
        &mut t.app,
        &doc,
        "paint_bucket",
        obj(vec![
            ("color", color("#7E2553")),
            ("tolerance", 0.into()),
            ("clip_to_selection", false.into()),
        ]),
        &[(15, 15)],
        &ui_p,
    );

    let (data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("scale", 4.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!(n(&data, "width"), 64);
    assert_eq!(n(&data, "height"), 64);
    assert_golden(&golden_store(), "p3_rgba_sessions", &image);
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    app: &mut PixoraApp,
    doc: &str,
    tool: &str,
    params: JsonValue,
    points: &[(i64, i64)],
    principal: &Principal,
) {
    let mut begin_params = obj(vec![("document_id", doc.into()), ("tool_id", tool.into())]);
    if let Some(obj) = params.as_object() {
        for (key, value) in obj {
            begin_params.insert(key.clone(), value.clone());
        }
    }
    let begin = assert_ok(&call(app, "begin_tool_session", begin_params, principal)).clone();
    let session = s(&begin, "session_id").to_string();
    for (index, &(x, y)) in points.iter().enumerate() {
        let kind = if index == 0 {
            "down"
        } else if index + 1 == points.len() {
            "up"
        } else {
            "move"
        };
        assert_ok(&call(
            app,
            "tool_pointer",
            obj(vec![
                ("session_id", session.clone().into()),
                ("kind", kind.into()),
                ("x", x.into()),
                ("y", y.into()),
            ]),
            principal,
        ));
    }
    if points.len() == 1 {
        assert_ok(&call(
            app,
            "tool_pointer",
            obj(vec![
                ("session_id", session.clone().into()),
                ("kind", "up".into()),
                ("x", points[0].0.into()),
                ("y", points[0].1.into()),
            ]),
            principal,
        ));
    }
    assert_ok(&call(
        app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        principal,
    ));
}
