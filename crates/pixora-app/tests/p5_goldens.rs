//! P5 golden tests: full interactive tool matrix in RGBA / Indexed /
//! Grayscale and onion-skin previews (`tests/goldens/p5_*.png`).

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

fn run_events(
    app: &mut PixoraApp,
    doc: &str,
    tool: &str,
    params: JsonValue,
    events: &[(&str, i64, i64)],
    principal: &Principal,
) -> JsonValue {
    let mut begin_params = obj(vec![("document_id", doc.into()), ("tool_id", tool.into())]);
    if let Some(map) = params.as_object() {
        for (key, value) in map {
            begin_params.insert(key.clone(), value.clone());
        }
    }
    let begin_res = call(app, "begin_tool_session", begin_params, principal);
    let begin = assert_ok(&begin_res).clone();
    let session = s(&begin, "session_id").to_string();
    for &(kind, x, y) in events {
        let response = call(
            app,
            "tool_pointer",
            obj(vec![
                ("session_id", session.clone().into()),
                ("kind", kind.into()),
                ("x", x.into()),
                ("y", y.into()),
            ]),
            principal,
        );
        assert_ok(&response);
    }
    let end_res = call(
        app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        principal,
    );
    assert_ok(&end_res).clone()
}

fn create_indexed_doc(app: &mut PixoraApp) -> String {
    let response = call(
        app,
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
                            color("#1D2B53"),
                            color("#7E2553"),
                            color("#008751"),
                            color("#AB5236"),
                            color("#5F574F"),
                            color("#C2C3C7"),
                            color("#FFF1E8"),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                    ("name", "P5Golden".into()),
                ]),
            ),
        ]),
        &ui(),
    );
    let data = assert_ok(&response);
    s(data, "document_id").to_string()
}

#[test]
fn p5_rgba_interactive_tools_golden() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 32.into()),
            ("height", 32.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();

    // Pencil freehand with a circle brush.
    run_events(
        &mut t.app,
        &doc,
        "pencil",
        obj(vec![
            ("color", color("#FF004D")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
        ]),
        &[
            ("down", 2, 2),
            ("move", 3, 3),
            ("move", 4, 3),
            ("move", 5, 4),
            ("move", 6, 4),
            ("up", 6, 4),
        ],
        &ui_p,
    );
    // Single-point square brush stamp.
    run_events(
        &mut t.app,
        &doc,
        "pencil",
        obj(vec![
            ("color", color("#FFA300")),
            ("brush", obj(vec![("size", 3.into()), ("shape", "square".into())])),
        ]),
        &[("down", 9, 3), ("up", 9, 3)],
        &ui_p,
    );
    // Angle-snapped line (horizontal snap from (12,10) to (12,8)).
    run_events(
        &mut t.app,
        &doc,
        "line",
        obj(vec![("color", color("#FFEC27")), ("angle_snap", true.into())]),
        &[("down", 2, 8), ("move", 12, 10), ("up", 12, 10)],
        &ui_p,
    );
    // Rectangle outline width 2.
    run_events(
        &mut t.app,
        &doc,
        "rectangle",
        obj(vec![("color", color("#00E436")), ("width", 2.into())]),
        &[("down", 2, 12), ("move", 12, 20), ("up", 12, 20)],
        &ui_p,
    );
    // Filled rectangle.
    run_events(
        &mut t.app,
        &doc,
        "filled_rectangle",
        obj(vec![("color", color("#29ADFF"))]),
        &[("down", 15, 2), ("move", 21, 7), ("up", 21, 7)],
        &ui_p,
    );
    // Ellipse outline.
    run_events(
        &mut t.app,
        &doc,
        "ellipse",
        obj(vec![("color", color("#7E2553"))]),
        &[("down", 15, 10), ("move", 24, 18), ("up", 24, 18)],
        &ui_p,
    );
    // Filled ellipse.
    run_events(
        &mut t.app,
        &doc,
        "filled_ellipse",
        obj(vec![("color", color("#AB5236"))]),
        &[("down", 25, 10), ("move", 30, 16), ("up", 30, 16)],
        &ui_p,
    );
    // Eraser stroke with partial opacity over the filled rectangle.
    run_events(
        &mut t.app,
        &doc,
        "eraser",
        obj(vec![
            ("brush", obj(vec![("size", 2.into()), ("shape", "square".into())])),
            ("opacity", 180.into()),
        ]),
        &[("down", 16, 4), ("move", 20, 4), ("up", 20, 4)],
        &ui_p,
    );
    // Paint bucket inside the rectangle outline.
    run_events(
        &mut t.app,
        &doc,
        "paint_bucket",
        obj(vec![("color", color("#008751"))]),
        &[("down", 4, 14), ("up", 4, 14)],
        &ui_p,
    );
    // Second layer with a cel moved through the Move tool (cel mode).
    let layer_res = call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Cel Move".into()),
        ]),
        &ui_p,
    );
    let layer_data = assert_ok(&layer_res).clone();
    let layer2 = s(&layer_data, "layer_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 24.into()),
                    ("width", 5.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FFF1E8")),
        ]),
        &ui_p,
    ));
    run_events(
        &mut t.app,
        &doc,
        "move",
        obj(vec![("layer_id", layer2.clone().into()), ("mode", "cel".into())]),
        &[("down", 4, 26), ("move", 7, 29), ("up", 7, 29)],
        &ui_p,
    );
    // Selection rectangle + Move tool (pixels mode) over a filled patch.
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 24.into()),
                    ("y", 22.into()),
                    ("width", 5.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF77A8")),
        ]),
        &ui_p,
    ));
    run_events(
        &mut t.app,
        &doc,
        "selection",
        obj(vec![]),
        &[("down", 24, 22), ("move", 28, 26), ("up", 28, 26)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &doc,
        "move",
        obj(vec![("mode", "pixels".into())]),
        &[("down", 25, 23), ("move", 26, 24), ("up", 26, 24)],
        &ui_p,
    );
    assert_ok(&call(
        &mut t.app,
        "clear_selection",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ));
    // Read-only interactive tools in the same document.
    run_events(
        &mut t.app,
        &doc,
        "eyedropper",
        obj(vec![]),
        &[("down", 4, 14), ("move", 4, 14), ("up", 4, 14)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &doc,
        "zoom",
        obj(vec![
            ("direction", "in".into()),
            ("factor", JsonValue::Float(2.0)),
        ]),
        &[("down", 16, 16), ("move", 18, 18), ("up", 18, 18)],
        &ui_p,
    );

    let (_data, image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.into()),
            ("target", "frame".into()),
            ("scale", 8.into()),
        ]),
        &ui_p,
    );
    // 256x256 exceeds the preview byte budget in the test policy, so the
    // preview is deterministically downscaled to 128x128.
    assert_eq!((image.width(), image.height()), (128, 128));
    assert_golden(&golden_store(), "p5_rgba_tools", &image);
}

#[test]
fn p5_indexed_and_gray_tools_golden() {
    let mut t = test_app();
    let ui_p = ui();

    let indexed_doc = create_indexed_doc(&mut t.app);
    run_events(
        &mut t.app,
        &indexed_doc,
        "pencil",
        obj(vec![("color", obj(vec![("palette_index", 7.into())]))]),
        &[
            ("down", 2, 2),
            ("move", 3, 3),
            ("move", 4, 3),
            ("move", 5, 4),
            ("up", 5, 4),
        ],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &indexed_doc,
        "line",
        obj(vec![
            ("color", obj(vec![("palette_index", 4.into())])),
            ("width", 2.into()),
        ]),
        &[("down", 2, 8), ("move", 13, 8), ("up", 13, 8)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &indexed_doc,
        "rectangle",
        obj(vec![("color", obj(vec![("palette_index", 2.into())]))]),
        &[("down", 8, 9), ("move", 13, 14), ("up", 13, 14)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &indexed_doc,
        "paint_bucket",
        obj(vec![("color", obj(vec![("palette_index", 5.into())]))]),
        &[("down", 10, 11), ("up", 10, 11)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &indexed_doc,
        "filled_ellipse",
        obj(vec![("color", obj(vec![("palette_index", 6.into())]))]),
        &[("down", 2, 10), ("move", 6, 14), ("up", 6, 14)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &indexed_doc,
        "eraser",
        obj(vec![]),
        &[("down", 5, 8), ("move", 8, 8), ("up", 8, 8)],
        &ui_p,
    );
    let (_idx_data, indexed_image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", indexed_doc.into()),
            ("target", "frame".into()),
            ("scale", 12.into()),
        ]),
        &ui_p,
    );
    assert_eq!((indexed_image.width(), indexed_image.height()), (192, 192));
    assert_golden(&golden_store(), "p5_indexed_tools", &indexed_image);

    // Grayscale document with opacity eraser over a checker background.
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
    let gray_doc = s(&created, "document_id").to_string();
    run_events(
        &mut t.app,
        &gray_doc,
        "pencil",
        obj(vec![("color", color("#FFFFFF"))]),
        &[
            ("down", 2, 2),
            ("move", 3, 3),
            ("move", 5, 3),
            ("move", 6, 4),
            ("up", 6, 4),
        ],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &gray_doc,
        "line",
        obj(vec![("color", color("#808080")), ("width", 2.into())]),
        &[("down", 2, 8), ("move", 13, 8), ("up", 13, 8)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &gray_doc,
        "filled_rectangle",
        obj(vec![("color", color("#404040"))]),
        &[("down", 9, 10), ("move", 13, 14), ("up", 13, 14)],
        &ui_p,
    );
    run_events(
        &mut t.app,
        &gray_doc,
        "eraser",
        obj(vec![
            ("opacity", 128.into()),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
        ]),
        &[("down", 10, 11), ("move", 12, 12), ("up", 12, 12)],
        &ui_p,
    );
    let (_gray_data, gray_image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", gray_doc.into()),
            ("target", "frame".into()),
            ("scale", 12.into()),
            ("background", "checker".into()),
        ]),
        &ui_p,
    );
    assert_eq!((gray_image.width(), gray_image.height()), (192, 192));
    assert_golden(&golden_store(), "p5_gray_tools", &gray_image);
}

#[test]
fn p5_onion_skin_goldens() {
    let mut t = test_app();
    let ui_p = ui();
    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 24.into()),
            ("height", 24.into()),
            ("color_mode", "rgba".into()),
            ("duration_ms", 100.into()),
        ]),
        &ui_p,
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();
    let f1 = s(&created, "frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 4.into()),
                    ("y", 6.into()),
                    ("width", 5.into()),
                    ("height", 8.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF004D")),
        ]),
        &ui_p,
    ));
    let f2_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 100.into()),
        ]),
        &ui_p,
    );
    let f2_data = assert_ok(&f2_res).clone();
    let f2 = s(&f2_data, "frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 9.into()),
                    ("y", 8.into()),
                    ("width", 7.into()),
                    ("height", 7.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#00E436")),
        ]),
        &ui_p,
    ));
    let f3_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 2.into()),
            ("duration_ms", 100.into()),
        ]),
        &ui_p,
    );
    let f3_data = assert_ok(&f3_res).clone();
    let f3 = s(&f3_data, "frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f3.into()),
            (
                "rect",
                obj(vec![
                    ("x", 14.into()),
                    ("y", 10.into()),
                    ("width", 6.into()),
                    ("height", 6.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#29ADFF")),
        ]),
        &ui_p,
    ));

    // Red/blue tint ghosts behind the current frame.
    let (_tint_data, tint_image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_id", f2.clone().into()),
            ("scale", 8.into()),
            (
                "onion_skin",
                obj(vec![
                    ("enabled", true.into()),
                    ("type", "red_blue_tint".into()),
                    ("position", "behind".into()),
                    ("prev_frames", 1.into()),
                    ("next_frames", 1.into()),
                    ("opacity_base", 96.into()),
                    ("opacity_step", 28.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_eq!((tint_image.width(), tint_image.height()), (192, 192));
    assert_golden(&golden_store(), "p5_onion_red_blue", &tint_image);

    // Merge ghosts in front of the current frame over a checker background.
    let (_merge_data, merge_image) = preview_image(
        &mut t.app,
        obj(vec![
            ("document_id", doc.into()),
            ("target", "frame".into()),
            ("frame_id", f2.into()),
            ("scale", 8.into()),
            ("background", "checker".into()),
            (
                "onion_skin",
                obj(vec![
                    ("enabled", true.into()),
                    ("type", "merge".into()),
                    ("position", "in_front".into()),
                    ("prev_frames", 1.into()),
                    ("next_frames", 1.into()),
                    ("opacity_base", 120.into()),
                    ("opacity_step", 40.into()),
                    ("loop_tag", false.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_eq!((merge_image.width(), merge_image.height()), (192, 192));
    assert_golden(&golden_store(), "p5_onion_merge_checker", &merge_image);
}
