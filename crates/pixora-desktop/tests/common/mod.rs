#![allow(dead_code)]
//! Shared helpers for `pixora-desktop` integration tests.

use std::sync::Arc;

use pixora_app::{CallOptions, JsonValue, PixoraApp, Policy, Principal};
use pixora_desktop::DesktopApp;
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

pub struct TestUi {
    pub ui: DesktopApp,
    pub clock: VirtualClock,
    pub ids: Arc<DeterministicIdGenerator>,
}

pub fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

pub fn test_ui() -> TestUi {
    test_ui_with_policy(Policy::for_tests())
}

pub fn test_ui_with_policy(policy: Policy) -> TestUi {
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy, Arc::new(clock.clone()), ids.clone(), 8192);
    TestUi {
        ui: DesktopApp::from_app(app),
        clock,
        ids,
    }
}

pub fn test_ui_with_workspace() -> (TestUi, TempWorkspace) {
    let mut t = test_ui();
    let ws = TempWorkspace::new("p8-desktop");
    t.ui.add_workspace_root(&ws.root().to_string_lossy(), Some("Test workspace"), true)
        .expect("workspace root");
    (t, ws)
}

fn brief(value: &JsonValue) -> String {
    let mut text = value.to_json_string();
    if text.len() > 600 {
        text.truncate(600);
        text.push_str("...");
    }
    text
}

pub fn s<'a>(value: &'a JsonValue, path: &str) -> &'a str {
    at(value, path)
        .and_then(JsonValue::as_str)
        .unwrap_or_else(|| panic!("'{path}' is not a string in {}", brief(value)))
}

pub fn n(value: &JsonValue, path: &str) -> i64 {
    at(value, path)
        .and_then(JsonValue::as_i64)
        .unwrap_or_else(|| panic!("'{path}' is not an integer in {}", brief(value)))
}

pub fn b(value: &JsonValue, path: &str) -> bool {
    at(value, path)
        .and_then(JsonValue::as_bool)
        .unwrap_or_else(|| panic!("'{path}' is not a bool in {}", brief(value)))
}

pub fn at<'a>(value: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    let mut current = value;
    for part in path.split('.') {
        let next = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|index| items.get(index))
        } else {
            None
        };
        current = next?;
    }
    Some(current)
}

pub fn agent_principal() -> Principal {
    Principal::mcp("agent-1").with_display_name("AI Agent")
}

pub fn agent_call(ui: &mut DesktopApp, op: &str, params: JsonValue) -> JsonValue {
    let options = CallOptions::new(agent_principal());
    let envelope = ui.app_mut().execute(op, params, &options);
    assert_eq!(
        envelope.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "agent {op} failed: {}",
        envelope.to_json_string()
    );
    envelope.get("data").cloned().unwrap_or(JsonValue::Null)
}

pub fn agent_execute(ui: &mut DesktopApp, op: &str, params: JsonValue) -> JsonValue {
    let options = CallOptions::new(agent_principal());
    ui.app_mut().execute(op, params, &options)
}

pub fn create_doc(ui: &mut DesktopApp, width: i64, height: i64, color_mode: &str) -> String {
    ui.create_document(&obj(vec![
        ("width", width.into()),
        ("height", height.into()),
        ("color_mode", color_mode.into()),
        ("name", "UI Test".into()),
    ]))
    .expect("create document")
}
