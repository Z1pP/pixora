//! P8 golden screenshots for Canvas View (CPU compositor + overlays + AI staged).
//! Goldens live in `tests/goldens/p8_*.png` and are auto-created on first run.

mod common;

use std::path::PathBuf;

use common::*;
use pixora_app::JsonValue;
use pixora_testkit::{GoldenStatus, GoldenStore, RgbaImage};

fn golden_store() -> GoldenStore {
    GoldenStore::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("goldens"),
    )
}

fn assert_golden(name: &str, image: &RgbaImage) {
    let store = golden_store();
    let report = store.compare(name, image).expect("golden compare");
    assert!(
        matches!(
            report.status,
            GoldenStatus::Matched | GoldenStatus::Created | GoldenStatus::Updated
        ),
        "unexpected golden status for {name}: {:?}",
        report.status
    );
    assert!(report.path.exists());
    // Immediately re-compare: an image that was just created must be deterministic.
    if matches!(report.status, GoldenStatus::Created) {
        let second = store.compare(name, image).expect("golden re-compare");
        assert!(
            matches!(second.status, GoldenStatus::Matched),
            "golden {name} not deterministic after creation: {:?}",
            second.status
        );
    }
}

fn canvas_png(result: &JsonValue) -> RgbaImage {
    let bytes = pixora_app::base64_decode(s(result, "frame_png_base64")).expect("base64 PNG");
    RgbaImage::decode_png(&bytes).expect("PNG decode")
}

fn fill(ui: &mut pixora_desktop::DesktopApp, doc: &str, x: i64, y: i64, w: i64, h: i64, hex: &str) {
    ui.api(
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.into()),
            (
                "rect",
                obj(vec![
                    ("x", x.into()),
                    ("y", y.into()),
                    ("width", w.into()),
                    ("height", h.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", obj(vec![("hex", hex.into())])),
        ]),
    )
    .expect("fill rectangle");
}

fn draw_scene(ui: &mut pixora_desktop::DesktopApp, doc: &str, size: i64) {
    // Simple deterministic pixel-art knight on a night background.
    fill(ui, doc, 0, 0, size, size, "#1A1C2C");
    fill(ui, doc, 3, 3, size - 6, 2, "#3B5DC9");
    fill(ui, doc, 5, 7, size - 10, size - 12, "#41A6F6");
    fill(ui, doc, 5, size - 7, size - 10, 3, "#29366F");
    fill(ui, doc, 7, 9, 2, 2, "#FFFFFF");
    fill(ui, doc, size - 9, 9, 2, 2, "#FFFFFF");
    fill(ui, doc, 9, 14, size - 18, 2, "#F4F4F4");
    fill(ui, doc, 10, 16, 2, 3, "#EF7D57");
    fill(ui, doc, size - 12, 16, 2, 3, "#EF7D57");
}

fn golden_view_params(doc: &str, zoom: f64, viewport: i64) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        ("zoom", JsonValue::Float(zoom)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", viewport.into()),
        ("viewport_height", viewport.into()),
    ])
}

#[test]
fn canvas_scene_golden() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 32, 32, "rgba");
    draw_scene(&mut t.ui, &doc, 32);
    t.ui.poll().expect("poll scene");
    let result =
        t.ui.render_canvas(&golden_view_params(&doc, 8.0, 256))
            .expect("render scene");
    assert_eq!(n(&result, "tiles"), 1);
    assert_eq!(s(&result, "scene_token"), s(&result, "render_token"));
    let image = canvas_png(&result);
    assert_eq!((image.width(), image.height()), (256, 256));
    // Nearest neighbor: canvas pixel (0,0) #1A1C2C fills an 8x8 block.
    assert_eq!(image.get_pixel(0, 0), Some([0x1A, 0x1C, 0x2C, 255]));
    assert_eq!(image.get_pixel(7, 7), Some([0x1A, 0x1C, 0x2C, 255]));
    assert_eq!(image.get_pixel(8, 8), Some([0x1A, 0x1C, 0x2C, 255]));
    // Knight body #41A6F6 at canvas (6,8) -> screen (48..56, 64..72).
    assert_eq!(image.get_pixel(48, 64), Some([0x41, 0xA6, 0xF6, 255]));
    assert_golden("p8_canvas_scene", &image);
}

#[test]
fn canvas_overlays_golden() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    draw_scene(&mut t.ui, &doc, 24);
    t.ui.poll().expect("poll scene");
    // Selection rectangle (3,3) 7x7 via API.
    t.ui.api(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("width", 7.into()),
                    ("height", 7.into()),
                ]),
            ),
        ]),
    )
    .expect("selection");
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(8.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 192.into()),
                    ("viewport_height", 192.into()),
                ]),
            ),
        ]),
    )
    .expect("view update");
    t.ui.poll().expect("poll selection");
    // Start an interactive rectangle gesture (kept active while rendering).
    t.ui.set_active_document(&doc).expect("activate");
    t.ui.select_tool("rectangle").expect("tool");
    t.ui.pointer_down(&doc, 16.0, 16.0, &JsonValue::empty_object())
        .expect("down");
    t.ui.pointer_move(&doc, 72.0, 56.0, &JsonValue::empty_object())
        .expect("move");
    let result =
        t.ui.render_canvas(&obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(8.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 192.into()),
            ("viewport_height", 192.into()),
            ("grid_visible", true.into()),
        ]))
        .expect("render overlays");
    assert_eq!(n(&result, "selection_bounds.x"), 3);
    assert_eq!(n(&result, "selection_bounds.width"), 7);
    assert_eq!(n(&result, "tool_preview_bounds.x"), 2);
    assert_eq!(n(&result, "tool_preview_bounds.y"), 2);
    assert_eq!(n(&result, "tool_preview_bounds.width"), 8);
    assert_eq!(n(&result, "tool_preview_bounds.height"), 6);
    let image = canvas_png(&result);
    assert_eq!((image.width(), image.height()), (192, 192));
    assert_golden("p8_canvas_overlays", &image);
    t.ui.pointer_cancel(&doc).expect("cancel gesture");
}

#[test]
fn canvas_ai_staged_golden() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    draw_scene(&mut t.ui, &doc, 24);
    t.ui.poll().expect("poll scene");
    // Reset view before the agent attaches the transaction preview.
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(8.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 192.into()),
                    ("viewport_height", 192.into()),
                ]),
            ),
        ]),
    )
    .expect("view update");
    let begin = agent_call(
        &mut t.ui,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "golden staged edit".into()),
        ]),
    );
    let tx = s(&begin, "transaction_id").to_string();
    agent_call(
        &mut t.ui,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 15.into()),
                    ("y", 15.into()),
                    ("width", 7.into()),
                    ("height", 5.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", obj(vec![("hex", "#F4D35E".into())])),
        ]),
    );
    t.ui.poll().expect("poll staged");
    let result =
        t.ui.render_canvas(&obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(8.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 192.into()),
            ("viewport_height", 192.into()),
            ("staged_preview", true.into()),
        ]))
        .expect("render staged");
    assert!(b(&result, "staged"));
    let image = canvas_png(&result);
    assert_eq!((image.width(), image.height()), (192, 192));
    // Staged yellow rectangle at canvas (16,16) -> screen (128,128).
    assert_eq!(image.get_pixel(128, 128), Some([0xF4, 0xD3, 0x5E, 255]));
    // Magenta staged border at canvas edge.
    let edge = image.get_pixel(0, 0).unwrap();
    assert!(
        edge[0] > 200 && edge[2] > 150 && edge[1] < 120,
        "staged edge {edge:?}"
    );
    assert_golden("p8_canvas_ai_staged", &image);
    // Rollback so the golden scene only exists in the staged overlay.
    agent_call(
        &mut t.ui,
        "rollback_transaction",
        obj(vec![("transaction_id", tx.into())]),
    );
}
