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

fn rect(x: i64, y: i64, width: i64, height: i64) -> JsonValue {
    obj(vec![
        ("x", x.into()),
        ("y", y.into()),
        ("width", width.into()),
        ("height", height.into()),
    ])
}

#[test]
fn outline_region_paints_exact_outer_contour_without_overwriting() {
    let mut app = custom_app(64, 8 << 20, 512);
    let (doc, layer, frame) = create_rgba(&mut app, 8, 8);
    assert_ok(&call(
        &mut app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("rect", rect(2, 2, 2, 2)),
            ("filled", true.into()),
            ("color", color("#FF0000")),
        ]),
        &ui(),
    ));
    // Existing neighboring pixel must be preserved by outline_region.
    assert_ok(&call(
        &mut app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 2.into()),
            ("color", color("#00FF00")),
        ]),
        &ui(),
    ));

    let outline = call(
        &mut app,
        "outline_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("color", color("#000000")),
            ("thickness", 1.into()),
            ("connectivity", 4.into()),
        ]),
        &ui(),
    );
    let outline_data = assert_ok(&outline).clone();
    assert_eq!(n(&outline_data, "changed.pixels_changed"), 9);
    assert!(!b(&outline_data, "no_change"));
    assert_eq!(pixel_hex(&mut app, &doc, 2, 2), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 1, 2), "#00FF00");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 1), "#000000");
    assert_eq!(pixel_hex(&mut app, &doc, 3, 1), "#000000");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 4), "#000000");
    assert_eq!(pixel_hex(&mut app, &doc, 4, 3), "#000000");
    // The existing green pixel joins the silhouette; its outer neighbors are outlined.
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#000000");
    assert_eq!(pixel_hex(&mut app, &doc, 0, 2), "#000000");
    // 4-connectivity does not fill diagonal corners of the 2x2 block.
    assert_eq!(pixel_hex(&mut app, &doc, 4, 1), "#00000000");

    // 8-connectivity includes corners; a second call with thickness=2 adds the
    // next ring and is also usable inside an apply_operations plan.
    let (doc2, layer2, frame2) = create_rgba(&mut app, 5, 5);
    let plan = call(
        &mut app,
        "apply_operations",
        obj(vec![
            ("document_id", doc2.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("layer_id", layer2.clone().into()),
                                ("frame_id", frame2.clone().into()),
                                ("x", 2.into()),
                                ("y", 2.into()),
                                ("color", color("#FF0000")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "outline_region".into()),
                        (
                            "params",
                            obj(vec![
                                ("layer_id", layer2.clone().into()),
                                ("frame_id", frame2.clone().into()),
                                ("color", color("#000000")),
                                ("thickness", 1.into()),
                                ("connectivity", 8.into()),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        &ui(),
    );
    assert_ok(&plan);
    assert_eq!(pixel_hex(&mut app, &doc2, 2, 2), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc2, 1, 1), "#000000");
    assert_eq!(pixel_hex(&mut app, &doc2, 3, 3), "#000000");
    let second_ring = call(
        &mut app,
        "outline_region",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("layer_id", layer2.into()),
            ("frame_id", frame2.into()),
            ("color", color("#0000FF")),
            ("thickness", 2.into()),
            ("connectivity", 8.into()),
        ]),
        &ui(),
    );
    let second_data = assert_ok(&second_ring).clone();
    assert_eq!(n(&second_data, "changed.pixels_changed"), 16);
    assert_eq!(pixel_hex(&mut app, &doc2, 0, 0), "#0000FF");
    assert_eq!(pixel_hex(&mut app, &doc2, 4, 4), "#0000FF");
}

#[test]
fn transform_region_moves_copies_flips_and_copies_between_frames() {
    let mut app = custom_app(64, 8 << 20, 512);
    let (doc, layer, frame) = create_rgba(&mut app, 8, 8);
    let mut pattern = |doc: &str, layer: &str, frame: &str| {
        call(
            &mut app,
            "draw_pixels",
            obj(vec![
                ("document_id", doc.into()),
                ("layer_id", layer.into()),
                ("frame_id", frame.into()),
                (
                    "pixels",
                    JsonValue::array([
                        obj(vec![
                            ("x", 1.into()),
                            ("y", 1.into()),
                            ("color", "#FF0000".into()),
                        ]),
                        obj(vec![
                            ("x", 2.into()),
                            ("y", 1.into()),
                            ("color", "#00FF00".into()),
                        ]),
                        obj(vec![
                            ("x", 1.into()),
                            ("y", 2.into()),
                            ("color", "#0000FF".into()),
                        ]),
                        obj(vec![
                            ("x", 2.into()),
                            ("y", 2.into()),
                            ("color", "#FFFF00".into()),
                        ]),
                    ]),
                ),
            ]),
            &ui(),
        )
    };
    // Move a 2x2 region by (+2,+2), erasing the source.
    assert_ok(&pattern(&doc, &layer, &frame));
    let moved = call(
        &mut app,
        "transform_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("rect", rect(1, 1, 2, 2)),
            ("dx", 2.into()),
            ("dy", 2.into()),
            ("erase_source", true.into()),
        ]),
        &ui(),
    );
    let moved_data = assert_ok(&moved).clone();
    assert_eq!(n(&moved_data, "pixels_transformed"), 4);
    assert!(!b(&moved_data, "no_change"));
    assert!(moved_data.get("source_changed").is_some_and(JsonValue::is_null));
    assert_eq!(pixel_hex(&mut app, &doc, 1, 1), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 2, 2), "#00000000");
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 4, 3), "#00FF00");
    assert_eq!(pixel_hex(&mut app, &doc, 3, 4), "#0000FF");
    assert_eq!(pixel_hex(&mut app, &doc, 4, 4), "#FFFF00");

    // Copy with horizontal flip: source stays intact, destination is mirrored.
    let flipped = call(
        &mut app,
        "transform_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("rect", rect(3, 3, 2, 2)),
            ("dx", 2.into()),
            ("dy", 0.into()),
            ("flip_horizontal", true.into()),
        ]),
        &ui(),
    );
    assert_ok(&flipped);
    assert_eq!(pixel_hex(&mut app, &doc, 3, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 5, 3), "#00FF00");
    assert_eq!(pixel_hex(&mut app, &doc, 6, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc, 6, 4), "#0000FF");

    // Rotate a 2x2 region 90 degrees clockwise in place.
    let (doc2, layer2, frame2) = create_rgba(&mut app, 4, 4);
    assert_ok(&call(
        &mut app,
        "draw_pixels",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "pixels",
                JsonValue::array([
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 1.into()),
                        ("color", "#FF0000".into()),
                    ]),
                    obj(vec![
                        ("x", 2.into()),
                        ("y", 1.into()),
                        ("color", "#00FF00".into()),
                    ]),
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 2.into()),
                        ("color", "#0000FF".into()),
                    ]),
                ]),
            ),
        ]),
        &ui(),
    ));
    let rotated = call(
        &mut app,
        "transform_region",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", frame2.clone().into()),
            ("rect", rect(1, 1, 2, 2)),
            ("angle", 90.into()),
            ("erase_source", true.into()),
        ]),
        &ui(),
    );
    assert_ok(&rotated);
    assert_eq!(pixel_hex(&mut app, &doc2, 1, 1), "#0000FF");
    assert_eq!(pixel_hex(&mut app, &doc2, 2, 1), "#FF0000");
    assert_eq!(pixel_hex(&mut app, &doc2, 2, 2), "#00FF00");
    assert_eq!(pixel_hex(&mut app, &doc2, 1, 2), "#00000000");

    // Copy the region to a duplicated frame; the source frame stays unchanged.
    let (doc3, layer3, frame3) = create_rgba(&mut app, 4, 4);
    assert_ok(&call(
        &mut app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("layer_id", layer3.clone().into()),
            ("frame_id", frame3.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui(),
    ));
    let duplicated = call(
        &mut app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame3.clone().into())])),
            ("mode", "copy".into()),
        ]),
        &ui(),
    );
    let dup_data = assert_ok(&duplicated).clone();
    let frame4 = s(&dup_data, "frame_id").to_string();
    let copied = call(
        &mut app,
        "transform_region",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("layer_id", layer3.clone().into()),
            ("frame_id", frame3.clone().into()),
            ("dest_frame_id", frame4.clone().into()),
            ("rect", rect(1, 1, 1, 1)),
            ("dx", 2.into()),
            ("dy", 1.into()),
        ]),
        &ui(),
    );
    assert_ok(&copied);
    assert_eq!(pixel_hex(&mut app, &doc3, 1, 1), "#FF0000");
    let frame4_pixel = call(
        &mut app,
        "get_pixel",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("layer_id", layer3.into()),
            ("frame_id", frame4.into()),
            ("x", 3.into()),
            ("y", 2.into()),
        ]),
        &ui(),
    );
    assert_eq!(s(assert_ok(&frame4_pixel), "pixel.color.hex"), "#FF0000");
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
