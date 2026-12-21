//! Post-1.0 authoring extensions: batch pixel painting, PNG import into an
//! existing cel, transforms/copy/recolor/duplicate_layer and staging-budget
//! collapsing for repeated edits of the same cel.

mod common;

use std::sync::Arc;

use common::*;
use pixora_app::{encode_png_rgba, PixoraApp};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

fn pixel_hex(app: &mut PixoraApp, doc: &str, x: i64, y: i64) -> String {
    let result = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    );
    let data = assert_ok(&result);
    if b(data, "pixel.empty") {
        "#00000000".to_string()
    } else {
        s(data, "pixel.color.hex").to_string()
    }
}

fn custom_app(max_plan_operations: u32, max_staging_bytes: u64, max_commands: u32) -> PixoraApp {
    let mut policy = Policy::for_tests();
    policy.limits.max_plan_operations = max_plan_operations;
    policy.transactions.max_staging_bytes = max_staging_bytes;
    policy.transactions.max_staging_commands = max_commands;
    let clock = Arc::new(VirtualClock::new(1_700_000_000_000));
    let ids = Arc::new(DeterministicIdGenerator::new());
    PixoraApp::with_ports(policy, clock, ids)
}

#[test]
fn draw_pixels_batch_paints_pixels_and_runs_in_one_change() {
    let mut app = custom_app(64, 1 << 20, 256);
    let (doc, layer, _frame) = create_rgba(&mut app, 8, 8);
    let result = call(
        &mut app,
        "draw_pixels",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.into()),
            (
                "runs",
                JsonValue::array([obj(vec![
                    ("y", 1.into()),
                    ("x0", 1.into()),
                    ("x1", 5.into()),
                    ("color", "#FF0000".into()),
                ])]),
            ),
            (
                "pixels",
                JsonValue::array([obj(vec![
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("color", color("#00FF00")),
                ])]),
            ),
        ]),
        &ui(),
    );
    let data = assert_ok(&result).clone();
    assert_eq!(n(&data, "changed.pixels_changed"), 5);
    assert_eq!(n(&data, "pixels_applied"), 5);
    assert!(!b(&data, "no_change"));
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 4, 1), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 5, 1), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#00FF00");

    // Undo removes the whole batch in one step.
    let undone = call(
        &mut app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    assert_ok(&undone);
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#00000000");
}

#[test]
fn repeated_draw_ops_in_one_plan_collapse_staging_cost() {
    // 128x128 RGBA = 64 KiB per buffer. Without pixel-session collapsing, 50
    // rectangle ops would charge ~100 KiB each (>1 MiB total) and exceed the
    // budget; one collapsed session keeps the staging cost near one buffer.
    let mut app = custom_app(2000, 1 << 20, 2000);
    let (doc, layer, frame) = create_rgba(&mut app, 128, 128);
    let mut ops = Vec::new();
    for index in 0..50 {
        ops.push(obj(vec![
            ("op", "draw_rectangle".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("frame_id", frame.clone().into()),
                    (
                        "rect",
                        obj(vec![
                            ("x", index.into()),
                            ("y", 0.into()),
                            ("width", 1.into()),
                            ("height", 1.into()),
                        ]),
                    ),
                    ("filled", true.into()),
                    ("color", color("#ABCDEF")),
                ]),
            ),
        ]));
    }
    let plan = call(
        &mut app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "collapsed staging".into()),
            ("operations", JsonValue::array(ops)),
        ]),
        &ui(),
    );
    let data = assert_ok(&plan).clone();
    assert_eq!(n(&data, "completed"), 50);
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#ABCDEF");
    assert_eq!(pixel_hex(&mut app, &doc, 49, 0), "#ABCDEF");
    assert_eq!(pixel_hex(&mut app, &doc, 50, 0), "#00000000");
    let undone = call(
        &mut app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    );
    assert_ok(&undone);
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 49, 0), "#00000000");
}

#[test]
fn transforms_recolor_copy_and_duplicate_layer_work() {
    let mut app = custom_app(64, 8 << 20, 512);
    let (doc, layer, frame) = create_rgba(&mut app, 4, 4);
    let seed = call(
        &mut app,
        "draw_pixels",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            (
                "pixels",
                JsonValue::array([obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("color", "#FF0000".into()),
                ])]),
            ),
        ]),
        &ui(),
    );
    assert_ok(&seed);

    let flip = call(
        &mut app,
        "flip_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("axis", "horizontal".into()),
        ]),
        &ui(),
    );
    assert_ok(&flip);
    assert_eq!(pixel_hex(&mut app, &doc, 3, 0), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#00000000");

    let rotate = call(
        &mut app,
        "rotate_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("angle", 90.into()),
        ]),
        &ui(),
    );
    assert_ok(&rotate);
    // (3,0) rotated 90° CW on 4x4 goes to (3,3).
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#FF0000");

    let recolor = call(
        &mut app,
        "replace_color",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("from", "#FF0000".into()),
            ("to", "#00FF00".into()),
        ]),
        &ui(),
    );
    let recolor_data = assert_ok(&recolor).clone();
    assert_eq!(n(&recolor_data, "replaced_pixels"), 1);
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#00FF00");

    let copy = call(
        &mut app,
        "copy_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
            ("dest_x", 0.into()),
            ("dest_y", 0.into()),
        ]),
        &ui(),
    );
    let copy_data = assert_ok(&copy).clone();
    assert_eq!(n(&copy_data, "pixels_copied"), 1);
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#00FF00");

    let duplicate = call(
        &mut app,
        "duplicate_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("name", "Copy Layer".into()),
        ]),
        &ui(),
    );
    let dup_data = assert_ok(&duplicate).clone();
    let copy_layer = s(&dup_data, "layer_id").to_string();
    assert_eq!(s(&dup_data, "name"), "Copy Layer");
    assert_eq!(n(&dup_data, "cel_count"), 1);
    let copied_layer_pixel = call(
        &mut app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", copy_layer.into()),
            ("frame_id", frame.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
        ]),
        &ui(),
    );
    assert_eq!(s(assert_ok(&copied_layer_pixel), "pixel.color.hex"), "#00FF00");

    let flip_frame = call(
        &mut app,
        "flip_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame.into()),
            ("axis", "vertical".into()),
        ]),
        &ui(),
    );
    assert_ok(&flip_frame);
    assert_eq!(pixel_hex(&mut app, &doc, 0, 3), "#00FF00");
}

#[test]
fn import_png_replaces_or_overlays_existing_cel() {
    let ws = TempWorkspace::new("p11-import-image");
    let png = encode_png_rgba(
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, // row 0: red, green
            0, 0, 255, 255, 0, 0, 0, 0, // row 1: blue, transparent
        ],
    );
    std::fs::write(ws.path("patch.png"), &png).expect("write png fixture");
    let mut app = custom_app(64, 8 << 20, 512);
    app.set_workspace_root(ws.root()).expect("workspace root");
    let (doc, layer, frame) = create_rgba(&mut app, 4, 4);

    let overlay = call(
        &mut app,
        "import_image",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("path", "patch.png".into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("mode", "overlay".into()),
        ]),
        &ui(),
    );
    assert_ok(&overlay);
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 1), "#00FF00");
    assert_eq!(pixel_hex(&mut app, &doc, 1, 2), "#0000FF");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 2), "#00000000");

    let replace = call(
        &mut app,
        "import_image",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.into()),
            ("path", "patch.png".into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("mode", "replace".into()),
        ]),
        &ui(),
    );
    let replace_data = assert_ok(&replace).clone();
    assert_eq!(s(&replace_data, "path"), "patch.png");
    assert_eq!(n(&replace_data, "width"), 2);
    assert_eq!(n(&replace_data, "height"), 2);
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 0), "#00000000");

    // Non-PNG files fail with a clear unsupported-format error.
    std::fs::write(ws.path("photo.jpg"), [0xFF, 0xD8, 0xFF, 0xE0]).expect("write jpeg stub");
    let jpeg = call(
        &mut app,
        "import_image",
        obj(vec![
            ("document_id", doc.into()),
            ("layer_id", layer.into()),
            ("path", "photo.jpg".into()),
        ]),
        &ui(),
    );
    assert_err(&jpeg, "FORMAT_UNSUPPORTED");

    // Workspace-relative path jail is enforced.
    let escape = call(
        &mut app,
        "import_image",
        obj(vec![
            ("document_id", "active".into()),
            ("path", "../outside.png".into()),
        ]),
        &ui(),
    );
    assert_err(&escape, "PATH_NOT_ALLOWED");
}

#[test]
fn transform_ops_are_available_inside_apply_operations() {
    let mut app = custom_app(64, 8 << 20, 512);
    let (doc, layer, _frame) = create_rgba(&mut app, 2, 2);
    let result = call(
        &mut app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixels".into()),
                        (
                            "params",
                            obj(vec![
                                ("layer_id", layer.clone().into()),
                                (
                                    "pixels",
                                    JsonValue::array([obj(vec![
                                        ("x", 0.into()),
                                        ("y", 0.into()),
                                        ("color", "#FF0000".into()),
                                    ])]),
                                ),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "flip_layer".into()),
                        (
                            "params",
                            obj(vec![
                                ("layer_id", layer.clone().into()),
                                ("axis", "horizontal".into()),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui(),
    );
    assert_ok(&result);
    assert_eq!(pixel_hex(&mut app, &doc, 1, 0), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 0, 0), "#00000000");
}
