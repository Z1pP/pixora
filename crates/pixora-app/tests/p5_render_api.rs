//! P5 render-tile API tests: scene tiles/caching, onion preview tiles,
//! staged overlays, invalidations and view intents.

mod common;

use common::*;
use pixora_app::{base64_decode, JsonValue, PixoraApp};

fn rgba_tile(tile: &JsonValue) -> Vec<u8> {
    base64_decode(s(tile, "rgba_base64")).expect("valid rgba_base64")
}

fn pixel_at(bytes: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let offset = (y * width + x) * 4;
    [
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]
}

fn tile_params(doc: &str, tiles: JsonValue) -> JsonValue {
    obj(vec![("document_id", doc.into()), ("tiles", tiles)])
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

fn tile_at(data: &JsonValue, index: usize) -> &JsonValue {
    &data
        .get("tiles")
        .and_then(JsonValue::as_array)
        .unwrap_or_else(|| panic!("missing tiles in {}", data.to_json_string()))[index]
}
fn two_tiles() -> JsonValue {
    JsonValue::array([
        obj(vec![("tx", 0.into()), ("ty", 0.into())]),
        obj(vec![("tx", 2.into()), ("ty", 1.into())]),
    ])
}

#[test]
fn render_tiles_scene_cache_regions_background_onion_and_errors() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, frame) = create_rgba(&mut t.app, 150, 100);
    // Filled red rectangle in tile (0,0).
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
            ("color", color("#FF0000FF")),
        ]),
        &ui_p,
    ));

    // Explicit tiles: per-tile geometry, x/y origin, RGBA payload.
    let data = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(&doc, two_tiles()),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&data, "document_id"), doc);
    assert_eq!(s(&data, "frame_id"), frame);
    assert_eq!(n(&data, "frame_index"), 0);
    assert_eq!(n(&data, "tile_size"), 64);
    assert!(!b(&data, "staged"));
    assert!(!b(&data, "preview"));
    let tiles = data.get("tiles").and_then(JsonValue::as_array).unwrap();
    assert_eq!(tiles.len(), 2);
    // Tile (0,0): 64x64, red at (5,5), transparent elsewhere.
    assert_eq!((n(&tiles[0], "tx"), n(&tiles[0], "ty")), (0, 0));
    assert_eq!((n(&tiles[0], "x"), n(&tiles[0], "y")), (0, 0));
    assert_eq!((n(&tiles[0], "width"), n(&tiles[0], "height")), (64, 64));
    let bytes0 = rgba_tile(&tiles[0]);
    assert_eq!(bytes0.len(), 64 * 64 * 4);
    assert_eq!(pixel_at(&bytes0, 64, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes0, 64, 40, 40), [0, 0, 0, 0]);
    // Tile (2,1): edge tile clipped to 22x36 at canvas (128,64).
    assert_eq!((n(&tiles[1], "tx"), n(&tiles[1], "ty")), (2, 1));
    assert_eq!((n(&tiles[1], "x"), n(&tiles[1], "y")), (128, 64));
    assert_eq!((n(&tiles[1], "width"), n(&tiles[1], "height")), (22, 36));
    let bytes1 = rgba_tile(&tiles[1]);
    assert_eq!(bytes1.len(), 22 * 36 * 4);
    assert!(bytes1.iter().all(|byte| *byte == 0));
    assert_eq!(s(&tiles[0], "token"), s(&data, "scene_token"));
    assert_eq!(s(&tiles[1], "token"), s(&data, "scene_token"));
    assert_eq!(s(&data, "render_token"), s(&data, "scene_token"));
    let token_before = s(&data, "scene_token").to_string();

    // Second call hits the scene cache.
    let stats_before = t.app.render_cache_stats();
    let data_second = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(&doc, two_tiles()),
        &ui_p,
    ))
    .clone();
    assert_eq!(s(&data_second, "scene_token"), token_before);
    let stats_after = t.app.render_cache_stats();
    assert!(
        n(&stats_after, "scene.hits") > n(&stats_before, "scene.hits"),
        "expected scene cache hits to grow: {} vs {}",
        stats_after.to_json_string(),
        stats_before.to_json_string()
    );
    assert_eq!(n(&stats_after, "scene.misses"), n(&stats_before, "scene.misses"));

    // Deterministic payload across identical requests.
    assert_eq!(rgba_tile(tile_at(&data_second, 0)), bytes0);

    // Background option is baked into tiles at canvas coordinates.
    let mut bg_params = tile_params(&doc, two_tiles());
    if let Some(map) = bg_params.as_object_mut() {
        map.insert("options".into(), obj(vec![("background", "#112233".into())]));
    }
    let bg_data = assert_ok(&call(&mut t.app, "get_render_tiles", bg_params.clone(), &ui_p)).clone();
    assert_eq!(s(&bg_data, "scene_token"), token_before);
    assert_ne!(s(&bg_data, "render_token"), token_before);
    assert_eq!(s(tile_at(&bg_data, 0), "token"), s(&bg_data, "render_token"));
    let bg_tile = tile_at(&bg_data, 0);
    let bg_bytes = rgba_tile(bg_tile);
    assert_eq!(pixel_at(&bg_bytes, 64, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bg_bytes, 64, 40, 40), [0x11, 0x22, 0x33, 0xFF]);
    let bg_tile1 = tile_at(&bg_data, 1);
    assert_eq!(pixel_at(&rgba_tile(bg_tile1), 22, 0, 0), [0x11, 0x22, 0x33, 0xFF]);
    // Checker background uses 8x8 cells.
    let mut checker_params = bg_params;
    if let Some(map) = checker_params.as_object_mut() {
        map.insert("options".into(), obj(vec![("background", "checker".into())]));
    }
    let checker = assert_ok(&call(&mut t.app, "get_render_tiles", checker_params, &ui_p)).clone();
    let checker_bytes = rgba_tile(tile_at(&checker, 0));
    assert_eq!(pixel_at(&checker_bytes, 64, 40, 40), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&checker_bytes, 64, 40 + 8, 40), [204, 204, 204, 255]);

    // Region request expands to overlapping tiles in row-major order.
    let region_data = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "region",
                obj(vec![
                    ("x", 120.into()),
                    ("y", 60.into()),
                    ("width", 30.into()),
                    ("height", 40.into()),
                ]),
            ),
        ]),
        &ui_p,
    ))
    .clone();
    let region_tiles = region_data.get("tiles").and_then(JsonValue::as_array).unwrap();
    let coords: Vec<(i64, i64)> = region_tiles
        .iter()
        .map(|tile| (n(tile, "tx"), n(tile, "ty")))
        .collect();
    assert_eq!(coords, vec![(1, 0), (2, 0), (1, 1), (2, 1)]);
    // Duplicate tile requests are deduplicated preserving order.
    let dedup = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(
            &doc,
            JsonValue::array([
                obj(vec![("tx", 1.into()), ("ty", 0.into())]),
                obj(vec![("tx", 0.into()), ("ty", 0.into())]),
                obj(vec![("tx", 1.into()), ("ty", 0.into())]),
            ]),
        ),
        &ui_p,
    ))
    .clone();
    assert_eq!(dedup.get("tiles").and_then(JsonValue::as_array).unwrap().len(), 2);

    // A scene change updates the token and returns fresh pixels.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 10.into()),
            ("y", 10.into()),
            ("color", color("#00FF00FF")),
        ]),
        &ui_p,
    ));
    let fresh = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(
            &doc,
            JsonValue::array([obj(vec![("tx", 0.into()), ("ty", 0.into())])]),
        ),
        &ui_p,
    ))
    .clone();
    assert_ne!(s(&fresh, "scene_token"), token_before);
    let fresh_bytes = rgba_tile(tile_at(&fresh, 0));
    assert_eq!(pixel_at(&fresh_bytes, 64, 10, 10), [0, 255, 0, 255]);

    // Errors: missing selection, conflicting selectors, bad tiles, unknown options.
    let missing = call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    );
    let err = assert_err(&missing, "INVALID_ARGUMENT");
    assert_eq!(s(err, "details.field"), "tiles");
    let both = call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("tiles", two_tiles()),
            (
                "region",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 8.into()),
                    ("height", 8.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&both, "INVALID_ARGUMENT");
    for bad_tiles in [
        JsonValue::array([obj(vec![("tx", 99.into()), ("ty", 0.into())])]),
        JsonValue::array([obj(vec![("tx", (-1i64).into()), ("ty", 0.into())])]),
        JsonValue::array([obj(vec![("tx", 0.into()), ("ty", 0.into()), ("extra", 1.into())])]),
        JsonValue::array([obj(vec![("tx", "zero".into()), ("ty", 0.into())])]),
        JsonValue::array([]),
        JsonValue::array(
            (0..257)
                .map(|index| obj(vec![("tx", (index % 3).into()), ("ty", ((index / 3) % 2).into())]))
                .collect::<Vec<_>>(),
        ),
    ] {
        let response = call(
            &mut t.app,
            "get_render_tiles",
            tile_params(&doc, bad_tiles),
            &ui_p,
        );
        assert_eq!(
            response.get("ok").and_then(JsonValue::as_bool),
            Some(false),
            "expected error: {}",
            response.to_json_string()
        );
    }
    let bad_region = call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "region",
                obj(vec![
                    ("x", 200.into()),
                    ("y", 200.into()),
                    ("width", 10.into()),
                    ("height", 10.into()),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&bad_region, "OUT_OF_BOUNDS");
    let bad_option = call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.into()),
            ("tiles", two_tiles()),
            ("options", obj(vec![("unknown", true.into())])),
        ]),
        &ui_p,
    );
    assert_err(&bad_option, "INVALID_ARGUMENT");
    let missing_doc = call(
        &mut t.app,
        "get_render_tiles",
        tile_params("doc_missing", two_tiles()),
        &ui_p,
    );
    assert_err(&missing_doc, "DOCUMENT_NOT_FOUND");

    // Multi-frame document: onion preview tiles use the preview cache only.
    let mut t2 = test_app();
    let (doc2, _l2, frame1) = create_rgba(&mut t2.app, 96, 64);
    assert_ok(&call(
        &mut t2.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 20.into()),
                    ("height", 20.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#FF0000FF")),
        ]),
        &ui_p,
    ));
    let dup = assert_ok(&call(
        &mut t2.app,
        "duplicate_frame",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame1.clone().into())])),
            ("mode", "copy".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let frame2 = s(&dup, "frame_id").to_string();
    // Clear the duplicated red rectangle on frame 2 so the frame-1 ghost is visible.
    assert_ok(&call(
        &mut t2.app,
        "erase_area",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 24.into()),
                    ("height", 24.into()),
                ]),
            ),
        ]),
        &ui_p,
    ));
    assert_ok(&call(
        &mut t2.app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 40.into()),
                    ("y", 20.into()),
                    ("width", 20.into()),
                    ("height", 20.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#0000FFFF")),
        ]),
        &ui_p,
    ));
    let tile_list = JsonValue::array([
        obj(vec![("tx", 0.into()), ("ty", 0.into())]),
        obj(vec![("tx", 1.into()), ("ty", 0.into())]),
    ]);
    let stats_scene_before = t2.app.render_cache_stats();
    let onion_params = obj(vec![
        ("document_id", doc2.clone().into()),
        ("frame_id", frame2.clone().into()),
        ("tiles", tile_list.clone()),
        (
            "options",
            obj(vec![(
                "onion_skin",
                obj(vec![
                    ("enabled", true.into()),
                    ("prev_frames", 1.into()),
                    ("next_frames", 0.into()),
                    ("type", "red_blue_tint".into()),
                ]),
            )]),
        ),
    ]);
    let onion_first = assert_ok(&call(
        &mut t2.app,
        "get_render_tiles",
        onion_params.clone(),
        &ui_p,
    ))
    .clone();
    assert!(b(&onion_first, "preview"));
    let preview1 = t2.app.render_cache_stats();
    assert!(n(&preview1, "preview.misses") > 0);
    assert_eq!(n(&preview1, "preview.entries"), 2);
    assert_eq!(
        n(&preview1, "scene.entries"),
        n(&stats_scene_before, "scene.entries")
    );
    assert_ne!(s(&onion_first, "render_token"), s(&onion_first, "scene_token"));
    // Frame 2 content is blue at (45,25) in tile (0,0); onion ghost from frame 1
    // adds a red-tinted ghost around canvas (0,0).
    let onion_bytes = rgba_tile(tile_at(&onion_first, 0));
    assert_eq!(pixel_at(&onion_bytes, 64, 45, 25), [0, 0, 255, 255]);
    let ghost_pixel = pixel_at(&onion_bytes, 64, 2, 2);
    assert_eq!(ghost_pixel[3], 68, "ghost opacity at distance 1");
    let onion_second = assert_ok(&call(&mut t2.app, "get_render_tiles", onion_params, &ui_p)).clone();
    assert_eq!(onion_second.get("tiles"), onion_first.get("tiles"));
    let preview2 = t2.app.render_cache_stats();
    assert_eq!(n(&preview2, "preview.hits"), n(&preview1, "preview.hits") + 2);
    assert_eq!(n(&preview2, "scene.entries"), n(&preview1, "scene.entries"));
    let _ = doc2;
}

#[test]
fn render_tiles_staged_overlay_and_view_intent_state() {
    let mut t = test_app();
    let ui_p = ui();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 40, 40);
    let tile = JsonValue::array([obj(vec![("tx", 0.into()), ("ty", 0.into())])]);
    // Warm no scene cache for this document initially.
    let before_stats = t.app.render_cache_stats();

    // Staged overlay belongs to the transaction owner only.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "staged tiles".into()),
        ]),
        &ui_p,
    ))
    .clone();
    let tx = s(&begin, "transaction_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("x", 7.into()),
            ("y", 7.into()),
            ("color", color("#FF00FFFF")),
        ]),
        &ui_p,
    ));
    let staged = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("tiles", tile.clone()),
        ]),
        &ui_p,
    ))
    .clone();
    assert!(b(&staged, "staged"));
    assert_eq!(n(&staged, "revision"), 1);
    assert!(s(&staged, "render_token").starts_with("staged:"));
    let staged_bytes = rgba_tile(tile_at(&staged, 0));
    assert_eq!(pixel_at(&staged_bytes, 40, 7, 7), [255, 0, 255, 255]);
    // Staged tiles never enter the scene tile cache.
    let after_staged_stats = t.app.render_cache_stats();
    assert_eq!(
        n(&after_staged_stats, "scene.entries"),
        n(&before_stats, "scene.entries")
    );
    assert_eq!(
        n(&after_staged_stats, "scene.hits"),
        n(&before_stats, "scene.hits")
    );

    // Foreign principal cannot read the staged overlay.
    let foreign = call(
        &mut t.app,
        "get_render_tiles",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("tiles", tile.clone()),
        ]),
        &mcp(),
    );
    assert_err(&foreign, "TRANSACTION_NOT_OWNER");

    // Committed view ignores the overlay until commit.
    let committed_before = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(&doc, tile.clone()),
        &ui_p,
    ))
    .clone();
    assert!(!b(&committed_before, "staged"));
    let bytes = rgba_tile(tile_at(&committed_before, 0));
    assert_eq!(pixel_at(&bytes, 40, 7, 7), [0, 0, 0, 0]);

    assert_ok(&call(
        &mut t.app,
        "commit_transaction",
        obj(vec![("transaction_id", tx.into())]),
        &ui_p,
    ));
    let committed_after = assert_ok(&call(
        &mut t.app,
        "get_render_tiles",
        tile_params(&doc, tile.clone()),
        &ui_p,
    ))
    .clone();
    assert_eq!(n(&committed_after, "revision"), 2);
    let bytes = rgba_tile(tile_at(&committed_after, 0));
    assert_eq!(pixel_at(&bytes, 40, 7, 7), [255, 0, 255, 255]);

    // View intent: zoom in/out/set/fit and pan accumulate in context-bound view state.
    let ctx = assert_ok(&call(
        &mut t.app,
        "get_context",
        obj(vec![("document_id", doc.clone().into())]),
        &ui_p,
    ))
    .clone();
    let context_id = s(&ctx, "context_id").to_string();

    let apply_intent = |app: &mut PixoraApp, intent: JsonValue| {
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
    let zoomed = assert_ok(&apply_intent(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(2.0)),
            ("anchor", obj(vec![("x", 3.into()), ("y", 4.into())])),
        ]),
    ))
    .clone();
    assert_eq!(float_at(&zoomed, "view_state.zoom"), 2.0);
    let panned = assert_ok(&apply_intent(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("direction", "out".into()),
            ("factor", JsonValue::Float(4.0)),
            (
                "pan",
                obj(vec![
                    ("dx", JsonValue::Float(5.0)),
                    ("dy", JsonValue::Float(-3.0)),
                ]),
            ),
        ]),
    ))
    .clone();
    assert_eq!(float_at(&panned, "view_state.zoom"), 0.5);
    assert_eq!(float_at(&panned, "view_state.pan.x"), 5.0);
    assert_eq!(float_at(&panned, "view_state.pan.y"), -3.0);
    let absolute = assert_ok(&apply_intent(
        &mut t.app,
        obj(vec![("type", "zoom".into()), ("set", JsonValue::Float(3.0))]),
    ))
    .clone();
    assert_eq!(float_at(&absolute, "view_state.zoom"), 3.0);
    let clamped = assert_ok(&apply_intent(
        &mut t.app,
        obj(vec![
            ("type", "zoom".into()),
            ("direction", "in".into()),
            ("factor", JsonValue::Float(10_000.0)),
        ]),
    ))
    .clone();
    assert_eq!(float_at(&clamped, "view_state.zoom"), 64.0);
    let fitted = assert_ok(&apply_intent(
        &mut t.app,
        obj(vec![("type", "zoom".into()), ("fit", true.into())]),
    ))
    .clone();
    assert_eq!(float_at(&fitted, "view_state.zoom"), 1.0);
    assert_eq!(float_at(&fitted, "view_state.pan.x"), 0.0);
    assert!(b(&fitted, "no_change"));
    // Invalid intents and foreign contexts.
    let bad_type = call(
        &mut t.app,
        "apply_view_intent",
        obj(vec![
            ("context_id", context_id.clone().into()),
            ("intent", obj(vec![("type", "rotate".into())])),
        ]),
        &ui_p,
    );
    assert_err(&bad_type, "UNSUPPORTED_PARAMETER");
    let bad_factor = call(
        &mut t.app,
        "apply_view_intent",
        obj(vec![
            ("context_id", context_id.clone().into()),
            (
                "intent",
                obj(vec![
                    ("type", "zoom".into()),
                    ("direction", "in".into()),
                    ("factor", JsonValue::Float(-1.0)),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&bad_factor, "VALUE_OUT_OF_RANGE");
    let bad_pan = call(
        &mut t.app,
        "apply_view_intent",
        obj(vec![
            ("context_id", context_id.clone().into()),
            (
                "intent",
                obj(vec![
                    ("type", "zoom".into()),
                    ("pan", obj(vec![("zoom", 1.into())])),
                ]),
            ),
        ]),
        &ui_p,
    );
    assert_err(&bad_pan, "INVALID_ARGUMENT");
    let missing = call(
        &mut t.app,
        "apply_view_intent",
        obj(vec![("context_id", context_id.clone().into())]),
        &ui_p,
    );
    assert_err(&missing, "INVALID_ARGUMENT");
    let foreign_context = call(
        &mut t.app,
        "apply_view_intent",
        obj(vec![
            ("context_id", context_id.into()),
            (
                "intent",
                obj(vec![("type", "zoom".into()), ("direction", "in".into())]),
            ),
        ]),
        &mcp(),
    );
    assert_err(&foreign_context, "PERMISSION_DENIED");
    // View state is ephemeral: document revision is untouched.
    let info_response = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.into())]),
        &ui_p,
    );
    let info = assert_ok(&info_response);
    assert_eq!(n(info, "revision"), 2);
}
