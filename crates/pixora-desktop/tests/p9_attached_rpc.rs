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

fn connect_rpc(addr: SocketAddr) -> (TcpStream, BufReader<TcpStream>) {
    let stream = TcpStream::connect(addr).expect("connect attached rpc");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let reader = BufReader::new(stream.try_clone().expect("clone stream"));
    (stream, reader)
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
    // Discovery state is private to the current user (0700 dir / 0600 file or user-only ACL).
    pixora_platform::verify_private_dir(&instance_dir).expect("private instance dir");
    pixora_platform::verify_private_file(&attached.discovery_path).expect("private discovery file");
    for profile in ["viewer", "editor", "exporter", "admin"] {
        let token = s(&discovery, &format!("tokens.{profile}"));
        assert_eq!(token, attached.profile_tokens[profile]);
        assert!(token.len() >= 32);
        assert_ne!(token, UI_TOKEN);
    }
    assert_eq!(
        attached.profile_tokens["editor"], attached.token,
        "legacy token field must remain the editor capability"
    );
    let distinct_tokens: std::collections::BTreeSet<&str> =
        attached.profile_tokens.values().map(String::as_str).collect();
    assert_eq!(
        distinct_tokens.len(),
        4,
        "each capability profile needs its own token"
    );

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

#[test]
fn attached_audit_action_is_validated_and_capabilities_cannot_read_audit() {
    let ws = pixora_testkit::TempWorkspace::new("p9-attach-audit");
    let instance_dir = ws.path("instances");
    let server = WebServer::bind_with_options(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        DesktopApp::new(Policy::for_tests()),
        Some(UI_TOKEN.to_string()),
        true,
        Some(instance_dir),
    )
    .expect("bind web + attached host");
    let attached = server.attached_info().expect("attached info").clone();
    let addr: SocketAddr = attached.endpoint.parse().expect("endpoint addr");
    let viewer_token = attached.profile_tokens["viewer"].clone();
    let digest = "a".repeat(64);
    let baseline_records = {
        let desktop = server.desktop();
        let guard = desktop.lock().expect("desktop lock");
        guard.app().audit_records().len()
    };

    // Viewer capability records an adapter audit event; principal is derived
    // server-side from the token, never from the event payload.
    let (mut stream, mut reader) = connect_rpc(addr);
    let recorded = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 1.into()),
            ("token", viewer_token.clone().into()),
            ("action", "audit".into()),
            (
                "event",
                obj(vec![
                    ("category", "authorization".into()),
                    ("operation", "draw_pixel".into()),
                    ("request_id", "req_mcp_000001".into()),
                    ("outcome", "denied".into()),
                    ("error_code", "READ_ONLY_PRINCIPAL".into()),
                    ("decision", "scope_denied".into()),
                    ("args_digest", digest.clone().into()),
                    ("duration_ms", 5.into()),
                    (
                        "origin",
                        obj(vec![
                            ("agent", "test-agent/1.0".into()),
                            ("correlation_id", "mcp:1".into()),
                        ]),
                    ),
                    ("document_id", "doc_000001".into()),
                ]),
            ),
        ]),
    );
    assert!(b(&recorded, "ok"), "{}", recorded.to_json_string());
    assert!(b(&recorded, "result.recorded"));
    let records = {
        let desktop = server.desktop();
        let guard = desktop.lock().expect("desktop lock");
        guard.app().audit_records().to_vec()
    };
    let last = records.last().expect("audit record").to_json();
    assert_eq!(s(&last, "principal_id"), "mcp_viewer");
    assert_eq!(s(&last, "principal_kind"), "mcp");
    assert_eq!(s(&last, "category"), "authorization");
    assert_eq!(s(&last, "operation"), "draw_pixel");
    assert_eq!(s(&last, "request_id"), "req_mcp_000001");
    assert_eq!(s(&last, "outcome"), "denied");
    assert_eq!(s(&last, "error_code"), "READ_ONLY_PRINCIPAL");
    assert_eq!(s(&last, "decision"), "scope_denied");
    assert_eq!(s(&last, "args_digest"), digest.as_str());
    assert_eq!(s(&last, "origin.agent"), "test-agent/1.0");
    assert_eq!(s(&last, "origin.correlation_id"), "mcp:1");
    assert_eq!(s(&last, "document_id"), "doc_000001");
    assert_eq!(n(&last, "duration_ms"), 5);
    assert_eq!(
        records.len(),
        baseline_records + 1,
        "the audit action must append exactly one record"
    );

    // Invalid audit events are rejected without appending records.
    let invalid_events = [
        // Client cannot sponsor a principal or other unknown field.
        obj(vec![
            ("category", "authorization".into()),
            ("operation", "draw_pixel".into()),
            ("request_id", "req_bad".into()),
            ("outcome", "denied".into()),
            ("principal_id", "ui_local".into()),
        ]),
        // Only adapter security categories are accepted.
        obj(vec![
            ("category", "api_call".into()),
            ("operation", "draw_pixel".into()),
            ("request_id", "req_bad".into()),
            ("outcome", "denied".into()),
        ]),
        // Digest must be a 64-character lowercase hex SHA-256.
        obj(vec![
            ("category", "authorization".into()),
            ("operation", "draw_pixel".into()),
            ("request_id", "req_bad".into()),
            ("outcome", "denied".into()),
            ("args_digest", "not-a-digest".into()),
        ]),
        // Error codes and decisions have strict shapes.
        obj(vec![
            ("category", "policy".into()),
            ("operation", "draw_pixel".into()),
            ("request_id", "req_bad".into()),
            ("outcome", "denied".into()),
            ("error_code", "bad code!".into()),
        ]),
        obj(vec![
            ("category", "confirmation".into()),
            ("operation", "delete_layer".into()),
            ("request_id", "req_bad".into()),
            ("outcome", "denied".into()),
            ("decision", "bad decision!".into()),
        ]),
    ];
    for (index, event) in invalid_events.into_iter().enumerate() {
        let response = rpc_request(
            &mut stream,
            &mut reader,
            &obj(vec![
                ("id", (10 + index).into()),
                ("token", viewer_token.clone().into()),
                ("action", "audit".into()),
                ("event", event),
            ]),
        );
        assert!(
            !b(&response, "ok"),
            "invalid event accepted: {}",
            response.to_json_string()
        );
        assert_eq!(s(&response, "error.code"), "INVALID_ARGUMENT");
    }
    let records_after_invalid = {
        let desktop = server.desktop();
        let guard = desktop.lock().expect("desktop lock");
        guard.app().audit_records().to_vec()
    };
    assert_eq!(records_after_invalid.len(), baseline_records + 1);

    // No attached capability profile can read the audit log through get_audit_log.
    for (index, profile) in ["viewer", "editor", "exporter", "admin"].into_iter().enumerate() {
        let token = attached.profile_tokens[profile].clone();
        let response = rpc_request(
            &mut stream,
            &mut reader,
            &obj(vec![
                ("id", (30 + index).into()),
                ("token", token.into()),
                ("action", "execute".into()),
                ("operation", "get_audit_log".into()),
                ("params", obj(vec![])),
                ("options", mcp_options("mcp", &["documents:read"])),
            ]),
        );
        assert!(b(&response, "ok"), "{}", response.to_json_string());
        assert!(!b(&response, "result.ok"), "{}", response.to_json_string());
        assert_eq!(s(&response, "result.error.code"), "PERMISSION_DENIED");
        let attempts = {
            let desktop = server.desktop();
            let guard = desktop.lock().expect("desktop lock");
            guard.app().audit_records().to_vec()
        };
        let attempt = attempts.last().expect("denied audit lookup record").to_json();
        assert_eq!(s(&attempt, "operation"), "get_audit_log");
        assert_eq!(s(&attempt, "outcome"), "error");
        assert_eq!(s(&attempt, "error_code"), "PERMISSION_DENIED");
        assert_eq!(s(&attempt, "principal_id"), &format!("mcp_{profile}"));
    }
}

#[test]
fn attached_capability_profiles_cannot_escalate_scopes() {
    let ws = pixora_testkit::TempWorkspace::new("p9-attach-capabilities");
    let instance_dir = ws.path("instances");
    let server = WebServer::bind_with_options(
        SocketAddr::from(([127, 0, 0, 1], 0)),
        DesktopApp::new(Policy::for_tests()),
        Some(UI_TOKEN.to_string()),
        true,
        Some(instance_dir),
    )
    .expect("bind web + attached host");
    let attached = server.attached_info().expect("attached info").clone();
    let addr: SocketAddr = attached.endpoint.parse().expect("endpoint addr");
    let viewer_token = attached.profile_tokens["viewer"].clone();
    let exporter_token = attached.profile_tokens["exporter"].clone();
    let editor_token = attached.profile_tokens["editor"].clone();
    let admin_token = attached.profile_tokens["admin"].clone();
    let editor_scopes = ["documents:read", "documents:create", "documents:write", "export"];

    // Editor creates a document.
    let (mut stream, mut reader) = connect_rpc(addr);
    let created = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 1.into()),
            ("token", editor_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "create_document".into()),
            (
                "params",
                obj(vec![
                    ("width", 8.into()),
                    ("height", 8.into()),
                    ("color_mode", "rgba".into()),
                    ("name", "Capability Test".into()),
                ]),
            ),
            ("options", mcp_options("mcp", &editor_scopes)),
        ]),
    );
    assert!(b(&created, "ok"));
    assert!(b(&created, "result.ok"));
    let doc_id = s(&created, "result.data.document_id").to_string();
    let revision = n(&created, "result.data.revision");

    // Viewer can read, even with an omitted scopes list (capability grants read).
    let (mut stream, mut reader) = connect_rpc(addr);
    let viewer_read = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 2.into()),
            ("token", viewer_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "get_document_info".into()),
            ("params", obj(vec![("document_id", doc_id.clone().into())])),
            ("options", mcp_options("mcp", &["documents:read"])),
        ]),
    );
    assert!(b(&viewer_read, "result.ok"));

    // Viewer claiming documents:write is rejected by the server-side capability check.
    let forged = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 3.into()),
            ("token", viewer_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("color", obj(vec![("hex", "#FF0000FF".into())])),
                ]),
            ),
            (
                "options",
                mcp_options("mcp", &["documents:read", "documents:write"]),
            ),
        ]),
    );
    assert!(!b(&forged, "ok"));
    assert_eq!(s(&forged, "error.code"), "PERMISSION_DENIED");
    drop(reader);
    drop(stream);

    // Viewer without forged scopes still cannot mutate through the Application API.
    let (mut stream, mut reader) = connect_rpc(addr);
    let viewer_write = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 4.into()),
            ("token", viewer_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("color", obj(vec![("hex", "#FF0000FF".into())])),
                ]),
            ),
            ("options", mcp_options("mcp", &["documents:read"])),
        ]),
    );
    assert!(b(&viewer_write, "ok"));
    assert!(!b(&viewer_write, "result.ok"));
    assert_eq!(s(&viewer_write, "result.error.code"), "READ_ONLY_PRINCIPAL");
    let after_denied = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 5.into()),
            ("token", viewer_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "get_document_info".into()),
            ("params", obj(vec![("document_id", doc_id.clone().into())])),
            ("options", mcp_options("mcp", &["documents:read"])),
        ]),
    );
    assert!(b(&after_denied, "result.ok"));
    assert_eq!(n(&after_denied, "result.data.revision"), revision);
    drop(reader);
    drop(stream);

    // Exporter can read but cannot claim write scopes.
    let (mut stream, mut reader) = connect_rpc(addr);
    let exporter_forged = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 6.into()),
            ("token", exporter_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 2.into()),
                    ("y", 2.into()),
                    ("color", obj(vec![("hex", "#00FF00FF".into())])),
                ]),
            ),
            (
                "options",
                mcp_options("mcp", &["documents:read", "documents:write"]),
            ),
        ]),
    );
    assert!(!b(&exporter_forged, "ok"));
    assert_eq!(s(&exporter_forged, "error.code"), "PERMISSION_DENIED");
    drop(reader);
    drop(stream);

    // Admin capability has the editor-scope capability and can edit.
    let (mut stream, mut reader) = connect_rpc(addr);
    let admin_write = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 7.into()),
            ("token", admin_token.clone().into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 3.into()),
                    ("y", 3.into()),
                    ("color", obj(vec![("hex", "#0000FFFF".into())])),
                ]),
            ),
            ("options", mcp_options("mcp", &editor_scopes)),
        ]),
    );
    assert!(b(&admin_write, "result.ok"));
    assert_eq!(n(&admin_write, "result.data.revision"), revision + 1);
    drop(reader);
    drop(stream);

    // Missing scopes use the token's capability scopes (admin can still write).
    let (mut stream, mut reader) = connect_rpc(addr);
    let options_without_scopes = obj(vec![(
        "principal",
        obj(vec![("id", "spoofed".into()), ("kind", "mcp".into())]),
    )]);
    let admin_default = rpc_request(
        &mut stream,
        &mut reader,
        &obj(vec![
            ("id", 8.into()),
            ("token", admin_token.into()),
            ("action", "execute".into()),
            ("operation", "draw_pixel".into()),
            (
                "params",
                obj(vec![
                    ("document_id", doc_id.clone().into()),
                    ("x", 4.into()),
                    ("y", 4.into()),
                    ("color", obj(vec![("hex", "#FFFF00FF".into())])),
                ]),
            ),
            ("options", options_without_scopes),
        ]),
    );
    assert!(b(&admin_default, "result.ok"));
    assert_eq!(n(&admin_default, "result.data.revision"), revision + 2);
    let _ = viewer_token;
}
