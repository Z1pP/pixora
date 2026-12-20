//! P8 Canvas View tests: client tile LRU cache, nearest-neighbor compositor,
//! deterministic overlays, zoom/pan view state, CPU blit PNG output and
//! incremental tile/query behavior.

mod common;

use common::*;
use pixora_app::JsonValue;
use pixora_desktop::canvas::{
    compose_viewport, encode_viewport_png, preview_bounds, CanvasOverlays, CanvasRect, TileCache, TileData,
    TileKey, TILE_SIZE,
};
use pixora_desktop::state::ViewState;
use pixora_testkit::RgbaImage;

fn tile(tx: i32, ty: i32, rgba: [u8; 4], token: &str) -> TileData {
    let width = TILE_SIZE as u32;
    let height = TILE_SIZE as u32;
    TileData {
        tx,
        ty,
        x: i64::from(tx) * TILE_SIZE,
        y: i64::from(ty) * TILE_SIZE,
        width,
        height,
        rgba: rgba.repeat((width * height) as usize),
        token: token.to_string(),
    }
}

fn key(doc: &str, frame: &str, tx: i32, ty: i32, token: &str) -> TileKey {
    TileKey {
        document_id: doc.to_string(),
        frame_id: frame.to_string(),
        tx,
        ty,
        render_token: token.to_string(),
    }
}

fn image_pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    image.get_pixel(x, y).expect("pixel in bounds")
}

fn viewport_pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

#[test]
fn tile_cache_lru_eviction_and_invalidation() {
    let mut cache = TileCache::new(2 * 64 * 64 * 4);
    assert!(cache.is_empty());
    cache.insert(key("doc", "frm", 0, 0, "t1"), tile(0, 0, [255, 0, 0, 255], "t1"));
    cache.insert(key("doc", "frm", 1, 0, "t1"), tile(1, 0, [0, 255, 0, 255], "t1"));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.bytes(), 2 * 64 * 64 * 4);
    // Touch (0,0) so (1,0) becomes least-recently used.
    assert!(cache.get(&key("doc", "frm", 0, 0, "t1")).is_some());
    cache.insert(key("doc", "frm", 2, 0, "t1"), tile(2, 0, [0, 0, 255, 255], "t1"));
    assert_eq!(cache.len(), 2);
    assert!(cache.peek(&key("doc", "frm", 1, 0, "t1")).is_none());
    assert!(cache.peek(&key("doc", "frm", 0, 0, "t1")).is_some());
    assert!(cache.peek(&key("doc", "frm", 2, 0, "t1")).is_some());
    let stats = cache.stats();
    assert_eq!(n(&stats, "hits"), 1);
    assert_eq!(n(&stats, "evictions"), 1);
    assert_eq!(n(&stats, "max_bytes"), 32768);

    // Region invalidation removes only overlapping tiles.
    let mut region = TileCache::new(1024 * 1024);
    region.insert(key("doc", "frm", 0, 0, "t1"), tile(0, 0, [1, 2, 3, 255], "t1"));
    region.insert(key("doc", "frm", 1, 0, "t1"), tile(1, 0, [1, 2, 3, 255], "t1"));
    region.insert(key("doc", "frm", 0, 1, "t1"), tile(0, 1, [1, 2, 3, 255], "t1"));
    region.insert(key("doc", "other", 0, 0, "t1"), tile(0, 0, [1, 2, 3, 255], "t1"));
    region.invalidate_region(
        "doc",
        &["frm".to_string()],
        CanvasRect {
            x: 70,
            y: 0,
            width: 10,
            height: 10,
        },
    );
    assert!(region.peek(&key("doc", "frm", 0, 0, "t1")).is_some());
    assert!(region.peek(&key("doc", "frm", 1, 0, "t1")).is_none());
    assert!(region.peek(&key("doc", "frm", 0, 1, "t1")).is_some());
    assert!(region.peek(&key("doc", "other", 0, 0, "t1")).is_some());

    // Frame and document invalidation.
    region.invalidate_frame("doc", Some("frm"));
    assert_eq!(region.len(), 1);
    assert!(region.peek(&key("doc", "other", 0, 0, "t1")).is_some());
    region.invalidate_document("doc");
    assert!(region.is_empty());
    assert_eq!(region.bytes(), 0);

    // Retain frames drops tiles of removed frames.
    let mut retain = TileCache::new(1024 * 1024);
    retain.insert(key("doc", "f1", 0, 0, "t1"), tile(0, 0, [9, 9, 9, 255], "t1"));
    retain.insert(key("doc", "f2", 0, 0, "t1"), tile(0, 0, [9, 9, 9, 255], "t1"));
    retain.retain_frames("doc", &["f2".to_string()]);
    assert_eq!(retain.len(), 1);
    assert!(retain.peek(&key("doc", "f2", 0, 0, "t1")).is_some());

    // Minimum cache budget still holds one tile.
    let mut tiny = TileCache::new(1);
    tiny.insert(key("doc", "f", 0, 0, "t1"), tile(0, 0, [0; 4], "t1"));
    tiny.insert(key("doc", "f", 1, 0, "t1"), tile(1, 0, [0; 4], "t1"));
    assert_eq!(tiny.len(), 1);
    assert!(tiny.peek(&key("doc", "f", 1, 0, "t1")).is_some());
}

#[test]
fn compose_viewport_nearest_sampling_checker_and_overlays() {
    // 2x2 canvas tile: red/green top row? RGBA pixels: (0,0)=red, (1,0)=green, (0,1)=blue, (1,1)=white.
    let mut rgba = Vec::new();
    for pixel in [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ] {
        rgba.extend_from_slice(&pixel);
    }
    let data = TileData {
        tx: 0,
        ty: 0,
        x: 0,
        y: 0,
        width: 2,
        height: 2,
        rgba,
        token: "t".into(),
    };
    let overlays = CanvasOverlays::default();
    // Zoom 2, pan (2,2): canvas occupies screen [2..6)x[2..6).
    let out = compose_viewport(8, 8, 2, 2, 2.0, 2.0, 2.0, &[&data], &overlays);
    // Backdrop outside the canvas.
    assert_eq!(viewport_pixel(&out, 8, 0, 0), [24, 24, 28, 255]);
    assert_eq!(viewport_pixel(&out, 8, 7, 7), [24, 24, 28, 255]);
    // Nearest-neighbor: each canvas pixel maps to a 2x2 block.
    assert_eq!(viewport_pixel(&out, 8, 2, 2), [255, 0, 0, 255]);
    assert_eq!(viewport_pixel(&out, 8, 3, 2), [255, 0, 0, 255]);
    assert_eq!(viewport_pixel(&out, 8, 4, 2), [0, 255, 0, 255]);
    assert_eq!(viewport_pixel(&out, 8, 4, 3), [0, 255, 0, 255]);
    assert_eq!(viewport_pixel(&out, 8, 2, 4), [0, 0, 255, 255]);
    assert_eq!(viewport_pixel(&out, 8, 5, 5), [255, 255, 255, 255]);
    assert_eq!(viewport_pixel(&out, 8, 6, 2), [24, 24, 28, 255]);

    // Transparent canvas pixels show the checkerboard (deterministic cells).
    let empty = compose_viewport(16, 16, 16, 16, 1.0, 0.0, 0.0, &[], &overlays);
    assert_eq!(viewport_pixel(&empty, 16, 2, 2), [196, 196, 200, 255]);
    assert_eq!(viewport_pixel(&empty, 16, 10, 2), [160, 160, 166, 255]);
    assert_eq!(viewport_pixel(&empty, 16, 10, 10), [196, 196, 200, 255]);

    // Overlays: grid, selection outline, tool preview, brush cursor, staged border.
    let annotated = CanvasOverlays {
        grid_spacing: Some((8, 8)),
        selection_bounds: Some(CanvasRect {
            x: 2,
            y: 2,
            width: 6,
            height: 6,
        }),
        tool_preview_bounds: Some(CanvasRect {
            x: 10,
            y: 10,
            width: 3,
            height: 3,
        }),
        cursor: Some((5, 5, 1)),
        staged: true,
    };
    let out = compose_viewport(16, 16, 16, 16, 1.0, 0.0, 0.0, &[], &annotated);
    // Grid line at x=8 over checker cell (x=8,y=3) blended white alpha 46.
    assert_eq!(viewport_pixel(&out, 16, 8, 3), [177, 177, 182, 255]);
    // Selection outline at its top-left corner (top and left edges overlap).
    assert_eq!(viewport_pixel(&out, 16, 2, 2), [33, 200, 255, 255]);
    // Tool preview outline at its top-left corner.
    assert_eq!(viewport_pixel(&out, 16, 10, 10), [255, 176, 33, 255]);
    // Brush cursor outline at its top-left corner (1x1 cursor overlaps its own edges).
    assert_eq!(viewport_pixel(&out, 16, 5, 5), [255, 255, 255, 255]);
    // AI staged frame border (magenta, 2px thick at canvas edge; corner overlaps twice).
    assert_eq!(viewport_pixel(&out, 16, 0, 0), [254, 67, 200, 255]);
    assert_eq!(viewport_pixel(&out, 16, 1, 0), [254, 67, 200, 255]);

    // preview_bounds parses ToolPreview bounds and rejects missing ones.
    let preview = obj(vec![(
        "bounds",
        obj(vec![
            ("x", 3.into()),
            ("y", 4.into()),
            ("width", 5.into()),
            ("height", 6.into()),
        ]),
    )]);
    let rect = preview_bounds(&preview).expect("bounds");
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (3, 4, 5, 6));
    assert!(preview_bounds(&JsonValue::empty_object()).is_none());

    // PNG encode/decode round-trip is deterministic.
    let png = encode_viewport_png(16, 16, &out);
    let decoded = RgbaImage::decode_png(&png).expect("decode PNG");
    assert_eq!(decoded.width(), 16);
    assert_eq!(decoded.height(), 16);
    assert_eq!(image_pixel(&decoded, 8, 3), [177, 177, 182, 255]);
    assert_eq!(image_pixel(&decoded, 0, 0), [254, 67, 200, 255]);
}

#[test]
fn view_state_zoom_anchor_pan_and_patch_validation() {
    let mut view = ViewState {
        zoom: 4.0,
        pan_x: 32.0,
        pan_y: 32.0,
        viewport_width: 640,
        viewport_height: 480,
        ..ViewState::default()
    };
    // Screen (100, 80) maps to canvas (17, 12).
    let before = view.screen_to_canvas(100.0, 80.0);
    assert_eq!(before, (17, 12));
    view.set_zoom_around(8.0, 100.0, 80.0);
    let (sx, sy) = view.canvas_to_screen(17.0, 12.0);
    assert!((sx - 100.0).abs() < 1e-9);
    assert!((sy - 80.0).abs() < 1e-9);
    // Zoom clamps to [0.125, 64].
    view.set_zoom_around(1000.0, 0.0, 0.0);
    assert_eq!(view.zoom, 64.0);
    view.set_zoom_around(0.0001, 0.0, 0.0);
    assert_eq!(view.zoom, 0.125);
    view.pan_by(5.0, -3.0);
    let pan_before = (view.pan_x, view.pan_y);
    assert_eq!(pan_before.1, view.pan_y);

    // apply_view_patch updates presentation fields and validates ranges.
    let err = view
        .apply_view_patch(&obj(vec![("zoom", JsonValue::Float(100.0))]))
        .expect_err("zoom out of range");
    assert_eq!(err.code, "INVALID_ARGUMENT");
    let err = view
        .apply_view_patch(&obj(vec![("viewport_width", 10.into())]))
        .expect_err("viewport too small");
    assert_eq!(err.code, "INVALID_ARGUMENT");
    view.apply_view_patch(&obj(vec![
        ("zoom", JsonValue::Float(2.0)),
        ("pan_x", JsonValue::Float(10.0)),
        ("pan_y", JsonValue::Float(20.0)),
        ("viewport_width", 320.into()),
        ("viewport_height", 240.into()),
        ("grid_visible", true.into()),
        ("onion_enabled", true.into()),
        ("staged_preview", false.into()),
        ("cursor_x", 7.into()),
        ("cursor_y", 9.into()),
    ]))
    .expect("valid patch");
    assert_eq!(view.zoom, 2.0);
    assert_eq!(view.viewport_width, 320);
    assert_eq!(view.cursor_canvas, Some((7, 9)));
    let json = view.to_json();
    assert_eq!(n(&json, "viewport_width"), 320);
    assert!(b(&json, "grid_visible"));
    assert_eq!(n(&json, "cursor.x"), 7);
    assert!(!b(&json, "staged_preview"));
}

#[test]
fn render_canvas_cpu_blit_cache_and_incremental_query_counters() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 100, 80, "rgba");
    // Paint a filled red rectangle (10x10) at top-left via the API.
    t.ui.api(
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 10.into()),
                    ("height", 10.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", obj(vec![("hex", "#FF0000".into())])),
        ]),
    )
    .expect("draw rectangle");
    t.ui.poll().expect("poll commit");

    // Hide some tiles by using a small viewport at zoom 4: visible top-left 25x25 canvas px.
    let params = obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", JsonValue::Float(4.0)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
        ("grid_visible", false.into()),
    ]);
    t.ui.poll().expect("drain");
    let baseline_tiles = t.ui.state().counters.tile_requests;
    let baseline_api = t.ui.state().counters.get("get_render_tiles");
    let res = t.ui.render_canvas(&params).expect("first render");
    assert_eq!(
        res.get("document_id").and_then(JsonValue::as_str),
        Some(doc.as_str())
    );
    assert_eq!(n(&res, "width"), 100);
    assert_eq!(n(&res, "tiles"), 1);
    assert_eq!(t.ui.state().counters.get("get_render_tiles"), baseline_api + 1);
    assert_eq!(t.ui.state().counters.tile_requests, baseline_tiles + 1);
    assert!(!s(&res, "render_token").is_empty());
    assert!(!s(&res, "scene_token").is_empty());

    // Decode the CPU-blitted PNG: at zoom 4 each canvas pixel is a 4x4 block.
    let bytes = pixora_app::base64_decode(s(&res, "frame_png_base64")).expect("base64 PNG");
    let image = RgbaImage::decode_png(&bytes).expect("valid PNG");
    assert_eq!((image.width(), image.height()), (100, 100));
    assert_eq!(image_pixel(&image, 0, 0), [255, 0, 0, 255]);
    assert_eq!(image_pixel(&image, 39, 39), [255, 0, 0, 255]);
    // Canvas pixel (10,10) is transparent → checkerboard at screen (40..44).
    assert_eq!(image_pixel(&image, 40, 40), [196, 196, 200, 255]);
    assert_eq!(image_pixel(&image, 52, 40), [160, 160, 166, 255]);

    // Pan within already cached tiles: zero new tile requests.
    let panned = obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", JsonValue::Float(4.0)),
        ("pan_x", JsonValue::Float(-20.0)),
        ("pan_y", JsonValue::Float(-20.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
    ]);
    let res2 = t.ui.render_canvas(&panned).expect("cached render");
    assert_eq!(t.ui.state().counters.tile_requests, baseline_tiles + 1);
    assert_eq!(t.ui.state().counters.get("get_render_tiles"), baseline_api + 1);
    let bytes2 = pixora_app::base64_decode(s(&res2, "frame_png_base64")).expect("base64 PNG");
    let image2 = RgbaImage::decode_png(&bytes2).expect("valid PNG");
    // Screen (0,0) now shows canvas pixel (5,5) which is red: (5*4-20)=0.
    assert_eq!(image_pixel(&image2, 0, 0), [255, 0, 0, 255]);
    // Canvas pixel (10,10) maps to screen (20,20) and is transparent there.
    assert_eq!(image_pixel(&image2, 20, 20), [196, 196, 200, 255]);

    // Zoom change over cached tiles also needs no API tile requests.
    let zoomed = obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", JsonValue::Float(2.0)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
    ]);
    let res3 = t.ui.render_canvas(&zoomed).expect("zoom render");
    assert_eq!(t.ui.state().counters.get("get_render_tiles"), baseline_api + 1);
    let bytes3 = pixora_app::base64_decode(s(&res3, "frame_png_base64")).expect("base64 PNG");
    let image3 = RgbaImage::decode_png(&bytes3).expect("valid PNG");
    assert_eq!(image_pixel(&image3, 18, 18), [255, 0, 0, 255]);
    assert_eq!(image_pixel(&image3, 20, 20), [196, 196, 200, 255]);

    // Pan into an uncached tile (tx=1) at zoom 4: exactly one incremental request.
    let before = t.ui.state().counters.tile_requests;
    let far = obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", JsonValue::Float(4.0)),
        ("pan_x", JsonValue::Float(-280.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
    ]);
    let res4 = t.ui.render_canvas(&far).expect("pan to new tile");
    assert_eq!(n(&res4, "tiles"), 1);
    assert_eq!(t.ui.state().counters.tile_requests, before + 1);
    let bytes4 = pixora_app::base64_decode(s(&res4, "frame_png_base64")).expect("base64 PNG");
    let image4 = RgbaImage::decode_png(&bytes4).expect("valid PNG");
    // Canvas x=70 is transparent; visible region starts there.
    assert_eq!(image_pixel(&image4, 10, 10), [196, 196, 200, 255]);

    // Incremental event reducer: a pixel commit does not refetch layers/timeline.
    let layers_before = t.ui.state().counters.get("get_layers");
    let timeline_before = t.ui.state().counters.get("get_timeline");
    t.ui.select_tool("pencil").expect("pencil");
    t.ui.set_color(&doc, true, "#00FF00").expect("green");
    // Zoom back so (1,1) maps to screen (4,4).
    t.ui.render_canvas(&obj(vec![
        ("document_id", doc.clone().into()),
        ("zoom", JsonValue::Float(4.0)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
    ]))
    .expect("reset view");
    t.ui.pointer_down(&doc, 4.0, 4.0, &JsonValue::empty_object())
        .expect("down");
    t.ui.pointer_up(&doc, 4.0, 4.0, &JsonValue::empty_object())
        .expect("up");
    assert_eq!(t.ui.state().counters.get("get_layers"), layers_before);
    assert_eq!(t.ui.state().counters.get("get_timeline"), timeline_before);
    assert!(t.ui.state().counters.incremental_refreshes > 0);

    // A structure change (new layer) refreshes layers and timeline.
    t.ui.create_layer(&doc, &obj(vec![("name", "Top".into())]))
        .expect("layer");
    assert!(t.ui.state().counters.get("get_layers") > layers_before);
    assert!(t.ui.state().counters.get("get_timeline") > timeline_before);

    // Stale tiles are refetched after the invalidation.
    let before_after_commit = t.ui.state().counters.tile_requests;
    let res5 =
        t.ui.render_canvas(&obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(4.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 100.into()),
            ("viewport_height", 100.into()),
        ]))
        .expect("render after commit");
    assert!(t.ui.state().counters.tile_requests > before_after_commit);
    let bytes5 = pixora_app::base64_decode(s(&res5, "frame_png_base64")).expect("base64 PNG");
    let image5 = RgbaImage::decode_png(&bytes5).expect("valid PNG");
    // Pixel (1,1) was painted green (screen (4..8,4..8)); pixel (0,0) remains red.
    assert_eq!(image_pixel(&image5, 5, 5), [0, 255, 0, 255]);
    assert_eq!(image_pixel(&image5, 1, 1), [255, 0, 0, 255]);
}
