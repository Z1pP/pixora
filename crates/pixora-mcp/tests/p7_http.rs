//! P7 Streamable HTTP transport tests: bearer auth, Host/Origin checks,
//! header/schema validation, JSON/SSE responses, rate limiting, real TCP
//! round-trips and the headless CLI HTTP mode.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_mcp::http::validate_loopback_bind;
use pixora_mcp::{handle_http_request, HttpConfig, HttpRequest, HttpServer, ServerConfig};

const TOKEN: &str = "p7-http-test-token-0123456789abcdef0123456789";

fn header_pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn rpc_body(id: i64, method: &str, params: JsonValue, client_caps: JsonValue) -> Vec<u8> {
    request(id, method, params, client_caps)
        .to_json_string()
        .into_bytes()
}

fn http_post(body: Vec<u8>, extra_headers: &[(&str, &str)]) -> HttpRequest {
    let mut headers = vec![
        ("Host".to_string(), "127.0.0.1:8765".to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Authorization".to_string(), format!("Bearer {TOKEN}")),
    ];
    for (name, value) in extra_headers {
        headers.push((name.to_string(), value.to_string()));
    }
    HttpRequest::new("POST", "/mcp", headers, body)
}

fn sse_data_messages(body: &str) -> Vec<JsonValue> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| JsonValue::parse(data).expect("SSE data is valid JSON"))
        .collect()
}

fn server_with_config(policy: Policy, configure: impl FnOnce(&mut ServerConfig)) -> McpTest {
    build_server(policy, pixora_mcp::Profile::Artist, false, configure)
}

#[test]
fn http_auth_host_origin_headers_and_error_mapping() {
    let mut t = artist_server();
    let config = HttpConfig::new(TOKEN);
    let plain_caps = caps(false, false);

    // server/discover is reachable without a token (bootstrap), no CORS header.
    let discover = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "POST",
            "/mcp",
            header_pairs(&[("Host", "127.0.0.1:8765"), ("Content-Type", "application/json")]),
            rpc_body(
                1,
                "server/discover",
                JsonValue::empty_object(),
                plain_caps.clone(),
            ),
        ),
    );
    assert_eq!(discover.status, 200);
    assert_eq!(discover.header("Content-Type"), Some("application/json"));
    assert_eq!(discover.header("Cache-Control"), Some("no-store"));
    assert_eq!(discover.header("X-Content-Type-Options"), Some("nosniff"));
    assert!(discover.header("Access-Control-Allow-Origin").is_none());
    let discover_json = discover.body_json();
    assert_eq!(n(&discover_json, "id"), 1);
    assert_eq!(s(&discover_json, "result.serverInfo.name"), "pixora-mcp");

    // Missing, malformed or wrong bearer token -> 401 with WWW-Authenticate.
    for (name, headers) in [
        (
            "missing",
            header_pairs(&[("Host", "127.0.0.1:8765"), ("Content-Type", "application/json")]),
        ),
        (
            "wrong",
            header_pairs(&[
                ("Host", "127.0.0.1:8765"),
                ("Content-Type", "application/json"),
                ("Authorization", "Bearer wrong-token"),
            ]),
        ),
        (
            "basic",
            header_pairs(&[
                ("Host", "127.0.0.1:8765"),
                ("Content-Type", "application/json"),
                ("Authorization", "Basic dXNlcjpwYXNz"),
            ]),
        ),
    ] {
        let response = handle_http_request(
            &mut t.server,
            &config,
            &HttpRequest::new(
                "POST",
                "/mcp",
                headers,
                rpc_body(2, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            ),
        );
        assert_eq!(response.status, 401, "case {name}");
        assert_eq!(response.header("WWW-Authenticate"), Some("Bearer"));
        assert!(response.body_text().to_ascii_lowercase().contains("bearer"));
        assert!(!response.body_text().contains(TOKEN));
    }
    // Query-string tokens are ignored.
    let query_token = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "POST",
            format!("/mcp?token={TOKEN}"),
            header_pairs(&[("Host", "127.0.0.1:8765"), ("Content-Type", "application/json")]),
            rpc_body(3, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
        ),
    );
    assert_eq!(query_token.status, 401);

    // Valid bearer + loopback Host/Origin -> 200 JSON-RPC JSON.
    let ok = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(4, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Origin", "http://localhost:3000")],
        ),
    );
    assert_eq!(ok.status, 200);
    let json = ok.body_json();
    assert_eq!(n(&json, "id"), 4);
    assert_eq!(s(&json, "result.tools.0.name"), "create_document");

    // Host/Origin restrictions (DNS rebinding protection).
    for host in ["evil.example", "127.0.0.1.evil.example", "localhost:0", ""] {
        let response = handle_http_request(
            &mut t.server,
            &config,
            &HttpRequest::new(
                "POST",
                "/mcp",
                header_pairs(&[
                    ("Host", host),
                    ("Content-Type", "application/json"),
                    ("Authorization", &format!("Bearer {TOKEN}")),
                ]),
                rpc_body(5, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            ),
        );
        assert_eq!(response.status, 403, "host {host:?}");
    }
    let missing_host = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "POST",
            "/mcp",
            header_pairs(&[
                ("Content-Type", "application/json"),
                ("Authorization", &format!("Bearer {TOKEN}")),
            ]),
            rpc_body(5, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
        ),
    );
    assert_eq!(missing_host.status, 403);
    for origin in ["https://evil.example", "null", "http://localhost.evil.example"] {
        let response = handle_http_request(
            &mut t.server,
            &config,
            &http_post(
                rpc_body(6, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
                &[("Origin", origin)],
            ),
        );
        assert_eq!(response.status, 403, "origin {origin:?}");
    }
    for (host, origin) in [
        ("localhost:8765", "http://127.0.0.1:8080"),
        ("[::1]:8765", "https://[::1]:8443"),
    ] {
        let response = handle_http_request(
            &mut t.server,
            &config,
            &HttpRequest::new(
                "POST",
                "/mcp",
                header_pairs(&[
                    ("Host", host),
                    ("Origin", origin),
                    ("Content-Type", "application/json"),
                    ("Authorization", &format!("Bearer {TOKEN}")),
                ]),
                rpc_body(7, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            ),
        );
        assert_eq!(response.status, 200, "host {host} origin {origin}");
    }
    let custom_config = HttpConfig::new(TOKEN).with_allowed_origin("https://trusted.local");
    let trusted = handle_http_request(
        &mut t.server,
        &custom_config,
        &http_post(
            rpc_body(8, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Origin", "https://trusted.local")],
        ),
    );
    assert_eq!(trusted.status, 200);
    let untrusted = handle_http_request(
        &mut t.server,
        &custom_config,
        &http_post(
            rpc_body(9, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Origin", "https://other.local")],
        ),
    );
    assert_eq!(untrusted.status, 403);

    // Method/path/content-type/parse errors.
    let get = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "GET",
            "/mcp",
            header_pairs(&[("Host", "127.0.0.1:8765")]),
            Vec::new(),
        ),
    );
    assert_eq!(get.status, 405);
    assert_eq!(get.header("Allow"), Some("POST"));
    let options = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "OPTIONS",
            "/mcp",
            header_pairs(&[("Host", "127.0.0.1:8765")]),
            Vec::new(),
        ),
    );
    assert_eq!(options.status, 405);
    let not_found = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "POST",
            "/other",
            header_pairs(&[
                ("Host", "127.0.0.1:8765"),
                ("Content-Type", "application/json"),
                ("Authorization", &format!("Bearer {TOKEN}")),
            ]),
            rpc_body(10, "ping", JsonValue::empty_object(), plain_caps.clone()),
        ),
    );
    assert_eq!(not_found.status, 404);
    let wrong_ct = handle_http_request(
        &mut t.server,
        &config,
        &HttpRequest::new(
            "POST",
            "/mcp",
            header_pairs(&[
                ("Host", "127.0.0.1:8765"),
                ("Content-Type", "text/plain"),
                ("Authorization", &format!("Bearer {TOKEN}")),
            ]),
            b"{}".to_vec(),
        ),
    );
    assert_eq!(wrong_ct.status, 415);
    let bad_json = handle_http_request(&mut t.server, &config, &http_post(b"{not json".to_vec(), &[]));
    assert_eq!(bad_json.status, 400);
    let bad_json_body = bad_json.body_json();
    assert_eq!(n(&bad_json_body, "error.code"), -32700);
    let non_object = handle_http_request(&mut t.server, &config, &http_post(b"[]".to_vec(), &[]));
    assert_eq!(non_object.status, 400);
    assert_eq!(n(&non_object.body_json(), "error.code"), -32600);
    let small_config = HttpConfig::new(TOKEN).with_max_body_bytes(32);
    let too_large = handle_http_request(
        &mut t.server,
        &small_config,
        &http_post(
            rpc_body(11, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[],
        ),
    );
    assert_eq!(too_large.status, 413);

    // Modern stateless mode rejects session/event-stream continuation headers.
    for header in ["Mcp-Session-Id", "Last-Event-ID"] {
        let response = handle_http_request(
            &mut t.server,
            &config,
            &http_post(
                rpc_body(12, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
                &[(header, "abc")],
            ),
        );
        assert_eq!(response.status, 400, "header {header}");
        assert_eq!(n(&response.body_json(), "error.code"), -32600);
    }

    // Protocol version / method / name header consistency.
    let bad_version = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(13, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("MCP-Protocol-Version", "1999-01-01")],
        ),
    );
    assert_eq!(bad_version.status, 400);
    assert_eq!(n(&bad_version.body_json(), "error.code"), -32600);
    let good_version = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(14, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("MCP-Protocol-Version", "2026-07-28")],
        ),
    );
    assert_eq!(good_version.status, 200);
    // Header vs _meta mismatch.
    let mut mismatch_params = JsonValue::empty_object();
    mismatch_params.insert(
        "_meta".to_string(),
        obj(vec![
            ("io.modelcontextprotocol/protocolVersion", "2025-11-25".into()),
            (
                "io.modelcontextprotocol/clientCapabilities",
                JsonValue::empty_object(),
            ),
        ]),
    );
    let mismatch_body = obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", 15.into()),
        ("method", "tools/list".into()),
        ("params", mismatch_params),
    ])
    .to_json_string()
    .into_bytes();
    let mismatch = handle_http_request(
        &mut t.server,
        &config,
        &http_post(mismatch_body, &[("MCP-Protocol-Version", "2026-07-28")]),
    );
    assert_eq!(mismatch.status, 400);
    let good_method = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(16, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Mcp-Method", "tools/list")],
        ),
    );
    assert_eq!(good_method.status, 200);
    let bad_method = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(17, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Mcp-Method", "tools/call")],
        ),
    );
    assert_eq!(bad_method.status, 400);
    let bad_name_on_list = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(18, "tools/list", JsonValue::empty_object(), plain_caps.clone()),
            &[("Mcp-Name", "draw_pixel")],
        ),
    );
    assert_eq!(bad_name_on_list.status, 400);
    let tool_args = obj(vec![("document_id", "active".into())]);
    let good_name = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(
                19,
                "tools/call",
                obj(vec![
                    ("name", "get_document_info".into()),
                    ("arguments", tool_args.clone()),
                ]),
                plain_caps.clone(),
            ),
            &[("Mcp-Name", "get_document_info")],
        ),
    );
    assert_eq!(good_name.status, 200);
    let bad_name = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(
                20,
                "tools/call",
                obj(vec![
                    ("name", "get_document_info".into()),
                    ("arguments", tool_args),
                ]),
                plain_caps.clone(),
            ),
            &[("Mcp-Name", "draw_pixel")],
        ),
    );
    assert_eq!(bad_name.status, 400);

    // JSON-RPC notification -> 202 Accepted with empty body.
    let notification_body = obj(vec![
        ("jsonrpc", "2.0".into()),
        ("method", "notifications/initialized".into()),
    ])
    .to_json_string()
    .into_bytes();
    let accepted = handle_http_request(&mut t.server, &config, &http_post(notification_body, &[]));
    assert_eq!(accepted.status, 202);
    assert!(accepted.body.is_empty());

    // Notifications are accepted; tools/list returns paginated tools (default 10).
    let list = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(21, "tools/list", JsonValue::empty_object(), plain_caps),
            &[],
        ),
    );
    let list_json = list.body_json();
    assert_eq!(s(&list_json, "result.resultType"), "complete");
    assert_eq!(s(&list_json, "result.tools.0.name"), "create_document");
    assert_eq!(
        list_json
            .get("result")
            .and_then(|r| r.get("tools"))
            .and_then(JsonValue::as_array)
            .map(|tools| tools.len()),
        Some(10)
    );
}

#[test]
fn http_sse_progress_and_subscriptions_are_request_scoped() {
    let mut t = artist_server();
    let config = HttpConfig::new(TOKEN);
    let caps_value = caps(false, false);

    // Accept: text/event-stream alone -> SSE even for a single response.
    let sse = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(1, "tools/list", JsonValue::empty_object(), caps_value.clone()),
            &[("Accept", "text/event-stream")],
        ),
    );
    assert_eq!(sse.status, 200);
    assert_eq!(sse.header("Content-Type"), Some("text/event-stream"));
    let text = sse.body_text();
    assert!(text.starts_with("event: message\ndata: "));
    assert!(text.ends_with("\n\n"));
    let messages = sse_data_messages(&text);
    assert_eq!(messages.len(), 1);
    assert_eq!(n(&messages[0], "id"), 1);
    assert!(messages[0].get("result").is_some());

    // Accept listing both JSON and SSE with a single response stays JSON.
    let json = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(2, "tools/list", JsonValue::empty_object(), caps_value.clone()),
            &[("Accept", "application/json, text/event-stream")],
        ),
    );
    assert_eq!(json.status, 200);
    assert_eq!(json.header("Content-Type"), Some("application/json"));

    // Progress notification + final response -> multi-output SSE.
    let mut params = obj(vec![
        ("name", "create_document".into()),
        (
            "arguments",
            obj(vec![
                ("width", 8.into()),
                ("height", 8.into()),
                ("color_mode", "rgba".into()),
            ]),
        ),
    ]);
    params.insert(
        "_meta".to_string(),
        obj(vec![
            ("io.modelcontextprotocol/protocolVersion", "2026-07-28".into()),
            (
                "io.modelcontextprotocol/clientInfo",
                obj(vec![("name", "test-host".into()), ("version", "1.0".into())]),
            ),
            (
                "io.modelcontextprotocol/clientCapabilities",
                JsonValue::empty_object(),
            ),
            ("progressToken", "progress-1".into()),
        ]),
    );
    let progress_body = obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", 3.into()),
        ("method", "tools/call".into()),
        ("params", params),
    ])
    .to_json_string()
    .into_bytes();
    let streamed = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            progress_body,
            &[("Accept", "application/json, text/event-stream")],
        ),
    );
    assert_eq!(streamed.status, 200);
    assert_eq!(streamed.header("Content-Type"), Some("text/event-stream"));
    let streamed_messages = sse_data_messages(&streamed.body_text());
    assert_eq!(streamed_messages.len(), 2);
    assert_eq!(s(&streamed_messages[0], "method"), "notifications/progress");
    assert_eq!(s(&streamed_messages[0], "params.progressToken"), "progress-1");
    assert_eq!(n(&streamed_messages[1], "id"), 3);
    assert!(streamed_messages[1].get("result").is_some());

    // subscriptions/listen always returns SSE and releases the subscription
    // when the request-scoped stream closes (no leak against max_subscriptions=2).
    for id in 10..13 {
        let listen = handle_http_request(
            &mut t.server,
            &config,
            &http_post(
                rpc_body(
                    id,
                    "subscriptions/listen",
                    obj(vec![(
                        "notifications",
                        obj(vec![
                            ("resourcesListChanged", true.into()),
                            (
                                "resourceSubscriptions",
                                JsonValue::array(["pixora://workspace/documents".into()]),
                            ),
                        ]),
                    )]),
                    caps_value.clone(),
                ),
                &[],
            ),
        );
        assert_eq!(listen.status, 200, "listen {id}: {}", listen.body_text());
        assert_eq!(listen.header("Content-Type"), Some("text/event-stream"));
        let messages = sse_data_messages(&listen.body_text());
        assert_eq!(messages.len(), 1);
        assert_eq!(
            s(&messages[0], "method"),
            "notifications/subscriptions/acknowledged"
        );
        let subscription_id = messages[0]
            .get("params")
            .and_then(|params| params.get("_meta"))
            .and_then(|meta| meta.get("io.modelcontextprotocol/subscriptionId"))
            .and_then(JsonValue::as_i64);
        assert_eq!(subscription_id, Some(id));
    }
}

#[test]
fn http_rate_limits_map_to_429_with_retry_after_and_tool_errors_stay_200() {
    let mut policy = Policy::for_tests();
    policy.rate_limit.requests_per_second = 1;
    let mut t = server_with_config(policy, |_| {});
    let config = HttpConfig::new(TOKEN);
    let caps_value = caps(false, false);
    let first = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(1, "ping", JsonValue::empty_object(), caps_value.clone()),
            &[],
        ),
    );
    assert_eq!(first.status, 200);
    let limited = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(2, "ping", JsonValue::empty_object(), caps_value.clone()),
            &[],
        ),
    );
    assert_eq!(limited.status, 429);
    assert_eq!(limited.header("Retry-After"), Some("1"));
    let body = limited.body_json();
    assert_eq!(s(&body, "error.data.code"), "RATE_LIMITED");
    assert!(b(&body, "error.data.retryable"));
    t.clock.advance_ms(1_000);
    let after = handle_http_request(
        &mut t.server,
        &config,
        &http_post(rpc_body(3, "ping", JsonValue::empty_object(), caps_value), &[]),
    );
    assert_eq!(after.status, 200);

    // Tool category quota -> HTTP 200 with isError + RATE_LIMITED structured error.
    let mut export_policy = Policy::for_tests();
    export_policy.rate_limit.exports_per_minute = 1;
    let mut t = server_with_config(export_policy, |_| {});
    let created = handle_http_request(
        &mut t.server,
        &config,
        &http_post(
            rpc_body(
                10,
                "tools/call",
                obj(vec![
                    ("name", "create_document".into()),
                    ("arguments", obj(vec![("width", 8.into()), ("height", 8.into())])),
                ]),
                caps(true, false),
            ),
            &[],
        ),
    );
    assert_eq!(created.status, 200);
    let created_json = created.body_json();
    let doc = s(&created_json, "result.structuredContent.data.document_id").to_string();
    let export_call = |id: i64| {
        rpc_body(
            id,
            "tools/call",
            obj(vec![
                ("name", "export_png".into()),
                ("arguments", obj(vec![("document_id", doc.clone().into())])),
            ]),
            caps(true, false),
        )
    };
    let first_export = handle_http_request(&mut t.server, &config, &http_post(export_call(11), &[]));
    assert_eq!(first_export.status, 200);
    let first_export_json = first_export.body_json();
    assert!(!b(response_result(&first_export_json), "isError"));
    let second_export = handle_http_request(&mut t.server, &config, &http_post(export_call(12), &[]));
    assert_eq!(second_export.status, 200);
    let second_json = second_export.body_json();
    let result = response_result(&second_json);
    assert!(b(result, "isError"));
    assert_eq!(s(result, "structuredContent.error.code"), "RATE_LIMITED");
    assert!(b(result, "structuredContent.error.retryable"));
    assert!(n(result, "structuredContent.error.details.retry_after_ms") > 0);
}

fn tcp_request(addr: std::net::SocketAddr, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(addr).expect("connect to HTTP test server");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut request = format!("POST {path} HTTP/1.1\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let _ = stream.write_all(request.as_bytes());
    let _ = stream.write_all(body);
    let mut response = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => response.extend_from_slice(&buffer[..read]),
            // Windows can report WSAECONNRESET when a closing loopback peer
            // resets the connection after the complete response was received.
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset && !response.is_empty() => {
                break;
            }
            Err(error) => panic!("read HTTP response: {error}"),
        }
    }
    response
}

#[test]
fn http_real_tcp_server_loopback_bind_and_roundtrip() {
    // Non-loopback binds are rejected before binding the socket.
    let err = HttpServer::bind("0.0.0.0:0".parse().unwrap(), HttpConfig::new(TOKEN))
        .err()
        .expect("non-loopback bind must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(HttpServer::bind_loopback("0.0.0.0", 0, HttpConfig::new(TOKEN)).is_err());
    assert!(validate_loopback_bind("127.0.0.1").is_ok());
    assert!(validate_loopback_bind("::1").is_ok());
    assert!(validate_loopback_bind("192.168.1.10").is_err());

    let mut t = artist_server();
    let http = HttpServer::bind("127.0.0.1:0".parse().unwrap(), HttpConfig::new(TOKEN))
        .expect("bind loopback HTTP server");
    let addr = http.local_addr().expect("local addr");
    let body = rpc_body(7, "tools/list", JsonValue::empty_object(), caps(false, false));
    let client_body = body.clone();
    let client = std::thread::spawn(move || {
        let host = format!("127.0.0.1:{}", addr.port());
        let auth = format!("Bearer {TOKEN}");
        tcp_request(
            addr,
            "/mcp",
            &[
                ("Host", host.as_str()),
                ("Content-Type", "application/json"),
                ("Authorization", auth.as_str()),
                ("Accept", "application/json"),
            ],
            &client_body,
        )
    });
    http.serve_one(&mut t.server).expect("serve one HTTP request");
    let raw = client.join().expect("client thread");
    let response = String::from_utf8(raw).expect("HTTP response is UTF-8");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.contains("Content-Type: application/json\r\n"));
    assert!(response.contains("Cache-Control: no-store\r\n"));
    let (_, response_body) = response.split_once("\r\n\r\n").expect("response has body");
    let json = JsonValue::parse(response_body).expect("JSON response");
    assert_eq!(n(&json, "id"), 7);
    assert_eq!(
        json.get("result")
            .and_then(|r| r.get("tools"))
            .and_then(JsonValue::as_array)
            .map(|tools| tools.len()),
        Some(10)
    );

    // Real TCP 401 without auth.
    let client_body = body.clone();
    let client = std::thread::spawn(move || {
        let host = format!("127.0.0.1:{}", addr.port());
        tcp_request(
            addr,
            "/mcp",
            &[("Host", host.as_str()), ("Content-Type", "application/json")],
            &client_body,
        )
    });
    http.serve_one(&mut t.server).expect("serve 401 request");
    let raw = client.join().expect("client thread");
    let response = String::from_utf8(raw).expect("HTTP response is UTF-8");
    assert!(
        response.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
        "{response}"
    );
    assert!(response.contains("WWW-Authenticate: Bearer\r\n"));
}

#[test]
fn cli_http_mode_requires_token_logs_port_without_secret_and_serves() {
    let exe = env!("CARGO_BIN_EXE_pixora-mcp");
    // Missing or short token fails cleanly on stderr with exit code 2.
    let missing = Command::new(exe)
        .args(["--transport", "http", "--port", "0", "--headless"])
        .env_remove("PIXORA_MCP_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("run CLI");
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("PIXORA_MCP_TOKEN"));
    let short = Command::new(exe)
        .args(["--transport", "http", "--port", "0", "--headless"])
        .env("PIXORA_MCP_TOKEN", "short-token")
        .stdin(Stdio::null())
        .output()
        .expect("run CLI");
    assert_eq!(short.status.code(), Some(2));
    assert!(short.stdout.is_empty());
    assert!(String::from_utf8_lossy(&short.stderr).contains("at least 32"));

    // Start a real headless HTTP server on an ephemeral loopback port.
    let mut child = Command::new(exe)
        .args([
            "--transport",
            "http",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
            "--headless",
            "--log-level",
            "info",
        ])
        .env("PIXORA_MCP_TOKEN", TOKEN)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pixora-mcp http");
    let stderr = child.stderr.take().expect("stderr pipe");
    let mut stderr_reader = BufReader::new(stderr);
    let mut startup_line = String::new();
    stderr_reader
        .read_line(&mut startup_line)
        .expect("read startup log line");
    assert!(
        !startup_line.contains(TOKEN) && !startup_line.contains("pixora-mcp: "),
        "unexpected startup line: {startup_line}"
    );
    let startup = JsonValue::parse(startup_line.trim()).expect("startup log JSON");
    assert_eq!(s(&startup, "message"), "server_started");
    assert_eq!(s(&startup, "fields.transport"), "http");
    assert_eq!(s(&startup, "fields.bind"), "127.0.0.1");
    let port = n(&startup, "fields.port");
    assert!(port > 0);
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let body = rpc_body(1, "tools/list", JsonValue::empty_object(), caps(false, false));
    let host = format!("127.0.0.1:{port}");
    let auth = format!("Bearer {TOKEN}");
    let raw = tcp_request(
        addr,
        "/mcp",
        &[
            ("Host", host.as_str()),
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
        ],
        &body,
    );
    let response = String::from_utf8(raw).expect("HTTP response UTF-8");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let (_, response_body) = response.split_once("\r\n\r\n").expect("body");
    let json = JsonValue::parse(response_body).expect("JSON body");
    assert_eq!(n(&json, "id"), 1);
    assert!(json
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(JsonValue::as_array)
        .is_some_and(|tools| !tools.is_empty()));
    let _ = child.kill();
    let _ = child.wait();
    assert!(!startup_line.contains(TOKEN), "token must never be logged");
}
