#![allow(dead_code)]
//! Shared helpers for `pixora-app` integration tests.

use std::sync::Arc;

use pixora_app::{CallOptions, PixoraApp, Principal};
use pixora_core::policy::Policy;
use pixora_core::util::JsonValue;
use pixora_testkit::{DeterministicIdGenerator, VirtualClock};

pub struct TestApp {
    pub app: PixoraApp,
    pub clock: VirtualClock,
    pub ids: Arc<DeterministicIdGenerator>,
}

pub fn test_app() -> TestApp {
    test_app_with_capacity(4096)
}

pub fn test_app_with_capacity(capacity: usize) -> TestApp {
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(
        Policy::for_tests(),
        Arc::new(clock.clone()),
        ids.clone(),
        capacity,
    );
    TestApp { app, clock, ids }
}

pub fn ui() -> Principal {
    Principal::ui("user-1").with_display_name("Artist")
}

pub fn mcp() -> Principal {
    Principal::mcp("agent-1")
}

pub fn read_only() -> Principal {
    Principal::read_only_mcp("reader-1")
}

pub fn call(app: &mut PixoraApp, op: &str, params: JsonValue, principal: &Principal) -> JsonValue {
    app.execute(op, params, &CallOptions::new(principal.clone()))
}

pub fn call_opts(app: &mut PixoraApp, op: &str, params: JsonValue, options: &CallOptions) -> JsonValue {
    app.execute(op, params, options)
}

pub fn assert_ok(result: &JsonValue) -> &JsonValue {
    assert_eq!(
        result.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "expected ok envelope, got: {}",
        result.to_json_string()
    );
    result.get("data").expect("ok envelope has data")
}

pub fn assert_err<'a>(result: &'a JsonValue, expected_code: &str) -> &'a JsonValue {
    assert_eq!(
        result.get("ok").and_then(JsonValue::as_bool),
        Some(false),
        "expected error {expected_code}, got ok: {}",
        result.to_json_string()
    );
    let error = result.get("error").expect("error envelope has error");
    let code = error.get("code").and_then(JsonValue::as_str).unwrap_or("");
    assert_eq!(
        code,
        expected_code,
        "unexpected error envelope: {}",
        result.to_json_string()
    );
    error
}

fn resolve_path<'a>(value: &'a JsonValue, path: &str) -> &'a JsonValue {
    let mut current = value;
    for part in path.split('.') {
        let next = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|idx| items.get(idx))
        } else {
            None
        };
        current = next.unwrap_or_else(|| panic!("missing path '{path}' in {}", value.to_json_string()));
    }
    current
}

pub fn s<'a>(value: &'a JsonValue, path: &str) -> &'a str {
    resolve_path(value, path)
        .as_str()
        .unwrap_or_else(|| panic!("path '{path}' is not a string in {}", value.to_json_string()))
}

pub fn n(value: &JsonValue, path: &str) -> i64 {
    resolve_path(value, path)
        .as_i64()
        .unwrap_or_else(|| panic!("path '{path}' is not an integer in {}", value.to_json_string()))
}

pub fn b(value: &JsonValue, path: &str) -> bool {
    resolve_path(value, path)
        .as_bool()
        .unwrap_or_else(|| panic!("path '{path}' is not a bool in {}", value.to_json_string()))
}

pub fn color(hex: &str) -> JsonValue {
    JsonValue::object([("hex", hex.into())])
}

pub fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

pub fn point(x: i64, y: i64) -> JsonValue {
    JsonValue::object([("x", x.into()), ("y", y.into())])
}

pub fn create_rgba(app: &mut PixoraApp, width: i64, height: i64) -> (String, String, String) {
    let result = call(
        app,
        "create_document",
        obj(vec![
            ("width", width.into()),
            ("height", height.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui(),
    );
    let data = assert_ok(&result);
    (
        s(data, "document_id").to_string(),
        s(data, "layer_id").to_string(),
        s(data, "frame_id").to_string(),
    )
}
