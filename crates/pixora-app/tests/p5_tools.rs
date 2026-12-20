//! P5 tool engine tests: all 12 interactive tools through `ToolSession`,
//! brush/ink/opacity/modifiers, previews, parity with programmatic
//! primitives, RGBA/Indexed/Grayscale, error handling and rollback.

mod common;

use common::*;
use pixora_app::{PixoraApp, Principal};
use pixora_core::util::JsonValue;

fn pixel_at(
    app: &mut PixoraApp,
    doc: &str,
    layer: Option<&str>,
    frame: Option<&str>,
    x: i64,
    y: i64,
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
    let response = call(app, "get_pixel", params, &ui());
    let data = assert_ok(&response);
    data.get("pixel").cloned().unwrap_or(JsonValue::Null)
}

fn pixel_hex_at(
    app: &mut PixoraApp,
    doc: &str,
    layer: Option<&str>,
    frame: Option<&str>,
    x: i64,
    y: i64,
) -> String {
    let value = pixel_at(app, doc, layer, frame, x, y);
    if value.get("empty").and_then(JsonValue::as_bool) == Some(true) {
        "#00000000".to_string()
    } else {
        value
            .get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn pixel_hex(app: &mut PixoraApp, doc: &str, x: i64, y: i64) -> String {
    pixel_hex_at(app, doc, None, None, x, y)
}

fn pixel_alpha(app: &mut PixoraApp, doc: &str, x: i64, y: i64) -> i64 {
    pixel_at(app, doc, None, None, x, y)
        .get("alpha")
        .and_then(JsonValue::as_i64)
        .unwrap_or(0)
}

fn pixel_signature(value: &JsonValue) -> JsonValue {
    obj(vec![
        ("empty", value.get("empty").cloned().unwrap_or(JsonValue::Null)),
        ("alpha", value.get("alpha").cloned().unwrap_or(JsonValue::Null)),
        ("color", value.get("color").cloned().unwrap_or(JsonValue::Null)),
    ])
}

fn pixel_at_staged(app: &mut PixoraApp, doc: &str, tx: &str, x: i64, y: i64) -> JsonValue {
    let response = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("transaction_id", tx.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    );
    assert_ok(&response)
        .get("pixel")
        .cloned()
        .unwrap_or(JsonValue::Null)
}

fn pixel_hex_staged(app: &mut PixoraApp, doc: &str, tx: &str, x: i64, y: i64) -> String {
    let value = pixel_at_staged(app, doc, tx, x, y);
    if value.get("empty").and_then(JsonValue::as_bool) == Some(true) {
        "#00000000".to_string()
    } else {
        value
            .get("color")
            .and_then(|c| c.get("hex"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn assert_same_pixels(app: &mut PixoraApp, doc_a: &str, doc_b: &str, width: i64, height: i64) {
    for y in 0..height {
        for x in 0..width {
            let pa = pixel_signature(&pixel_at(app, doc_a, None, None, x, y));
            let pb = pixel_signature(&pixel_at(app, doc_b, None, None, x, y));
            assert_eq!(pa, pb, "pixel mismatch at ({x}, {y}): {pa:?} vs {pb:?}");
        }
    }
}

fn nonempty_count(app: &mut PixoraApp, doc: &str, width: i64, height: i64) -> usize {
    let mut count = 0;
    for y in 0..height {
        for x in 0..width {
            if pixel_hex(app, doc, x, y) != "#00000000" {
                count += 1;
            }
        }
    }
    count
}

fn begin(
    app: &mut PixoraApp,
    doc: &str,
    tool: &str,
    extra: Vec<(&str, JsonValue)>,
    principal: &Principal,
) -> (String, JsonValue) {
    let mut pairs = vec![("document_id", doc.into()), ("tool_id", tool.into())];
    pairs.extend(extra);
    let response = call(app, "begin_tool_session", obj(pairs), principal);
    let data = assert_ok(&response).clone();
    let session = s(&data, "session_id").to_string();
    (session, data)
}

fn pointer_flat(
    app: &mut PixoraApp,
    session: &str,
    kind: &str,
    x: i64,
    y: i64,
    principal: &Principal,
) -> JsonValue {
    call(
        app,
        "tool_pointer",
        obj(vec![
            ("session_id", session.into()),
            ("kind", kind.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        principal,
    )
}

fn pointer_nested(app: &mut PixoraApp, session: &str, event: JsonValue, principal: &Principal) -> JsonValue {
    call(
        app,
        "tool_pointer",
        obj(vec![("session_id", session.into()), ("event", event)]),
        principal,
    )
}

fn end_session(app: &mut PixoraApp, session: &str, principal: &Principal) -> JsonValue {
    call(
        app,
        "tool_end",
        obj(vec![("session_id", session.into())]),
        principal,
    )
}

fn cancel_session(app: &mut PixoraApp, session: &str, principal: &Principal) -> JsonValue {
    call(
        app,
        "tool_cancel",
        obj(vec![("session_id", session.into())]),
        principal,
    )
}

fn stroke_event(kind: &str, x: i64, y: i64) -> JsonValue {
    obj(vec![("type", kind.into()), ("x", x.into()), ("y", y.into())])
}

fn float_at(value: &JsonValue, path: &str) -> f64 {
    let mut current = value;
    for part in path.split('.') {
        current = current
            .get(part)
            .unwrap_or_else(|| panic!("missing {path} in {}", value.to_json_string()));
    }
    current
        .as_f64()
        .unwrap_or_else(|| panic!("{path} is not a number in {}", value.to_json_string()))
}

fn create_indexed(app: &mut PixoraApp) -> String {
    let response = call(
        app,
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
                    ("name", "ToolPalette".into()),
                ]),
            ),
        ]),
        &ui(),
    );
    let data = assert_ok(&response);
    s(data, "document_id").to_string()
}

fn create_grayscale(app: &mut PixoraApp) -> String {
    let response = call(
        app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "grayscale".into()),
        ]),
        &ui(),
    );
    let data = assert_ok(&response);
    s(data, "document_id").to_string()
}

#[test]
fn tool_pointer_stages_live_preview_and_resets_before_commit() {
    let mut t = test_app();
    let ui_p = ui();

    // Shape preview is rebuilt from the base on every move (old larger bounds vanish).
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 12, 12);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 12, 12);
    let (rect_session, rect_begin) = begin(
        &mut t.app,
        &doc_a,
        "rectangle",
        vec![
            ("color", color("#FF0000")),
            ("pointer", obj(vec![("x", 1.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    let rect_tx = s(&rect_begin, "transaction_id").to_string();
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_a, &rect_tx, 1, 1), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 1, 1), "#00000000");
    assert_ok(&pointer_flat(&mut t.app, &rect_session, "move", 5, 5, &ui_p));
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_a, &rect_tx, 5, 5), "#FF0000");
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_a, &rect_tx, 3, 3), "#00000000");
    // Shrinking the rectangle replaces the staged overlay instead of accumulating it.
    assert_ok(&pointer_flat(&mut t.app, &rect_session, "move", 3, 3, &ui_p));
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_a, &rect_tx, 5, 5), "#00000000");
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_a, &rect_tx, 3, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 3, 3), "#00000000");
    assert_ok(&pointer_flat(&mut t.app, &rect_session, "up", 3, 3, &ui_p));
    let rect_end = end_session(&mut t.app, &rect_session, &ui_p);
    assert_eq!(s(assert_ok(&rect_end), "primitive"), "draw_rectangle");
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 3, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 5, 5), "#00000000");
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_a, &doc_b, 12, 12);

    // Semi-transparent pencil: the live overlay is reset before the final apply,
    // so opacity is not applied twice and parity with the direct primitive holds.
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 12, 12);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 12, 12);
    let (pencil_session, pencil_begin) = begin(
        &mut t.app,
        &doc_c,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "normal".into()),
            ("pointer", obj(vec![("x", 1.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    let pencil_tx = s(&pencil_begin, "transaction_id").to_string();
    assert_ok(&pointer_flat(&mut t.app, &pencil_session, "move", 4, 1, &ui_p));
    let staged_hex = pixel_hex_staged(&mut t.app, &doc_c, &pencil_tx, 1, 1);
    assert_ne!(staged_hex, "#00000000");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 1, 1), "#00000000");
    assert_ok(&pointer_flat(&mut t.app, &pencil_session, "up", 4, 1, &ui_p));
    let pencil_end = end_session(&mut t.app, &pencil_session, &ui_p);
    assert_eq!(s(assert_ok(&pencil_end), "primitive"), "draw_polyline");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 1, 1), staged_hex);
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("points", JsonValue::array([point(1, 1), point(4, 1)])),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "normal".into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 12, 12);

    // Cancel discards the staged preview and restores the committed pixels.
    let rev_before = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_c.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    let (cancel_probe, cancel_begin) = begin(
        &mut t.app,
        &doc_c,
        "pencil",
        vec![
            ("color", color("#00FF00")),
            ("pointer", obj(vec![("x", 6.into()), ("y", 6.into())])),
        ],
        &ui_p,
    );
    let cancel_tx = s(&cancel_begin, "transaction_id").to_string();
    assert_eq!(pixel_hex_staged(&mut t.app, &doc_c, &cancel_tx, 6, 6), "#00FF00");
    assert_ok(&cancel_session(&mut t.app, &cancel_probe, &ui_p));
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 6, 6), "#00000000");
    let rev_after = n(
        assert_ok(&call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc_c.clone().into())]),
            &ui_p,
        )),
        "revision",
    );
    assert_eq!(rev_after, rev_before);
}

#[test]
fn pencil_brush_modifiers_preview_and_parity() {
    let mut t = test_app();
    let ui_p = ui();

    // Freehand circle brush gesture with initial `pointer` in begin and nested events.
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 12, 12);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 12, 12);
    let (session, begin_data) = begin(
        &mut t.app,
        &doc_a,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
            ("pointer", obj(vec![("x", 3.into()), ("y", 3.into())])),
        ],
        &ui_p,
    );
    assert_eq!(s(&begin_data, "state"), "active");
    assert!(b(&begin_data, "mutates_document"));
    assert!(begin_data.get("transaction_id").is_some());
    assert!(begin_data.get("lease").is_some());
    assert_eq!(
        s(&begin_data, "lease.transaction_id"),
        s(&begin_data, "transaction_id")
    );
    assert!(n(&begin_data, "lease.expires_at") > 0);
    assert_eq!(s(&begin_data, "preview.tool_id"), "pencil");
    assert_eq!(s(&begin_data, "preview.kind"), "stroke");
    assert_eq!(n(&begin_data, "preview.point_count"), 1);
    // One point with a multi-pixel brush already derives a single stamp.
    assert_eq!(s(&begin_data, "preview.data.primitive"), "draw_polyline");

    let move_resp = pointer_nested(
        &mut t.app,
        &session,
        obj(vec![
            ("type", "move".into()),
            ("x", 4.into()),
            ("y", 3.into()),
            ("pressure", JsonValue::Float(0.5)),
            ("modifiers", obj(vec![("shift", false.into())])),
        ]),
        &ui_p,
    );
    let move_data = assert_ok(&move_resp).clone();
    assert_eq!(s(&move_data, "state"), "active");
    assert_eq!(n(&move_data, "preview.point_count"), 2);
    assert_eq!(s(&move_data, "preview.kind"), "stroke");
    assert_eq!(s(&move_data, "preview.data.primitive"), "draw_polyline");
    assert_eq!(n(&move_data, "preview.data.derived.width"), 2);
    assert_eq!(n(&move_data, "preview.bounds.x"), 3);
    assert_eq!(n(&move_data, "preview.bounds.y"), 3);
    assert_eq!(n(&move_data, "preview.bounds.width"), 2);
    assert_eq!(n(&move_data, "preview.bounds.height"), 1);
    assert!(b(&move_data, "no_change"));

    let up_resp = pointer_nested(
        &mut t.app,
        &session,
        obj(vec![("type", "up".into()), ("x", 5.into()), ("y", 4.into())]),
        &ui_p,
    );
    assert_eq!(s(assert_ok(&up_resp), "state"), "active");
    let end_resp = end_session(&mut t.app, &session, &ui_p);
    let end_data = assert_ok(&end_resp).clone();
    assert_eq!(s(&end_data, "state"), "committed");
    assert_eq!(s(&end_data, "primitive"), "draw_polyline");
    assert_eq!(n(&end_data, "revision"), 2);
    assert!(!b(&end_data, "no_change"));
    assert!(!s(&end_data, "undo_entry_id").is_empty());

    let programmatic = call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("color", color("#FF0000")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
            (
                "points",
                JsonValue::array([point(3, 3), point(4, 3), point(5, 4)]),
            ),
        ]),
        &ui_p,
    );
    assert_ok(&programmatic);
    assert_same_pixels(&mut t.app, &doc_a, &doc_b, 12, 12);
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 3, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 0, 0), "#00000000");

    // Single-point stamp with a 3x3 square brush (derives draw_polyline [p, p]).
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 10, 10);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 10, 10);
    let (stamp_session, _stamp_begin) = begin(
        &mut t.app,
        &doc_c,
        "pencil",
        vec![
            ("color", color("#00FF00")),
            ("brush", obj(vec![("size", 3.into()), ("shape", "square".into())])),
            ("pointer", obj(vec![("x", 5.into()), ("y", 5.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &stamp_session, "up", 5, 5, &ui_p));
    let stamp_end = end_session(&mut t.app, &stamp_session, &ui_p);
    let stamp_data = assert_ok(&stamp_end).clone();
    assert_eq!(s(&stamp_data, "primitive"), "draw_polyline");
    let stamp_prog = call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("color", color("#00FF00")),
            ("brush", obj(vec![("size", 3.into()), ("shape", "square".into())])),
            ("points", JsonValue::array([point(5, 5), point(5, 5)])),
        ]),
        &ui_p,
    );
    assert_ok(&stamp_prog);
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 10, 10);
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 4, 4), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 5, 5), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 6, 6), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 3, 5), "#00000000");

    // Small single-point pencil derives draw_pixel.
    let (doc_e, _le, _fe) = create_rgba(&mut t.app, 8, 8);
    let (dot_session, _dot_begin) = begin(
        &mut t.app,
        &doc_e,
        "pencil",
        vec![
            ("color", color("#0000FF")),
            ("pointer", obj(vec![("x", 2.into()), ("y", 2.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &dot_session, "up", 2, 2, &ui_p));
    let dot_end = end_session(&mut t.app, &dot_session, &ui_p);
    let dot_data = assert_ok(&dot_end).clone();
    assert_eq!(s(&dot_data, "primitive"), "draw_pixel");
    assert_eq!(pixel_hex(&mut t.app, &doc_e, 2, 2), "#0000FF");

    // Shift modifier turns a pencil stroke into a straight draw_line.
    let (doc_f, _lf, _ff) = create_rgba(&mut t.app, 12, 12);
    let (doc_g, _lg, _fg) = create_rgba(&mut t.app, 12, 12);
    let (line_session, _line_begin) = begin(
        &mut t.app,
        &doc_f,
        "pencil",
        vec![("color", color("#FF00FF"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &line_session, "down", 1, 1, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &line_session,
        obj(vec![
            ("type", "move".into()),
            ("x", 7.into()),
            ("y", 4.into()),
            ("modifiers", obj(vec![("shift", true.into())])),
        ]),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &line_session, "up", 7, 4, &ui_p));
    let line_end = end_session(&mut t.app, &line_session, &ui_p);
    let line_data = assert_ok(&line_end).clone();
    assert_eq!(s(&line_data, "primitive"), "draw_line");
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc_g.clone().into()),
            ("from", point(1, 1)),
            ("to", point(7, 4)),
            ("color", color("#FF00FF")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_f, &doc_g, 12, 12);
    assert_eq!(pixel_hex(&mut t.app, &doc_f, 1, 1), "#FF00FF");
    assert_eq!(pixel_hex(&mut t.app, &doc_f, 7, 4), "#FF00FF");
}

#[test]
fn line_angle_snap_and_shape_gestures_parity() {
    let mut t = test_app();
    let ui_p = ui();

    // Line with a circle brush.
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 16, 16);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 16, 16);
    let (session, _) = begin(
        &mut t.app,
        &doc_a,
        "line",
        vec![
            ("color", color("#00FF00")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &session, "down", 2, 2, &ui_p));
    let mid = pointer_nested(&mut t.app, &session, stroke_event("move", 10, 4), &ui_p);
    let mid_data = assert_ok(&mid).clone();
    assert_eq!(s(&mid_data, "preview.kind"), "shape");
    assert_eq!(s(&mid_data, "preview.data.primitive"), "draw_line");
    assert_eq!(n(&mid_data, "preview.bounds.x"), 2);
    assert_eq!(n(&mid_data, "preview.bounds.width"), 9);
    assert_eq!(n(&mid_data, "preview.bounds.height"), 3);
    assert_ok(&pointer_flat(&mut t.app, &session, "up", 10, 4, &ui_p));
    let end = end_session(&mut t.app, &session, &ui_p);
    let end_data = assert_ok(&end).clone();
    assert_eq!(s(&end_data, "primitive"), "draw_line");
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("from", point(2, 2)),
            ("to", point(10, 4)),
            ("color", color("#00FF00")),
            ("brush", obj(vec![("size", 2.into()), ("shape", "circle".into())])),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_a, &doc_b, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 2, 2), "#00FF00");

    // Angle snap via shift modifier: (2,2)->(10,4) snaps to horizontal (10,2).
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 16, 16);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 16, 16);
    let (snap_session, _) = begin(
        &mut t.app,
        &doc_c,
        "line",
        vec![("color", color("#00FF00")), ("angle_snap", true.into())],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &snap_session, "down", 2, 2, &ui_p));
    let snap_mid = pointer_nested(
        &mut t.app,
        &snap_session,
        obj(vec![
            ("type", "move".into()),
            ("x", 10.into()),
            ("y", 4.into()),
            ("modifiers", obj(vec![("shift", true.into())])),
        ]),
        &ui_p,
    );
    let snap_mid_data = assert_ok(&snap_mid).clone();
    assert_eq!(s(&snap_mid_data, "preview.data.primitive"), "draw_line");
    assert_eq!(n(&snap_mid_data, "preview.bounds.x"), 2);
    assert_eq!(n(&snap_mid_data, "preview.bounds.y"), 2);
    assert_eq!(n(&snap_mid_data, "preview.bounds.width"), 9);
    assert_eq!(n(&snap_mid_data, "preview.bounds.height"), 1);
    assert_ok(&pointer_flat(&mut t.app, &snap_session, "up", 10, 4, &ui_p));
    let snap_end = end_session(&mut t.app, &snap_session, &ui_p);
    assert_eq!(s(assert_ok(&snap_end), "primitive"), "draw_line");
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("from", point(2, 2)),
            ("to", point(10, 2)),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 10, 2), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 10, 4), "#00000000");

    // Diagonal angle snap plus top-level size/shape brush parameters.
    let (doc_e, _le, _fe) = create_rgba(&mut t.app, 16, 16);
    let (doc_f, _lf, _ff) = create_rgba(&mut t.app, 16, 16);
    let (diag_session, _) = begin(
        &mut t.app,
        &doc_e,
        "line",
        vec![
            ("color", color("#FF0000")),
            ("angle_snap", true.into()),
            ("size", 2.into()),
            ("shape", "square".into()),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &diag_session, "down", 1, 1, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &diag_session,
        obj(vec![
            ("type", "move".into()),
            ("x", 5.into()),
            ("y", 4.into()),
            ("modifiers", obj(vec![("shift", true.into())])),
        ]),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &diag_session, "up", 5, 4, &ui_p));
    let diag_end = end_session(&mut t.app, &diag_session, &ui_p);
    assert_eq!(s(assert_ok(&diag_end), "primitive"), "draw_line");
    assert_ok(&call(
        &mut t.app,
        "draw_line",
        obj(vec![
            ("document_id", doc_f.clone().into()),
            ("from", point(1, 1)),
            ("to", point(5, 5)),
            ("color", color("#FF0000")),
            ("size", 2.into()),
            ("shape", "square".into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_e, &doc_f, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_e, 5, 5), "#FF0000");

    // Rectangle outline with width 2.
    let (doc_g, _lg, _fg) = create_rgba(&mut t.app, 16, 16);
    let (doc_h, _lh, _fh) = create_rgba(&mut t.app, 16, 16);
    let (rect_session, _) = begin(
        &mut t.app,
        &doc_g,
        "rectangle",
        vec![("color", color("#FF0000")), ("width", 2.into())],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &rect_session, "down", 2, 2, &ui_p));
    let rect_mid = pointer_nested(&mut t.app, &rect_session, stroke_event("move", 8, 7), &ui_p);
    let rect_mid_data = assert_ok(&rect_mid).clone();
    assert_eq!(s(&rect_mid_data, "preview.data.primitive"), "draw_rectangle");
    assert_eq!(n(&rect_mid_data, "preview.bounds.width"), 7);
    assert_eq!(n(&rect_mid_data, "preview.bounds.height"), 6);
    assert_ok(&pointer_flat(&mut t.app, &rect_session, "up", 8, 7, &ui_p));
    let rect_end = end_session(&mut t.app, &rect_session, &ui_p);
    assert_eq!(s(assert_ok(&rect_end), "primitive"), "draw_rectangle");
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc_h.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 7.into()),
                    ("height", 6.into()),
                ]),
            ),
            ("width", 2.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_g, &doc_h, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_g, 2, 2), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_g, 5, 4), "#00000000");

    // Filled rectangle.
    let (doc_i, _li, _fi) = create_rgba(&mut t.app, 16, 16);
    let (doc_j, _lj, _fj) = create_rgba(&mut t.app, 16, 16);
    let (frect_session, _) = begin(
        &mut t.app,
        &doc_i,
        "filled_rectangle",
        vec![("color", color("#0000FF"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &frect_session, "down", 3, 3, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &frect_session,
        stroke_event("move", 6, 5),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &frect_session, "up", 6, 5, &ui_p));
    let frect_end = end_session(&mut t.app, &frect_session, &ui_p);
    assert_eq!(s(assert_ok(&frect_end), "primitive"), "draw_rectangle");
    assert_ok(&call(
        &mut t.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc_j.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("width", 4.into()),
                    ("height", 3.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_i, &doc_j, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_i, 4, 4), "#0000FF");

    // Ellipse outline.
    let (doc_k, _lk, _fk) = create_rgba(&mut t.app, 16, 16);
    let (doc_l, _ll, _fl) = create_rgba(&mut t.app, 16, 16);
    let (ellipse_session, _) = begin(
        &mut t.app,
        &doc_k,
        "ellipse",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &ellipse_session, "down", 2, 2, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &ellipse_session,
        stroke_event("move", 9, 8),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &ellipse_session, "up", 9, 8, &ui_p));
    let ellipse_end = end_session(&mut t.app, &ellipse_session, &ui_p);
    assert_eq!(s(assert_ok(&ellipse_end), "primitive"), "draw_ellipse");
    assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc_l.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 8.into()),
                    ("height", 7.into()),
                ]),
            ),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_k, &doc_l, 16, 16);
    assert!(nonempty_count(&mut t.app, &doc_k, 16, 16) > 0);

    // Filled ellipse.
    let (doc_m, _lm, _fm) = create_rgba(&mut t.app, 16, 16);
    let (doc_n, _ln, _fn) = create_rgba(&mut t.app, 16, 16);
    let (fellipse_session, _) = begin(
        &mut t.app,
        &doc_m,
        "filled_ellipse",
        vec![("color", color("#00FFFF"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &fellipse_session, "down", 3, 3, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &fellipse_session,
        stroke_event("move", 10, 9),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &fellipse_session, "up", 10, 9, &ui_p));
    let fellipse_end = end_session(&mut t.app, &fellipse_session, &ui_p);
    assert_eq!(s(assert_ok(&fellipse_end), "primitive"), "draw_ellipse");
    assert_ok(&call(
        &mut t.app,
        "draw_ellipse",
        obj(vec![
            ("document_id", doc_n.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("width", 8.into()),
                    ("height", 7.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#00FFFF")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_m, &doc_n, 16, 16);
    assert_eq!(pixel_hex(&mut t.app, &doc_m, 6, 6), "#00FFFF");
}

#[test]
fn eraser_freehand_and_bucket_sources_parity() {
    let mut t = test_app();
    let ui_p = ui();

    // Eraser freehand stroke vs erase_stroke.
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 12, 12);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 12, 12);
    for doc in [&doc_a, &doc_b] {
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
                        ("width", 12.into()),
                        ("height", 12.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#0000FF")),
            ]),
            &ui_p,
        ));
    }
    let (session, _) = begin(
        &mut t.app,
        &doc_a,
        "eraser",
        vec![
            ("brush", obj(vec![("size", 2.into()), ("shape", "square".into())])),
            ("opacity", 200.into()),
            ("pointer", obj(vec![("x", 1.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    let eraser_mid = pointer_nested(&mut t.app, &session, stroke_event("move", 5, 1), &ui_p);
    let eraser_mid_data = assert_ok(&eraser_mid).clone();
    assert_eq!(s(&eraser_mid_data, "preview.data.primitive"), "erase_stroke");
    assert_ok(&pointer_flat(&mut t.app, &session, "up", 5, 1, &ui_p));
    let end = end_session(&mut t.app, &session, &ui_p);
    let end_data = assert_ok(&end).clone();
    assert_eq!(s(&end_data, "primitive"), "erase_stroke");
    assert_eq!(n(&end_data, "revision"), 3);
    assert_ok(&call(
        &mut t.app,
        "erase_stroke",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("points", JsonValue::array([point(1, 1), point(5, 1)])),
            ("brush", obj(vec![("size", 2.into()), ("shape", "square".into())])),
            ("opacity", 200.into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_a, &doc_b, 12, 12);
    assert!(pixel_hex(&mut t.app, &doc_a, 1, 1) != "#0000FF");
    assert!(pixel_alpha(&mut t.app, &doc_a, 1, 1) < 255);
    assert_eq!(pixel_hex(&mut t.app, &doc_a, 11, 11), "#0000FF");

    // Paint bucket on the active layer.
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 12, 12);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 12, 12);
    for doc in [&doc_c, &doc_d] {
        assert_ok(&call(
            &mut t.app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 2.into()),
                        ("y", 2.into()),
                        ("width", 8.into()),
                        ("height", 8.into()),
                    ]),
                ),
                ("color", color("#FF0000")),
            ]),
            &ui_p,
        ));
    }
    let (bucket_session, bucket_begin) = begin(
        &mut t.app,
        &doc_c,
        "paint_bucket",
        vec![
            ("color", color("#00FF00")),
            ("pointer", obj(vec![("x", 3.into()), ("y", 3.into())])),
        ],
        &ui_p,
    );
    assert_eq!(s(&bucket_begin, "preview.data.primitive"), "fill_area");
    assert_ok(&pointer_flat(&mut t.app, &bucket_session, "up", 3, 3, &ui_p));
    let bucket_end = end_session(&mut t.app, &bucket_session, &ui_p);
    let bucket_data = assert_ok(&bucket_end).clone();
    assert_eq!(s(&bucket_data, "primitive"), "fill_area");
    assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 12, 12);
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 3, 3), "#00FF00");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 2, 2), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 0, 0), "#00000000");

    // sample_merged bucket reads the visible composite (layer 2 flood follows layer 1 content).
    let (doc_e, layer1_e, _fe) = create_rgba(&mut t.app, 14, 14);
    let (doc_f, layer1_f, _ff) = create_rgba(&mut t.app, 14, 14);
    for doc in [&doc_e, &doc_f] {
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
                        ("width", 7.into()),
                        ("height", 14.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#FF0000")),
            ]),
            &ui_p,
        ));
    }
    let layer2_e = {
        let created = call(
            &mut t.app,
            "create_layer",
            obj(vec![
                ("document_id", doc_e.clone().into()),
                ("name", "TopE".into()),
            ]),
            &ui_p,
        );
        let data = assert_ok(&created);
        s(data, "layer_id").to_string()
    };
    let layer2_f = {
        let created = call(
            &mut t.app,
            "create_layer",
            obj(vec![
                ("document_id", doc_f.clone().into()),
                ("name", "TopF".into()),
            ]),
            &ui_p,
        );
        let data = assert_ok(&created);
        s(data, "layer_id").to_string()
    };
    let (merged_session, _) = begin(
        &mut t.app,
        &doc_e,
        "paint_bucket",
        vec![
            ("color", color("#0000FF")),
            ("layer_id", layer2_e.clone().into()),
            ("sample_merged", true.into()),
            ("pointer", obj(vec![("x", 3.into()), ("y", 3.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &merged_session, "up", 3, 3, &ui_p));
    let merged_end = end_session(&mut t.app, &merged_session, &ui_p);
    assert_eq!(s(assert_ok(&merged_end), "primitive"), "fill_area");
    assert_ok(&call(
        &mut t.app,
        "fill_area",
        obj(vec![
            ("document_id", doc_f.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#0000FF")),
            ("layer_id", layer2_f.clone().into()),
            ("source", "visible_composite".into()),
        ]),
        &ui_p,
    ));
    for y in 0..14 {
        for x in 0..14 {
            let pa = pixel_signature(&pixel_at(&mut t.app, &doc_e, Some(&layer2_e), None, x, y));
            let pb = pixel_signature(&pixel_at(&mut t.app, &doc_f, Some(&layer2_f), None, x, y));
            assert_eq!(pa, pb, "layer 2 mismatch at ({x}, {y})");
            let base_a = pixel_signature(&pixel_at(&mut t.app, &doc_e, Some(&layer1_e), None, x, y));
            let base_b = pixel_signature(&pixel_at(&mut t.app, &doc_f, Some(&layer1_f), None, x, y));
            assert_eq!(base_a, base_b, "layer 1 mismatch at ({x}, {y})");
        }
    }
    assert_eq!(
        pixel_hex_at(&mut t.app, &doc_e, Some(&layer2_e), None, 3, 3),
        "#0000FF"
    );
    assert_eq!(
        pixel_hex_at(&mut t.app, &doc_e, Some(&layer2_e), None, 10, 3),
        "#00000000"
    );
    assert_eq!(
        pixel_hex_at(&mut t.app, &doc_e, Some(&layer1_e), None, 3, 3),
        "#FF0000"
    );
}

#[test]
fn ink_opacity_and_color_modes_parity() {
    let mut t = test_app();
    let ui_p = ui();

    // Base document filled with opaque blue, used for ink comparisons.
    let make_blue_doc = |t: &mut TestApp| -> String {
        let (doc, _l, _f) = create_rgba(&mut t.app, 8, 8);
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
                ("color", color("#0000FF")),
            ]),
            &ui_p,
        ));
        doc
    };

    // Ink normal with opacity 128: interactive vs programmatic parity.
    let doc_a = make_blue_doc(&mut t);
    let doc_b = make_blue_doc(&mut t);
    let doc_ref_normal = make_blue_doc(&mut t);
    let (session, _) = begin(
        &mut t.app,
        &doc_a,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "normal".into()),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &session, "down", 2, 2, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &session, "up", 5, 2, &ui_p));
    let end = end_session(&mut t.app, &session, &ui_p);
    let end_data = assert_ok(&end).clone();
    assert_eq!(s(&end_data, "primitive"), "draw_polyline");
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("points", JsonValue::array([point(2, 2), point(5, 2)])),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "normal".into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_a, &doc_b, 8, 8);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_ref_normal.clone().into()),
            ("x", 3.into()),
            ("y", 2.into()),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "normal".into()),
        ]),
        &ui_p,
    ));
    let normal_hex = pixel_hex(&mut t.app, &doc_a, 3, 2);
    assert_ne!(normal_hex, "#FF0000");
    assert_ne!(normal_hex, "#0000FF");
    assert_eq!(normal_hex, pixel_hex(&mut t.app, &doc_ref_normal, 3, 2));

    // Ink copy with opacity 128: replaces destination with alpha-reduced source.
    let doc_c = make_blue_doc(&mut t);
    let doc_d = make_blue_doc(&mut t);
    let doc_ref_copy = make_blue_doc(&mut t);
    let (copy_session, _) = begin(
        &mut t.app,
        &doc_c,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "copy".into()),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &copy_session, "down", 2, 2, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &copy_session, "up", 5, 2, &ui_p));
    let copy_end = end_session(&mut t.app, &copy_session, &ui_p);
    assert_eq!(s(assert_ok(&copy_end), "primitive"), "draw_polyline");
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("points", JsonValue::array([point(2, 2), point(5, 2)])),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "copy".into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 8, 8);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_ref_copy.clone().into()),
            ("x", 3.into()),
            ("y", 2.into()),
            ("color", color("#FF0000")),
            ("opacity", 128.into()),
            ("ink", "copy".into()),
        ]),
        &ui_p,
    ));
    let copy_hex = pixel_hex(&mut t.app, &doc_c, 3, 2);
    assert_ne!(copy_hex, normal_hex);
    assert_eq!(copy_hex, pixel_hex(&mut t.app, &doc_ref_copy, 3, 2));
    assert_eq!(copy_hex, "#FF000080");

    // Unsupported ink fails at end, rolls back and releases the lease.
    let (doc_r, _lr, _fr) = create_rgba(&mut t.app, 8, 8);
    let (bad_ink_session, _) = begin(
        &mut t.app,
        &doc_r,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("ink", "lock_alpha".into()),
            ("pointer", obj(vec![("x", 1.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &bad_ink_session, "up", 1, 1, &ui_p));
    let bad_ink_end = end_session(&mut t.app, &bad_ink_session, &ui_p);
    assert_err(&bad_ink_end, "UNSUPPORTED_PARAMETER");
    assert_eq!(pixel_hex(&mut t.app, &doc_r, 1, 1), "#00000000");
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc_r.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), 1);

    // Indexed document: palette color, indexed eraser rules.
    let doc_i1 = create_indexed(&mut t.app);
    let doc_i2 = create_indexed(&mut t.app);
    let (idx_session, _) = begin(
        &mut t.app,
        &doc_i1,
        "pencil",
        vec![("color", obj(vec![("palette_index", 2.into())]))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &idx_session, "down", 1, 1, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &idx_session, "up", 4, 1, &ui_p));
    let idx_end = end_session(&mut t.app, &idx_session, &ui_p);
    assert_eq!(s(assert_ok(&idx_end), "primitive"), "draw_polyline");
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_i2.clone().into()),
            ("points", JsonValue::array([point(1, 1), point(4, 1)])),
            ("color", obj(vec![("palette_index", 2.into())])),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_i1, &doc_i2, 8, 8);
    assert_eq!(pixel_hex(&mut t.app, &doc_i1, 2, 1), "#00FF00");

    let (idx_bad_erase, _) = begin(
        &mut t.app,
        &doc_i1,
        "eraser",
        vec![
            ("opacity", 128.into()),
            ("pointer", obj(vec![("x", 2.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &idx_bad_erase, "up", 2, 1, &ui_p));
    let idx_bad_end = end_session(&mut t.app, &idx_bad_erase, &ui_p);
    assert_err(&idx_bad_end, "UNSUPPORTED_PARAMETER");
    assert_eq!(pixel_hex(&mut t.app, &doc_i1, 2, 1), "#00FF00");
    let idx_info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc_i1.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&idx_info), "revision"), 2);

    let (idx_erase, _) = begin(
        &mut t.app,
        &doc_i1,
        "eraser",
        vec![("pointer", obj(vec![("x", 2.into()), ("y", 1.into())]))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &idx_erase, "up", 2, 1, &ui_p));
    let idx_erase_end = end_session(&mut t.app, &idx_erase, &ui_p);
    assert_eq!(s(assert_ok(&idx_erase_end), "primitive"), "erase_stroke");
    assert_ok(&call(
        &mut t.app,
        "erase_stroke",
        obj(vec![
            ("document_id", doc_i2.clone().into()),
            ("points", JsonValue::array([point(2, 1), point(2, 1)])),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_i1, &doc_i2, 8, 8);
    assert_eq!(pixel_hex(&mut t.app, &doc_i1, 2, 1), "#00000000");

    // Grayscale document: red converts to luma #4D4D4D; opacity erases alpha.
    let doc_g1 = create_grayscale(&mut t.app);
    let doc_g2 = create_grayscale(&mut t.app);
    let (gray_session, _) = begin(
        &mut t.app,
        &doc_g1,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &gray_session, "down", 1, 1, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &gray_session, "up", 4, 1, &ui_p));
    let gray_end = end_session(&mut t.app, &gray_session, &ui_p);
    assert_eq!(s(assert_ok(&gray_end), "primitive"), "draw_polyline");
    assert_ok(&call(
        &mut t.app,
        "draw_polyline",
        obj(vec![
            ("document_id", doc_g2.clone().into()),
            ("points", JsonValue::array([point(1, 1), point(4, 1)])),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_g1, &doc_g2, 8, 8);
    assert_eq!(pixel_hex(&mut t.app, &doc_g1, 2, 1), "#4D4D4D");
    assert_eq!(pixel_alpha(&mut t.app, &doc_g1, 2, 1), 255);

    let (gray_erase, _) = begin(
        &mut t.app,
        &doc_g1,
        "eraser",
        vec![
            ("opacity", 128.into()),
            ("pointer", obj(vec![("x", 3.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &gray_erase, "up", 3, 1, &ui_p));
    let gray_erase_end = end_session(&mut t.app, &gray_erase, &ui_p);
    assert_eq!(s(assert_ok(&gray_erase_end), "primitive"), "erase_stroke");
    assert_ok(&call(
        &mut t.app,
        "erase_stroke",
        obj(vec![
            ("document_id", doc_g2.clone().into()),
            ("points", JsonValue::array([point(3, 1), point(3, 1)])),
            ("opacity", 128.into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_g1, &doc_g2, 8, 8);
    assert!(pixel_alpha(&mut t.app, &doc_g1, 3, 1) < 255);
    assert_eq!(pixel_alpha(&mut t.app, &doc_g1, 2, 1), 255);
}

#[test]
fn selection_move_eyedropper_and_zoom_tools() {
    let mut t = test_app();
    let ui_p = ui();

    // Selection drag gesture vs programmatic create_selection.
    let (doc_a, _la, _fa) = create_rgba(&mut t.app, 12, 12);
    let (doc_b, _lb, _fb) = create_rgba(&mut t.app, 12, 12);
    let (sel_session, _) = begin(&mut t.app, &doc_a, "selection", vec![], &ui_p);
    assert_ok(&pointer_flat(&mut t.app, &sel_session, "down", 2, 2, &ui_p));
    let sel_mid = pointer_nested(&mut t.app, &sel_session, stroke_event("move", 5, 5), &ui_p);
    let sel_mid_data = assert_ok(&sel_mid).clone();
    assert_eq!(s(&sel_mid_data, "preview.kind"), "shape");
    assert_eq!(s(&sel_mid_data, "preview.data.primitive"), "create_selection");
    assert_eq!(n(&sel_mid_data, "preview.bounds.width"), 4);
    assert_eq!(n(&sel_mid_data, "preview.bounds.height"), 4);
    assert_ok(&pointer_flat(&mut t.app, &sel_session, "up", 5, 5, &ui_p));
    let sel_end = end_session(&mut t.app, &sel_session, &ui_p);
    let sel_end_data = assert_ok(&sel_end).clone();
    assert_eq!(s(&sel_end_data, "primitive"), "create_selection");
    assert!(b(&sel_end_data, "result.selection.non_empty"));
    assert_eq!(n(&sel_end_data, "result.selection.bounds.x"), 2);
    assert_eq!(n(&sel_end_data, "result.selection.bounds.y"), 2);
    assert_eq!(n(&sel_end_data, "result.selection.bounds.width"), 4);
    assert_eq!(n(&sel_end_data, "result.selection.bounds.height"), 4);
    assert_ok(&call(
        &mut t.app,
        "create_selection",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    let sel_prog = call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc_b.clone().into())]),
        &ui_p,
    );
    let sel_sel = call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc_a.clone().into())]),
        &ui_p,
    );
    assert_eq!(
        assert_ok(&sel_sel).get("selection").and_then(|v| v.get("bounds")),
        assert_ok(&sel_prog)
            .get("selection")
            .and_then(|v| v.get("bounds"))
    );

    // Selection tool with explicit shape + operation add/subtract.
    let ellipse_shape = obj(vec![
        ("type", "ellipse".into()),
        ("x", 4.into()),
        ("y", 1.into()),
        ("width", 5.into()),
        ("height", 6.into()),
    ]);
    let (add_session, _) = begin(
        &mut t.app,
        &doc_a,
        "selection",
        vec![
            ("shape", ellipse_shape.clone()),
            ("operation", "add".into()),
            ("pointer", obj(vec![("x", 6.into()), ("y", 4.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &add_session, "up", 6, 4, &ui_p));
    let add_end = end_session(&mut t.app, &add_session, &ui_p);
    let add_data = assert_ok(&add_end).clone();
    assert_eq!(s(&add_data, "primitive"), "create_selection");
    assert_ok(&call(
        &mut t.app,
        "create_selection",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("shape", ellipse_shape),
            ("operation", "add".into()),
        ]),
        &ui_p,
    ));
    let subtract_shape = obj(vec![
        ("type", "rectangle".into()),
        ("x", 2.into()),
        ("y", 2.into()),
        ("width", 2.into()),
        ("height", 2.into()),
    ]);
    let (sub_session, _) = begin(
        &mut t.app,
        &doc_a,
        "selection",
        vec![
            ("shape", subtract_shape.clone()),
            ("operation", "subtract".into()),
            ("pointer", obj(vec![("x", 2.into()), ("y", 2.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &sub_session, "up", 2, 2, &ui_p));
    let sub_end = end_session(&mut t.app, &sub_session, &ui_p);
    assert_eq!(s(assert_ok(&sub_end), "primitive"), "create_selection");
    assert_ok(&call(
        &mut t.app,
        "create_selection",
        obj(vec![
            ("document_id", doc_b.clone().into()),
            ("shape", subtract_shape),
            ("operation", "subtract".into()),
        ]),
        &ui_p,
    ));
    let sel_a = call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc_a.clone().into())]),
        &ui_p,
    );
    let sel_b = call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc_b.clone().into())]),
        &ui_p,
    );
    assert_eq!(
        assert_ok(&sel_a).get("selection").and_then(|v| v.get("bounds")),
        assert_ok(&sel_b).get("selection").and_then(|v| v.get("bounds"))
    );
    assert_eq!(
        b(assert_ok(&sel_a), "selection.non_empty"),
        b(assert_ok(&sel_b), "selection.non_empty")
    );

    // Move tool (cel mode) vs move_layer_content.
    let (doc_c, _lc, _fc) = create_rgba(&mut t.app, 12, 12);
    let (doc_d, _ld, _fd) = create_rgba(&mut t.app, 12, 12);
    for doc in [&doc_c, &doc_d] {
        assert_ok(&call(
            &mut t.app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "rect",
                    obj(vec![
                        ("x", 1.into()),
                        ("y", 1.into()),
                        ("width", 3.into()),
                        ("height", 3.into()),
                    ]),
                ),
                ("filled", true.into()),
                ("color", color("#FF0000")),
            ]),
            &ui_p,
        ));
    }
    let (cel_session, _) = begin(&mut t.app, &doc_c, "move", vec![("mode", "cel".into())], &ui_p);
    assert_ok(&pointer_flat(&mut t.app, &cel_session, "down", 4, 4, &ui_p));
    let cel_mid = pointer_nested(&mut t.app, &cel_session, stroke_event("move", 8, 8), &ui_p);
    let cel_mid_data = assert_ok(&cel_mid).clone();
    assert_eq!(s(&cel_mid_data, "preview.data.primitive"), "move_layer_content");
    assert_ok(&pointer_flat(&mut t.app, &cel_session, "up", 8, 8, &ui_p));
    let cel_end = end_session(&mut t.app, &cel_session, &ui_p);
    let cel_end_data = assert_ok(&cel_end).clone();
    assert_eq!(s(&cel_end_data, "primitive"), "move_layer_content");
    assert_ok(&call(
        &mut t.app,
        "move_layer_content",
        obj(vec![
            ("document_id", doc_d.clone().into()),
            ("dx", 4.into()),
            ("dy", 4.into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_c, &doc_d, 12, 12);
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 5, 5), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_c, 1, 1), "#00000000");

    // Move tool (pixels mode) vs move_selection.
    let (doc_e, _le, _fe) = create_rgba(&mut t.app, 12, 12);
    let (doc_f, _lf, _ff) = create_rgba(&mut t.app, 12, 12);
    for doc in [&doc_e, &doc_f] {
        assert_ok(&call(
            &mut t.app,
            "draw_rectangle",
            obj(vec![
                ("document_id", doc.clone().into()),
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
            &ui_p,
        ));
        assert_ok(&call(
            &mut t.app,
            "create_selection",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "shape",
                    obj(vec![
                        ("type", "rectangle".into()),
                        ("x", 2.into()),
                        ("y", 2.into()),
                        ("width", 4.into()),
                        ("height", 4.into()),
                    ]),
                ),
            ]),
            &ui_p,
        ));
    }
    let (pix_session, _) = begin(&mut t.app, &doc_e, "move", vec![("mode", "pixels".into())], &ui_p);
    assert_ok(&pointer_flat(&mut t.app, &pix_session, "down", 3, 3, &ui_p));
    assert_ok(&pointer_nested(
        &mut t.app,
        &pix_session,
        stroke_event("move", 5, 4),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &pix_session, "up", 5, 4, &ui_p));
    let pix_end = end_session(&mut t.app, &pix_session, &ui_p);
    let pix_end_data = assert_ok(&pix_end).clone();
    assert_eq!(s(&pix_end_data, "primitive"), "move_selection");
    assert_ok(&call(
        &mut t.app,
        "move_selection",
        obj(vec![
            ("document_id", doc_f.clone().into()),
            ("dx", 2.into()),
            ("dy", 1.into()),
        ]),
        &ui_p,
    ));
    assert_same_pixels(&mut t.app, &doc_e, &doc_f, 12, 12);
    let moved_sel = call(
        &mut t.app,
        "get_selection",
        obj(vec![("document_id", doc_e.clone().into())]),
        &ui_p,
    );
    let moved_sel_data = assert_ok(&moved_sel);
    assert_eq!(n(moved_sel_data, "selection.bounds.x"), 4);
    assert_eq!(n(moved_sel_data, "selection.bounds.y"), 3);
    assert_eq!(pixel_hex(&mut t.app, &doc_e, 4, 3), "#FF0000");
    assert_eq!(pixel_hex(&mut t.app, &doc_e, 2, 2), "#00000000");

    // Eyedropper pushes a sample colour without modifying the document.
    let (doc_g, _lg, _fg) = create_rgba(&mut t.app, 8, 8);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc_g.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#123456")),
        ]),
        &ui_p,
    ));
    let (eye_session, eye_begin) = begin(&mut t.app, &doc_g, "eyedropper", vec![], &ui_p);
    assert!(!b(&eye_begin, "mutates_document"));
    assert!(eye_begin.get("transaction_id").is_none());
    assert!(eye_begin.get("lease").is_none());
    let eye_down = pointer_flat(&mut t.app, &eye_session, "down", 3, 3, &ui_p);
    let eye_down_data = assert_ok(&eye_down).clone();
    assert_eq!(s(&eye_down_data, "preview.kind"), "pick");
    assert_ok(&pointer_flat(&mut t.app, &eye_session, "up", 3, 3, &ui_p));
    let eye_end = end_session(&mut t.app, &eye_session, &ui_p);
    let eye_data = assert_ok(&eye_end).clone();
    assert_eq!(s(&eye_data, "state"), "committed");
    assert_eq!(s(&eye_data, "sample.picked.color.hex"), "#123456");
    assert_eq!(s(&eye_data, "sample.picked.source"), "composite");
    let direct_sample = call(
        &mut t.app,
        "sample_color",
        obj(vec![
            ("document_id", doc_g.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
        ]),
        &ui_p,
    );
    assert_eq!(
        eye_data.get("sample").unwrap().get("picked").unwrap(),
        assert_ok(&direct_sample).get("picked").unwrap()
    );
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc_g.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), 2);

    // Zoom produces a ViewIntent applied to the context view state.
    let ctx_resp = call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc_g.clone().into())]),
        &ui_p,
    );
    let ctx = assert_ok(&ctx_resp).clone();
    let context_id = s(&ctx, "context_id").to_string();
    let apply = |app: &mut PixoraApp, intent: JsonValue| -> JsonValue {
        call(
            app,
            "apply_view_intent",
            obj(vec![
                ("context_id", context_id.clone().into()),
                ("intent", intent),
            ]),
            &ui_p,
        )
    };
    let (zoom_session, zoom_begin) = begin(
        &mut t.app,
        &doc_g,
        "zoom",
        vec![
            ("direction", "in".into()),
            ("factor", JsonValue::Float(2.0)),
            ("pointer", obj(vec![("x", 4.into()), ("y", 4.into())])),
        ],
        &ui_p,
    );
    assert!(!b(&zoom_begin, "mutates_document"));
    assert!(zoom_begin.get("transaction_id").is_none());
    assert_eq!(s(&zoom_begin, "preview.kind"), "view");
    assert_eq!(s(&zoom_begin, "view_intent.type"), "zoom");
    assert_eq!(s(&zoom_begin, "view_intent.direction"), "in");
    assert_eq!(float_at(&zoom_begin, "view_intent.factor"), 2.0);
    assert_eq!(n(&zoom_begin, "view_intent.anchor.x"), 4);
    let zoom_move = pointer_nested(&mut t.app, &zoom_session, stroke_event("move", 6, 7), &ui_p);
    let zoom_move_data = assert_ok(&zoom_move).clone();
    assert_eq!(n(&zoom_move_data, "view_intent.anchor.x"), 6);
    assert_eq!(n(&zoom_move_data, "view_intent.anchor.y"), 7);
    assert_eq!(s(&zoom_move_data, "preview.data.view_intent.type"), "zoom");
    assert_ok(&pointer_flat(&mut t.app, &zoom_session, "up", 6, 7, &ui_p));
    let zoom_end = end_session(&mut t.app, &zoom_session, &ui_p);
    let zoom_end_data = assert_ok(&zoom_end).clone();
    assert_eq!(s(&zoom_end_data, "state"), "committed");
    assert_eq!(s(&zoom_end_data, "view_intent.type"), "zoom");
    assert_eq!(n(&zoom_end_data, "view_intent.anchor.x"), 6);
    let applied = apply(&mut t.app, zoom_end_data.get("view_intent").unwrap().clone());
    assert_eq!(float_at(assert_ok(&applied), "view_state.zoom"), 2.0);

    // Zoom out divides, direction=set sets an absolute zoom.
    let (zoom_out, _) = begin(
        &mut t.app,
        &doc_g,
        "zoom",
        vec![
            ("direction", "out".into()),
            ("factor", JsonValue::Float(4.0)),
            ("pointer", obj(vec![("x", 1.into()), ("y", 1.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &zoom_out, "up", 1, 1, &ui_p));
    let zoom_out_end = end_session(&mut t.app, &zoom_out, &ui_p);
    let zoom_out_data = assert_ok(&zoom_out_end).clone();
    let applied_out = apply(&mut t.app, zoom_out_data.get("view_intent").unwrap().clone());
    assert_eq!(float_at(assert_ok(&applied_out), "view_state.zoom"), 0.5);

    let (zoom_set, _) = begin(
        &mut t.app,
        &doc_g,
        "zoom",
        vec![
            ("direction", "set".into()),
            ("set", JsonValue::Float(3.5)),
            ("pointer", obj(vec![("x", 0.into()), ("y", 0.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &zoom_set, "up", 0, 0, &ui_p));
    let zoom_set_end = end_session(&mut t.app, &zoom_set, &ui_p);
    let zoom_set_data = assert_ok(&zoom_set_end).clone();
    assert_eq!(float_at(&zoom_set_data, "view_intent.set"), 3.5);
    let applied_set = apply(&mut t.app, zoom_set_data.get("view_intent").unwrap().clone());
    assert_eq!(float_at(assert_ok(&applied_set), "view_state.zoom"), 3.5);
}

#[test]
fn session_validation_errors_cancel_and_permissions() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 8, 8);

    // Gesture must start with `down`; the failed session is removed and lease released.
    let (session, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    let bad_first = pointer_flat(&mut t.app, &session, "move", 1, 1, &ui_p);
    let err = assert_err(&bad_first, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "kind");
    let gone = end_session(&mut t.app, &session, &ui_p);
    assert_err(&gone, "SESSION_NOT_FOUND");
    let (probe, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&cancel_session(&mut t.app, &probe, &ui_p));

    // Events after up are rejected and the lease is released.
    let (after_up, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &after_up, "down", 1, 1, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &after_up, "up", 2, 2, &ui_p));
    let extra = pointer_flat(&mut t.app, &after_up, "move", 3, 3, &ui_p);
    let err = assert_err(&extra, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "kind");
    assert_err(&end_session(&mut t.app, &after_up, &ui_p), "SESSION_NOT_FOUND");
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), 1);

    // Missing pointer coordinate keeps the session usable.
    let (missing_coord, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    let malformed = call(
        &mut t.app,
        "tool_pointer",
        obj(vec![
            ("session_id", missing_coord.clone().into()),
            ("kind", "down".into()),
            ("x", 1.into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&malformed, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "pointer.y");
    assert_ok(&pointer_flat(&mut t.app, &missing_coord, "down", 1, 1, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &missing_coord, "up", 1, 1, &ui_p));
    let recovered_end = end_session(&mut t.app, &missing_coord, &ui_p);
    assert_eq!(s(assert_ok(&recovered_end), "primitive"), "draw_pixel");

    // Cancel via tool_cancel rolls back and frees the lease.
    let rev_before = {
        let info = call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        );
        n(assert_ok(&info), "revision")
    };
    let (cancel_tool, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &cancel_tool, "down", 2, 2, &ui_p));
    assert_ok(&pointer_flat(&mut t.app, &cancel_tool, "move", 4, 4, &ui_p));
    let cancelled = cancel_session(&mut t.app, &cancel_tool, &ui_p);
    let cancelled_data = assert_ok(&cancelled).clone();
    assert_eq!(s(&cancelled_data, "state"), "cancelled");
    assert!(b(&cancelled_data, "rolled_back"));
    assert_eq!(n(&cancelled_data, "revision"), rev_before);
    assert_err(&end_session(&mut t.app, &cancel_tool, &ui_p), "SESSION_NOT_FOUND");
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 2), "#00000000");

    // Pointer cancel event also rolls back and frees the lease.
    let (pcancel_tool, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &pcancel_tool, "down", 2, 2, &ui_p));
    let pcancel = pointer_nested(
        &mut t.app,
        &pcancel_tool,
        obj(vec![("type", "cancel".into())]),
        &ui_p,
    );
    let pcancel_data = assert_ok(&pcancel).clone();
    assert_eq!(s(&pcancel_data, "state"), "cancelled");
    assert_eq!(n(&pcancel_data, "revision"), rev_before);
    assert_err(
        &end_session(&mut t.app, &pcancel_tool, &ui_p),
        "SESSION_NOT_FOUND",
    );
    let lease_probe = call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let lease_data = assert_ok(&lease_probe).clone();
    let tx_id = s(&lease_data, "transaction_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![("transaction_id", tx_id.into())]),
        &ui_p,
    ));

    // Pressure outside 0..=1 fails the gesture; valid pressure + pressure_size commits.
    let (pressure_bad, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    let bad_pressure = pointer_nested(
        &mut t.app,
        &pressure_bad,
        obj(vec![
            ("type", "down".into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("pressure", JsonValue::Float(1.5)),
        ]),
        &ui_p,
    );
    assert_err(&bad_pressure, "VALUE_OUT_OF_RANGE");
    assert_err(
        &end_session(&mut t.app, &pressure_bad, &ui_p),
        "SESSION_NOT_FOUND",
    );
    assert_eq!(pixel_hex(&mut t.app, &doc, 0, 0), "#00000000");
    let (pressure_ok, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#0000FF")), ("pressure_size", true.into())],
        &ui_p,
    );
    assert_ok(&pointer_nested(
        &mut t.app,
        &pressure_ok,
        obj(vec![
            ("type", "down".into()),
            ("x", 1.into()),
            ("y", 6.into()),
            ("pressure", JsonValue::Float(0.3)),
        ]),
        &ui_p,
    ));
    assert_ok(&pointer_nested(
        &mut t.app,
        &pressure_ok,
        obj(vec![
            ("type", "move".into()),
            ("x", 3.into()),
            ("y", 6.into()),
            ("pressure", JsonValue::Float(0.8)),
        ]),
        &ui_p,
    ));
    assert_ok(&pointer_flat(&mut t.app, &pressure_ok, "up", 3, 6, &ui_p));
    let pressure_end = end_session(&mut t.app, &pressure_ok, &ui_p);
    assert_eq!(s(assert_ok(&pressure_end), "primitive"), "draw_polyline");
    assert_eq!(pixel_hex(&mut t.app, &doc, 2, 6), "#0000FF");

    // End without pointer and invalid brush fail at end and roll back.
    let rev = {
        let info = call(
            &mut t.app,
            "get_document_info",
            obj(vec![("document_id", doc.clone().into())]),
            &ui_p,
        );
        n(assert_ok(&info), "revision")
    };
    let (empty_session, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    assert_err(
        &end_session(&mut t.app, &empty_session, &ui_p),
        "INVALID_ARGUMENT",
    );

    let (bad_brush, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![
            ("color", color("#FF0000")),
            ("brush", obj(vec![("size", 0.into()), ("shape", "square".into())])),
            ("pointer", obj(vec![("x", 4.into()), ("y", 4.into())])),
        ],
        &ui_p,
    );
    assert_ok(&pointer_flat(&mut t.app, &bad_brush, "up", 4, 4, &ui_p));
    assert_err(&end_session(&mut t.app, &bad_brush, &ui_p), "VALUE_OUT_OF_RANGE");
    let info = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    assert_eq!(n(assert_ok(&info), "revision"), rev);

    // Begin parameter validation and permissions.
    let with_tx = call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "pencil".into()),
            ("transaction_id", "tx_probe".into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&with_tx, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "transaction_id");
    let unknown = call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "spray".into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&unknown, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "tool_id");
    let reader = read_only();
    let denied = call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "pencil".into()),
        ]),
        &reader,
    );
    assert_err(&denied, "READ_ONLY_PRINCIPAL");
    let (ro_zoom, _) = begin(
        &mut t.app,
        &doc,
        "zoom",
        vec![("pointer", obj(vec![("x", 2.into()), ("y", 2.into())]))],
        &reader,
    );
    assert_ok(&pointer_flat(&mut t.app, &ro_zoom, "up", 2, 2, &reader));
    let ro_end = end_session(&mut t.app, &ro_zoom, &reader);
    assert_eq!(s(assert_ok(&ro_end), "view_intent.type"), "zoom");

    // Foreign principal cannot drive or end someone else's session.
    let mcp_p = mcp();
    let (owned, _) = begin(
        &mut t.app,
        &doc,
        "pencil",
        vec![("color", color("#FF0000"))],
        &ui_p,
    );
    let foreign_pointer = pointer_flat(&mut t.app, &owned, "down", 5, 5, &mcp_p);
    assert_err(&foreign_pointer, "PERMISSION_DENIED");
    let foreign_end = end_session(&mut t.app, &owned, &mcp_p);
    assert_err(&foreign_end, "PERMISSION_DENIED");
    let own_cancel = cancel_session(&mut t.app, &owned, &ui_p);
    assert_eq!(s(assert_ok(&own_cancel), "state"), "cancelled");
}
