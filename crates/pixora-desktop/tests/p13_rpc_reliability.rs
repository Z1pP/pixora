//! Stage 3 attached RPC reliability tests: concurrent/pipelined requests,
//! connection and in-flight limits, queue deadlines, idle/slow peers,
//! oversized responses, malformed traffic, stress/fault injection and
//! graceful shutdown.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_desktop::attached_rpc::{start_attached_host_with_config, AttachedHost, AttachedHostConfig};
use pixora_desktop::DesktopApp;
use pixora_testkit::TempWorkspace;

fn mcp_scopes() -> JsonValue {
    JsonValue::Array(
        ["documents:read", "documents:create", "documents:write", "export"]
            .into_iter()
            .map(Into::into)
            .collect(),
    )
}

fn options_json(timeout_ms: Option<i64>) -> JsonValue {
    let mut options = obj(vec![
        (
            "principal",
            obj(vec![
                ("id", "agent-attached".into()),
                ("kind", "mcp".into()),
                ("scopes", mcp_scopes()),
            ]),
        ),
        (
            "origin",
            obj(vec![
                ("agent", "p13-test-agent".into()),
                ("correlation_id", "p13-corr".into()),
            ]),
        ),
    ]);
    if let Some(ms) = timeout_ms {
        options.insert("timeout_ms", ms);
    }
    options
}

fn now_request(id: i64, token: &str) -> JsonValue {
    obj(vec![
        ("id", id.into()),
        ("token", token.into()),
        ("action", "now".into()),
    ])
}

fn execute_request(
    id: i64,
    token: &str,
    operation: &str,
    params: JsonValue,
    timeout_ms: Option<i64>,
) -> JsonValue {
    obj(vec![
        ("id", id.into()),
        ("token", token.into()),
        ("action", "execute".into()),
        ("operation", operation.into()),
        ("params", params),
        ("options", options_json(timeout_ms)),
    ])
}

fn connect_rpc(addr: SocketAddr, timeout: Duration) -> (TcpStream, BufReader<TcpStream>) {
    let stream = TcpStream::connect(addr).expect("connect attached rpc");
    stream.set_nodelay(true).expect("nodelay");
    stream.set_read_timeout(Some(timeout)).expect("read timeout");
    let reader = BufReader::new(stream.try_clone().expect("clone stream"));
    (stream, reader)
}

fn write_request(stream: &mut TcpStream, value: &JsonValue) {
    let mut line = value.to_json_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).expect("write rpc");
    stream.flush().expect("flush rpc");
}

fn read_response(reader: &mut BufReader<TcpStream>) -> JsonValue {
    let mut line = String::new();
    let read = reader.read_line(&mut line).expect("read rpc response");
    assert!(read > 0, "attached RPC closed connection unexpectedly");
    JsonValue::parse(line.trim()).expect("valid RPC response JSON")
}

fn rpc(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, value: &JsonValue) -> JsonValue {
    write_request(stream, value);
    read_response(reader)
}

fn assert_peer_closed(reader: &mut BufReader<TcpStream>) {
    let mut tail = String::new();
    let read = reader.read_line(&mut tail);
    assert!(
        matches!(read, Ok(0)) || read.is_err(),
        "attached RPC connection must be closed, got {read:?}"
    );
}

struct TestHost {
    host: AttachedHost,
    desktop: Arc<Mutex<DesktopApp>>,
    addr: SocketAddr,
    token: String,
}

fn start_host(configure: impl FnOnce(&mut AttachedHostConfig)) -> (TestHost, TempWorkspace) {
    let ws = TempWorkspace::new("p13-rpc");
    let desktop = Arc::new(Mutex::new(DesktopApp::new(Policy::for_tests())));
    let mut config = AttachedHostConfig::default();
    configure(&mut config);
    let host = start_attached_host_with_config(Arc::clone(&desktop), Some(ws.path("instances")), config)
        .expect("start attached host");
    let info = host.info().clone();
    let addr = info.endpoint.parse().expect("endpoint addr");
    (
        TestHost {
            host,
            desktop,
            addr,
            token: info.token,
        },
        ws,
    )
}

fn create_document(
    stream: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    token: &str,
    id: i64,
    name: &str,
) -> String {
    let response = rpc(
        stream,
        reader,
        &execute_request(
            id,
            token,
            "create_document",
            obj(vec![
                ("width", 32.into()),
                ("height", 32.into()),
                ("color_mode", "rgba".into()),
                ("name", name.into()),
            ]),
            None,
        ),
    );
    assert!(b(&response, "ok"), "{}", response.to_json_string());
    assert!(b(&response, "result.ok"), "{}", response.to_json_string());
    s(&response, "result.data.document_id").to_string()
}

#[test]
fn pipelined_and_parallel_requests_share_state_safely() {
    let (test_host, _ws) = start_host(|config| {
        config.worker_threads = 4;
        config.max_connections = 16;
        config.max_in_flight_requests = 32;
        config.max_in_flight_per_connection = 8;
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();

    let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
    let doc_id = create_document(&mut stream, &mut reader, &token, 1, "p13-pipeline");

    // Pipelined requests on one connection: no waiting for each response
    // before sending the next request. Responses are matched by id because
    // dispatch is asynchronous.
    let mut expected = std::collections::BTreeSet::new();
    for index in 0..6i64 {
        let request_id = 100 + index;
        expected.insert(request_id);
        write_request(
            &mut stream,
            &execute_request(
                request_id,
                &token,
                "get_document_info",
                obj(vec![("document_id", doc_id.clone().into())]),
                None,
            ),
        );
    }
    let mut responses = std::collections::BTreeMap::new();
    for _ in 0..expected.len() {
        let response = read_response(&mut reader);
        let id = n(&response, "id");
        assert!(b(&response, "ok"), "{}", response.to_json_string());
        assert!(b(&response, "result.ok"), "{}", response.to_json_string());
        assert_eq!(s(&response, "result.data.document_id"), doc_id);
        assert!(responses.insert(id, response).is_none(), "duplicate id {id}");
    }
    assert_eq!(
        responses
            .keys()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        expected
    );

    // Parallel connections mutate the same shared document; Desktop
    // serializes mutations and no update is lost.
    let mut workers = Vec::new();
    for worker in 0..4i64 {
        let worker_addr = addr;
        let worker_token = token.clone();
        let worker_doc = doc_id.clone();
        workers.push(thread::spawn(move || {
            let (mut stream, mut reader) = connect_rpc(worker_addr, Duration::from_secs(5));
            for row in 0..10i64 {
                let response = rpc(
                    &mut stream,
                    &mut reader,
                    &execute_request(
                        1000 + worker * 100 + row,
                        &worker_token,
                        "draw_pixel",
                        obj(vec![
                            ("document_id", worker_doc.clone().into()),
                            ("x", worker.into()),
                            ("y", row.into()),
                            ("color", obj(vec![("hex", "#FF8800".into())])),
                        ]),
                        None,
                    ),
                );
                assert!(b(&response, "ok"), "{}", response.to_json_string());
                assert!(b(&response, "result.ok"), "{}", response.to_json_string());
            }
        }));
    }
    for worker in workers {
        worker.join().expect("worker thread");
    }

    let info = rpc(
        &mut stream,
        &mut reader,
        &execute_request(
            900,
            &token,
            "get_document_info",
            obj(vec![("document_id", doc_id.into())]),
            None,
        ),
    );
    assert_eq!(n(&info, "result.data.revision"), 1 + 40);
}

#[test]
fn in_flight_limits_return_retryable_server_busy() {
    let (test_host, _ws) = start_host(|config| {
        config.worker_threads = 1;
        config.max_connections = 8;
        config.max_in_flight_requests = 1;
        config.max_in_flight_per_connection = 1;
        config.max_queue_wait = Duration::from_secs(5);
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();

    let (mut first_stream, mut first_reader) = connect_rpc(addr, Duration::from_secs(5));
    let (mut second_stream, mut second_reader) = connect_rpc(addr, Duration::from_secs(5));
    let (mut bad_stream, mut bad_reader) = connect_rpc(addr, Duration::from_secs(5));

    // Hold the Desktop lock so the single worker blocks executing request 1.
    let guard = test_host.desktop.lock().expect("desktop lock");
    write_request(&mut first_stream, &now_request(1, &token));
    thread::sleep(Duration::from_millis(120));

    // Pre-auth failure (bad token) is rejected without consuming the
    // saturated worker/in-flight budget.
    let unauthorized = rpc(&mut bad_stream, &mut bad_reader, &now_request(99, "wrong-token"));
    assert!(!b(&unauthorized, "ok"));
    assert_eq!(s(&unauthorized, "error.code"), "UNAUTHORIZED");
    assert_peer_closed(&mut bad_reader);

    // Second connection hits the global in-flight limit.
    let global_busy = rpc(&mut second_stream, &mut second_reader, &now_request(2, &token));
    assert!(!b(&global_busy, "ok"), "{}", global_busy.to_json_string());
    assert_eq!(s(&global_busy, "error.code"), "SERVER_BUSY");
    assert!(b(&global_busy, "error.retryable"));
    assert!(n(&global_busy, "error.retry_after_ms") >= 1);
    assert!(at(&global_busy, "close").is_none());

    // Pipelining a second request on the first connection hits the
    // per-connection in-flight limit.
    write_request(&mut first_stream, &now_request(3, &token));
    let connection_busy = read_response(&mut first_reader);
    assert_eq!(n(&connection_busy, "id"), 3);
    assert!(!b(&connection_busy, "ok"));
    assert_eq!(s(&connection_busy, "error.code"), "SERVER_BUSY");
    assert!(b(&connection_busy, "error.retryable"));
    assert!(n(&connection_busy, "error.retry_after_ms") >= 1);

    drop(guard);
    let first_response = read_response(&mut first_reader);
    assert_eq!(n(&first_response, "id"), 1);
    assert!(b(&first_response, "ok"), "{}", first_response.to_json_string());

    // Busy responses keep the connection usable: the same connection (not
    // reconnected) succeeds once capacity is free.
    let retry = rpc(&mut second_stream, &mut second_reader, &now_request(4, &token));
    assert!(b(&retry, "ok"), "{}", retry.to_json_string());
    assert_eq!(n(&retry, "id"), 4);
}

#[test]
fn queue_deadline_expires_without_executing_operation() {
    let (test_host, _ws) = start_host(|config| {
        config.worker_threads = 1;
        config.max_connections = 8;
        config.max_in_flight_requests = 8;
        config.max_in_flight_per_connection = 8;
        config.max_queue_wait = Duration::from_millis(120);
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();
    let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
    let doc_id = create_document(&mut stream, &mut reader, &token, 1, "p13-queue-existing");

    let guard = test_host.desktop.lock().expect("desktop lock");
    write_request(&mut stream, &now_request(10, &token));
    thread::sleep(Duration::from_millis(120));

    // Explicit timeout_ms expires in the queue while the worker is blocked.
    write_request(
        &mut stream,
        &execute_request(
            11,
            &token,
            "create_document",
            obj(vec![
                ("width", 4.into()),
                ("height", 4.into()),
                ("color_mode", "rgba".into()),
                ("name", "expired-explicit".into()),
            ]),
            Some(50),
        ),
    );
    let expired = read_response(&mut reader);
    assert_eq!(n(&expired, "id"), 11);
    assert!(!b(&expired, "ok"), "{}", expired.to_json_string());
    assert_eq!(s(&expired, "error.code"), "REQUEST_TIMEOUT");
    assert!(b(&expired, "error.retryable"));
    assert!(n(&expired, "error.retry_after_ms") >= 1);

    // Without timeout_ms the configured default queue wait applies.
    write_request(
        &mut stream,
        &execute_request(
            12,
            &token,
            "create_document",
            obj(vec![
                ("width", 4.into()),
                ("height", 4.into()),
                ("color_mode", "rgba".into()),
                ("name", "expired-default".into()),
            ]),
            None,
        ),
    );
    let expired_default = read_response(&mut reader);
    assert_eq!(n(&expired_default, "id"), 12);
    assert!(!b(&expired_default, "ok"));
    assert_eq!(s(&expired_default, "error.code"), "REQUEST_TIMEOUT");
    assert!(b(&expired_default, "error.retryable"));

    drop(guard);
    let blocked = read_response(&mut reader);
    assert_eq!(n(&blocked, "id"), 10);
    assert!(b(&blocked, "ok"), "{}", blocked.to_json_string());

    // Expired requests must never have been dispatched to PixoraApp.
    let workspace = rpc(
        &mut stream,
        &mut reader,
        &execute_request(13, &token, "get_workspace_state", obj(vec![]), None),
    );
    assert!(b(&workspace, "result.ok"), "{}", workspace.to_json_string());
    let documents = workspace
        .get("result")
        .and_then(|result| result.get("data"))
        .and_then(|data| data.get("documents"))
        .and_then(JsonValue::as_array)
        .expect("workspace documents");
    assert_eq!(documents.len(), 1);
    assert_eq!(
        documents[0].get("document_id").and_then(JsonValue::as_str),
        Some(doc_id.as_str())
    );
    assert_eq!(
        documents[0].get("title").and_then(JsonValue::as_str),
        Some("p13-queue-existing")
    );
}

#[test]
fn connection_limit_rejects_excess_connections_with_retryable_busy() {
    let (test_host, _ws) = start_host(|config| {
        config.max_connections = 2;
        config.idle_timeout = Duration::from_secs(5);
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();

    let (mut first_stream, mut first_reader) = connect_rpc(addr, Duration::from_secs(5));
    assert!(b(
        &rpc(&mut first_stream, &mut first_reader, &now_request(1, &token)),
        "ok"
    ));
    let (mut second_stream, mut second_reader) = connect_rpc(addr, Duration::from_secs(5));
    assert!(b(
        &rpc(&mut second_stream, &mut second_reader, &now_request(2, &token)),
        "ok"
    ));

    // Third connection is rejected immediately with retryable SERVER_BUSY.
    let (mut third_stream, mut third_reader) = connect_rpc(addr, Duration::from_secs(2));
    let _ = third_stream.flush();
    let busy = read_response(&mut third_reader);
    assert!(!b(&busy, "ok"), "{}", busy.to_json_string());
    assert!(at(&busy, "id").is_some_and(JsonValue::is_null));
    assert_eq!(s(&busy, "error.code"), "SERVER_BUSY");
    assert!(b(&busy, "error.retryable"));
    assert!(n(&busy, "error.retry_after_ms") >= 1);
    assert!(b(&busy, "close"));
    assert_peer_closed(&mut third_reader);
    drop(third_reader);
    drop(third_stream);

    // Closing one client releases its slot (RAII lease) for a new connection.
    drop(first_reader);
    drop(first_stream);
    let mut reclaimed = false;
    for attempt in 0..80 {
        let stream = TcpStream::connect(addr).expect("connect retry");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut writer = stream.try_clone().expect("clone");
        let mut reader = BufReader::new(stream);
        let mut request_line = now_request(10 + attempt, &token).to_json_string();
        request_line.push('\n');
        let _ = writer
            .write_all(request_line.as_bytes())
            .and_then(|_| writer.flush());
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Ok(_) => {}
        }
        let response = JsonValue::parse(line.trim()).expect("retry response JSON");
        if b(&response, "ok") {
            assert_eq!(n(&response, "id"), 10 + attempt);
            reclaimed = true;
            break;
        }
        assert_eq!(s(&response, "error.code"), "SERVER_BUSY");
        thread::sleep(Duration::from_millis(25));
    }
    assert!(reclaimed, "connection slot was not released after closing peer");
}

#[test]
fn idle_slow_malformed_and_oversized_requests_are_isolated() {
    let (test_host, _ws) = start_host(|config| {
        config.max_connections = 8;
        config.idle_timeout = Duration::from_millis(200);
        config.write_timeout = Duration::from_secs(1);
        config.max_response_line_bytes = 512;
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();

    // Idle connection with no data is closed after the idle timeout.
    let started = Instant::now();
    let (idle_stream, mut idle_reader) = connect_rpc(addr, Duration::from_secs(2));
    let mut line = String::new();
    let read = idle_reader.read_line(&mut line);
    assert!(
        matches!(read, Ok(0)) || read.is_err(),
        "idle connection must be closed, got {read:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(idle_stream);

    // Slow peer that only sends a partial line is closed after the idle timeout.
    let (mut slow_stream, mut slow_reader) = connect_rpc(addr, Duration::from_secs(2));
    slow_stream
        .write_all(b"{\"id\":1,\"token\":\"")
        .expect("write partial request");
    slow_stream.flush().expect("flush partial request");
    let mut line = String::new();
    let read = slow_reader.read_line(&mut line);
    assert!(
        matches!(read, Ok(0)) || read.is_err(),
        "partial line connection must be closed, got {read:?}"
    );

    // Malformed JSON, non-object JSON and invalid UTF-8 each close only their
    // own connection with INVALID_REQUEST.
    for payload in [&b"not-json\n"[..], &b"[]\n"[..], &[0xff, 0xfe, b'\n'][..]] {
        let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(2));
        stream.write_all(payload).expect("write malformed");
        stream.flush().expect("flush malformed");
        let response = read_response(&mut reader);
        assert!(!b(&response, "ok"), "{}", response.to_json_string());
        assert_eq!(s(&response, "error.code"), "INVALID_REQUEST");
        assert_peer_closed(&mut reader);
    }

    // Oversized response is replaced by a fallback error line while the
    // connection stays usable for later requests.
    let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(2));
    write_request(
        &mut stream,
        &execute_request(20, &token, "get_capabilities", obj(vec![]), None),
    );
    let mut oversized_line = String::new();
    let read = reader.read_line(&mut oversized_line).expect("read fallback");
    assert!(read > 0);
    assert!(
        oversized_line.len() <= 512,
        "fallback response exceeds configured max: {}",
        oversized_line.len()
    );
    let fallback = JsonValue::parse(oversized_line.trim()).expect("fallback JSON");
    assert!(!b(&fallback, "ok"));
    assert_eq!(n(&fallback, "id"), 20);
    assert_eq!(s(&fallback, "error.code"), "RESPONSE_TOO_LARGE");
    assert!(!b(&fallback, "error.retryable"));
    let usable = rpc(&mut stream, &mut reader, &now_request(21, &token));
    assert!(b(&usable, "ok"), "{}", usable.to_json_string());

    // A well-formed request on a fresh connection still works after all faults.
    let (mut healthy_stream, mut healthy_reader) = connect_rpc(addr, Duration::from_secs(2));
    let healthy = rpc(&mut healthy_stream, &mut healthy_reader, &now_request(30, &token));
    assert!(b(&healthy, "ok"), "{}", healthy.to_json_string());
    assert_eq!(n(&healthy, "id"), 30);
}

#[test]
fn stress_and_fault_injection_keep_server_healthy_and_shutdown_is_graceful() {
    let (test_host, _ws) = start_host(|config| {
        config.worker_threads = 4;
        config.max_connections = 12;
        config.max_in_flight_requests = 48;
        config.max_in_flight_per_connection = 8;
        config.idle_timeout = Duration::from_secs(5);
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();
    let discovery_path = test_host.host.info().discovery_path.clone();

    let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
    let doc_id = create_document(&mut stream, &mut reader, &token, 1, "p13-stress");

    let mut threads = Vec::new();
    for worker in 0..4i64 {
        let worker_token = token.clone();
        let worker_doc = doc_id.clone();
        threads.push(thread::spawn(move || {
            let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
            for row in 0..10i64 {
                let response = rpc(
                    &mut stream,
                    &mut reader,
                    &execute_request(
                        2000 + worker * 100 + row,
                        &worker_token,
                        "draw_pixel",
                        obj(vec![
                            ("document_id", worker_doc.clone().into()),
                            ("x", (worker * 2).into()),
                            ("y", row.into()),
                            ("color", obj(vec![("hex", "#00AAFF".into())])),
                        ]),
                        None,
                    ),
                );
                assert!(b(&response, "ok"), "{}", response.to_json_string());
                assert!(b(&response, "result.ok"), "{}", response.to_json_string());
            }
        }));
    }
    // Fault injection in parallel with valid traffic: malformed garbage and
    // unauthorized requests must only terminate their own connections.
    let garbage_token = token.clone();
    threads.push(thread::spawn(move || {
        let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
        stream.write_all(b"{broken json\n").expect("write garbage");
        stream.flush().expect("flush garbage");
        let response = read_response(&mut reader);
        assert_eq!(s(&response, "error.code"), "INVALID_REQUEST");
        let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
        let response = rpc(&mut stream, &mut reader, &now_request(1, "bogus-token"));
        assert_eq!(s(&response, "error.code"), "UNAUTHORIZED");
        assert_peer_closed(&mut reader);
        let (mut stream, mut reader) = connect_rpc(addr, Duration::from_secs(5));
        let response = rpc(
            &mut stream,
            &mut reader,
            &execute_request(2, &garbage_token, "get_document_info", obj(vec![]), None),
        );
        assert!(b(&response, "ok"), "{}", response.to_json_string());
        assert!(b(&response, "result.ok"), "{}", response.to_json_string());
    }));
    for thread in threads {
        thread.join().expect("stress thread");
    }

    let info = rpc(
        &mut stream,
        &mut reader,
        &execute_request(
            900,
            &token,
            "get_document_info",
            obj(vec![("document_id", doc_id.into())]),
            None,
        ),
    );
    assert_eq!(n(&info, "result.data.revision"), 1 + 40);

    // Graceful shutdown closes active peers promptly and removes discovery.
    let (mut idle_stream, mut idle_reader) = connect_rpc(addr, Duration::from_secs(5));
    assert!(b(
        &rpc(&mut idle_stream, &mut idle_reader, &now_request(901, &token)),
        "ok"
    ));
    let started = Instant::now();
    drop(test_host.host);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "graceful shutdown took too long: {:?}",
        started.elapsed()
    );
    assert!(!discovery_path.exists());
    let mut tail = String::new();
    let read = idle_reader.read_line(&mut tail);
    assert!(
        matches!(read, Ok(0)) || read.is_err(),
        "active connection must be closed on shutdown, got {read:?}"
    );
}

#[test]
fn shared_rate_limit_applies_across_connections_and_recovers() {
    let (test_host, _ws) = start_host(|config| {
        config.rate_limit_requests = 3;
        config.rate_limit_window = Duration::from_millis(300);
    });
    let addr = test_host.addr;
    let token = test_host.token.clone();
    let (mut first_stream, mut first_reader) = connect_rpc(addr, Duration::from_secs(5));
    let (mut second_stream, mut second_reader) = connect_rpc(addr, Duration::from_secs(5));

    for id in 1..=3i64 {
        let (stream, reader) = if id % 2 == 1 {
            (&mut first_stream, &mut first_reader)
        } else {
            (&mut second_stream, &mut second_reader)
        };
        let response = rpc(stream, reader, &now_request(id, &token));
        assert!(b(&response, "ok"), "request {id}: {}", response.to_json_string());
    }

    // The shared budget is exhausted across both connections; the fourth
    // request is rejected with a retryable RATE_LIMITED error and keeps the
    // connection open for subsequent requests.
    let limited = rpc(&mut first_stream, &mut first_reader, &now_request(4, &token));
    assert_eq!(
        s(&limited, "error.code"),
        "RATE_LIMITED",
        "{}",
        limited.to_json_string()
    );
    assert!(b(&limited, "error.retryable"));
    assert!(n(&limited, "error.retry_after_ms") >= 1);
    let limited_other = rpc(&mut second_stream, &mut second_reader, &now_request(5, &token));
    assert_eq!(s(&limited_other, "error.code"), "RATE_LIMITED");
    assert!(limited_other.get("close").is_none());

    thread::sleep(Duration::from_millis(350));
    let recovered = rpc(&mut second_stream, &mut second_reader, &now_request(6, &token));
    assert!(b(&recovered, "ok"), "{}", recovered.to_json_string());

    // Disabling the budget via a large config still works through normalize.
    let permissive = AttachedHostConfig {
        rate_limit_requests: 0,
        rate_limit_window: Duration::ZERO,
        ..AttachedHostConfig::default()
    };
    let ws = TempWorkspace::new("p13-rpc-permissive");
    let desktop = Arc::new(Mutex::new(DesktopApp::new(Policy::for_tests())));
    let host = start_attached_host_with_config(desktop, Some(ws.path("instances")), permissive)
        .expect("permissive attached host");
    let info = host.info().clone();
    let peer_addr: SocketAddr = info.endpoint.parse().expect("endpoint addr");
    let (mut stream, mut reader) = connect_rpc(peer_addr, Duration::from_secs(5));
    let ok = rpc(&mut stream, &mut reader, &now_request(7, &info.token));
    assert!(b(&ok, "ok"), "{}", ok.to_json_string());
    drop(host);
}
