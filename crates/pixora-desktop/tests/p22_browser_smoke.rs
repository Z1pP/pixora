//! Stage 14 automated browser smoke E2E: launches an installed Chromium
//! browser (Edge/Chrome/Chromium) headless against the real loopback web shell,
//! drives the SPA through Chrome DevTools Protocol (dependency-free raw
//! WebSocket client), draws, saves and exports, and verifies the produced files.
//!
//! The test skips cleanly when no Chromium browser is installed (or
//! `PIXORA_DESKTOP_BROWSER` points to an invalid path).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pixora_app::{JsonValue, Policy};
use pixora_desktop::app_window::resolve_browser;
use pixora_desktop::{DesktopApp, WebServer};
use pixora_testkit::{RgbaImage, TempWorkspace};

fn obj(pairs: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::object(pairs)
}

fn parse_json(text: &str) -> Result<JsonValue, String> {
    JsonValue::parse(text).map_err(|error| format!("invalid JSON: {error}"))
}

fn http_get(host_port: &str, path: &str) -> Result<String, String> {
    let mut stream =
        TcpStream::connect(host_port).map_err(|error| format!("connect {host_port}: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| error.to_string())?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write HTTP request: {error}"))?;
    stream.flush().map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    let mut buffer = [0u8; 4096];
    loop {
        let count = stream
            .read(&mut buffer)
            .map_err(|error| format!("read HTTP response: {error}"))?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if header_end.is_none() {
            if let Some(pos) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..pos]);
                if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
                    return Err(format!(
                        "unexpected HTTP status: {}",
                        head.lines().next().unwrap_or("")
                    ));
                }
                content_length = head.lines().find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    if key.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                });
                header_end = Some(pos + 4);
            }
        }
        if let (Some(start), Some(length)) = (header_end, content_length) {
            if bytes.len() >= start + length {
                break;
            }
        }
    }
    let start = header_end.ok_or_else(|| "HTTP response has no header terminator".to_string())?;
    let end = content_length
        .map(|length| (start + length).min(bytes.len()))
        .unwrap_or(bytes.len());
    Ok(String::from_utf8_lossy(&bytes[start..end]).to_string())
}

fn parse_ws_url(ws_url: &str) -> Result<(String, String), String> {
    let rest = ws_url
        .strip_prefix("ws://")
        .ok_or_else(|| format!("unsupported devtools URL {ws_url:?}"))?;
    let (host_port, path) = match rest.split_once('/') {
        Some((host, tail)) => (host, format!("/{tail}")),
        None => (rest, "/".to_string()),
    };
    if host_port.is_empty() {
        return Err("empty websocket host".into());
    }
    Ok((host_port.to_string(), path))
}

fn page_websocket_url(host_port: &str) -> Result<String, String> {
    let body = http_get(host_port, "/json/list")?;
    let targets = parse_json(body.trim())?;
    let items = targets
        .as_array()
        .ok_or_else(|| "devtools /json/list is not an array".to_string())?;
    let mut fallback = None;
    for target in items {
        let target_type = target.get("type").and_then(JsonValue::as_str).unwrap_or("");
        if target_type != "page" {
            continue;
        }
        let Some(url) = target.get("webSocketDebuggerUrl").and_then(JsonValue::as_str) else {
            continue;
        };
        if target.get("url").and_then(JsonValue::as_str) == Some("about:blank") {
            return Ok(url.to_string());
        }
        if fallback.is_none() {
            fallback = Some(url.to_string());
        }
    }
    fallback.ok_or_else(|| "no page target with webSocketDebuggerUrl".to_string())
}

struct WsClient {
    writer: TcpStream,
    reader: BufReader<TcpStream>,
    next_id: i64,
}

impl WsClient {
    fn connect(host_port: &str, path: &str) -> Result<Self, String> {
        let mut stream = TcpStream::connect(host_port).map_err(|error| format!("connect ws: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .map_err(|error| error.to_string())?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|error| format!("ws handshake write: {error}"))?;
        stream.flush().map_err(|error| error.to_string())?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream
                .read_exact(&mut byte)
                .map_err(|error| format!("ws handshake read: {error}"))?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("websocket handshake header too large".into());
            }
        }
        let head = String::from_utf8_lossy(&header);
        if !head.starts_with("HTTP/1.1 101") {
            return Err(format!(
                "websocket upgrade rejected: {}",
                head.lines().next().unwrap_or("")
            ));
        }
        let reader_stream = stream.try_clone().map_err(|error| error.to_string())?;
        Ok(Self {
            writer: stream,
            reader: BufReader::new(reader_stream),
            next_id: 0,
        })
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(0x80 | (opcode & 0x0F));
        let length = payload.len();
        if length < 126 {
            out.push(0x80 | length as u8);
        } else if length <= usize::from(u16::MAX) {
            out.push(0x80 | 126);
            out.extend_from_slice(&(length as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(length as u64).to_be_bytes());
        }
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        out.extend_from_slice(&mask);
        for (index, byte) in payload.iter().enumerate() {
            out.push(byte ^ mask[index % 4]);
        }
        self.writer
            .write_all(&out)
            .map_err(|error| format!("ws write: {error}"))?;
        self.writer.flush().map_err(|error| error.to_string())
    }

    fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>), String> {
        let mut header = [0u8; 2];
        self.reader
            .read_exact(&mut header)
            .map_err(|error| format!("ws read header: {error}"))?;
        let fin = header[0] & 0x80 != 0;
        let opcode = header[0] & 0x0F;
        let masked = header[1] & 0x80 != 0;
        let mut length = u64::from(header[1] & 0x7F);
        if length == 126 {
            let mut ext = [0u8; 2];
            self.reader
                .read_exact(&mut ext)
                .map_err(|error| format!("ws read length: {error}"))?;
            length = u64::from(u16::from_be_bytes(ext));
        } else if length == 127 {
            let mut ext = [0u8; 8];
            self.reader
                .read_exact(&mut ext)
                .map_err(|error| format!("ws read length: {error}"))?;
            length = u64::from_be_bytes(ext);
        }
        if length > 16 * 1024 * 1024 {
            return Err(format!("websocket frame too large: {length}"));
        }
        let mut mask = [0u8; 4];
        if masked {
            self.reader
                .read_exact(&mut mask)
                .map_err(|error| format!("ws read mask: {error}"))?;
        }
        let mut payload = vec![0u8; length as usize];
        self.reader
            .read_exact(&mut payload)
            .map_err(|error| format!("ws read payload: {error}"))?;
        if masked {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        Ok((fin, opcode, payload))
    }

    fn read_text(&mut self) -> Result<String, String> {
        let mut message = Vec::new();
        let mut assembling = false;
        loop {
            let (fin, opcode, payload) = self.read_frame()?;
            match opcode {
                0x1 | 0x2 => {
                    message.clear();
                    message.extend_from_slice(&payload);
                    assembling = true;
                    if fin {
                        return String::from_utf8(message)
                            .map_err(|error| format!("ws non-utf8 message: {error}"));
                    }
                }
                0x0 if assembling => {
                    message.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(message)
                            .map_err(|error| format!("ws non-utf8 message: {error}"));
                    }
                }
                0x9 => self.send_frame(0xA, &payload)?,
                0x8 => return Err("websocket closed by browser".into()),
                _ => {}
            }
        }
    }

    fn call(&mut self, method: &str, params: JsonValue) -> Result<JsonValue, String> {
        self.next_id += 1;
        let id = self.next_id;
        let message = obj(vec![
            ("id", id.into()),
            ("method", method.to_string().into()),
            ("params", params),
        ]);
        self.send_frame(0x1, message.to_json_string().as_bytes())?;
        loop {
            let text = self.read_text()?;
            let value = parse_json(&text)?;
            if value.get("id").and_then(JsonValue::as_i64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(format!("CDP {method} error: {}", error.to_json_string()));
            }
            return Ok(value.get("result").cloned().unwrap_or(JsonValue::Null));
        }
    }

    fn evaluate(&mut self, expression: &str) -> Result<JsonValue, String> {
        let result = self.call(
            "Runtime.evaluate",
            obj(vec![
                ("expression", expression.to_string().into()),
                ("awaitPromise", true.into()),
                ("returnByValue", true.into()),
            ]),
        )?;
        if let Some(exception) = result.get("exceptionDetails") {
            return Err(format!("JS exception: {}", exception.to_json_string()));
        }
        Ok(result
            .get("result")
            .and_then(|value| value.get("value"))
            .cloned()
            .unwrap_or(JsonValue::Null))
    }
}

struct BrowserSession {
    child: Child,
    profile_dir: PathBuf,
    stop: Arc<AtomicBool>,
    server_thread: Option<thread::JoinHandle<()>>,
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.server_thread.take() {
            let _ = handle.join();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

const BROWSER_LAUNCH_TIMEOUT: Duration = Duration::from_secs(45);
const BROWSER_LAUNCH_ATTEMPTS: usize = 2;

fn devtools_url_from_active_port(profile_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile_dir.join("DevToolsActivePort")).ok()?;
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    let path = lines
        .next()
        .map(str::trim)
        .filter(|path| path.starts_with('/'))
        .unwrap_or("/");
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

fn recent_stderr(tail: &Arc<Mutex<VecDeque<String>>>) -> String {
    match tail.lock() {
        Ok(lines) if lines.is_empty() => "<no stderr output>".to_string(),
        Ok(lines) => lines.iter().cloned().collect::<Vec<_>>().join(" | "),
        Err(_) => "<stderr lock poisoned>".to_string(),
    }
}

fn spawn_browser(browser: &Path, profile_dir: &Path) -> Result<(Child, String), String> {
    let mut command = Command::new(browser);
    command.args([
        "--headless=new",
        "--disable-gpu",
        "--no-sandbox",
        "--disable-dev-shm-usage",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-crash-reporter",
        "--disable-breakpad",
        "--password-store=basic",
        "--use-mock-keychain",
        "--metrics-recording-only",
        "--mute-audio",
        "--hide-scrollbars",
        "--window-size=1200,800",
        "--remote-debugging-port=0",
        &format!("--user-data-dir={}", profile_dir.display()),
        "about:blank",
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot launch {}: {error}", browser.display()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "browser stderr was not piped".to_string())?;
    let (tx, rx) = mpsc::channel();
    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let tail_for_reader = Arc::clone(&stderr_tail);
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(mut tail) = tail_for_reader.lock() {
                if tail.len() >= 20 {
                    tail.pop_front();
                }
                tail.push_back(line.clone());
            }
            if let Some(rest) = line.split_once("DevTools listening on ") {
                let _ = tx.send(rest.1.to_string());
            }
        }
    });
    let deadline = Instant::now() + BROWSER_LAUNCH_TIMEOUT;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(url) => return Ok((child, url)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(100)),
        }
        if let Some(url) = devtools_url_from_active_port(profile_dir) {
            return Ok((child, url));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                thread::sleep(Duration::from_millis(100));
                return Err(format!(
                    "browser exited before reporting a DevTools endpoint (status {status}); stderr: {}",
                    recent_stderr(&stderr_tail)
                ));
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "cannot poll browser process: {error}; stderr: {}",
                    recent_stderr(&stderr_tail)
                ));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "browser did not report a DevTools endpoint within {}s; stderr: {}",
                BROWSER_LAUNCH_TIMEOUT.as_secs(),
                recent_stderr(&stderr_tail)
            ));
        }
    }
}

fn wait_for_eval(
    ws: &mut WsClient,
    expression: &str,
    timeout: Duration,
    label: &str,
) -> Result<JsonValue, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match ws.evaluate(expression) {
            Ok(value) => {
                let truthy = match &value {
                    JsonValue::Bool(flag) => *flag,
                    JsonValue::Int(_) | JsonValue::Float(_) => value.as_i64().unwrap_or(0) != 0,
                    JsonValue::String(text) => !text.is_empty(),
                    JsonValue::Object(_) | JsonValue::Array(_) => true,
                    _ => false,
                };
                if truthy {
                    return Ok(value);
                }
            }
            Err(error) => {
                // JS exceptions from our own expressions are deterministic;
                // only navigation/context transitions are worth retrying.
                if error.starts_with("JS exception:") || Instant::now() >= deadline {
                    return Err(format!("{label}: {error}"));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("{label}: timed out waiting for truthy result"));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn browser_smoke_e2e_loads_spa_draws_saves_and_exports() {
    let Some(browser) = resolve_browser() else {
        eprintln!("browser smoke E2E skipped: no Chromium browser found (set PIXORA_DESKTOP_BROWSER)");
        return;
    };
    let ws_state = TempWorkspace::new("stage14-browser-smoke");
    let mut desktop = DesktopApp::new(Policy::for_tests());
    desktop
        .add_workspace_root(&ws_state.root().to_string_lossy(), Some("Browser Smoke"), true)
        .expect("workspace root");
    let server = WebServer::bind_loopback("127.0.0.1", 0, desktop, None).expect("bind UI server");
    let url = server.url();
    let stop = Arc::new(AtomicBool::new(false));
    let server_stop = Arc::clone(&stop);
    let server_thread = thread::spawn(move || {
        let _ = server.serve_until(server_stop);
    });

    let profile_dir = ws_state.path("browser-profile");
    std::fs::create_dir_all(&profile_dir).expect("browser profile dir");
    let mut launch_errors = Vec::new();
    let mut launched = None;
    for attempt in 1..=BROWSER_LAUNCH_ATTEMPTS {
        let attempt_dir = profile_dir.join(format!("attempt-{attempt}"));
        std::fs::create_dir_all(&attempt_dir).expect("browser profile attempt dir");
        match spawn_browser(&browser, &attempt_dir) {
            Ok(spawned) => {
                launched = Some(spawned);
                break;
            }
            Err(error) => {
                eprintln!("browser smoke E2E launch attempt {attempt} failed: {error}");
                launch_errors.push(format!("attempt {attempt}: {error}"));
            }
        }
    }
    let (child, browser_ws) = match launched {
        Some(spawned) => spawned,
        None => {
            stop.store(true, Ordering::SeqCst);
            let _ = server_thread.join();
            panic!(
                "browser smoke E2E failed to launch browser: {}",
                launch_errors.join("; ")
            );
        }
    };
    let session = BrowserSession {
        child,
        profile_dir,
        stop,
        server_thread: Some(server_thread),
    };

    let (host_port, _) = parse_ws_url(&browser_ws).expect("parse devtools browser ws url");
    let page_ws = wait_for_page_target(&host_port);
    let (page_host, page_path) = parse_ws_url(&page_ws).expect("parse page ws url");
    let mut client = WsClient::connect(&page_host, &page_path).expect("connect page ws");
    client
        .call("Page.navigate", obj(vec![("url", url.clone().into())]))
        .expect("Page.navigate");
    let ready = wait_for_eval(
        &mut client,
        r##"(async () => {
            const sleep = ms => new Promise(r => setTimeout(r, ms));
            for (let i = 0; i < 150; i++) {
                if (document.querySelector('[data-action="dialog-new"]') && typeof S !== "undefined" && S.snap && S.snap.settings && typeof api === "function") {
                    return { title: document.title, ready: true };
                }
                await sleep(100);
            }
            return false;
        })()"##,
        Duration::from_secs(30),
        "SPA load",
    )
    .expect("SPA should load in the real browser");
    assert_eq!(
        ready.get("title").and_then(JsonValue::as_str),
        Some("Pixora"),
        "unexpected SPA title: {}",
        ready.to_json_string()
    );

    // Create a document through the real dialog.
    let created = wait_for_eval(
        &mut client,
        r##"(async () => {
            const sleep = ms => new Promise(r => setTimeout(r, ms));
            document.querySelector('[data-action="dialog-new"]').click();
            let form = null;
            for (let i = 0; i < 50; i++) {
                form = document.getElementById('modalForm');
                if (form) break;
                await sleep(50);
            }
            if (!form) return 'no-modal';
            form.elements.width.value = '32';
            form.elements.height.value = '32';
            form.elements.name.value = 'Browser Smoke';
            form.querySelector('button.primary').click();
            for (let i = 0; i < 150; i++) {
                const canvas = document.getElementById('canvasImg');
                if (!document.getElementById('modalForm') && S.snap && S.snap.document && document.querySelectorAll('#tabs .tab').length >= 1 && canvas && canvas.width > 1) {
                    return { ok: true, document_id: S.snap.document.document_id };
                }
                await sleep(100);
            }
            return {
                ok: false,
                reason: 'create-timeout',
                modal_open: !!document.getElementById('modalForm'),
                has_document: !!(S.snap && S.snap.document),
                tabs: document.querySelectorAll('#tabs .tab').length,
                canvas_width: canvas ? canvas.width : 0,
                canvas_height: canvas ? canvas.height : 0,
                toasts: (S.localToasts || []).map(x => x.message)
            };
        })()"##,
        Duration::from_secs(30),
        "document creation",
    )
    .expect("SPA new-document dialog should create a document");
    assert_eq!(
        created.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "{}",
        created.to_json_string()
    );
    let document_id = created
        .get("document_id")
        .and_then(JsonValue::as_str)
        .expect("document_id")
        .to_string();

    // Draw a full-canvas red rectangle through the SPA API helper and verify
    // the real browser canvas renderer painted red pixels.
    let red_pixels = wait_for_eval(
        &mut client,
        r##"(async () => {
            const sleep = ms => new Promise(r => setTimeout(r, ms));
            const doc = S.snap.document;
            await api("tool/select", { tool: "filled_rectangle" });
            await api("palette/color", { document_id: doc.document_id, hex: "#FF0000", foreground: true });
            const view = doc.view || {};
            const zoom = view.zoom || 4;
            const panX = view.pan_x ?? 32;
            const panY = view.pan_y ?? 32;
            const x0 = panX + zoom * 0.5;
            const y0 = panY + zoom * 0.5;
            const x1 = panX + zoom * 31.5;
            const y1 = panY + zoom * 31.5;
            await api("pointer/down", { document_id: doc.document_id, screen_x: x0, screen_y: y0 });
            await api("pointer/move", { document_id: doc.document_id, screen_x: x1, screen_y: y1 });
            await api("pointer/up", { document_id: doc.document_id, screen_x: x1, screen_y: y1 });
            await refreshState(true);
            for (let i = 0; i < 100; i++) {
                const canvas = document.getElementById('canvasImg');
                if (canvas && canvas.width > 1) {
                    const data = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
                    let red = 0;
                    for (let p = 0; p < data.length; p += 4) {
                        if (data[p] > 200 && data[p + 1] < 60 && data[p + 2] < 60 && data[p + 3] > 200) red++;
                    }
                    if (red > 100) return red;
                }
                await sleep(50);
            }
            return 0;
        })()"##,
        Duration::from_secs(30),
        "canvas draw",
    )
    .expect("SPA canvas should paint the drawn red rectangle");
    assert!(
        red_pixels.as_i64().unwrap_or(0) > 100,
        "expected red pixels on canvas: {}",
        red_pixels.to_json_string()
    );

    // Save and export from the real browser through fetch + X-Pixora-Token.
    let saved = wait_for_eval(
        &mut client,
        r##"(async () => {
            const doc = S.snap.document;
            const saved = await api("document/save", { document_id: doc.document_id, path: "browser-smoke.pixora" });
            const exported = await api("document/export", { document_id: doc.document_id, format: "png", params: { path: "browser-smoke.png" } });
            return {
                saved_path: saved.path,
                saved_bytes: saved.bytes_written,
                exported_path: exported.output.path,
                exported_bytes: exported.output.bytes
            };
        })()"##,
        Duration::from_secs(30),
        "save/export fetch",
    )
    .expect("SPA save/export requests should succeed");
    assert_eq!(
        saved.get("saved_path").and_then(JsonValue::as_str),
        Some("browser-smoke.pixora")
    );
    assert_eq!(
        saved.get("exported_path").and_then(JsonValue::as_str),
        Some("browser-smoke.png")
    );
    assert!(saved.get("saved_bytes").and_then(JsonValue::as_i64).unwrap_or(0) > 0);
    assert!(
        saved
            .get("exported_bytes")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0)
            > 0
    );

    let saved_bytes = ws_state.read("browser-smoke.pixora");
    assert_eq!(&saved_bytes[..8], b"PIXORA\r\n");
    let png_bytes = ws_state.read("browser-smoke.png");
    let image = RgbaImage::decode_png(&png_bytes).expect("exported PNG decodes");
    assert_eq!((image.width(), image.height()), (32, 32));
    assert_eq!(image.get_pixel(0, 0), Some([255, 0, 0, 255]));
    assert_eq!(image.get_pixel(31, 31), Some([255, 0, 0, 255]));
    assert!(!document_id.is_empty(), "document id should be present");

    // Accessibility controls from the real Settings dialog: high contrast,
    // reduced motion and larger hit targets apply immediately and persist.
    let accessibility = wait_for_eval(
        &mut client,
        r##"(async () => {
            const sleep = ms => new Promise(r => setTimeout(r, ms));
            document.querySelector('[data-action="dialog-settings"]').click();
            let form = null;
            for (let i = 0; i < 60; i++) {
                form = document.getElementById('modalForm');
                if (form) break;
                await sleep(50);
            }
            if (!form) return { ok: false, reason: 'no-settings-form' };
            form.elements.high_contrast.checked = true;
            form.elements.large_targets.checked = true;
            form.elements.reduce_motion.checked = true;
            form.querySelector('button[type="submit"]').click();
            for (let i = 0; i < 120; i++) {
                const root = document.documentElement;
                if (!document.getElementById('modalForm')
                    && root.classList.contains('high-contrast')
                    && root.classList.contains('large-targets')
                    && root.classList.contains('reduce-motion')) {
                    const tool = document.querySelector('.tool-btn');
                    const toolStyle = tool ? getComputedStyle(tool) : null;
                    return {
                        ok: true,
                        large_targets: !!(S.snap && S.snap.settings && S.snap.settings.large_targets),
                        tool_height: tool ? tool.getBoundingClientRect().height : 0,
                        tool_min_height: toolStyle ? parseFloat(toolStyle.minHeight) : 0
                    };
                }
                await sleep(50);
            }
            return {
                ok: false,
                reason: 'settings-not-applied',
                modal_open: !!document.getElementById('modalForm'),
                classes: document.documentElement.className,
                settings: S.snap && S.snap.settings
            };
        })()"##,
        Duration::from_secs(20),
        "accessibility settings",
    )
    .expect("Settings dialog should apply accessibility options");
    assert_eq!(
        accessibility.get("ok").and_then(JsonValue::as_bool),
        Some(true),
        "{}",
        accessibility.to_json_string()
    );
    assert_eq!(
        accessibility.get("large_targets").and_then(JsonValue::as_bool),
        Some(true),
        "{}",
        accessibility.to_json_string()
    );
    assert!(
        accessibility
            .get("tool_height")
            .and_then(JsonValue::as_f64)
            .unwrap_or(0.0)
            >= 36.0,
        "large hit targets should enlarge tool buttons: {}",
        accessibility.to_json_string()
    );
    assert!(
        accessibility
            .get("tool_min_height")
            .and_then(JsonValue::as_f64)
            .unwrap_or(0.0)
            >= 36.0,
        "tool button min-height should reflect larger hit targets: {}",
        accessibility.to_json_string()
    );
    drop(client);
    drop(session);
}

fn wait_for_page_target(host_port: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(url) = page_websocket_url(host_port) {
            return url;
        }
        if Instant::now() >= deadline {
            panic!("devtools page target was not available within 15s");
        }
        thread::sleep(Duration::from_millis(100));
    }
}
