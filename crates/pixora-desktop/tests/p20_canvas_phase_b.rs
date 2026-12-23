//! Stage 11: Desktop Canvas View rendering through the two-phase Phase B path
//! (`canvas_raw` / `canvas`): HTTP/controller parity, superseding and lock
//! release while the viewport is composed/encoded.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use pixora_app::{base64_decode, JsonValue, Policy};
use pixora_desktop::web::{handle_web_request, WebConfig, WebRequest};
use pixora_desktop::{CanvasRenderTarget, DesktopApp, PreparedCanvasRender, RenderedCanvas};
use pixora_testkit::RgbaImage;

const TOKEN: &str = "stage11_token_0123456789abcdef";

fn request(path: &str, body: JsonValue) -> WebRequest {
    WebRequest::new(
        "POST",
        path,
        vec![
            ("Host".to_string(), "127.0.0.1:41234".to_string()),
            ("X-Pixora-Token".to_string(), TOKEN.to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ],
        body.to_json_string().into_bytes(),
    )
}

fn post_ok(response: &pixora_desktop::WebResponse) -> JsonValue {
    assert_eq!(response.status, 200);
    let json = response.body_json();
    assert_eq!(
        json.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "{}",
        json.to_json_string()
    );
    json
}

fn post_error_code(response: &pixora_desktop::WebResponse) -> String {
    assert_eq!(response.status, 200);
    let json = response.body_json();
    assert_eq!(json.get("ok").and_then(JsonValue::as_bool), Some(false));
    s(&json, "error.code").to_string()
}

fn parse_raw_frame(response: &pixora_desktop::WebResponse) -> (JsonValue, Vec<u8>) {
    assert_eq!(response.status, 200);
    assert_eq!(response.header("Content-Type"), Some("application/octet-stream"));
    let raw = &response.body;
    assert!(raw.len() > 4);
    let meta_len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    assert!(4 + meta_len <= raw.len());
    let meta = JsonValue::parse(std::str::from_utf8(&raw[4..4 + meta_len]).expect("raw meta utf8"))
        .expect("raw meta json");
    (meta, raw[4 + meta_len..].to_vec())
}

fn viewport_pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

fn draw_red_square(ui: &mut DesktopApp, doc: &str) {
    ui.api(
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.into()),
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
    ui.poll().expect("poll commit");
}

fn view_params(doc: &str) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        ("zoom", JsonValue::Float(4.0)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 100.into()),
        ("viewport_height", 100.into()),
        ("grid_visible", false.into()),
    ])
}

#[test]
fn http_canvas_endpoints_use_phase_b_split_and_match_direct_renders() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 100, 80, "rgba");
    draw_red_square(&mut t.ui, &doc);
    let params = view_params(&doc);

    let direct_png = t.ui.render_canvas(&params).expect("direct canvas png");
    let direct_raw = t.ui.render_canvas_raw(&params).expect("direct canvas raw");
    let direct_meta_len =
        u32::from_be_bytes([direct_raw[0], direct_raw[1], direct_raw[2], direct_raw[3]]) as usize;
    let direct_meta =
        JsonValue::parse(std::str::from_utf8(&direct_raw[4..4 + direct_meta_len]).unwrap()).unwrap();
    let direct_pixels = direct_raw[4 + direct_meta_len..].to_vec();

    let desktop = Mutex::new(t.ui);
    let cfg = WebConfig::new(TOKEN);
    let before = {
        let guard = desktop.lock().expect("desktop lock");
        (
            guard.state().counters.canvas_renders,
            guard.state().counters.tile_requests,
        )
    };

    // PNG canvas endpoint: same deterministic PNG as the direct controller call.
    let png_body = post_ok(&handle_web_request(
        &desktop,
        &cfg,
        &request("/api/canvas", params.clone()),
    ));
    let png_data = png_body.get("data").cloned().expect("canvas data");
    assert!(png_data.get("superseded").is_none());
    assert_eq!(
        s(&png_data, "frame_png_base64"),
        s(&direct_png, "frame_png_base64")
    );
    assert_eq!(n(&png_data, "width"), 100);
    assert_eq!(n(&png_data, "height"), 100);
    assert_eq!(n(&png_data, "tiles"), 1);
    assert_eq!(s(&png_data, "document_id"), doc);
    let png_image =
        RgbaImage::decode_png(&base64_decode(s(&png_data, "frame_png_base64")).expect("canvas base64"))
            .expect("canvas PNG");
    assert_eq!((png_image.width(), png_image.height()), (100, 100));
    assert_eq!(png_image.get_pixel(0, 0), Some([255, 0, 0, 255]));
    assert_eq!(png_image.get_pixel(39, 39), Some([255, 0, 0, 255]));
    assert_eq!(png_image.get_pixel(40, 40), Some([196, 196, 200, 255]));

    // Raw canvas endpoint: metadata-prefixed RGBA equals the direct raw frame.
    let raw_response = handle_web_request(&desktop, &cfg, &request("/api/canvas_raw", params.clone()));
    let (raw_meta, raw_pixels) = parse_raw_frame(&raw_response);
    assert!(raw_meta.get("frame_png_base64").is_none());
    assert!(raw_meta.get("superseded").is_none());
    assert_eq!(s(&raw_meta, "document_id"), doc);
    assert_eq!(n(&raw_meta, "width"), 100);
    assert_eq!(n(&raw_meta, "height"), 100);
    assert_eq!(n(&raw_meta, "tiles"), 1);
    assert_eq!(n(&raw_meta, "canvas_width"), 100);
    assert_eq!(n(&raw_meta, "canvas_height"), 80);
    assert_eq!(raw_pixels.len(), 100 * 100 * 4);
    assert_eq!(raw_pixels, direct_pixels);
    assert_eq!(viewport_pixel(&raw_pixels, 100, 0, 0), [255, 0, 0, 255]);
    assert_eq!(viewport_pixel(&raw_pixels, 100, 40, 40), [196, 196, 200, 255]);
    assert_eq!(s(&raw_meta, "render_token"), s(&direct_meta, "render_token"));
    {
        let guard = desktop.lock().expect("desktop lock");
        // Cache was primed by the direct calls: HTTP renders fetch no new tiles.
        assert_eq!(guard.state().counters.tile_requests, before.1);
        // Both HTTP canvases went through Phase C.
        assert_eq!(guard.state().counters.canvas_renders, before.0 + 2);
    }

    // Errors keep the endpoint-specific JSON envelopes.
    let empty = Mutex::new(DesktopApp::new(Policy::for_tests()));
    let no_doc_raw = handle_web_request(
        &empty,
        &cfg,
        &request("/api/canvas_raw", JsonValue::empty_object()),
    );
    assert_eq!(post_error_code(&no_doc_raw), "NO_ACTIVE_DOCUMENT");
    let no_doc_png = handle_web_request(&empty, &cfg, &request("/api/canvas", JsonValue::empty_object()));
    assert_eq!(post_error_code(&no_doc_png), "NO_ACTIVE_DOCUMENT");
    let bad_view = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "/api/canvas_raw",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("zoom", JsonValue::Float(0.0)),
            ]),
        ),
    );
    assert_eq!(post_error_code(&bad_view), "INVALID_ARGUMENT");

    let html = pixora_desktop::web::INDEX_HTML;
    assert!(html.contains("json.data.superseded"));
    assert!(html.contains("if (seq !== canvasRequestSeq) return;"));
    assert!(html.contains("if (!frame) {"));
    assert!(html.contains("return refreshCanvas(attempt + 1);"));
    assert!(html.contains("scheduleCanvas(10);"));
}

#[test]
fn canvas_superseding_skips_or_discards_stale_phase_b_renders() {
    fn assert_send<T: Send>() {}
    assert_send::<PreparedCanvasRender>();
    assert_send::<RenderedCanvas>();

    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    let params = view_params(&doc);

    // Raw target: a newer request supersedes an older one before Phase B.
    let first = t.ui.prepare_canvas_raw(&params).expect("first raw");
    assert_eq!(first.document_id(), doc);
    assert_eq!(first.target(), CanvasRenderTarget::Raw);
    assert_eq!(first.target().as_str(), "canvas_raw");
    assert_eq!((first.width(), first.height()), (100, 100));
    assert!(first.metadata().get("frame_png_base64").is_none());
    let second = t.ui.prepare_canvas_raw(&params).expect("second raw");
    assert!(!first.is_current());
    assert!(second.is_current());
    assert!(first.render_if_current().is_none());
    let stale = t.ui.finish_canvas_render(first, None);
    assert!(stale.rgba.is_none());
    assert_eq!(
        stale.meta.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(n(&stale.meta, "width"), 100);
    assert_eq!(t.ui.state().counters.canvas_renders, 0);
    let rendered = second.render_if_current().expect("current raw renders");
    assert!(rendered.frame_png_base64.is_none());
    assert_eq!(rendered.rgba.len(), 100 * 100 * 4);
    let finished = t.ui.finish_canvas_render(second, Some(rendered));
    assert!(finished.rgba.is_some());
    assert!(finished.meta.get("superseded").is_none());
    assert_eq!(t.ui.state().counters.canvas_renders, 1);

    // Raw target: an in-flight Phase B result superseded before Phase C is discarded.
    let in_flight = t.ui.prepare_canvas_raw(&params).expect("in-flight raw");
    let in_flight_rendered = in_flight.render_if_current().expect("current at Phase B start");
    let newer = t.ui.prepare_canvas_raw(&params).expect("newer raw");
    let discarded = t.ui.finish_canvas_render(in_flight, Some(in_flight_rendered));
    assert!(discarded.rgba.is_none());
    assert_eq!(
        discarded.meta.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(t.ui.state().counters.canvas_renders, 1);
    let newer_rendered = newer.render_if_current().expect("newer raw renders");
    let newer_finished = t.ui.finish_canvas_render(newer, Some(newer_rendered));
    assert!(newer_finished.rgba.is_some());
    assert_eq!(t.ui.state().counters.canvas_renders, 2);

    // PNG target has independent generations and encodes PNG in Phase B.
    let raw_pending = t.ui.prepare_canvas_raw(&params).expect("raw");
    let png_first = t.ui.prepare_canvas(&params).expect("png first");
    assert_eq!(png_first.target(), CanvasRenderTarget::Png);
    assert_eq!(png_first.target().as_str(), "canvas");
    assert!(
        raw_pending.is_current(),
        "raw and png generations are independent"
    );
    let png_second = t.ui.prepare_canvas(&params).expect("png second");
    assert!(!png_first.is_current());
    assert!(png_second.is_current());
    assert!(png_first.render_if_current().is_none());
    let stale_png = t.ui.finish_canvas_render(png_first, None);
    assert!(stale_png.rgba.is_none());
    assert!(stale_png.meta.get("frame_png_base64").is_none());
    assert_eq!(
        stale_png.meta.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    let png_rendered = png_second.render_if_current().expect("png renders");
    let png_b64 = png_rendered
        .frame_png_base64
        .clone()
        .expect("png encoded in Phase B");
    assert!(png_b64.starts_with("iVBOR"));
    let png_finished = t.ui.finish_canvas_render(png_second, Some(png_rendered));
    assert!(png_finished.rgba.is_some());
    assert_eq!(s(&png_finished.meta, "frame_png_base64"), png_b64);
    assert!(png_finished.meta.get("superseded").is_none());
    assert_eq!(t.ui.state().counters.canvas_renders, 3);
    let _ = t.ui.finish_canvas_render(raw_pending, None);
}

#[test]
fn web_canvas_runs_phase_b_without_holding_controller_lock() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 256, 256, "rgba");
    let desktop = Arc::new(Mutex::new(t.ui));
    let before = {
        let guard = desktop.lock().expect("desktop lock");
        (
            guard.state().counters.canvas_renders,
            guard.state().counters.tile_requests,
        )
    };

    let worker_desktop = Arc::clone(&desktop);
    let worker_request = request(
        "/api/canvas_raw",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("zoom", JsonValue::Float(1.0)),
            ("pan_x", JsonValue::Float(0.0)),
            ("pan_y", JsonValue::Float(0.0)),
            ("viewport_width", 1536.into()),
            ("viewport_height", 1536.into()),
            ("grid_visible", false.into()),
        ]),
    );
    let done = Arc::new(AtomicBool::new(false));
    let worker_done = Arc::clone(&done);
    let handle = thread::spawn(move || {
        let cfg = WebConfig::new(TOKEN);
        let response = handle_web_request(&worker_desktop, &cfg, &worker_request);
        worker_done.store(true, Ordering::SeqCst);
        response
    });

    // Phase A increments tile_requests (tile cache fill) under the lock; Phase B
    // composes 1536×1536 without the lock; Phase C increments canvas_renders.
    // Observing tile_requests advanced while canvas_renders is unchanged and
    // the worker is still running while we hold the lock proves Phase B releases it.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut observed_split = false;
    while Instant::now() < deadline && !done.load(Ordering::SeqCst) {
        if let Ok(guard) = desktop.try_lock() {
            let view_ready = guard
                .state()
                .tabs
                .iter()
                .find(|tab| tab.id == doc)
                .is_some_and(|tab| tab.view.viewport_width == 1536);
            let tile_requests = guard.state().counters.tile_requests;
            let canvas_renders = guard.state().counters.canvas_renders;
            if view_ready
                && tile_requests > before.1
                && canvas_renders == before.0
                && !done.load(Ordering::SeqCst)
            {
                observed_split = true;
                drop(guard);
                break;
            }
            drop(guard);
        }
        thread::yield_now();
    }

    let response = handle.join().expect("canvas worker panicked");
    assert!(
        observed_split,
        "canvas_raw must release Mutex<DesktopApp> between Phase A and Phase C"
    );
    let (meta, pixels) = parse_raw_frame(&response);
    assert_eq!(n(&meta, "width"), 1536);
    assert_eq!(n(&meta, "height"), 1536);
    assert_eq!(pixels.len(), 1536 * 1536 * 4);
    assert_eq!(n(&meta, "canvas_width"), 256);
    assert_eq!(n(&meta, "canvas_height"), 256);
    let guard = desktop.lock().expect("desktop lock");
    assert_eq!(guard.state().counters.canvas_renders, before.0 + 1);
    assert_eq!(guard.state().counters.tile_requests, before.1 + 1);
}
