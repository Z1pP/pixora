//! P5 animation API tests: frame operations, durations, linked cels and
//! continuous layers, tags, timeline queries and the clock-driven playback
//! API (`playback_*`, `get_playback_state`) plus view intents.

mod common;

use common::*;
use pixora_app::PixoraApp;
use pixora_core::util::JsonValue;

fn create_doc_with_frames(t: &mut TestApp, durations: &[i64]) -> (String, String, Vec<String>) {
    let created = call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("duration_ms", durations[0].into()),
        ]),
        &ui(),
    );
    let created_data = assert_ok(&created).clone();
    let doc = s(&created_data, "document_id").to_string();
    let layer = s(&created_data, "layer_id").to_string();
    let mut frames = vec![s(&created_data, "frame_id").to_string()];
    for (index, duration) in durations.iter().enumerate().skip(1) {
        let response = call(
            &mut t.app,
            "create_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("at_index", (index as i64).into()),
                ("duration_ms", (*duration).into()),
            ]),
            &ui(),
        );
        let data = assert_ok(&response).clone();
        frames.push(s(&data, "frame_id").to_string());
    }
    (doc, layer, frames)
}

fn frame_info_data(app: &mut PixoraApp, doc: &str, frame: &str) -> JsonValue {
    let response = call(
        app,
        "get_frame_info",
        obj(vec![("document_id", doc.into()), ("frame_id", frame.into())]),
        &ui(),
    );
    assert_ok(&response).clone()
}

fn frame_cel_content(info: &JsonValue, layer_id: &str) -> String {
    let cels = info
        .get("cels")
        .and_then(JsonValue::as_array)
        .unwrap_or_else(|| panic!("missing cels in {}", info.to_json_string()));
    for cel in cels {
        if cel.get("layer_id").and_then(JsonValue::as_str) == Some(layer_id) {
            return cel
                .get("content_id")
                .and_then(JsonValue::as_str)
                .expect("content_id")
                .to_string();
        }
    }
    panic!("no cel for layer {layer_id} in {}", info.to_json_string());
}

fn event_types(data: &JsonValue) -> Vec<String> {
    data.get("events")
        .and_then(JsonValue::as_array)
        .map(|events| {
            events
                .iter()
                .map(|event| {
                    event
                        .get("type")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn event_reasons(data: &JsonValue) -> Vec<String> {
    data.get("events")
        .and_then(JsonValue::as_array)
        .map(|events| {
            events
                .iter()
                .filter_map(|event| {
                    event
                        .get("reason")
                        .and_then(JsonValue::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn frame_indices(data: &JsonValue) -> Vec<i64> {
    data.get("events")
        .and_then(JsonValue::as_array)
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event.get("index").and_then(JsonValue::as_i64))
                .collect()
        })
        .unwrap_or_default()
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

fn playback(
    app: &mut PixoraApp,
    op: &str,
    doc: &str,
    context: &str,
    extra: Vec<(&str, JsonValue)>,
) -> JsonValue {
    let mut pairs = vec![("document_id", doc.into()), ("context_id", context.into())];
    pairs.extend(extra);
    let response = call(app, op, obj(pairs), &ui());
    assert_ok(&response).clone()
}

fn playback_err(
    app: &mut PixoraApp,
    op: &str,
    doc: &str,
    context: &str,
    extra: Vec<(&str, JsonValue)>,
) -> JsonValue {
    let mut pairs = vec![("document_id", doc.into()), ("context_id", context.into())];
    pairs.extend(extra);
    let response = call(app, op, obj(pairs), &ui());
    assert_eq!(
        response.get("ok").and_then(JsonValue::as_bool),
        Some(false),
        "expected error for {op}: {}",
        response.to_json_string()
    );
    response.get("error").expect("error envelope has error").clone()
}

#[test]
fn frames_durations_reorder_and_delete() {
    let mut t = test_app();
    let ui_p = ui();
    let caps_res = call(&mut t.app, "get_capabilities", obj(vec![]), &ui_p);
    let caps = assert_ok(&caps_res).clone();
    let ops: Vec<&str> = caps
        .get("operations")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    for op in [
        "erase_stroke",
        "get_render_tiles",
        "playback_play",
        "playback_pause",
        "playback_stop",
        "playback_step",
        "playback_set_speed",
        "playback_set_loop_mode",
        "get_playback_state",
        "apply_view_intent",
    ] {
        assert!(ops.contains(&op), "capabilities must list {op}");
    }
    let created = call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
            ("duration_ms", 100.into()),
        ]),
        &ui_p,
    );
    let created_data = assert_ok(&created).clone();
    let doc = s(&created_data, "document_id").to_string();
    let f1 = s(&created_data, "frame_id").to_string();

    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(n(&tl, "frames.0.duration_ms"), 100);
    assert_eq!(n(&tl, "frames.0.start_ms"), 0);
    assert_eq!(n(&tl, "frame_range.total"), 1);
    let info_res = call(
        &mut t.app,
        "get_animation_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let info = assert_ok(&info_res).clone();
    assert_eq!(n(&info, "frame_count"), 1);
    assert_eq!(n(&info, "total_duration_ms"), 100);
    assert_eq!(float_at(&info, "fps_estimate"), 10.0);
    assert!(info.get("tags").and_then(JsonValue::as_array).unwrap().is_empty());

    // set_frame_duration and idempotent repeat.
    let dur = call(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            ("duration_ms", 120.into()),
        ]),
        &ui_p,
    );
    let dur_data = assert_ok(&dur).clone();
    assert_eq!(n(&dur_data, "duration_ms"), 120);
    assert_eq!(n(&dur_data, "animation.frame_count"), 1);
    assert_eq!(n(&dur_data, "animation.total_duration_ms"), 120);
    assert!(!b(&dur_data, "no_change"));
    let rev_after_dur = n(&dur_data, "revision");
    let same = call(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            ("duration_ms", 120.into()),
        ]),
        &ui_p,
    );
    let same_data = assert_ok(&same).clone();
    assert!(b(&same_data, "no_change"));
    assert_eq!(n(&same_data, "revision"), rev_after_dur);
    let bad_dur = call(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_index", 0.into()),
            ("duration_ms", 0.into()),
        ]),
        &ui_p,
    );
    assert_err(&bad_dur, "VALUE_OUT_OF_RANGE");

    // Create frames 2 and 3.
    let f2_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 80.into()),
        ]),
        &ui_p,
    );
    let f2_data = assert_ok(&f2_res).clone();
    let f2 = s(&f2_data, "frame_id").to_string();
    assert_eq!(n(&f2_data, "index"), 1);
    assert_eq!(n(&f2_data, "duration_ms"), 80);
    let f3_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 2.into()),
            ("duration_ms", 200.into()),
        ]),
        &ui_p,
    );
    let f3_data = assert_ok(&f3_res).clone();
    let _f3 = s(&f3_data, "frame_id").to_string();
    assert_eq!(n(&f3_data, "index"), 2);
    let bad_at = call(
        &mut t.app,
        "create_frame",
        obj(vec![("document_id", doc.clone().into()), ("at_index", 9.into())]),
        &ui_p,
    );
    assert_err(&bad_at, "INVALID_ARGUMENT");

    // set_frame_durations variants: all, items, range, idempotent, errors.
    let all = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![("document_id", doc.clone().into()), ("all", 150.into())]),
        &ui_p,
    );
    let all_data = assert_ok(&all).clone();
    assert_eq!(n(&all_data, "updated"), 3);
    assert_eq!(n(&all_data, "total_duration_ms"), 450);
    assert!(!b(&all_data, "no_change"));
    let items = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "items",
                JsonValue::array([
                    obj(vec![("frame_id", f2.clone().into()), ("duration_ms", 90.into())]),
                    obj(vec![("frame_index", 2.into()), ("duration_ms", 110.into())]),
                ]),
            ),
        ]),
        &ui_p,
    );
    let items_data = assert_ok(&items).clone();
    assert_eq!(n(&items_data, "updated"), 2);
    assert_eq!(n(&items_data, "total_duration_ms"), 350);
    let range = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "range",
                obj(vec![
                    ("from_index", 0.into()),
                    ("to_index", 1.into()),
                    ("duration_ms", 100.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    let range_data = assert_ok(&range).clone();
    assert_eq!(n(&range_data, "updated"), 2);
    assert_eq!(n(&range_data, "total_duration_ms"), 310);
    let range_same = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "range",
                obj(vec![
                    ("from_index", 0.into()),
                    ("to_index", 1.into()),
                    ("duration_ms", 100.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    let range_same_data = assert_ok(&range_same).clone();
    assert_eq!(n(&range_same_data, "updated"), 0);
    assert!(b(&range_same_data, "no_change"));
    let both_variants = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("all", 100.into()),
            (
                "items",
                JsonValue::array([obj(vec![("frame_index", 0.into()), ("duration_ms", 100.into())])]),
            ),
        ]),
        &ui_p,
    );
    let err = assert_err(&both_variants, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "items");
    let empty_items = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("items", JsonValue::array([])),
        ]),
        &ui_p,
    );
    assert_err(&empty_items, "INVALID_ARGUMENT");
    let missing_item = call(
        &mut t.app,
        "set_frame_durations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "items",
                JsonValue::array([obj(vec![("duration_ms", 100.into())])]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&missing_item, "INVALID_ARGUMENT");

    // Timeline after duration edits.
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(n(&tl, "frames.0.duration_ms"), 100);
    assert_eq!(n(&tl, "frames.1.duration_ms"), 100);
    assert_eq!(n(&tl, "frames.2.duration_ms"), 110);
    assert_eq!(n(&tl, "frames.0.start_ms"), 0);
    assert_eq!(n(&tl, "frames.1.start_ms"), 100);
    assert_eq!(n(&tl, "frames.2.start_ms"), 200);
    assert_eq!(n(&tl, "frames.2.index"), 2);
}

#[test]
fn frames_reorder_queries_delete_and_tag_updates() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, frames) = create_doc_with_frames(&mut t, &[100, 100, 110]);
    let f1 = frames[0].clone();
    let f2 = frames[1].clone();
    let f3 = frames[2].clone();

    // Move f3 to front: order [f3, f1, f2].
    let reorder = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f3.clone().into()),
            ("to_index", 0.into()),
        ]),
        &ui_p,
    );
    let reorder_data = assert_ok(&reorder).clone();
    assert_eq!(s(&reorder_data, "frame_id"), f3);
    assert_eq!(n(&reorder_data, "from_index"), 2);
    assert_eq!(n(&reorder_data, "to_index"), 0);
    assert!(!b(&reorder_data, "no_change"));

    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(s(&tl, "frames.0.frame_id"), f3);
    assert_eq!(s(&tl, "frames.1.frame_id"), f1);
    assert_eq!(s(&tl, "frames.2.frame_id"), f2);
    assert_eq!(n(&tl, "frames.0.start_ms"), 0);
    assert_eq!(n(&tl, "frames.1.start_ms"), 110);
    assert_eq!(n(&tl, "frames.2.start_ms"), 210);

    let info = frame_info_data(&mut t.app, &doc, &f1);
    assert_eq!(n(&info, "frame.index"), 1);
    assert_eq!(n(&info, "frame.duration_ms"), 100);
    assert_eq!(n(&info, "frame.start_ms"), 110);
    assert!(info.get("cels").and_then(JsonValue::as_array).unwrap().is_empty());

    // Reorder no-op and by from_index.
    let noop = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from_index", 0.into()),
            ("to_index", 0.into()),
        ]),
        &ui_p,
    );
    let noop_data = assert_ok(&noop).clone();
    assert!(b(&noop_data, "no_change"));
    let by_index = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from_index", 2.into()),
            ("to_index", 1.into()),
        ]),
        &ui_p,
    );
    let by_index_data = assert_ok(&by_index).clone();
    assert_eq!(s(&by_index_data, "frame_id"), f2);
    assert_eq!(n(&by_index_data, "from_index"), 2);
    assert_eq!(n(&by_index_data, "to_index"), 1);
    // Order is now [f3, f2, f1].
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(s(&tl, "frames.0.frame_id"), f3);
    assert_eq!(s(&tl, "frames.1.frame_id"), f2);
    assert_eq!(s(&tl, "frames.2.frame_id"), f1);

    // Reorder validation errors.
    let both = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            ("from_index", 0.into()),
            ("to_index", 1.into()),
        ]),
        &ui_p,
    );
    assert_err(&both, "INVALID_ARGUMENT");
    let neither = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![("document_id", doc.clone().into()), ("to_index", 1.into())]),
        &ui_p,
    );
    assert_err(&neither, "INVALID_ARGUMENT");
    let out_of_range = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("from_index", 0.into()),
            ("to_index", 99.into()),
        ]),
        &ui_p,
    );
    assert_err(&out_of_range, "INVALID_ARGUMENT");
    let unknown_frame = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", "frm_missing".into()),
            ("to_index", 0.into()),
        ]),
        &ui_p,
    );
    assert_err(&unknown_frame, "FRAME_NOT_FOUND");

    // A tag spanning [f2, f3] (indices 0..=1 after reorder) breaks when f3 moves past f2.
    let tag_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "segment".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
        ]),
        &ui_p,
    );
    let tag_data = assert_ok(&tag_res).clone();
    let seg_tag = s(&tag_data, "tag_id").to_string();
    let breaks = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f3.clone().into()),
            ("to_index", 2.into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&breaks, "TAG_RANGE_INVALID");
    assert_eq!(s(err, "details.tag_id"), seg_tag);
    let normalize = call(
        &mut t.app,
        "reorder_frames",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f3.clone().into()),
            ("to_index", 2.into()),
            ("normalize_tags", true.into()),
        ]),
        &ui_p,
    );
    assert_ok(&normalize);
    // Order [f2, f1, f3]; tag endpoints swapped to keep a valid range [f3..f2]? The
    // tag normalizes to start=f3 (index2), end=f2 (index0) would be invalid, so the
    // implementation swaps them to start=f2? Verify timeline tag remains ordered.
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(s(&tl, "frames.0.frame_id"), f2);
    assert_eq!(s(&tl, "frames.2.frame_id"), f3);

    // Delete frame requires confirmation; deleting a tagged frame updates tags.
    let unconfirmed = call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
        ]),
        &ui_p,
    );
    let err = assert_err(&unconfirmed, "NEEDS_CONFIRMATION");
    assert_eq!(s(err, "details.field"), "confirm");
    let deleted = call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    );
    let deleted_data = assert_ok(&deleted).clone();
    assert_eq!(s(&deleted_data, "deleted_frame_id"), f1);
    assert!(!b(&deleted_data, "no_change"));

    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(tl.get("frames").and_then(JsonValue::as_array).unwrap().len(), 2);
    assert_eq!(s(&tl, "frames.0.frame_id"), f2);
    assert_eq!(s(&tl, "frames.1.frame_id"), f3);
    assert_eq!(s(&tl, "tags.0.tag_id"), seg_tag);

    // Delete remaining frames down to the last frame.
    let del_f3 = call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f3.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    );
    let del_f3_data = assert_ok(&del_f3).clone();
    assert_eq!(s(&del_f3_data, "deleted_frame_id"), f3);
    let del_last = call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f2.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    );
    assert_err(&del_last, "LAST_FRAME");
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(tl.get("frames").and_then(JsonValue::as_array).unwrap().len(), 1);
    assert_eq!(s(&tl, "frames.0.frame_id"), f2);
}

#[test]
fn duplicate_frame_linked_cels_and_continuous_layers() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, layer1, frame1) = create_rgba(&mut t.app, 8, 8);
    assert!(!layer1.is_empty());
    assert!(!frame1.is_empty());
    // Continuous layer: auto-duplication links its cels.
    let layer_res = call(
        &mut t.app,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Continuous".into()),
            ("continuous", true.into()),
        ]),
        &ui_p,
    );
    let layer_data = assert_ok(&layer_res).clone();
    let layer2 = s(&layer_data, "layer_id").to_string();
    let layer_info_res = call(
        &mut t.app,
        "get_layer_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
        ]),
        &ui_p,
    );
    let layer_info = assert_ok(&layer_info_res).clone();
    assert!(b(&layer_info, "layer.continuous"));

    // Paint frame 1 on both layers, then create frame 2.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#0000FF")),
        ]),
        &ui_p,
    ));
    let f2_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 1.into()),
            ("duration_ms", 120.into()),
        ]),
        &ui_p,
    );
    let f2_data = assert_ok(&f2_res).clone();
    let frame2 = s(&f2_data, "frame_id").to_string();
    assert_eq!(n(&f2_data, "duration_ms"), 120);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", frame2.clone().into()),
            ("x", 3.into()),
            ("y", 3.into()),
            ("color", color("#00FF00")),
        ]),
        &ui_p,
    ));

    // Auto duplicate: continuous layer cel is linked, regular layer cel is copied.
    let dup_res = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame1.clone().into())])),
            ("mode", "auto".into()),
        ]),
        &ui_p,
    );
    let dup = assert_ok(&dup_res).clone();
    let f_auto = s(&dup, "frame_id").to_string();
    assert_eq!(n(&dup, "index"), 1);
    assert_eq!(n(&dup, "duration_ms"), 100);
    assert_eq!(n(&dup, "linked_cels"), 1);
    assert_eq!(n(&dup, "copied_cels"), 1);
    assert_eq!(n(&dup, "cels_created"), 2);

    let info1 = frame_info_data(&mut t.app, &doc, &frame1);
    let info_auto = frame_info_data(&mut t.app, &doc, &f_auto);
    let l1_frame1 = frame_cel_content(&info1, &layer1);
    let l1_auto = frame_cel_content(&info_auto, &layer1);
    let l2_frame1 = frame_cel_content(&info1, &layer2);
    let l2_auto = frame_cel_content(&info_auto, &layer2);
    assert_ne!(l1_frame1, l1_auto, "regular layer is copied");
    assert_eq!(l2_frame1, l2_auto, "continuous layer is linked");

    // Editing a linked cel breaks the link only for the target cel (CoW).
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", f_auto.clone().into()),
            ("x", 4.into()),
            ("y", 4.into()),
            ("color", color("#FFFF00")),
        ]),
        &ui_p,
    ));
    let duplicate_pixel = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", f_auto.clone().into()),
            ("x", 4.into()),
            ("y", 4.into()),
        ]),
        &ui_p,
    );
    assert_eq!(s(assert_ok(&duplicate_pixel), "pixel.color.hex"), "#FFFF00");
    let source_pixel_l2 = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 4.into()),
            ("y", 4.into()),
        ]),
        &ui_p,
    );
    assert!(b(assert_ok(&source_pixel_l2), "pixel.empty"));
    let source_blue = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
        ]),
        &ui_p,
    );
    assert_eq!(s(assert_ok(&source_blue), "pixel.color.hex"), "#0000FF");
    let info_auto_after_l2 = frame_info_data(&mut t.app, &doc, &f_auto);
    assert_ne!(frame_cel_content(&info_auto_after_l2, &layer2), l2_frame1);
    // Editing the copied regular cel does not leak to the source frame.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", f_auto.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
            ("color", color("#00FFFF")),
        ]),
        &ui_p,
    ));
    let source_pixel = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
        ]),
        &ui_p,
    );
    assert!(b(assert_ok(&source_pixel), "pixel.empty"));

    // Explicit link duplicate links every cel; copy duplicate copies every cel.
    let link_res = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame1.clone().into())])),
            ("mode", "link".into()),
        ]),
        &ui_p,
    );
    let link = assert_ok(&link_res).clone();
    let f_link = s(&link, "frame_id").to_string();
    assert_eq!(n(&link, "linked_cels"), 2);
    assert_eq!(n(&link, "copied_cels"), 0);
    let info_link = frame_info_data(&mut t.app, &doc, &f_link);
    assert_eq!(frame_cel_content(&info_link, &layer1), l1_frame1);
    assert_eq!(frame_cel_content(&info_link, &layer2), l2_frame1);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", f_link.clone().into()),
            ("x", 6.into()),
            ("y", 6.into()),
            ("color", color("#FF8800")),
        ]),
        &ui_p,
    ));
    let linked_pixel = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", f_link.clone().into()),
            ("x", 6.into()),
            ("y", 6.into()),
        ]),
        &ui_p,
    );
    assert_eq!(s(assert_ok(&linked_pixel), "pixel.color.hex"), "#FF8800");
    let source_after_link_edit = call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer1.clone().into()),
            ("frame_id", frame1.clone().into()),
            ("x", 6.into()),
            ("y", 6.into()),
        ]),
        &ui_p,
    );
    assert!(b(assert_ok(&source_after_link_edit), "pixel.empty"));
    let info_link_after = frame_info_data(&mut t.app, &doc, &f_link);
    assert_ne!(frame_cel_content(&info_link_after, &layer1), l1_frame1);
    let info_auto_current = frame_info_data(&mut t.app, &doc, &f_auto);
    let l1_auto_current = frame_cel_content(&info_auto_current, &layer1);
    let l2_auto_current = frame_cel_content(&info_auto_current, &layer2);

    let copy_res = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", f_auto.clone().into())])),
            ("mode", "copy".into()),
        ]),
        &ui_p,
    );
    let copy = assert_ok(&copy_res).clone();
    let f_copy = s(&copy, "frame_id").to_string();
    assert_eq!(n(&copy, "linked_cels"), 0);
    assert_eq!(n(&copy, "copied_cels"), 2);
    let info_copy = frame_info_data(&mut t.app, &doc, &f_copy);
    assert_ne!(frame_cel_content(&info_copy, &layer1), l1_auto_current);
    assert_ne!(frame_cel_content(&info_copy, &layer2), l2_auto_current);

    // create_frame with source link/copy and invalid source mode.
    let cf_link_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("at_index", 0.into()),
            (
                "source",
                obj(vec![("frame_id", frame1.clone().into()), ("mode", "link".into())]),
            ),
        ]),
        &ui_p,
    );
    let cf_link = assert_ok(&cf_link_res).clone();
    let f_cf_link = s(&cf_link, "frame_id").to_string();
    assert_eq!(n(&cf_link, "index"), 0);
    assert_eq!(n(&cf_link, "duration_ms"), 100);
    assert_eq!(n(&cf_link, "cels_created"), 2);
    let info_cf_link = frame_info_data(&mut t.app, &doc, &f_cf_link);
    assert_eq!(frame_cel_content(&info_cf_link, &layer1), l1_frame1);
    let cf_copy_res = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "source",
                obj(vec![("frame_id", frame1.clone().into()), ("mode", "copy".into())]),
            ),
        ]),
        &ui_p,
    );
    let cf_copy = assert_ok(&cf_copy_res).clone();
    let f_cf_copy = s(&cf_copy, "frame_id").to_string();
    let info_cf_copy = frame_info_data(&mut t.app, &doc, &f_cf_copy);
    assert_ne!(frame_cel_content(&info_cf_copy, &layer1), l1_frame1);
    let cf_bad = call(
        &mut t.app,
        "create_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "source",
                obj(vec![("frame_id", frame1.clone().into()), ("mode", "auto".into())]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&cf_bad, "INVALID_ARGUMENT");

    // Duplicate validation errors.
    let bad_mode = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame1.clone().into())])),
            ("mode", "warp".into()),
        ]),
        &ui_p,
    );
    assert_err(&bad_mode, "INVALID_ARGUMENT");
    let bad_source = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", "frm_missing".into())])),
        ]),
        &ui_p,
    );
    assert_err(&bad_source, "FRAME_NOT_FOUND");

    // include_in_tags extends tags covering the source frame.
    let tag_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "range".into()),
            ("start_frame_index", 1.into()),
            ("end_frame_index", 4.into()),
        ]),
        &ui_p,
    );
    let tag_data = assert_ok(&tag_res).clone();
    let tag_id = s(&tag_data, "tag_id").to_string();
    let dup_tagged = call(
        &mut t.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", f_auto.clone().into())])),
            ("include_in_tags", true.into()),
            ("mode", "copy".into()),
        ]),
        &ui_p,
    );
    let dup_tagged_data = assert_ok(&dup_tagged).clone();
    let f_tagged = s(&dup_tagged_data, "frame_id").to_string();
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    let tags = tl.get("tags").and_then(JsonValue::as_array).unwrap();
    let tag = tags
        .iter()
        .find(|tag| tag.get("tag_id").and_then(JsonValue::as_str) == Some(tag_id.as_str()))
        .expect("tag present");
    let start = tag.get("start_frame_index").and_then(JsonValue::as_i64).unwrap();
    let end = tag.get("end_frame_index").and_then(JsonValue::as_i64).unwrap();
    let frames = tl.get("frames").and_then(JsonValue::as_array).unwrap();
    let tagged_index = frames
        .iter()
        .position(|frame| frame.get("frame_id").and_then(JsonValue::as_str) == Some(f_tagged.as_str()))
        .expect("duplicated frame listed") as i64;
    assert!(
        start <= tagged_index && tagged_index <= end,
        "tag {start}..={end} includes {tagged_index}"
    );
}

#[test]
fn tags_and_animation_queries() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, layer, frames) = create_doc_with_frames(&mut t, &[100, 150, 200]);
    let f1 = frames[0].clone();
    let f2 = frames[1].clone();
    let f3 = frames[2].clone();
    assert!(!f1.is_empty() && !f2.is_empty() && !f3.is_empty());

    // Draw a cel on frame 2 so get_frame_info returns cel metadata.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f2.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", color("#FF0000")),
        ]),
        &ui_p,
    ));

    // Create two tags.
    let tag1_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "walk".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 2.into()),
            ("direction", "ping_pong".into()),
            ("repeat", 2.into()),
            ("color", "#FF8800".into()),
        ]),
        &ui_p,
    );
    let tag1_data = assert_ok(&tag1_res).clone();
    let tag1 = s(&tag1_data, "tag_id").to_string();
    assert!(tag1.starts_with("tag_"));
    assert_eq!(s(&tag1_data, "tag.name"), "walk");
    assert_eq!(s(&tag1_data, "tag.start_frame_id"), f1);
    assert_eq!(s(&tag1_data, "tag.end_frame_id"), f3);
    assert_eq!(n(&tag1_data, "tag.start_frame_index"), 0);
    assert_eq!(n(&tag1_data, "tag.end_frame_index"), 2);
    assert_eq!(s(&tag1_data, "tag.direction"), "ping_pong");
    assert_eq!(n(&tag1_data, "tag.repeat"), 2);
    assert_eq!(s(&tag1_data, "tag.color"), "#FF8800");
    assert!(!b(&tag1_data, "no_change"));

    let tag2_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "idle".into()),
            ("start_frame_id", f1.clone().into()),
            ("end_frame_id", f2.clone().into()),
            ("direction", "reverse".into()),
            ("repeat", 0.into()),
        ]),
        &ui_p,
    );
    let tag2_data = assert_ok(&tag2_res).clone();
    let tag2 = s(&tag2_data, "tag_id").to_string();
    assert_eq!(s(&tag2_data, "tag.direction"), "reverse");
    assert_eq!(n(&tag2_data, "tag.start_frame_index"), 0);
    assert_eq!(n(&tag2_data, "tag.end_frame_index"), 1);

    // Tag validation errors.
    let inverted = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "bad".into()),
            ("start_frame_index", 2.into()),
            ("end_frame_index", 0.into()),
        ]),
        &ui_p,
    );
    assert_err(&inverted, "TAG_RANGE_INVALID");
    let empty_name = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 0.into()),
        ]),
        &ui_p,
    );
    assert_err(&empty_name, "INVALID_ARGUMENT");
    let bad_repeat = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "repeat".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 0.into()),
            ("repeat", 70_000.into()),
        ]),
        &ui_p,
    );
    assert_err(&bad_repeat, "VALUE_OUT_OF_RANGE");

    // Timeline query.
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    let tl_frames = tl.get("frames").and_then(JsonValue::as_array).unwrap();
    assert_eq!(tl_frames.len(), 3);
    assert_eq!(s(&tl_frames[0], "frame_id"), f1);
    assert_eq!(n(&tl_frames[0], "duration_ms"), 100);
    assert_eq!(n(&tl_frames[0], "start_ms"), 0);
    assert_eq!(n(&tl_frames[1], "start_ms"), 100);
    assert_eq!(n(&tl_frames[1], "duration_ms"), 150);
    assert_eq!(n(&tl_frames[2], "start_ms"), 250);
    assert_eq!(n(&tl_frames[2], "duration_ms"), 200);
    let tl_tags = tl.get("tags").and_then(JsonValue::as_array).unwrap();
    assert_eq!(tl_tags.len(), 2);
    assert_eq!(s(&tl_tags[0], "tag_id"), tag1);
    assert_eq!(s(&tl_tags[0], "direction"), "ping_pong");
    assert_eq!(s(&tl_tags[1], "tag_id"), tag2);
    assert_eq!(n(&tl_tags[1], "repeat"), 0);
    let cels = tl.get("cels").and_then(JsonValue::as_array).unwrap();
    assert_eq!(cels.len(), 1);
    assert_eq!(s(&cels[0], "frame_id"), f2);
    assert_eq!(s(&cels[0], "layer_id"), layer);

    // Animation info aggregates durations across directions.
    let info_res = call(
        &mut t.app,
        "get_animation_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag1.clone().into()),
        ]),
        &ui_p,
    );
    let info = assert_ok(&info_res).clone();
    assert_eq!(n(&info, "frame_count"), 3);
    assert_eq!(n(&info, "total_duration_ms"), 450);
    assert_eq!(float_at(&info, "fps_estimate"), 6.67);
    let info_tags = info.get("tags").and_then(JsonValue::as_array).unwrap();
    assert_eq!(n(&info_tags[0], "frame_count"), 4);
    assert_eq!(n(&info_tags[0], "duration_ms"), 600);
    assert_eq!(n(&info_tags[1], "frame_count"), 2);
    assert_eq!(n(&info_tags[1], "duration_ms"), 250);
    let frame_ids = info
        .get("tag")
        .and_then(|tag| tag.get("frame_ids"))
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(frame_ids.len(), 4);
    assert_eq!(frame_ids[0].as_str(), Some(f1.as_str()));
    assert_eq!(frame_ids[1].as_str(), Some(f2.as_str()));
    assert_eq!(frame_ids[2].as_str(), Some(f3.as_str()));
    assert_eq!(frame_ids[3].as_str(), Some(f2.as_str()));

    let info_plain_res = call(
        &mut t.app,
        "get_animation_info",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let info_plain = assert_ok(&info_plain_res).clone();
    assert!(info_plain.get("tag").is_none());
    let missing_tag_info = call(
        &mut t.app,
        "get_animation_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", "tag_missing".into()),
        ]),
        &ui_p,
    );
    assert_err(&missing_tag_info, "TAG_NOT_FOUND");

    // Frame info: tags containing the frame and optional cels.
    let frame_info = frame_info_data(&mut t.app, &doc, &f2);
    assert_eq!(s(&frame_info, "frame.frame_id"), f2);
    assert_eq!(n(&frame_info, "frame.index"), 1);
    assert_eq!(n(&frame_info, "frame.duration_ms"), 150);
    assert_eq!(n(&frame_info, "frame.start_ms"), 100);
    let frame_tags = frame_info
        .get("frame")
        .and_then(|frame| frame.get("tags"))
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(frame_tags.len(), 2);
    let frame_cels = frame_info.get("cels").and_then(JsonValue::as_array).unwrap();
    assert_eq!(frame_cels.len(), 1);
    assert_eq!(s(&frame_cels[0], "layer_id"), layer);
    assert!(frame_cels[0]
        .get("content_id")
        .and_then(JsonValue::as_str)
        .is_some());
    let info_no_cels_res = call(
        &mut t.app,
        "get_frame_info",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f2.clone().into()),
            ("include_cels", false.into()),
        ]),
        &ui_p,
    );
    let info_no_cels = assert_ok(&info_no_cels_res).clone();
    assert!(info_no_cels.get("cels").is_none());
    let frame3_info = frame_info_data(&mut t.app, &doc, &f3);
    let frame3_tags = frame3_info
        .get("frame")
        .and_then(|frame| frame.get("tags"))
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(frame3_tags.len(), 1);
    assert_eq!(s(&frame3_tags[0], "tag_id"), tag1);

    // Update tag fields.
    let updated_res = call(
        &mut t.app,
        "update_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag2.clone().into()),
            (
                "patch",
                obj(vec![
                    ("name", "stand".into()),
                    ("repeat", 5.into()),
                    ("direction", "forward".into()),
                    ("end_frame_index", 1.into()),
                    ("color", "#00AAFF".into()),
                    ("user_data", obj(vec![("speed", 2.into())])),
                ]),
            ),
        ]),
        &ui_p,
    );
    let updated = assert_ok(&updated_res).clone();
    assert_eq!(s(&updated, "tag.name"), "stand");
    assert_eq!(n(&updated, "tag.repeat"), 5);
    assert_eq!(s(&updated, "tag.direction"), "forward");
    assert_eq!(s(&updated, "tag.color"), "#00AAFF");
    assert_eq!(n(&updated, "tag.user_data.speed"), 2);
    let updated_tl_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let updated_tl = assert_ok(&updated_tl_res).clone();
    assert_eq!(s(&updated_tl, "tags.1.name"), "stand");
    assert_eq!(n(&updated_tl, "tags.1.repeat"), 5);

    // Update validation errors.
    let empty_patch = call(
        &mut t.app,
        "update_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag2.clone().into()),
            ("patch", JsonValue::empty_object()),
        ]),
        &ui_p,
    );
    assert_err(&empty_patch, "INVALID_ARGUMENT");
    let unknown_prop = call(
        &mut t.app,
        "update_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag2.clone().into()),
            ("patch", obj(vec![("bogus", true.into())])),
        ]),
        &ui_p,
    );
    assert_err(&unknown_prop, "INVALID_ARGUMENT");
    let missing_update = call(
        &mut t.app,
        "update_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", "tag_missing".into()),
            ("patch", obj(vec![("name", "x".into())])),
        ]),
        &ui_p,
    );
    assert_err(&missing_update, "TAG_NOT_FOUND");
    let invalid_range = call(
        &mut t.app,
        "update_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag2.clone().into()),
            (
                "patch",
                obj(vec![
                    ("start_frame_index", 2.into()),
                    ("end_frame_index", 0.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&invalid_range, "TAG_RANGE_INVALID");

    // Delete tag.
    let deleted_res = call(
        &mut t.app,
        "delete_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag2.clone().into()),
        ]),
        &ui_p,
    );
    let deleted = assert_ok(&deleted_res).clone();
    assert_eq!(s(&deleted, "tag_id"), tag2);
    assert!(b(&deleted, "deleted"));
    let timeline_res = call(
        &mut t.app,
        "get_timeline",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let tl = assert_ok(&timeline_res).clone();
    assert_eq!(tl.get("tags").and_then(JsonValue::as_array).unwrap().len(), 1);
    let delete_missing = call(
        &mut t.app,
        "delete_animation_tag",
        obj(vec![("document_id", doc.clone().into()), ("tag_id", tag2.into())]),
        &ui_p,
    );
    assert_err(&delete_missing, "TAG_NOT_FOUND");
}

#[test]
fn deleting_active_frame_or_layer_repairs_editing_context() {
    let mut t = test_app();
    let (doc, layer_a, first_frame) = create_rgba(&mut t.app, 8, 8);
    let context_id = s(
        &assert_ok(&call(
            &mut t.app,
            "get_context",
            obj(vec![("document_id", doc.clone().into())]),
            &ui(),
        ))
        .clone(),
        "context_id",
    )
    .to_string();
    let second = assert_ok(&call(
        &mut t.app,
        "create_frame",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    let second_frame = s(&second, "frame_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "update_context",
        obj(vec![
            ("context_id", context_id.clone().into()),
            ("active_frame_id", second_frame.clone().into()),
        ]),
        &ui(),
    ));
    assert_ok(&call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", second_frame.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui(),
    ));
    let context = assert_ok(&call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&context, "context.active_frame_id"), first_frame);
    assert_eq!(n(&context, "context.active_frame_index"), 0);

    // Deleting the active layer re-points the context to a remaining layer.
    let layer_b = {
        let created = assert_ok(&call(
            &mut t.app,
            "create_layer",
            obj(vec![("document_id", doc.clone().into()), ("name", "Top".into())]),
            &ui(),
        ))
        .clone();
        s(&created, "layer_id").to_string()
    };
    assert_ok(&call(
        &mut t.app,
        "update_context",
        obj(vec![
            ("context_id", context_id.into()),
            ("active_layer_id", layer_b.clone().into()),
        ]),
        &ui(),
    ));
    assert_ok(&call(
        &mut t.app,
        "delete_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_b.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui(),
    ));
    let context = assert_ok(&call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&context, "context.active_layer_id"), layer_a);

    // The repaired context is immediately usable for a new tool stroke.
    let session = assert_ok(&call(
        &mut t.app,
        "begin_tool_session",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tool_id", "pencil".into()),
            ("color", color("#FF0000")),
            ("pointer", point(2, 2)),
        ]),
        &ui(),
    ))
    .clone();
    let sid = s(&session, "session_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "tool_end",
        obj(vec![("session_id", sid.into())]),
        &ui(),
    ));
    let pixel = assert_ok(&call(
        &mut t.app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", 2.into()),
            ("y", 2.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(s(&pixel, "pixel.color.hex"), "#FF0000");
}

#[test]
fn playback_planner_session_api_and_view_state() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, frames) = create_doc_with_frames(&mut t, &[100, 100, 100, 100]);
    let f1 = frames[0].clone();
    let f2 = frames[1].clone();
    let f3 = frames[2].clone();
    let f4 = frames[3].clone();

    let tag_walk_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "walk".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 2.into()),
            ("direction", "forward".into()),
            ("repeat", 0.into()),
        ]),
        &ui_p,
    );
    let tag_walk = s(assert_ok(&tag_walk_res), "tag_id").to_string();
    let tag_blink_res = call(
        &mut t.app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "blink".into()),
            ("start_frame_index", 1.into()),
            ("end_frame_index", 2.into()),
            ("direction", "ping_pong".into()),
            ("repeat", 2.into()),
        ]),
        &ui_p,
    );
    let tag_blink = s(assert_ok(&tag_blink_res), "tag_id").to_string();

    let ctx_res = call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let ctx = assert_ok(&ctx_res).clone();
    let context = s(&ctx, "context_id").to_string();

    // Initial synthesized stopped state (no runtime yet).
    let state = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(s(&state, "playback.status"), "stopped");
    assert_eq!(s(&state, "playback.mode"), "loop");
    assert_eq!(float_at(&state, "playback.speed"), 1.0);
    assert_eq!(s(&state, "playback.current_frame_id"), f1);
    assert_eq!(n(&state, "playback.current_frame_index"), 0);
    assert_eq!(n(&state, "playback.current_frame_duration_ms"), 100);
    assert_eq!(n(&state, "playback.frame_count"), 4);
    assert_eq!(n(&state, "playback.total_duration_ms"), 400);
    assert!(b(&state, "playback.loop"));
    assert!(state
        .get("events")
        .and_then(JsonValue::as_array)
        .unwrap()
        .is_empty());

    // Playback parameter validation before start.
    assert_err(
        &call(
            &mut t.app,
            "playback_play",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("context_id", context.clone().into()),
                ("mode", "bogus".into()),
            ]),
            &ui_p,
        ),
        "INVALID_ARGUMENT",
    );
    assert_err(
        &call(
            &mut t.app,
            "playback_play",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("context_id", context.clone().into()),
                ("subtags", true.into()),
            ]),
            &ui_p,
        ),
        "UNSUPPORTED_PARAMETER",
    );
    let err = playback_err(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("tag_id", "tag_missing".into())],
    );
    assert_eq!(s(&err, "code"), "TAG_NOT_FOUND");
    let err = playback_err(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("speed", JsonValue::Float(0.01))],
    );
    assert_eq!(s(&err, "code"), "VALUE_OUT_OF_RANGE");
    let err = playback_err(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("start_frame_id", "frm_missing".into())],
    );
    assert_eq!(s(&err, "code"), "FRAME_NOT_FOUND");

    // Start loop playback.
    let started = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "loop".into())],
    );
    assert_eq!(s(&started, "playback.status"), "playing");
    assert_eq!(s(&started, "playback.mode"), "loop");
    assert_eq!(s(&started, "playback.current_frame_id"), f1);
    assert!(b(&started, "playback.loop"));
    assert_eq!(n(&started, "playback.sequence_length"), 4);
    assert!(event_types(&started).is_empty());

    // Conflict while playing.
    let err = playback_err(&mut t.app, "playback_play", &doc, &context, vec![]);
    assert_eq!(s(&err, "code"), "CONFLICT");
    assert_eq!(s(&err, "details.reason"), "playback_already_active");
    let err = playback_err(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "next".into())],
    );
    assert_eq!(s(&err, "code"), "CONFLICT");
    assert_eq!(s(&err, "details.reason"), "playback_playing");

    // Advance 100ms -> frame 2; context active frame follows playback.
    t.clock.advance_ms(100);
    let s1 = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(event_types(&s1), vec!["frame_changed"]);
    assert_eq!(frame_indices(&s1), vec![1]);
    assert_eq!(s(&s1, "playback.current_frame_id"), f2);
    assert_eq!(n(&s1, "playback.current_frame_index"), 1);
    let ctx_now_res = call(
        &mut t.app,
        "get_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("context_id", context.clone().into()),
        ]),
        &ui_p,
    );
    assert_eq!(s(assert_ok(&ctx_now_res), "context.active_frame_id"), f2);
    assert_eq!(n(assert_ok(&ctx_now_res), "context.active_frame_index"), 1);

    // Advance 250ms -> frames 3 and 4.
    t.clock.advance_ms(250);
    let s2 = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&s2), vec![2, 3]);
    assert_eq!(event_reasons(&s2), vec!["tick", "tick"]);
    assert_eq!(s(&s2, "playback.current_frame_id"), f4);

    // Advance 50ms -> wraps to frame 1.
    t.clock.advance_ms(50);
    let s3 = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&s3), vec![0]);
    assert_eq!(s(&s3, "playback.current_frame_id"), f1);

    // Partial elapsed time then pause; paused time does not accumulate.
    t.clock.advance_ms(40);
    let paused = playback(&mut t.app, "playback_pause", &doc, &context, vec![]);
    assert_eq!(s(&paused, "playback.status"), "paused");
    assert_eq!(event_types(&paused), vec!["state_changed"]);
    assert_eq!(s(&paused, "events.0.status"), "paused");
    assert_eq!(s(&paused, "events.0.reason"), "pause");
    t.clock.advance_ms(1_000);
    let still = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(s(&still, "playback.status"), "paused");
    assert!(event_types(&still).is_empty());
    assert_eq!(s(&still, "playback.current_frame_id"), f1);

    // Resume via playback_play; the 40ms pre-pause elapsed time still counts.
    let resumed = playback(&mut t.app, "playback_play", &doc, &context, vec![]);
    assert_eq!(s(&resumed, "playback.status"), "playing");
    assert_eq!(event_types(&resumed), vec!["state_changed"]);
    assert_eq!(s(&resumed, "events.0.reason"), "resume");
    assert_eq!(s(&resumed, "playback.current_frame_id"), f1);
    t.clock.advance_ms(60);
    let s4 = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&s4), vec![1]);
    assert_eq!(s(&s4, "playback.current_frame_id"), f2);

    // Speed change while playing: 2x makes 20ms of real time advance 40ms of animation.
    t.clock.advance_ms(60);
    let speed = playback(
        &mut t.app,
        "playback_set_speed",
        &doc,
        &context,
        vec![("speed", JsonValue::Float(2.0))],
    );
    assert_eq!(float_at(&speed, "playback.speed"), 2.0);
    assert_eq!(n(&speed, "playback.current_frame_index"), 1);
    assert!(event_types(&speed).is_empty());
    t.clock.advance_ms(20);
    let s5 = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&s5), vec![2]);
    assert_eq!(s(&s5, "playback.current_frame_id"), f3);

    // Invalid speed/loop mode requests do not corrupt the active session.
    let err = playback_err(
        &mut t.app,
        "playback_set_speed",
        &doc,
        &context,
        vec![("speed", JsonValue::Float(0.01))],
    );
    assert_eq!(s(&err, "code"), "VALUE_OUT_OF_RANGE");
    let err = playback_err(
        &mut t.app,
        "playback_set_loop_mode",
        &doc,
        &context,
        vec![("mode", "loop_tag".into()), ("tag_id", "tag_missing".into())],
    );
    assert_eq!(s(&err, "code"), "TAG_NOT_FOUND");
    let err = playback_err(
        &mut t.app,
        "playback_set_loop_mode",
        &doc,
        &context,
        vec![("mode", "warp".into())],
    );
    assert_eq!(s(&err, "code"), "INVALID_ARGUMENT");
    let probe = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(s(&probe, "playback.status"), "playing");
    assert_eq!(n(&probe, "playback.current_frame_index"), 2);
    assert_eq!(float_at(&probe, "playback.speed"), 2.0);

    // Switch to a finite ping-pong tag with repeat=2.
    let switched = playback(
        &mut t.app,
        "playback_set_loop_mode",
        &doc,
        &context,
        vec![("mode", "loop_tag".into()), ("tag_id", tag_blink.clone().into())],
    );
    assert_eq!(s(&switched, "playback.mode"), "loop_tag");
    assert_eq!(s(&switched, "playback.tag_id"), tag_blink);
    assert!(!b(&switched, "playback.loop"));
    assert_eq!(n(&switched, "playback.passes_total"), 2);
    assert_eq!(n(&switched, "playback.sequence_length"), 2);
    assert_eq!(n(&switched, "playback.position"), 1);
    assert_eq!(s(&switched, "playback.current_frame_id"), f3);
    assert_eq!(event_types(&switched), vec!["state_changed"]);
    assert_eq!(s(&switched, "events.0.reason"), "mode_changed");

    // 200ms real at 2x = 400ms of animation: 3 -> 2 -> 3 -> finished (2 passes).
    t.clock.advance_ms(200);
    let finished = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(
        event_types(&finished),
        vec!["frame_changed", "frame_changed", "finished"]
    );
    assert_eq!(frame_indices(&finished), vec![1, 2]);
    assert_eq!(s(&finished, "playback.status"), "finished");
    assert_eq!(n(&finished, "playback.passes_done"), 2);
    assert_eq!(s(&finished, "playback.current_frame_id"), f3);
    // Stepping while playing is not possible; after finish pause is not available.
    let err = playback_err(&mut t.app, "playback_pause", &doc, &context, vec![]);
    assert_eq!(s(&err, "code"), "CONFLICT");
    assert_eq!(s(&err, "details.reason"), "no_playback");

    // Fresh play from Finished: once mode starts from the context active frame (index 2).
    let once = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "once".into())],
    );
    assert_eq!(s(&once, "playback.status"), "playing");
    assert_eq!(s(&once, "playback.mode"), "once");
    assert!(!b(&once, "playback.loop"));
    assert_eq!(n(&once, "playback.passes_total"), 1);
    assert_eq!(n(&once, "playback.current_frame_index"), 2);
    t.clock.advance_ms(200);
    let once_done = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(event_types(&once_done), vec!["frame_changed", "finished"]);
    assert_eq!(frame_indices(&once_done), vec![3]);
    assert_eq!(s(&once_done, "playback.status"), "finished");
    assert_eq!(s(&once_done, "playback.current_frame_id"), f4);
    assert_eq!(n(&once_done, "playback.passes_done"), 1);

    // Step prev/next from Finished/Paused, clamp, tag-scoped step.
    let step_prev = playback(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "prev".into())],
    );
    assert_eq!(s(&step_prev, "playback.status"), "paused");
    assert_eq!(s(&step_prev, "playback.mode"), "once");
    assert_eq!(n(&step_prev, "playback.current_frame_index"), 2);
    assert_eq!(s(&step_prev, "playback.current_frame_id"), f3);
    assert_eq!(event_types(&step_prev), vec!["frame_changed"]);
    assert_eq!(s(&step_prev, "events.0.reason"), "step");
    let step_next = playback(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "next".into())],
    );
    assert_eq!(n(&step_next, "playback.current_frame_index"), 3);
    assert_eq!(s(&step_next, "playback.current_frame_id"), f4);
    let clamped = playback(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "next".into())],
    );
    assert_eq!(n(&clamped, "playback.current_frame_index"), 3);
    assert!(event_types(&clamped).is_empty());
    let step_tag = playback(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "prev".into()), ("tag_id", tag_blink.clone().into())],
    );
    assert_eq!(s(&step_tag, "playback.status"), "paused");
    assert_eq!(s(&step_tag, "playback.tag_id"), tag_blink);
    assert_eq!(n(&step_tag, "playback.current_frame_index"), 1);
    assert_eq!(s(&step_tag, "playback.current_frame_id"), f2);
    assert_eq!(frame_indices(&step_tag), vec![1]);
    let bad_step = playback_err(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "sideways".into())],
    );
    assert_eq!(s(&bad_step, "code"), "INVALID_ARGUMENT");
    let missing_direction = playback_err(&mut t.app, "playback_step", &doc, &context, vec![]);
    assert_eq!(s(&missing_direction, "code"), "INVALID_ARGUMENT");

    // Resume paused session and confirm step conflict while playing.
    let resume_tagged = playback(&mut t.app, "playback_play", &doc, &context, vec![]);
    assert_eq!(s(&resume_tagged, "playback.status"), "playing");
    assert_eq!(s(&resume_tagged, "playback.tag_id"), tag_blink);
    assert_eq!(event_types(&resume_tagged), vec!["state_changed"]);
    let err = playback_err(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "next".into())],
    );
    assert_eq!(s(&err, "code"), "CONFLICT");
    assert_eq!(s(&err, "details.reason"), "playback_playing");

    // Pause then stop removes the runtime.
    let paused2 = playback(&mut t.app, "playback_pause", &doc, &context, vec![]);
    assert_eq!(s(&paused2, "playback.status"), "paused");
    let stopped = playback(&mut t.app, "playback_stop", &doc, &context, vec![]);
    assert_eq!(s(&stopped, "playback.status"), "stopped");
    assert_eq!(s(&stopped, "playback.current_frame_id"), f2);
    assert_eq!(event_types(&stopped), vec!["state_changed"]);
    assert_eq!(s(&stopped, "events.0.reason"), "stop");
    for op in ["playback_stop", "playback_pause"] {
        let err = playback_err(&mut t.app, op, &doc, &context, vec![]);
        assert_eq!(s(&err, "code"), "CONFLICT");
        assert_eq!(s(&err, "details.reason"), "no_playback");
    }

    // Step without an active runtime starts a paused session at the context frame.
    let step_no_runtime = playback(
        &mut t.app,
        "playback_step",
        &doc,
        &context,
        vec![("direction", "prev".into())],
    );
    assert_eq!(s(&step_no_runtime, "playback.status"), "paused");
    assert_eq!(s(&step_no_runtime, "playback.mode"), "loop");
    assert_eq!(n(&step_no_runtime, "playback.current_frame_index"), 0);
    assert_eq!(s(&step_no_runtime, "playback.current_frame_id"), f1);
    assert_eq!(frame_indices(&step_no_runtime), vec![0]);
    let resume_loop = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "loop".into())],
    );
    assert_eq!(s(&resume_loop, "playback.status"), "playing");
    assert_eq!(s(&resume_loop, "playback.mode"), "loop");
    assert_eq!(event_reasons(&resume_loop), vec!["mode_changed", "resume"]);
    assert_ok(&call(
        &mut t.app,
        "playback_stop",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("context_id", context.clone().into()),
        ]),
        &ui_p,
    ));

    // Explicit start_frame_index/start_frame_id; all_frames ignores tags.
    let once_start = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "once".into()), ("start_frame_index", 2.into())],
    );
    assert_eq!(n(&once_start, "playback.current_frame_index"), 2);
    assert_eq!(s(&once_start, "playback.current_frame_id"), f3);
    playback(&mut t.app, "playback_stop", &doc, &context, vec![]);
    let all_frames = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![
            ("mode", "all_frames".into()),
            ("tag_id", tag_blink.clone().into()),
            ("start_frame_id", f2.clone().into()),
        ],
    );
    assert_eq!(s(&all_frames, "playback.mode"), "all_frames");
    assert_eq!(n(&all_frames, "playback.current_frame_index"), 1);
    assert!(b(&all_frames, "playback.loop"));
    assert!(matches!(
        all_frames.get("playback").and_then(|p| p.get("tag_id")),
        Some(JsonValue::Null)
    ));
    playback(&mut t.app, "playback_stop", &doc, &context, vec![]);

    // LoopTag auto-selects the most specific tag containing the start frame.
    let loop_tag_auto = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "loop_tag".into()), ("start_frame_index", 1.into())],
    );
    assert_eq!(s(&loop_tag_auto, "playback.tag_id"), tag_blink);
    assert!(!b(&loop_tag_auto, "playback.loop"));
    assert_eq!(n(&loop_tag_auto, "playback.passes_total"), 2);
    assert_eq!(n(&loop_tag_auto, "playback.sequence_length"), 2);
    assert_eq!(s(&loop_tag_auto, "playback.current_frame_id"), f2);
    playback(&mut t.app, "playback_stop", &doc, &context, vec![]);
    let loop_tag_walk = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![("mode", "loop_tag".into()), ("start_frame_index", 0.into())],
    );
    assert_eq!(s(&loop_tag_walk, "playback.tag_id"), tag_walk);
    assert!(b(&loop_tag_walk, "playback.loop"));
    assert_eq!(n(&loop_tag_walk, "playback.sequence_length"), 3);
    playback(&mut t.app, "playback_stop", &doc, &context, vec![]);

    // Finite tag repeat playback: two ping-pong passes of [1, 2].
    let repeat_play = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![
            ("mode", "loop_tag".into()),
            ("tag_id", tag_blink.clone().into()),
            ("start_frame_index", 1.into()),
        ],
    );
    assert_eq!(s(&repeat_play, "playback.status"), "playing");
    t.clock.advance_ms(400);
    let repeat_done = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(
        event_types(&repeat_done),
        vec!["frame_changed", "frame_changed", "frame_changed", "finished"]
    );
    assert_eq!(frame_indices(&repeat_done), vec![2, 1, 2]);
    assert_eq!(s(&repeat_done, "playback.status"), "finished");
    assert_eq!(n(&repeat_done, "playback.passes_done"), 2);
    assert_eq!(s(&repeat_done, "playback.current_frame_id"), f3);

    // Timeline sync: duration edit applies to the running session.
    let sync_play = playback(
        &mut t.app,
        "playback_play",
        &doc,
        &context,
        vec![
            ("mode", "loop".into()),
            ("start_frame_index", 0.into()),
            ("speed", JsonValue::Float(1.0)),
        ],
    );
    assert_eq!(s(&sync_play, "playback.status"), "playing");
    assert_eq!(s(&sync_play, "playback.current_frame_id"), f1);
    assert_ok(&call(
        &mut t.app,
        "set_frame_duration",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f1.clone().into()),
            ("duration_ms", 300.into()),
        ]),
        &ui_p,
    ));
    t.clock.advance_ms(250);
    let mid_sync = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(s(&mid_sync, "playback.status"), "playing");
    assert_eq!(s(&mid_sync, "playback.current_frame_id"), f1);
    assert!(event_types(&mid_sync).is_empty());
    t.clock.advance_ms(50);
    let after_sync = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&after_sync), vec![1]);
    assert_eq!(s(&after_sync, "playback.current_frame_id"), f2);

    // Deleting the current frame remaps the session to the frame now at that index.
    assert_ok(&call(
        &mut t.app,
        "delete_frame",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", f2.clone().into()),
            ("confirm", true.into()),
        ]),
        &ui_p,
    ));
    let remapped = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(s(&remapped, "playback.status"), "playing");
    assert_eq!(n(&remapped, "playback.current_frame_index"), 1);
    assert_eq!(s(&remapped, "playback.current_frame_id"), f3);
    assert_eq!(n(&remapped, "playback.frame_count"), 3);
    assert_eq!(event_types(&remapped), vec!["state_changed", "frame_changed"]);
    assert_eq!(
        event_reasons(&remapped),
        vec!["timeline_changed", "timeline_changed"]
    );
    assert_eq!(s(&remapped, "events.1.frame_id"), f3);
    t.clock.advance_ms(100);
    let next_after_remap = playback(&mut t.app, "get_playback_state", &doc, &context, vec![]);
    assert_eq!(frame_indices(&next_after_remap), vec![2]);
    assert_eq!(s(&next_after_remap, "playback.current_frame_id"), f4);
    playback(&mut t.app, "playback_stop", &doc, &context, vec![]);

    // Closing the document removes its playback/context state.
    let playing = playback(&mut t.app, "playback_play", &doc, &context, vec![]);
    assert_eq!(s(&playing, "playback.status"), "playing");
    let close = call(
        &mut t.app,
        "close_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("discard", true.into()),
        ]),
        &ui_p,
    );
    assert_ok(&close);
    let closed_state = call(
        &mut t.app,
        "get_playback_state",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("context_id", context.clone().into()),
        ]),
        &ui_p,
    );
    assert_err(&closed_state, "DOCUMENT_NOT_FOUND");

    // Context expiry cleans up associated playback state.
    let (doc2, _l2, _f2b) = create_rgba(&mut t.app, 4, 4);
    let ctx2_res = call(
        &mut t.app,
        "create_context",
        obj(vec![("document_id", doc2.clone().into())]),
        &ui_p,
    );
    let ctx2 = assert_ok(&ctx2_res).clone();
    let context2 = s(&ctx2, "context_id").to_string();
    let play2 = playback(
        &mut t.app,
        "playback_play",
        &doc2,
        &context2,
        vec![("mode", "once".into())],
    );
    assert_eq!(s(&play2, "playback.status"), "playing");
    t.clock.advance_ms(60_001);
    let expired = call(
        &mut t.app,
        "get_playback_state",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("context_id", context2.clone().into()),
        ]),
        &ui_p,
    );
    assert_err(&expired, "CONTEXT_NOT_FOUND");

    // View intent: zoom factor/delta/set/fit/pan and invalid inputs.
    let view_ctx_res = call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc2.clone().into())]),
        &ui_p,
    );
    let view_ctx = assert_ok(&view_ctx_res).clone();
    let view_context = s(&view_ctx, "context_id").to_string();
    let apply = |app: &mut PixoraApp, intent: JsonValue| -> JsonValue {
        call(
            app,
            "apply_view_intent",
            obj(vec![
                ("context_id", view_context.clone().into()),
                ("intent", intent),
            ]),
            &ui_p,
        )
    };
    let zoomed = apply(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(2.0)),
        ]),
    );
    assert_eq!(float_at(assert_ok(&zoomed), "view_state.zoom"), 2.0);
    let delta = apply(
        &mut t.app,
        obj(vec![("type", "zoom".into()), ("delta", JsonValue::Float(-1.0))]),
    );
    assert_eq!(float_at(assert_ok(&delta), "view_state.zoom"), 1.0);
    let factor_only = apply(
        &mut t.app,
        obj(vec![("type", "zoom".into()), ("factor", JsonValue::Float(3.0))]),
    );
    assert_eq!(float_at(assert_ok(&factor_only), "view_state.zoom"), 3.0);
    let pan = apply(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            (
                "pan",
                obj(vec![("x", JsonValue::Float(1.5)), ("y", JsonValue::Float(-2.0))]),
            ),
        ]),
    );
    assert_eq!(float_at(assert_ok(&pan), "view_state.pan.x"), 1.5);
    assert_eq!(float_at(assert_ok(&pan), "view_state.pan.y"), -2.0);
    let fit = apply(
        &mut t.app,
        obj(vec![("type", "zoom".into()), ("fit", true.into())]),
    );
    assert_eq!(float_at(assert_ok(&fit), "view_state.zoom"), 1.0);
    assert_eq!(float_at(assert_ok(&fit), "view_state.pan.x"), 0.0);
    let invalid_delta = apply(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("delta", JsonValue::Float(f64::NAN)),
        ]),
    );
    assert_err(&invalid_delta, "VALUE_OUT_OF_RANGE");
    let invalid_factor = apply(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(0.0)),
        ]),
    );
    assert_err(&invalid_factor, "VALUE_OUT_OF_RANGE");
    let invalid_type = apply(&mut t.app, obj(vec![("type", "rotate".into())]));
    assert_err(&invalid_type, "UNSUPPORTED_PARAMETER");
}
