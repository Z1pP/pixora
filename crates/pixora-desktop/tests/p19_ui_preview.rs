//! Stage 10: Desktop UI previews through the two-phase Phase B path
//! (`document/export_preview`, `ai/staged_preview`): HTTP/controller parity,
//! stale-request superseding, lease validation and controller lock release.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use pixora_app::{base64_decode, ErrorCode, JsonValue, Policy};
use pixora_desktop::web::{handle_web_request, WebConfig, WebRequest};
use pixora_desktop::{DesktopApp, PreparedUiPreview, UiPreviewKind};
use pixora_testkit::RgbaImage;

const TOKEN: &str = "stage10_token_0123456789abcdef";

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

fn decode_png_base64(value: &str) -> RgbaImage {
    let bytes = base64_decode(value).expect("valid base64 PNG");
    RgbaImage::decode_png(&bytes).expect("valid PNG")
}

fn begin_agent_tx(ui: &mut DesktopApp, doc: &str, label: &str) -> String {
    let data = agent_call(
        ui,
        "begin_transaction",
        obj(vec![("document_id", doc.into()), ("label", label.into())]),
    );
    s(&data, "transaction_id").to_string()
}

fn stage_pixel(ui: &mut DesktopApp, doc: &str, tx: &str, x: i64, y: i64, hex: &str) {
    agent_call(
        ui,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("transaction_id", tx.into()),
            ("x", x.into()),
            ("y", y.into()),
            ("color", obj(vec![("hex", hex.into())])),
        ]),
    );
}

fn artifact_count(ui: &mut DesktopApp, doc: &str) -> usize {
    let data = ui
        .api(
            "list_artifacts",
            obj(vec![("document_id", doc.into()), ("limit", 50.into())]),
        )
        .expect("list_artifacts");
    data.get("artifacts")
        .and_then(JsonValue::as_array)
        .map_or(0, |items| items.len())
}

#[test]
fn http_preview_endpoints_use_phase_b_split_and_match_direct_results() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    let preview_params = || obj(vec![("target", "frame".into()), ("scale", 2.into())]);
    let direct_export =
        t.ui.export_preview(&doc, &preview_params())
            .expect("direct export preview");
    assert!(s(&direct_export, "preview_png_base64").starts_with("iVBOR"));

    let desktop = Mutex::new(t.ui);
    let cfg = WebConfig::new(TOKEN);

    // Export preview over the HTTP facade (two-phase split) matches the direct
    // controller result byte-for-byte and keeps the same payload shape.
    let response = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "/api/document/export_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("params", preview_params()),
            ]),
        ),
    );
    let body = post_ok(&response);
    let data = body.get("data").cloned().expect("response data");
    assert!(data.get("superseded").is_none());
    assert_eq!(
        s(&data, "preview_png_base64"),
        s(&direct_export, "preview_png_base64")
    );
    assert_eq!(n(&data, "data.width"), n(&direct_export, "data.width"));
    assert_eq!(n(&data, "data.height"), n(&direct_export, "data.height"));
    assert_eq!(n(&data, "data.revision"), n(&direct_export, "data.revision"));
    assert!(at(&data, "data.preview.bytes_base64").is_none());
    let image = decode_png_base64(s(&data, "preview_png_base64"));
    assert_eq!((image.width(), image.height()), (48, 48));
    {
        let guard = desktop.lock().expect("desktop lock");
        assert_eq!(guard.state().counters.get("get_document_preview"), 2);
    }

    // Staged preview over the HTTP facade matches the direct controller call.
    let tx = {
        let mut guard = desktop.lock().expect("desktop lock");
        let tx = begin_agent_tx(&mut guard, &doc, "stage preview");
        stage_pixel(&mut guard, &doc, &tx, 5, 5, "#FF0000");
        guard.poll().expect("poll staged events");
        tx
    };
    let direct_staged = {
        let mut guard = desktop.lock().expect("desktop lock");
        guard.staged_preview(&doc).expect("direct staged preview")
    };
    let staged_body = post_ok(&handle_web_request(
        &desktop,
        &cfg,
        &request(
            "/api/ai/staged_preview",
            obj(vec![("document_id", doc.clone().into())]),
        ),
    ));
    let staged = staged_body.get("data").cloned().expect("staged data");
    assert!(staged.get("superseded").is_none());
    assert_eq!(s(&staged, "transaction_id"), tx);
    assert_eq!(
        s(&staged, "preview_png_base64"),
        s(&direct_staged, "preview_png_base64")
    );
    let staged_image = decode_png_base64(s(&staged, "preview_png_base64"));
    assert_eq!((staged_image.width(), staged_image.height()), (24, 24));
    assert_eq!(staged_image.get_pixel(5, 5), Some([255, 0, 0, 255]));
    {
        let guard = desktop.lock().expect("desktop lock");
        let snap = guard.snapshot();
        assert!(at(&snap, "document.staged_preview").is_some_and(|v| !v.is_null()));
        assert_eq!(guard.state().counters.get("get_document_preview"), 4);
    }

    // Phase B validation errors still surface as localized error envelopes.
    let bad = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "/api/document/export_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "params",
                    obj(vec![("target", "frame".into()), ("scale", 99.into())]),
                ),
            ]),
        ),
    );
    assert_eq!(post_error_code(&bad), "VALUE_OUT_OF_RANGE");

    // Without a live AI lease the staged preview fails in Phase A (CONFLICT).
    {
        let mut guard = desktop.lock().expect("desktop lock");
        guard.takeover(&doc).expect("takeover");
    }
    let none = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "/api/ai/staged_preview",
            obj(vec![("document_id", doc.clone().into())]),
        ),
    );
    assert_eq!(post_error_code(&none), "CONFLICT");

    // No active document resolves to NO_ACTIVE_DOCUMENT.
    let empty = Mutex::new(DesktopApp::new(Policy::for_tests()));
    let no_doc = handle_web_request(
        &empty,
        &cfg,
        &request("/api/document/export_preview", JsonValue::empty_object()),
    );
    assert_eq!(post_error_code(&no_doc), "NO_ACTIVE_DOCUMENT");

    // The embedded SPA guards stale out-of-order preview responses.
    let html = pixora_desktop::web::INDEX_HTML;
    assert!(html.contains("exportPreviewSeq"));
    assert!(html.contains("stagedPreviewSeq"));
    assert!(html.contains("res.superseded"));
}

#[test]
fn preview_superseding_and_lease_changes_discard_stale_phase_b_results() {
    fn assert_send<T: Send>() {}
    assert_send::<PreparedUiPreview>();

    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 24, 24, "rgba");
    let export_cmd = obj(vec![
        ("document_id", doc.clone().into()),
        (
            "params",
            obj(vec![("target", "frame".into()), ("scale", 1.into())]),
        ),
    ]);

    // A newer export preview supersedes an older request before Phase B, so
    // the stale request is cancelled without rendering.
    let first = t.ui.prepare_export_preview(&export_cmd).expect("first export");
    assert_eq!(first.kind(), UiPreviewKind::Export);
    assert_eq!(first.kind().as_str(), "document/export_preview");
    assert_eq!(first.document_id(), doc);
    assert_eq!(first.transaction_id(), None);
    let second = t.ui.prepare_export_preview(&export_cmd).expect("second export");
    assert!(!first.is_current());
    assert!(second.is_current());
    let first_outcome = first.run_if_current();
    let cancelled = first_outcome
        .result
        .as_ref()
        .expect_err("superseded preview must not render");
    assert_eq!(cancelled.code, ErrorCode::Cancelled);
    let second_outcome = second.run_if_current();
    assert!(second_outcome.result.is_ok());
    let first_result =
        t.ui.finish_ui_preview(first, first_outcome)
            .expect("finish stale export");
    assert_eq!(
        first_result.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(first_result
        .get("preview_png_base64")
        .is_some_and(JsonValue::is_null));
    assert!(first_result.get("data").is_some_and(JsonValue::is_null));
    let second_result =
        t.ui.finish_ui_preview(second, second_outcome)
            .expect("finish current export");
    assert!(s(&second_result, "preview_png_base64").starts_with("iVBOR"));
    assert!(second_result.get("superseded").is_none());
    assert_eq!(
        artifact_count(&mut t.ui, &doc),
        1,
        "superseded export preview must not create an artifact"
    );

    // A staged preview rendered while current, then superseded before Phase C,
    // must discard its in-flight result instead of updating staged state.
    let tx = begin_agent_tx(&mut t.ui, &doc, "staged preview");
    stage_pixel(&mut t.ui, &doc, &tx, 5, 5, "#FF0000");
    t.ui.poll().expect("poll staged events");
    let staged_cmd = obj(vec![("document_id", doc.clone().into())]);
    let stale_staged = t.ui.prepare_staged_preview(&staged_cmd).expect("stale staged");
    assert_eq!(stale_staged.kind(), UiPreviewKind::Staged);
    assert_eq!(stale_staged.kind().as_str(), "ai/staged_preview");
    assert_eq!(stale_staged.transaction_id(), Some(tx.as_str()));
    let stale_outcome = stale_staged.run_if_current();
    assert!(stale_outcome.result.is_ok());
    let current_staged = t.ui.prepare_staged_preview(&staged_cmd).expect("current staged");
    let stale_result =
        t.ui.finish_ui_preview(stale_staged, stale_outcome)
            .expect("finish superseded staged");
    assert_eq!(
        stale_result.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(stale_result
        .get("preview_png_base64")
        .is_some_and(JsonValue::is_null));
    assert_eq!(s(&stale_result, "transaction_id"), tx);
    assert!(
        at(&t.ui.snapshot(), "document.staged_preview").is_some_and(JsonValue::is_null),
        "stale staged summary must not be stored"
    );
    assert_eq!(
        artifact_count(&mut t.ui, &doc),
        1,
        "discarded staged preview must not create an artifact"
    );
    let current_outcome = current_staged.run_if_current();
    assert!(current_outcome.result.is_ok());
    let current_result =
        t.ui.finish_ui_preview(current_staged, current_outcome)
            .expect("finish current staged");
    assert!(s(&current_result, "preview_png_base64").starts_with("iVBOR"));
    assert_eq!(s(&current_result, "transaction_id"), tx);
    assert!(at(&t.ui.snapshot(), "document.staged_preview").is_some_and(|value| !value.is_null()));
    assert_eq!(artifact_count(&mut t.ui, &doc), 2);

    // If the AI lease is revoked/taken over while Phase B runs, the staged
    // preview is stale and must not repopulate staged state or store PNG.
    let lease_staged = t.ui.prepare_staged_preview(&staged_cmd).expect("lease staged");
    let lease_outcome = lease_staged.run_if_current();
    assert!(lease_outcome.result.is_ok());
    t.ui.takeover(&doc).expect("takeover");
    let lease_result =
        t.ui.finish_ui_preview(lease_staged, lease_outcome)
            .expect("finish revoked staged");
    assert_eq!(
        lease_result.get("superseded").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(lease_result
        .get("preview_png_base64")
        .is_some_and(JsonValue::is_null));
    assert!(at(&t.ui.snapshot(), "document.staged_preview").is_some_and(JsonValue::is_null));
    assert_eq!(artifact_count(&mut t.ui, &doc), 2);

    let audits = t.ui.app().audit_records();
    let cancelled_audits = audits
        .iter()
        .filter(|record| {
            record.operation == "get_document_preview"
                && record.outcome == "error"
                && record.error_code.as_deref() == Some("CANCELLED")
        })
        .count();
    assert!(
        cancelled_audits >= 3,
        "superseded/stale previews should finish as CANCELLED, got {cancelled_audits}"
    );

    let err = t.ui.staged_preview(&doc).expect_err("no active transaction");
    assert_eq!(err.code, "CONFLICT");
}

#[test]
fn web_preview_runs_phase_b_without_holding_controller_lock() {
    let mut policy = Policy::for_tests();
    policy.limits.max_canvas_side = 256;
    policy.limits.max_canvas_pixels = 65_536;
    policy.preview.max_side_limit = 4096;
    policy.preview.default_max_side = 4096;
    policy.preview.max_bytes = 16 * 1024 * 1024;
    let mut t = test_ui_with_policy(policy);
    let doc = create_doc(&mut t.ui, 256, 256, "rgba");
    let desktop = Arc::new(Mutex::new(t.ui));
    let before = {
        let guard = desktop.lock().expect("desktop lock");
        (
            guard.state().counters.get("get_document_preview"),
            guard
                .app()
                .audit_records()
                .iter()
                .filter(|record| record.operation == "get_document_preview")
                .count(),
        )
    };

    let worker_desktop = Arc::clone(&desktop);
    let worker_request = request(
        "/api/document/export_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "params",
                obj(vec![
                    ("target", "document".into()),
                    ("scale", 8.into()),
                    ("max_width", 4096.into()),
                    ("max_height", 4096.into()),
                ]),
            ),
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

    // Observe the split window: Phase A has recorded the UI counter/audit
    // start, Phase C has not stored the preview artifact yet, and the worker
    // thread is still running — yet we can hold the controller lock.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut observed_split = false;
    while Instant::now() < deadline && !done.load(Ordering::SeqCst) {
        if let Ok(guard) = desktop.try_lock() {
            let count = guard.state().counters.get("get_document_preview");
            let audits = guard
                .app()
                .audit_records()
                .iter()
                .filter(|record| record.operation == "get_document_preview")
                .count();
            if count > before.0 && audits == before.1 && !done.load(Ordering::SeqCst) {
                observed_split = true;
                drop(guard);
                break;
            }
            drop(guard);
        }
        thread::yield_now();
    }

    let response = handle.join().expect("preview worker panicked");
    assert!(
        observed_split,
        "web preview must release Mutex<DesktopApp> between Phase A and Phase C"
    );
    let body = post_ok(&response);
    let data = body.get("data").cloned().expect("response data");
    assert!(s(&data, "preview_png_base64").starts_with("iVBOR"));
    assert_eq!(n(&data, "data.width"), 2048);
    assert_eq!(n(&data, "data.height"), 2048);
    let guard = desktop.lock().expect("desktop lock");
    assert_eq!(guard.state().counters.get("get_document_preview"), before.0 + 1);
    assert_eq!(
        guard
            .app()
            .audit_records()
            .iter()
            .filter(|record| record.operation == "get_document_preview")
            .count(),
        before.1 + 1
    );
}
