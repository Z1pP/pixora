#![allow(dead_code)]
//! Shared helpers for `pixora-mcp` integration tests.

use std::sync::Arc;

use pixora_app::{JsonValue, PixoraApp, Policy};
use pixora_mcp::{McpServer, Profile, ServerConfig, PROTOCOL_VERSION};
use pixora_testkit::{DeterministicIdGenerator, VirtualClock};

pub const TEST_SECRET: [u8; 32] = [7u8; 32];
pub const TEST_EPOCH_MS: u64 = 1_700_000_000_000;

pub struct McpTest {
    pub server: McpServer,
    pub clock: VirtualClock,
    pub config: ServerConfig,
}

pub fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

pub fn color(hex: &str) -> JsonValue {
    obj(vec![("hex", hex.into())])
}

pub fn point(x: i64, y: i64) -> JsonValue {
    obj(vec![("x", x.into()), ("y", y.into())])
}

pub fn caps(elicitation: bool, tasks: bool) -> JsonValue {
    let mut map = JsonValue::empty_object();
    if elicitation {
        map.insert("elicitation".to_string(), JsonValue::empty_object());
    }
    if tasks {
        map.insert(
            "extensions".to_string(),
            obj(vec![("io.modelcontextprotocol/tasks", JsonValue::empty_object())]),
        );
    }
    map
}

pub fn meta(client_caps: JsonValue) -> JsonValue {
    obj(vec![
        ("io.modelcontextprotocol/protocolVersion", PROTOCOL_VERSION.into()),
        (
            "io.modelcontextprotocol/clientInfo",
            obj(vec![("name", "test-host".into()), ("version", "1.0".into())]),
        ),
        ("io.modelcontextprotocol/clientCapabilities", client_caps),
    ])
}

pub fn build_server(
    policy: Policy,
    profile: Profile,
    read_only: bool,
    configure: impl FnOnce(&mut ServerConfig),
) -> McpTest {
    let clock = VirtualClock::new(TEST_EPOCH_MS);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_ports(policy.clone(), Arc::new(clock.clone()), ids);
    let mut config = ServerConfig::new(policy)
        .with_profile(profile)
        .with_read_only(read_only);
    configure(&mut config);
    let server = McpServer::with_secret(config.clone(), app, TEST_SECRET);
    McpTest {
        server,
        clock,
        config,
    }
}

pub fn artist_server() -> McpTest {
    build_server(Policy::for_tests(), Profile::Artist, false, |_| {})
}

pub fn viewer_server() -> McpTest {
    build_server(Policy::for_tests(), Profile::Viewer, false, |_| {})
}

pub fn limited_page_server() -> McpTest {
    build_server(Policy::for_tests(), Profile::Artist, false, |config| {
        config.policy.mcp.default_tools_page_size = 4;
        config.policy.mcp.max_tools_page_size = 10;
        config.resource_page_size = 3;
    })
}

pub fn request(id: i64, method: &str, mut params: JsonValue, client_caps: JsonValue) -> JsonValue {
    if let Some(obj) = params.as_object_mut() {
        obj.insert("_meta".to_string(), meta(client_caps));
    }
    obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", id.into()),
        ("method", method.into()),
        ("params", params),
    ])
}

pub fn notification(method: &str, params: JsonValue) -> JsonValue {
    obj(vec![
        ("jsonrpc", "2.0".into()),
        ("method", method.into()),
        ("params", params),
    ])
}

pub fn tools_call_request(
    id: i64,
    name: &str,
    arguments: JsonValue,
    client_caps: JsonValue,
    extra: Vec<(&str, JsonValue)>,
) -> JsonValue {
    let mut params = obj(vec![("name", name.into()), ("arguments", arguments)]);
    if let Some(map) = params.as_object_mut() {
        for (key, value) in extra {
            map.insert(key.to_string(), value);
        }
    }
    request(id, "tools/call", params, client_caps)
}

pub fn send(server: &mut McpServer, message: JsonValue) -> Vec<JsonValue> {
    server.handle_value(message)
}

pub fn find_response(messages: &[JsonValue], id: i64) -> JsonValue {
    messages
        .iter()
        .find(|message| {
            message.get("id").and_then(JsonValue::as_i64) == Some(id)
                && (message.get("result").is_some() || message.get("error").is_some())
        })
        .unwrap_or_else(|| {
            panic!(
                "no response with id {id} in {}",
                JsonValue::Array(messages.to_vec()).to_json_string()
            )
        })
        .clone()
}

pub fn response_result(response: &JsonValue) -> &JsonValue {
    assert!(
        response.get("error").is_none(),
        "expected result, got JSON-RPC error: {}",
        response.to_json_string()
    );
    response.get("result").expect("response has result")
}

pub fn assert_rpc_error(response: &JsonValue, code: i64) -> JsonValue {
    let error = response
        .get("error")
        .unwrap_or_else(|| panic!("expected JSON-RPC error: {}", response.to_json_string()));
    assert_eq!(
        error.get("code").and_then(JsonValue::as_i64),
        Some(code),
        "unexpected JSON-RPC error: {}",
        response.to_json_string()
    );
    error.clone()
}

pub fn tool_call_one(
    server: &mut McpServer,
    id: i64,
    name: &str,
    arguments: JsonValue,
    client_caps: JsonValue,
) -> JsonValue {
    let messages = send(
        server,
        tools_call_request(id, name, arguments, client_caps, Vec::new()),
    );
    find_response(&messages, id)
}

pub fn tool_call_with(
    server: &mut McpServer,
    id: i64,
    name: &str,
    arguments: JsonValue,
    client_caps: JsonValue,
    extra: Vec<(&str, JsonValue)>,
) -> Vec<JsonValue> {
    send(
        server,
        tools_call_request(id, name, arguments, client_caps, extra),
    )
}

pub fn structured(response: &JsonValue) -> &JsonValue {
    let result = response_result(response);
    if result.get("structuredContent").is_none() {
        panic!(
            "tool result missing structuredContent: {}",
            response.to_json_string()
        );
    }
    result.get("structuredContent").expect("structuredContent")
}

pub fn tool_success(server: &mut McpServer, id: i64, name: &str, arguments: JsonValue) -> JsonValue {
    let response = tool_call_one(server, id, name, arguments, caps(true, true));
    let result = response_result(&response);
    assert_eq!(
        result.get("isError").and_then(JsonValue::as_bool),
        Some(false),
        "expected tool success for {name}: {}",
        response.to_json_string()
    );
    structured(&response).clone()
}

pub fn tool_error(server: &mut McpServer, id: i64, name: &str, arguments: JsonValue) -> JsonValue {
    let response = tool_call_one(server, id, name, arguments, caps(true, true));
    let result = response_result(&response);
    assert_eq!(
        result.get("isError").and_then(JsonValue::as_bool),
        Some(true),
        "expected tool error for {name}: {}",
        response.to_json_string()
    );
    let envelope = structured(&response).clone();
    assert_eq!(envelope.get("ok").and_then(JsonValue::as_bool), Some(false));
    envelope
}

pub fn error_code(envelope: &JsonValue) -> &str {
    envelope
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
}

pub fn ok_data(envelope: &JsonValue) -> &JsonValue {
    assert_eq!(
        envelope.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "expected ok envelope: {}",
        envelope.to_json_string()
    );
    envelope.get("data").expect("ok envelope has data")
}

pub fn s<'a>(value: &'a JsonValue, path: &str) -> &'a str {
    resolve(value, path)
        .as_str()
        .unwrap_or_else(|| panic!("'{path}' is not a string in {}", value.to_json_string()))
}

pub fn n(value: &JsonValue, path: &str) -> i64 {
    resolve(value, path)
        .as_i64()
        .unwrap_or_else(|| panic!("'{path}' is not an integer in {}", value.to_json_string()))
}

pub fn b(value: &JsonValue, path: &str) -> bool {
    resolve(value, path)
        .as_bool()
        .unwrap_or_else(|| panic!("'{path}' is not a bool in {}", value.to_json_string()))
}

pub fn f(value: &JsonValue, path: &str) -> f64 {
    resolve(value, path)
        .as_f64()
        .unwrap_or_else(|| panic!("'{path}' is not a number in {}", value.to_json_string()))
}

pub fn resolve<'a>(value: &'a JsonValue, path: &str) -> &'a JsonValue {
    let mut current = value;
    for part in path.split('.') {
        let next = if let Some(map) = current.as_object() {
            map.get(part)
        } else if let Some(items) = current.as_array() {
            part.parse::<usize>().ok().and_then(|index| items.get(index))
        } else {
            None
        };
        current = next.unwrap_or_else(|| panic!("missing path '{path}' in {}", value.to_json_string()));
    }
    current
}

pub fn create_document(server: &mut McpServer, id: i64, args: JsonValue) -> JsonValue {
    tool_success(server, id, "create_document", args)
}
