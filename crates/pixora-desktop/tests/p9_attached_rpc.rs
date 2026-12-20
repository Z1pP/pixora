//! P9 attached AppHost RPC tests: discovery file, token/Host-independent
//! loopback bind, principal restrictions, shared Desktop state and cleanup.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_desktop::attached_rpc::{ATTACH_PROTOCOL, INSTANCE_DIR_ENV};
use pixora_desktop::{DesktopApp, WebServer};

const UI_TOKEN: &str = "ui_token_0123456789abcdef";

fn rpc_request(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, value: &JsonValue) -> JsonValue {
    let mut line = value.to_json_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).expect("write rpc");
    stream.flush().expect("flush rpc");
    let mut response = String::new();
    reader.read_line(&mut response).expect("read rpc response");
    assert!(!response.is_empty(), "attached RPC closed connection");
    JsonValue::parse(response.trim()).expect("valid RPC response JSON")
}

fn mcp_options(principal_kind: &str, scopes: &[&str]) -> JsonValue {
    obj(vec![
        (
            "principal",
            obj(vec![
                ("id", "agent-attached".into()),
                ("kind", principal_kind.into()),
                (
                    "scopes",
                    JsonValue::Array(scopes.iter().map(|s| JsonValue::String((*s).into())).collect()),
                ),
            ]),
        ),
        (
            "origin",
            obj(vec![
                ("agent", "p9-test-agent".into()),
                ("correlation_id", "req-1".into()),
            ]),
        ),
    ])
}

#[test]
fn attached_rpc_publishes_discovery_shares_state_and_rejects_unsafe_principals() {
    let ws = pixora_testkit::TempWorkspace::new("p9-attach");
    let instance_dir = ws.path("instances");
    let server = WebServer::bind_with_options(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        DesktopApp::new(Policy::for_tests()),
        Some(UI_TOKEN.to_string()),
        true,
        Some(instance_dir.clone()),
    )
    .expect("bind web + attached host");
    let attached = server.attached_info().expect("attached info").clone();
    assert!(attached.discovery_path.is_file());
    assert_eq!(attached.discovery_path.parent(), Some(instance_dir.as_path()));
    assert!(attached.token.len() >= 32);
    assert_ne!(attached.token, UI_TOKEN);

    // Discovery file has the published protocol, loopback endpoint and token.
    let discovery =
        JsonValue::parse(&std::fs::read_to_string(&attached.discovery_path).expect("read discovery"))
            .expect("discovery JSON");
    assert_eq!(s(&discovery, "protocol"), ATTACH_PROTOCOL);
    assert_eq!(s(&discovery, "instance_id"), attached.instance_id);
    assert_eq!(s(&discovery, "addr"), attached.endpoint);
    assert_eq!(s(&discovery, "token"), attached.token);
    assert_eq!(n(&discovery, "pid"), i64::from(std::process::id()));
    assert!(s(&discovery, "app").contains("desktop"));

    let addr: SocketAddr = attached.endpoint.parse().expect("endpoint addr");
    assert!(addr.ip().is_loopback());

    // Wrong token -> UNAUTHORIZED and connection closes.
    {
        let mut stream = TcpStream::connect(addr).expect("connect attached");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let response = rpc_request(
            &mut stream,
            &mut reader,
            &obj(vec![
                ("id", 1.into()),
                ("token", "wrong-token".into()),
                ("action", "now".into()),
            ]),
        );
        assert!(!b(&response, "ok"));
        assert_eq!(s(&response, "error.code"), "UNAUTHORIZED");
        let mut tail = String::new();
        assert_eq!(reader.read_line(&mut tail).unwrap(), 0);
    }

    // Authenticated connection: handshake + execute operations on the shared app.
    let mut stream = TcpStream::connect(addr).expect("connect attached 2");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let now = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 2.into()),
            ("token", attached.token.clone().into()),
            ("action", "now".into()),
        ]),
    );
    assert!(b(&now, "ok"));
    assert!(n(&now, "server_time_ms") > 0);

    let mcp_scopes = ["documents:read", "documents:create", "documents:write", "export"];
    let created = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 3.into()),
            ("token", attached.token.clone().into()),
            ("action", "execute".into()),
            ("operation", "create_document".into()),
            (
                "params",
                obj(vec![
                    ("width", 16.into()),
                    ("height", 16.into()),
                    ("color_mode", "rgba".into()),
                    ("name", "Attached Test".into()),
                ]),
            ),
            ("options", mcp_options("mcp", &mcp_scopes)),
        ]),
    );
    assert!(b(&created, "ok"));
    assert!(b(&created, "result.ok"));
    let doc_id = s(&created, "result.data.document_id").to_string();

    let pixel = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 4.into()),
            ("token", attached.token.clone().into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 3.into()),
                    ("y", 4.into()),
                    ("color", obj(vec![("hex", "#FF0000".into())])),
                ]),
            ),
            ("options", mcp_options("mcp", &mcp_scopes)),
        ]),
    );
    assert!(b(&pixel, "ok"));
    assert!(b(&pixel, "result.ok"));
    assert_eq!(n(&pixel, "result.data.revision"), 2);

    // UI/system principal spoofing and lease:revoke escalation are rejected.
    let spoof_ui = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 5.into()),
            ("token", attached.token.clone().into()),
            ("action", "execute".into()),
            ("operation", "get_document_info".into()),
            ("params", obj(vec![("document_id", doc_id.clone().into())])),
            ("options", mcp_options("ui", &mcp_scopes)),
        ]),
    );
    assert!(!b(&spoof_ui, "ok"));
    assert_eq!(s(&spoof_ui, "error.code"), "PERMISSION_DENIED");
    // Principal spoofing closes the connection; reconnect for the next probe.
    drop(reader);
    drop(stream);
    let mut stream = TcpStream::connect(addr).expect("connect attached 3");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let escalation = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 6.into()),
            ("token", attached.token.clone().into()),
            ("action", "execute".into()),
            ("operation", "revoke_write_lease".into()),
            ("params", obj(vec![("document_id", doc_id.clone().into())])),
            ("options", mcp_options("mcp", &["documents:read", "lease:revoke"])),
        ]),
    );
    assert!(!b(&escalation, "ok"));
    assert_eq!(s(&escalation, "error.code"), "PERMISSION_DENIED");
    drop(reader);
    drop(stream);
    let mut stream = TcpStream::connect(addr).expect("connect attached 4");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    // Malformed requests are rejected without crashing the host.
    let malformed = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![("id", 7.into()), ("token", attached.token.clone().into())]),
    );
    assert!(!b(&malformed, "ok"));
    assert_eq!(s(&malformed, "error.code"), "INVALID_ARGUMENT");

    // The Desktop UI store sees the attached client's document after polling.
    let desktop = server.desktop();
    let snapshot = {
        let mut guard = desktop.lock().expect("desktop lock");
        guard.poll().expect("desktop poll");
        guard.snapshot()
    };
    assert_eq!(s(&snapshot, "active_document_id"), doc_id);
    assert_eq!(s(&snapshot, "document.info.title"), "Attached Test");
    assert_eq!(n(&snapshot, "document.info.revision"), 2);
    // Attached endpoint metadata is exposed in the UI without the secret token.
    assert_eq!(s(&snapshot, "mcp_attach.instance_id"), attached.instance_id);
    assert_eq!(
        s(&snapshot, "mcp_attach.attach_command"),
        format!("pixora-mcp --attach {}", attached.instance_id)
    );
    let snapshot_text = snapshot.to_json_string();
    assert!(!snapshot_text.contains(&attached.token));
    assert!(!snapshot_text.contains(UI_TOKEN));

    // The shared PixoraApp contains the attached client's pixels.
    let preview = {
        let mut guard = desktop.lock().expect("desktop lock");
        guard
            .api(
                "get_document_preview",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("target", "frame".into()),
                    ("scale", 1.into()),
                ]),
            )
            .expect("preview")
    };
    let image = pixora_testkit::RgbaImage::decode_png(
        &pixora_app::base64_decode(s(&preview, "preview.bytes_base64")).expect("base64"),
    )
    .expect("PNG");
    assert_eq!(image.get_pixel(3, 4), Some([255, 0, 0, 255]));

    // Dropping the web server stops the attached host and removes its discovery file.
    let discovery_path = attached.discovery_path.clone();
    drop(server);
    assert!(!discovery_path.exists());

    // The env variable name is part of the public contract (tests/isolated hosts).
    assert_eq!(INSTANCE_DIR_ENV, "PIXORA_DESKTOP_INSTANCE_DIR");
}
