//! Stage 4 attached RPC tests: AI Context/visual read-only operations go through
//! the two-phase split path and are audited under the MCP principal.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_desktop::attached_rpc::{start_attached_host_with_config, AttachedHostConfig};
use pixora_desktop::DesktopApp;
use pixora_testkit::TempWorkspace;

fn options_json() -> JsonValue {
    obj(vec![
        (
            "principal",
            obj(vec![
                ("id", "mcp_viewer".into()),
                ("kind", "mcp".into()),
                (
                    "scopes",
                    JsonValue::array([
                        JsonValue::String("documents:read".into()),
                        JsonValue::String("documents:create".into()),
                        JsonValue::String("documents:write".into()),
                        JsonValue::String("export".into()),
                    ]),
                ),
            ]),
        ),
        ("origin", obj(vec![("agent", "p14-test-agent".into())])),
    ])
}

fn rpc(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, value: &JsonValue) -> JsonValue {
    let mut line = value.to_json_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).expect("write rpc");
    stream.flush().expect("flush rpc");
    let mut response = String::new();
    reader.read_line(&mut response).expect("read rpc response");
    assert!(!response.is_empty(), "attached RPC closed connection");
    JsonValue::parse(response.trim()).expect("valid RPC response JSON")
}

fn execute(
    stream: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    id: i64,
    token: &str,
    operation: &str,
    params: JsonValue,
) -> JsonValue {
    rpc(
        stream,
        reader,
        &obj(vec![
            ("id", id.into()),
            ("token", token.into()),
            ("action", "execute".into()),
            ("operation", operation.into()),
            ("params", params),
            ("options", options_json()),
        ]),
    )
}

#[test]
fn attached_ai_context_and_visual_operations_capture_and_finish_under_lock() {
    let ws = TempWorkspace::new("p14-attach-context");
    let desktop = Arc::new(Mutex::new(DesktopApp::new(Policy::for_tests())));
    let host = start_attached_host_with_config(
        Arc::clone(&desktop),
        Some(ws.path("instances")),
        AttachedHostConfig::default(),
    )
    .expect("start attached host");
    let info = host.info().clone();
    let addr: SocketAddr = info.endpoint.parse().expect("endpoint addr");
    let token = info.token.clone();
    let stream = TcpStream::connect(addr).expect("connect attached rpc");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut stream = stream;

    let created = execute(
        &mut stream,
        &mut reader,
        1,
        &token,
        "create_document",
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    assert!(b(&created, "ok"), "{}", created.to_json_string());
    let doc = s(&created, "result.data.document_id").to_string();
    let layer = s(&created, "result.data.layer_id").to_string();
    let frame = s(&created, "result.data.frame_id").to_string();

    let ctx = execute(
        &mut stream,
        &mut reader,
        2,
        &token,
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "standard".into()),
        ]),
    );
    assert!(b(&ctx, "ok"), "{}", ctx.to_json_string());
    assert!(b(&ctx, "result.ok"), "{}", ctx.to_json_string());
    assert_eq!(s(&ctx, "result.data.document_id"), doc);
    let epoch = s(&ctx, "result.data.revision_epoch").to_string();
    let hash = s(&ctx, "result.data.state_hash").to_string();
    let revision = n(&ctx, "result.data.revision");
    assert!(epoch.starts_with("ep_"));
    assert_eq!(hash.len(), 16);

    let delta = execute(
        &mut stream,
        &mut reader,
        3,
        &token,
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", revision.into()),
            ("revision_epoch", epoch.clone().into()),
            ("since_state_hash", hash.clone().into()),
        ]),
    );
    assert!(b(&delta, "result.ok"), "{}", delta.to_json_string());
    assert!(b(&delta, "result.data.no_change"));

    assert!(b(
        &execute(
            &mut stream,
            &mut reader,
            4,
            &token,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", 1.into()),
                ("y", 1.into()),
                ("color", obj(vec![("hex", "#112233FF".into())])),
            ]),
        ),
        "result.ok"
    ));

    let inspect = execute(
        &mut stream,
        &mut reader,
        5,
        &token,
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 4.into()),
            ("height", 4.into()),
            ("include_image", true.into()),
        ]),
    );
    assert!(b(&inspect, "result.ok"), "{}", inspect.to_json_string());
    assert_eq!(n(&inspect, "result.data.opaque_pixels"), 1);
    assert!(s(&inspect, "result.data.image.artifact_id").starts_with("art_"));

    let diff = execute(
        &mut stream,
        &mut reader,
        6,
        &token,
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("include_preview", true.into()),
        ]),
    );
    assert!(b(&diff, "result.ok"), "{}", diff.to_json_string());
    // base/target default to the same committed state -> identical (include_preview still creates target PNG)
    assert!(b(&diff, "result.data.identical"));
    assert_eq!(n(&diff, "result.data.changed_pixels"), 0);
    assert!(s(&diff, "result.data.preview.artifact_id").starts_with("art_"));

    let historical = execute(
        &mut stream,
        &mut reader,
        7,
        &token,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("revision", revision.into()),
            ("revision_epoch", epoch.clone().into()),
        ]),
    );
    assert!(b(&historical, "result.ok"), "{}", historical.to_json_string());
    assert_eq!(n(&historical, "result.data.revision"), revision);
    assert_eq!(s(&historical, "result.data.state_hash"), hash);

    let planned = execute(
        &mut stream,
        &mut reader,
        20,
        &token,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", layer.clone().into()),
                            ("frame_id", frame.clone().into()),
                            ("x", 3.into()),
                            ("y", 3.into()),
                            ("color", obj(vec![("hex", "#00FF00FF".into())])),
                        ]),
                    ),
                ])]),
            ),
            ("include_preview", false.into()),
        ]),
    );
    assert!(b(&planned, "result.ok"), "{}", planned.to_json_string());
    assert!(b(&planned, "result.data.valid"));
    assert_eq!(s(&planned, "result.data.plan_version"), "1.0");

    // Audit records are written by Phase C for the two-phase operations.
    {
        let guard = desktop.lock().expect("desktop lock");
        let operations: Vec<&str> = guard
            .app()
            .audit_records()
            .iter()
            .filter(|r| r.principal_id.starts_with("mcp_"))
            .map(|r| r.operation.as_str())
            .collect();
        for expected in [
            "get_document_context",
            "get_document_changes",
            "inspect_region",
            "get_image_diff",
            "get_document_preview",
            "plan_operations",
        ] {
            assert!(
                operations.contains(&expected),
                "missing audit for {expected}: {operations:?}"
            );
        }
    }

    let _ = frame;
    drop(reader);
    drop(stream);
    drop(host);
}
