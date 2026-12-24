//! P8 web-shell and dialogs tests: loopback security (Host/Origin/token/limits),
//! embedded SPA contract, real TCP transport, CLI smoke and the web command
//! facade that drives documents, panels, dialogs, settings and workspace roots.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_desktop::web::{handle_web_request, WebConfig, WebRequest, WebServer};
use pixora_desktop::DesktopApp;

const TOKEN: &str = "test_token_0123456789abcdef";

fn request(method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> WebRequest {
    WebRequest::new(
        method,
        path,
        headers
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body.as_bytes().to_vec(),
    )
}

fn authorized(method: &str, path: &str, body: &str) -> WebRequest {
    request(
        method,
        path,
        &[
            ("Host", "127.0.0.1:41234"),
            ("X-Pixora-Token", TOKEN),
            ("Content-Type", "application/json"),
        ],
        body,
    )
}

fn api_error_code(response: &pixora_desktop::WebResponse) -> String {
    let json = response.body_json();
    assert_eq!(json.get("ok").and_then(JsonValue::as_bool), Some(false));
    s(&json, "error.code").to_string()
}

#[test]
fn web_shell_security_headers_spa_and_error_statuses() {
    let desktop = Mutex::new(DesktopApp::new(Policy::for_tests()));
    let cfg = WebConfig::new(TOKEN);

    // Embedded SPA served at / and /index.html with strict headers.
    let root = handle_web_request(
        &desktop,
        &cfg,
        &request("GET", "/", &[("Host", "127.0.0.1:41234")], ""),
    );
    assert_eq!(root.status, 200);
    assert_eq!(root.header("Content-Type"), Some("text/html; charset=utf-8"));
    assert_eq!(root.header("Cache-Control"), Some("no-store"));
    assert_eq!(root.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(root.header("X-Frame-Options"), Some("DENY"));
    assert_eq!(root.header("Referrer-Policy"), Some("no-referrer"));
    assert_eq!(root.header("Cross-Origin-Opener-Policy"), Some("same-origin"));
    assert_eq!(root.header("Cross-Origin-Resource-Policy"), Some("same-origin"));
    assert_eq!(
        root.header("Permissions-Policy"),
        Some("camera=(), microphone=(), geolocation=()")
    );
    let csp = root.header("Content-Security-Policy").unwrap_or("");
    assert!(csp.contains("default-src 'self'"));
    assert!(csp.contains("script-src 'self'"));
    assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));
    assert!(csp.contains("object-src 'none'"));
    assert!(csp.contains("frame-ancestors 'none'"));
    assert!(root.header("Access-Control-Allow-Origin").is_none());
    let html = root.body_text();
    assert!(html.contains("<!doctype html>"));
    let scripts = pixora_desktop::web::APP_SCRIPTS;
    for needle in [
        "id=\"canvasImg\"",
        "aria-label=\"Canvas view\"",
        "id=\"toolbar\"",
        "id=\"layers\"",
        "id=\"palette\"",
        "id=\"frames\"",
        "id=\"aiPanel\"",
        "id=\"properties\"",
        "id=\"status\"",
        "id=\"tabs\"",
        "id=\"modalRoot\"",
        "id=\"zoomLabel\"",
        "role=\"dialog\"",
        "aria-live=\"polite\"",
        "data-action=\"tool\"",
        "if (!doc || !sel.non_empty) return;",
        "data-action=\"zoom-fit\"",
        "data-action=\"toggle-grid\"",
        "data-action=\"dialog-shortcuts\"",
        "location.hash",
        "X-Pixora-Token",
        "devicePixelRatio",
        "leaseInfo",
        "pixoraRequestClose",
        "pixora:close",
        "beforeunload",
        "rel=\"icon\"",
        "/favicon.svg",
    ] {
        let present = html.contains(needle) || pixora_desktop::web::APP_JS.contains(needle);
        assert!(present, "SPA missing {needle}");
    }
    // The shell links the split embedded assets instead of inlining CSS/JS.
    assert!(html.contains("<link rel=\"stylesheet\" href=\"/app.css\">"));
    assert!(!html.contains("<style>"));
    assert!(!html.contains("<script>"));
    assert!(
        html.len() < 40_000,
        "HTML shell should stay small, got {}",
        html.len()
    );
    for (route, _) in scripts {
        let needle = format!("<script src=\"{route}\"></script>");
        assert!(html.contains(&needle), "SPA shell missing {needle}");
    }
    // Embedded assets are served from the same loopback origin with strict headers.
    let css = handle_web_request(
        &desktop,
        &cfg,
        &request("GET", "/app.css", &[("Host", "127.0.0.1:41234")], ""),
    );
    assert_eq!(css.status, 200);
    assert_eq!(css.header("Content-Type"), Some("text/css; charset=utf-8"));
    assert_eq!(css.header("Cache-Control"), Some("no-store"));
    assert_eq!(css.header("X-Content-Type-Options"), Some("nosniff"));
    assert!(css.body_text().contains("--bg-app"));
    assert!(css.body_text().contains("html.large-targets"));
    assert!(css.body_text().contains("prefers-reduced-motion"));
    assert!(!css.body_text().contains(TOKEN));
    let css_head = handle_web_request(
        &desktop,
        &cfg,
        &request("HEAD", "/app.css", &[("Host", "127.0.0.1:41234")], ""),
    );
    assert_eq!(css_head.status, 200);
    assert!(css_head.body.is_empty());
    assert_eq!(css_head.header("Content-Type"), Some("text/css; charset=utf-8"));
    for (route, body) in scripts {
        let script = handle_web_request(
            &desktop,
            &cfg,
            &request("GET", route, &[("Host", "127.0.0.1:41234")], ""),
        );
        assert_eq!(script.status, 200, "asset {route}");
        assert_eq!(
            script.header("Content-Type"),
            Some("text/javascript; charset=utf-8"),
            "asset {route}"
        );
        assert_eq!(script.header("Cache-Control"), Some("no-store"));
        assert_eq!(script.body_text(), *body, "asset {route} body");
        assert!(!script.body_text().contains(TOKEN));
        let script_head = handle_web_request(
            &desktop,
            &cfg,
            &request("HEAD", route, &[("Host", "127.0.0.1:41234")], ""),
        );
        assert_eq!(script_head.status, 200);
        assert!(script_head.body.is_empty());
    }
    assert_eq!(
        handle_web_request(
            &desktop,
            &cfg,
            &request("GET", "/app-evil.js", &[("Host", "127.0.0.1:41234")], "")
        )
        .status,
        404
    );
    // The token is never embedded in the served page, assets or API responses.
    assert!(!html.contains(TOKEN));
    assert!(!pixora_desktop::web::APP_JS.contains(TOKEN));
    assert!(!pixora_desktop::web::APP_CSS.contains(TOKEN));
    assert!(pixora_desktop::web::APP_JS.contains("large_targets"));
    let head = handle_web_request(
        &desktop,
        &cfg,
        &request("HEAD", "/", &[("Host", "localhost")], ""),
    );
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert_eq!(head.header("Content-Type"), Some("text/html; charset=utf-8"));
    assert_eq!(
        handle_web_request(
            &desktop,
            &cfg,
            &request("GET", "/index.html", &[("Host", "[::1]:99")], "")
        )
        .status,
        200
    );
    assert_eq!(
        handle_web_request(
            &desktop,
            &cfg,
            &request("GET", "/favicon.ico", &[("Host", "127.0.0.1")], "")
        )
        .status,
        204
    );
    let favicon = handle_web_request(
        &desktop,
        &cfg,
        &request("GET", "/favicon.svg", &[("Host", "127.0.0.1")], ""),
    );
    assert_eq!(favicon.status, 200);
    assert_eq!(favicon.header("Content-Type"), Some("image/svg+xml"));
    assert!(favicon.body_text().contains("<svg"));
    assert!(favicon.body_text().contains("Pixora"));
    assert_eq!(
        handle_web_request(
            &desktop,
            &cfg,
            &request("GET", "/missing", &[("Host", "127.0.0.1")], "")
        )
        .status,
        404
    );
    // API endpoints reject GET (POST only).
    let wrong_method = handle_web_request(
        &desktop,
        &cfg,
        &request("GET", "/api/state", &[("Host", "127.0.0.1")], ""),
    );
    assert_eq!(wrong_method.status, 405);
    assert_eq!(api_error_code(&wrong_method), "METHOD_NOT_ALLOWED");

    // Host / Origin validation (before authentication).
    let no_host = handle_web_request(&desktop, &cfg, &request("POST", "/api/state", &[], "{}"));
    assert_eq!(no_host.status, 403);
    for host in [
        "evil.example",
        "127.0.0.1.evil",
        "192.168.1.10:80",
        "localhost.evil",
        "[::2]",
    ] {
        let response = handle_web_request(
            &desktop,
            &cfg,
            &request(
                "POST",
                "/api/state",
                &[("Host", host), ("X-Pixora-Token", TOKEN)],
                "{}",
            ),
        );
        assert_eq!(response.status, 403, "host {host} must be rejected");
    }
    let bad_origin = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "POST",
            "/api/state",
            &[
                ("Host", "127.0.0.1:41234"),
                ("Origin", "https://evil.example"),
                ("X-Pixora-Token", TOKEN),
            ],
            "{}",
        ),
    );
    assert_eq!(bad_origin.status, 403);
    let good_origin = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "POST",
            "/api/state",
            &[
                ("Host", "127.0.0.1:41234"),
                ("Origin", "http://127.0.0.1:41234"),
                ("X-Pixora-Token", TOKEN),
            ],
            "{}",
        ),
    );
    assert_eq!(good_origin.status, 200);

    // Authentication: token header required, query-string tokens are not accepted.
    for headers in [
        vec![("Host", "127.0.0.1:41234")],
        vec![("Host", "127.0.0.1:41234"), ("X-Pixora-Token", "wrong")],
        vec![
            ("Host", "127.0.0.1:41234"),
            ("X-Pixora-Token", TOKEN),
            ("X-Pixora-Token", TOKEN),
        ],
    ] {
        let response = handle_web_request(&desktop, &cfg, &request("POST", "/api/state", &headers, "{}"));
        assert_eq!(response.status, 401);
        assert_eq!(api_error_code(&response), "UNAUTHORIZED");
        assert!(!response.body_text().contains(TOKEN));
    }
    let query_token = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "POST",
            &format!("/api/state?token={TOKEN}"),
            &[("Host", "127.0.0.1:41234")],
            "{}",
        ),
    );
    assert_eq!(query_token.status, 401);

    // Content-Type / size / JSON validation.
    let bad_type = handle_web_request(
        &desktop,
        &cfg,
        &request(
            "POST",
            "/api/state",
            &[
                ("Host", "127.0.0.1:41234"),
                ("X-Pixora-Token", TOKEN),
                ("Content-Type", "text/plain"),
            ],
            "{}",
        ),
    );
    assert_eq!(bad_type.status, 415);
    let small_cfg = WebConfig {
        token: TOKEN.to_string(),
        max_body_bytes: 8,
        max_header_bytes: 1024,
    };
    let too_large = handle_web_request(
        &desktop,
        &small_cfg,
        &authorized("POST", "/api/state", "{\"a\":1234567890}"),
    );
    assert_eq!(too_large.status, 413);
    assert_eq!(api_error_code(&too_large), "PAYLOAD_TOO_LARGE");
    for body in ["{", "[]", "123", "\"hello\"", "null"] {
        let response = handle_web_request(&desktop, &cfg, &authorized("POST", "/api/state", body));
        assert_eq!(response.status, 400, "body {body:?}");
        assert_eq!(api_error_code(&response), "INVALID_JSON");
    }

    // Authorized state call works with empty body and with JSON object.
    let state = handle_web_request(&desktop, &cfg, &authorized("POST", "/api/state", ""));
    assert_eq!(state.status, 200);
    let json = state.body_json();
    assert_eq!(json.get("ok").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(s(&json, "data.version"), env!("CARGO_PKG_VERSION"));
    assert!(at(&json, "data.settings.theme").is_some());
    assert!(!state.body_text().contains(TOKEN));

    // Unknown endpoints surface a structured application error envelope.
    let unknown = handle_web_request(&desktop, &cfg, &authorized("POST", "/api/nope", "{}"));
    assert_eq!(unknown.status, 200);
    assert_eq!(api_error_code(&unknown), "INVALID_ARGUMENT");
}

#[test]
fn raw_canvas_endpoint_serves_metadata_prefixed_rgba() {
    let mut t = test_ui();
    let doc = create_doc(&mut t.ui, 8, 8, "rgba");
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(1.0)),
                    ("pan_x", JsonValue::Float(0.0)),
                    ("pan_y", JsonValue::Float(0.0)),
                    ("viewport_width", 64.into()),
                    ("viewport_height", 64.into()),
                ]),
            ),
        ]),
    )
    .expect("view/update");
    let desktop = Mutex::new(t.ui);
    let cfg = WebConfig::new(TOKEN);
    let expected_doc = doc.clone();
    let body = obj(vec![
        ("document_id", doc.into()),
        ("zoom", JsonValue::Float(1.0)),
        ("pan_x", JsonValue::Float(0.0)),
        ("pan_y", JsonValue::Float(0.0)),
        ("viewport_width", 64.into()),
        ("viewport_height", 64.into()),
    ])
    .to_json_string();
    let response = handle_web_request(&desktop, &cfg, &authorized("POST", "/api/canvas_raw", &body));
    assert_eq!(response.status, 200);
    assert_eq!(response.header("Content-Type"), Some("application/octet-stream"));
    let content_length = response.body.len().to_string();
    assert_eq!(response.header("Content-Length"), Some(content_length.as_str()));
    let raw = &response.body;
    assert!(raw.len() > 4);
    let meta_len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    assert_eq!(raw.len(), 4 + meta_len + 64 * 64 * 4);
    let meta =
        JsonValue::parse(std::str::from_utf8(&raw[4..4 + meta_len]).expect("meta utf8")).expect("meta json");
    assert_eq!(s(&meta, "document_id"), expected_doc);
    assert_eq!(n(&meta, "width"), 64);
    assert_eq!(n(&meta, "height"), 64);
    assert!(meta.get("frame_png_base64").is_none());
    let pixels = &raw[4 + meta_len..];
    assert_eq!(&pixels[..4], &[196, 196, 200, 255]);
    assert_eq!(pixels.len(), 64 * 64 * 4);
}

#[test]
fn web_server_loopback_tcp_and_cli_smoke() {
    // Non-loopback and malformed binds are rejected.
    assert!(WebServer::bind_loopback(
        "0.0.0.0",
        0,
        DesktopApp::new(Policy::for_tests()),
        Some(TOKEN.to_string())
    )
    .is_err());
    assert!(WebServer::bind_loopback(
        "192.168.1.5",
        0,
        DesktopApp::new(Policy::for_tests()),
        Some(TOKEN.to_string())
    )
    .is_err());
    assert!(WebServer::bind_loopback(
        "not-an-ip",
        0,
        DesktopApp::new(Policy::for_tests()),
        Some(TOKEN.to_string())
    )
    .is_err());

    let server = WebServer::bind_loopback(
        "127.0.0.1",
        0,
        DesktopApp::new(Policy::for_tests()),
        Some(TOKEN.to_string()),
    )
    .expect("bind loopback");
    let addr = server.local_addr().expect("addr");
    assert!(addr.ip().is_loopback());
    let url = server.url();
    assert!(url.starts_with(&format!("http://{addr}/#token=")), "url {url}");
    assert!(!url.contains("?token="));
    assert_eq!(server.token(), TOKEN);

    // Real TCP round-trip for the SPA document.
    {
        let mut stream = TcpStream::connect(addr).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        server.serve_one().expect("serve_one");
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("Content-Type: text/html; charset=utf-8"));
        assert!(response.contains("canvasImg"));
    }
    // Real TCP authorized API POST.
    let body = "{}";
    {
        let mut stream = TcpStream::connect(addr).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let raw = format!(
            "POST /api/state HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Pixora-Token: {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            addr.port(),
            body.len()
        );
        stream.write_all(raw.as_bytes()).unwrap();
        server.serve_one().expect("serve_one");
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("\"ok\":true"));
        assert!(!response.contains(TOKEN));
    }
    // Real TCP unauthorized request returns 401.
    {
        let mut stream = TcpStream::connect(addr).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let raw = "POST /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        stream.write_all(raw.as_bytes()).unwrap();
        server.serve_one().expect("serve_one");
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{response}"
        );
    }
    drop(server);

    // CLI smoke: flags validated before binding; diagnostics go to stderr and exit code 2.
    let bin = env!("CARGO_BIN_EXE_pixora-desktop");
    let version = Command::new(bin)
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        format!("pixora-desktop {}", env!("CARGO_PKG_VERSION"))
    );
    let help = Command::new(bin).arg("--help").output().expect("run --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("USAGE:"));
    assert!(help_text.contains("--workspace"));
    assert!(help_text.contains("--token"));
    for args in [
        vec!["--bind", "0.0.0.0"],
        vec!["--bind", "nonsense"],
        vec!["--port", "abc"],
        vec!["--token", "short"],
        vec!["--log-level", "verbose"],
        vec!["--bogus"],
        vec!["--workspace"],
        vec!["--workspace="],
    ] {
        let out = Command::new(bin).args(&args).output().expect("run bad args");
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(out.stdout.is_empty(), "args {args:?} printed stdout");
        assert!(!out.stderr.is_empty(), "args {args:?} had no diagnostic");
    }

    // Spawn the real server binary on an ephemeral port, read its URL, make a request, then stop it.
    let ws = pixora_testkit::TempWorkspace::new("p8-cli-server");
    let token = "cli_token_0123456789abcdef";
    let mut child = Command::new(bin)
        .args([
            "--workspace",
            &ws.root().to_string_lossy(),
            "--port",
            "0",
            "--token",
            token,
            "--log-level",
            "error",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn server");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read URL line");
    let url = line.trim();
    if !url.starts_with("Pixora Desktop UI: http://127.0.0.1:") {
        let _ = child.kill();
        let mut stderr = String::new();
        if let Some(mut handle) = child.stderr.take() {
            let _ = std::io::Read::read_to_string(&mut handle, &mut stderr);
        }
        panic!("server did not print URL (stdout={line:?}, stderr={stderr:?})");
    }
    assert!(url.contains("#token="), "url {url:?}");
    let addr_part = url
        .trim_start_matches("Pixora Desktop UI: http://")
        .split("/#")
        .next()
        .expect("addr");
    let mut stream = TcpStream::connect(addr_part).expect("connect spawned server");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream
        .write_all(
            format!(
                "POST /api/state HTTP/1.1\r\nHost: {addr_part}\r\nX-Pixora-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            )
            .as_bytes(),
        )
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.contains("\"ok\":true"));
    // The CLI registered the workspace root at startup.
    assert!(
        response.contains("Test workspace")
            || response.contains("cli-server")
            || response.contains("\"workspace_roots\"")
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn web_command_facade_drives_panels_dialogs_export_and_roots() {
    let mut t = test_ui();
    let ws = pixora_testkit::TempWorkspace::new("p8-web-facade");
    let root =
        t.ui.web_command(
            "roots/add",
            &obj(vec![
                ("path", ws.root().to_string_lossy().into_owned().into()),
                ("display_name", "Web root".into()),
                ("writable", true.into()),
            ]),
        )
        .expect("roots/add");
    let root_id = s(&root, "root_id").to_string();
    assert_eq!(s(&root, "display_name"), "Web root");

    // Create a document via the web facade.
    let created =
        t.ui.web_command(
            "document/new",
            &obj(vec![
                ("width", 16.into()),
                ("height", 16.into()),
                ("color_mode", "rgba".into()),
                ("name", "Web Doc".into()),
            ]),
        )
        .expect("document/new");
    let doc = s(&created, "document_id").to_string();
    let state =
        t.ui.web_command("state", &JsonValue::empty_object())
            .expect("state");
    assert_eq!(s(&state, "active_document_id"), doc);
    assert_eq!(n(&state, "document.info.canvas.width"), 16);

    // View update + tool selection/options + canvas + pointer input.
    t.ui.web_command("tool/select", &obj(vec![("tool", "pencil".into())]))
        .expect("tool/select");
    t.ui.web_command(
        "tool/options",
        &obj(vec![("size", 2.into()), ("opacity", 255.into())]),
    )
    .expect("tool/options");
    t.ui.web_command(
        "view/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            (
                "patch",
                obj(vec![
                    ("zoom", JsonValue::Float(2.0)),
                    ("pan_x", JsonValue::Float(5.0)),
                    ("pan_y", JsonValue::Float(6.0)),
                    ("viewport_width", 128.into()),
                    ("viewport_height", 128.into()),
                ]),
            ),
        ]),
    )
    .expect("view/update");
    let canvas =
        t.ui.web_command("canvas", &obj(vec![("document_id", doc.clone().into())]))
            .expect("canvas");
    assert!(s(&canvas, "frame_png_base64").starts_with("iVBOR"));
    assert_eq!(n(&canvas, "width"), 128);
    // Canvas pixel (2,2) maps to screen x = 2*2+5 = 9, y = 2*2+6 = 10.
    t.ui.web_command(
        "pointer/down",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("screen_x", 9.5.into()),
            ("screen_y", 10.5.into()),
        ]),
    )
    .expect("pointer/down");
    t.ui.web_command(
        "pointer/move",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("screen_x", 11.5.into()),
            ("screen_y", 10.5.into()),
        ]),
    )
    .expect("pointer/move");
    let up =
        t.ui.web_command(
            "pointer/up",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("screen_x", 11.5.into()),
                ("screen_y", 10.5.into()),
            ]),
        )
        .expect("pointer/up");
    assert!(b(&up, "committed"));
    let state =
        t.ui.web_command("state", &JsonValue::empty_object())
            .expect("state 2");
    assert_eq!(n(&state, "document.info.revision"), 2);
    let view = at(&state, "document.view").unwrap();
    assert_eq!(view.get("zoom").and_then(JsonValue::as_f64), Some(2.0));
    assert_eq!(n(view, "tool_options.size"), 2);

    // Layers panel commands.
    let layer =
        t.ui.web_command(
            "layer/create",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "Web Layer".into()),
            ]),
        )
        .expect("layer/create");
    let layer_id = s(&layer, "layer_id").to_string();
    t.ui.web_command(
        "layer/select",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
        ]),
    )
    .expect("layer/select");
    t.ui.web_command(
        "layer/rename",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("name", "Renamed".into()),
        ]),
    )
    .expect("layer/rename");
    t.ui.web_command(
        "layer/opacity",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("opacity", 180.into()),
        ]),
    )
    .expect("layer/opacity");
    t.ui.web_command(
        "layer/blend",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("blend_mode", "multiply".into()),
        ]),
    )
    .expect("layer/blend");
    t.ui.web_command(
        "layer/visibility",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("visible", false.into()),
        ]),
    )
    .expect("layer/visibility");
    t.ui.web_command(
        "layer/properties",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("patch", obj(vec![("locked", true.into())])),
        ]),
    )
    .expect("layer/properties");
    t.ui.web_command(
        "layer/properties",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("patch", obj(vec![("locked", false.into())])),
        ]),
    )
    .expect("layer/properties unlock");
    let state =
        t.ui.web_command("state", &JsonValue::empty_object())
            .expect("state 3");
    let layers = at(&state, "document.layers.layers")
        .and_then(JsonValue::as_array)
        .unwrap();
    let found = layers
        .iter()
        .find(|l: &&JsonValue| s(l, "id") == layer_id)
        .expect("layer present");
    assert_eq!(s(found, "name"), "Renamed");
    assert_eq!(n(found, "opacity"), 180);
    assert_eq!(s(found, "blend_mode"), "multiply");
    assert!(!b(found, "visible"));
    assert!(!b(found, "locked"));
    // Show the active layer again before editing it further.
    t.ui.web_command(
        "layer/visibility",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer_id.clone().into()),
            ("visible", true.into()),
        ]),
    )
    .expect("layer/visibility show");

    // Timeline: frame create/duplicate/select/duration + tags.
    let frame2 =
        t.ui.web_command("frame/create", &obj(vec![("document_id", doc.clone().into())]))
            .expect("frame/create");
    let frame2_id = s(&frame2, "frame_id").to_string();
    t.ui.web_command(
        "frame/duplicate",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("source_frame", obj(vec![("frame_id", frame2_id.clone().into())])),
            ("mode", "copy".into()),
        ]),
    )
    .expect("frame/duplicate");
    t.ui.web_command(
        "frame/select",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2_id.clone().into()),
        ]),
    )
    .expect("frame/select");
    t.ui.web_command(
        "frame/duration",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", frame2_id.clone().into()),
            ("duration_ms", 150.into()),
        ]),
    )
    .expect("frame/duration");
    let tag =
        t.ui.web_command(
            "tag/create",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "walk".into()),
                ("start_frame_index", 0.into()),
                ("end_frame_index", 1.into()),
                ("direction", "forward".into()),
                ("repeat", 0.into()),
                ("color", "#4A90E2".into()),
            ]),
        )
        .expect("tag/create");
    let tag_id = s(&tag, "tag_id").to_string();
    t.ui.web_command(
        "tag/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag_id.clone().into()),
            ("repeat", 2.into()),
        ]),
    )
    .expect("tag/update shallow");
    t.ui.web_command(
        "tag/update",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("tag_id", tag_id.clone().into()),
            ("patch", obj(vec![("repeat", 3.into())])),
        ]),
    )
    .expect("tag/update patch");
    let state =
        t.ui.web_command("state", &JsonValue::empty_object())
            .expect("state 4");
    let tags = at(&state, "document.timeline.tags")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(tags[0].get("repeat").and_then(JsonValue::as_i64), Some(3));
    let frames = at(&state, "document.timeline.frames")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert!(frames.len() >= 3);
    t.ui.web_command(
        "frame/delete",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("frame_id", s(&frame2, "frame_id").into()),
            ("confirm", false.into()),
        ]),
    )
    .expect_err("frame delete needs confirmation");

    // Palette and FG/BG commands.
    let palette =
        t.ui.web_command(
            "palette/create",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "Web palette".into()),
                (
                    "entries",
                    JsonValue::Array(vec![
                        obj(vec![("hex", "#112233".into())]),
                        obj(vec![("hex", "#445566".into())]),
                    ]),
                ),
            ]),
        )
        .expect("palette/create");
    assert!(palette.get("palette_id").is_some());
    t.ui.web_command(
        "palette/add",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("hex", "#778899".into()),
            ("name", "slate".into()),
        ]),
    )
    .expect("palette/add");
    t.ui.web_command(
        "palette/set_color",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("index", 1.into()),
            ("hex", "#AABBCC".into()),
        ]),
    )
    .expect("palette/set_color");
    t.ui.web_command(
        "palette/select",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("index", 0.into()),
            ("foreground", true.into()),
        ]),
    )
    .expect("palette/select");
    t.ui.web_command(
        "palette/color",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("foreground", false.into()),
            ("hex", "#010203".into()),
        ]),
    )
    .expect("palette/color");
    t.ui.web_command("palette/swap", &obj(vec![("document_id", doc.clone().into())]))
        .expect("palette/swap");
    let state =
        t.ui.web_command("state", &JsonValue::empty_object())
            .expect("state 5");
    assert_eq!(
        at(&state, "document.context.context.foreground.hex").and_then(JsonValue::as_str),
        Some("#010203")
    );
    t.ui.web_command(
        "palette/remove",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("index", 2.into()),
            ("confirm", false.into()),
        ]),
    )
    .expect_err("palette remove needs confirmation");
    t.ui.web_command(
        "palette/remove",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("index", 2.into()),
            ("confirm", true.into()),
        ]),
    )
    .expect("palette/remove");

    // Selection + history commands.
    t.ui.api(
        "create_selection",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "shape",
                obj(vec![
                    ("type", "rectangle".into()),
                    ("x", 1.into()),
                    ("y", 1.into()),
                    ("width", 3.into()),
                    ("height", 3.into()),
                ]),
            ),
        ]),
    )
    .expect("create selection");
    t.ui.web_command(
        "selection/move",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("dx", 1.into()),
            ("dy", 1.into()),
        ]),
    )
    .expect("selection/move");
    t.ui.web_command(
        "selection/invert",
        &obj(vec![("document_id", doc.clone().into())]),
    )
    .expect("selection/invert");
    t.ui.web_command("selection/clear", &obj(vec![("document_id", doc.clone().into())]))
        .expect("selection/clear");
    let rev_before_undo = n(
        &t.ui.web_command("state", &JsonValue::empty_object()).unwrap(),
        "document.info.revision",
    );
    t.ui.web_command("history/undo", &obj(vec![("document_id", doc.clone().into())]))
        .expect("history/undo");
    let after_undo = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    let rev_after_undo = n(&after_undo, "document.info.revision");
    assert_eq!(rev_after_undo, rev_before_undo + 1);
    t.ui.web_command("history/redo", &obj(vec![("document_id", doc.clone().into())]))
        .expect("history/redo");

    // Playback endpoints.
    t.ui.web_command("playback/play", &obj(vec![("document_id", doc.clone().into())]))
        .expect("playback/play");
    t.ui.web_command("playback/pause", &obj(vec![("document_id", doc.clone().into())]))
        .expect("playback/pause");
    t.ui.web_command(
        "playback/speed",
        &obj(vec![("document_id", doc.clone().into()), ("speed", 2.0.into())]),
    )
    .expect("playback/speed");
    t.ui.web_command(
        "playback/mode",
        &obj(vec![("document_id", doc.clone().into()), ("mode", "loop".into())]),
    )
    .expect("playback/mode");
    t.ui.web_command("playback/stop", &obj(vec![("document_id", doc.clone().into())]))
        .expect("playback/stop");

    // Dialog, shortcut and toast endpoints.
    let dialog =
        t.ui.web_command(
            "dialog/open",
            &obj(vec![
                ("kind", "export".into()),
                ("data", obj(vec![("format", "png".into())])),
            ]),
        )
        .expect("dialog/open");
    assert_eq!(s(&dialog, "kind"), "export");
    let state = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    assert_eq!(s(&state, "dialog.kind"), "export");
    t.ui.web_command("dialog/close", &JsonValue::empty_object())
        .expect("dialog/close");
    let key =
        t.ui.web_command("key", &obj(vec![("key", "b".into())]))
            .expect("key");
    assert!(b(&key, "handled"));
    // Trigger a localized error toast, then dismiss it through the endpoint.
    let _ =
        t.ui.web_command("tool/select", &obj(vec![("tool", "spray".into())]));
    let state = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    let toasts = state.get("toasts").and_then(JsonValue::as_array).unwrap();
    assert!(!toasts.is_empty());
    let toast_id = toasts
        .last()
        .unwrap()
        .get("id")
        .and_then(JsonValue::as_i64)
        .unwrap();
    t.ui.web_command("toast/dismiss", &obj(vec![("id", toast_id.into())]))
        .expect("toast/dismiss");
    let state = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    assert!(state
        .get("toasts")
        .and_then(JsonValue::as_array)
        .map(|items| items
            .iter()
            .all(|x| x.get("id").and_then(JsonValue::as_i64) != Some(toast_id)))
        .unwrap_or(true));

    // Export preview + export to the workspace, save, open and activate.
    let preview =
        t.ui.web_command(
            "document/export_preview",
            &obj(vec![
                ("document_id", doc.clone().into()),
                (
                    "params",
                    obj(vec![("target", "frame".into()), ("scale", 2.into())]),
                ),
            ]),
        )
        .expect("export_preview");
    assert!(s(&preview, "preview_png_base64").starts_with("iVBOR"));
    let exported =
        t.ui.web_command(
            "document/export",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("format", "png".into()),
                ("params", obj(vec![("path", "web/out.png".into())])),
            ]),
        )
        .expect("export png");
    assert_eq!(s(&exported, "output.path"), "web/out.png");
    assert!(ws.exists("web/out.png"));
    let bad_format =
        t.ui.web_command(
            "document/export",
            &obj(vec![
                ("document_id", doc.clone().into()),
                ("format", "bmp".into()),
            ]),
        )
        .expect_err("bad format");
    assert_eq!(bad_format.code, "INVALID_ARGUMENT");
    t.ui.web_command(
        "document/save",
        &obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "web/doc.pixora".into()),
        ]),
    )
    .expect("document/save");
    assert!(ws.exists("web/doc.pixora"));
    let files =
        t.ui.web_command(
            "roots/files",
            &obj(vec![
                ("root_id", root_id.clone().into()),
                ("subdir", "web".into()),
            ]),
        )
        .expect("roots/files");
    let entries = files.get("entries").and_then(JsonValue::as_array).unwrap();
    assert!(entries.iter().any(|e| s(e, "path") == "web/out.png"));
    assert!(entries.iter().any(|e| s(e, "path") == "web/doc.pixora"));
    let roots =
        t.ui.web_command("roots/list", &JsonValue::empty_object())
            .expect("roots/list");
    assert_eq!(
        roots.get("roots").and_then(JsonValue::as_array).map(|r| r.len()),
        Some(1)
    );
    // Create a second tab, switch between tabs, then close it.
    let second =
        t.ui.web_command(
            "document/new",
            &obj(vec![
                ("width", 8.into()),
                ("height", 8.into()),
                ("color_mode", "rgba".into()),
            ]),
        )
        .expect("document/new 2");
    let second_id = s(&second, "document_id").to_string();
    assert_ne!(second_id, doc);
    t.ui.web_command(
        "document/activate",
        &obj(vec![("document_id", doc.clone().into())]),
    )
    .expect("document/activate");
    assert_eq!(
        s(
            &t.ui.web_command("state", &JsonValue::empty_object()).unwrap(),
            "active_document_id"
        ),
        doc
    );
    t.ui.web_command("document/close", &obj(vec![("document_id", second_id.into())]))
        .expect("document/close 2");

    // Close the saved document and reopen it from the workspace root.
    t.ui.web_command("document/close", &obj(vec![("document_id", doc.clone().into())]))
        .expect("document/close saved");
    let opened =
        t.ui.web_command("document/open", &obj(vec![("path", "web/doc.pixora".into())]))
            .expect("document/open");
    let opened_id = s(&opened, "document_id").to_string();
    assert_ne!(opened_id, doc);
    assert_eq!(
        s(
            &t.ui.web_command("state", &JsonValue::empty_object()).unwrap(),
            "active_document_id"
        ),
        opened_id
    );
    t.ui.web_command("document/close", &obj(vec![("document_id", opened_id.into())]))
        .expect("document/close reopened");
    t.ui.web_command("roots/remove", &obj(vec![("root_id", root_id.into())]))
        .expect("roots/remove");
    let roots =
        t.ui.web_command("roots/list", &JsonValue::empty_object())
            .expect("roots/list 2");
    assert_eq!(
        roots.get("roots").and_then(JsonValue::as_array).map(|r| r.len()),
        Some(0)
    );

    // Recovery journal is empty in v1.0.
    let recovery =
        t.ui.web_command("recovery/list", &JsonValue::empty_object())
            .expect("recovery/list");
    assert_eq!(
        recovery
            .get("entries")
            .and_then(JsonValue::as_array)
            .map(|e| e.len()),
        Some(0)
    );

    // Settings update + reset via web facade; roots are preserved on reset.
    t.ui.web_command(
        "settings/update",
        &obj(vec![("theme", "light".into()), ("language", "en".into())]),
    )
    .expect("settings/update");
    let state = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    assert_eq!(s(&state, "settings.theme"), "light");
    assert_eq!(s(&state, "settings.language"), "en");
    t.ui.web_command("settings/reset", &JsonValue::empty_object())
        .expect("settings/reset");
    let state = t.ui.web_command("state", &JsonValue::empty_object()).unwrap();
    assert_eq!(s(&state, "settings.theme"), "dark");
    assert_eq!(s(&state, "settings.language"), "ru");
}
