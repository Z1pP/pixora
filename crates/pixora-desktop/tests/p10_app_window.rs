//! P10 app-mode desktop window CLI tests: `--app-window` validation, fallback
//! when no Chromium browser is available and launch line with an explicit
//! harmless executable (no real browser window is opened by the test suite).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use pixora_testkit::TempWorkspace;

const TOKEN: &str = "p10_cli_token_0123456789abcdef";

fn read_line(reader: &mut BufReader<impl Read>) -> String {
    let mut line = String::new();
    let read = reader.read_line(&mut line).expect("read line");
    assert!(read > 0, "unexpected EOF on child output");
    line.trim().to_string()
}

fn http_get(url_line: &str, token: &str) -> String {
    let addr_part = url_line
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
    response
}

fn spawn_cli(ws: &TempWorkspace, browser: &str, profile: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_pixora-desktop"))
        .args([
            "--workspace",
            &ws.root().to_string_lossy(),
            "--port",
            "0",
            "--token",
            TOKEN,
            "--log-level",
            "error",
            "--no-mcp-attach",
            "--recovery-dir",
            &ws.path("recovery").to_string_lossy(),
            "--app-window",
        ])
        .env("PIXORA_DESKTOP_BROWSER", browser)
        .env("PIXORA_DESKTOP_APP_PROFILE_DIR", profile)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pixora-desktop")
}

#[test]
fn cli_app_window_flag_validation_and_help() {
    let bin = env!("CARGO_BIN_EXE_pixora-desktop");
    let help = Command::new(bin).arg("--help").output().expect("run --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--app-window"));
    assert!(help_text.contains("PIXORA_DESKTOP_BROWSER"));
    assert!(help_text.contains("PIXORA_DESKTOP_APP_PROFILE_DIR"));
    assert!(help_text.contains("--recovery-dir"));
    assert!(help_text.contains("--no-mcp-attach"));

    let bad = Command::new(bin)
        .arg("--app-window=1")
        .output()
        .expect("run bad --app-window");
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(!bad.stderr.is_empty());
}

#[test]
fn cli_app_window_falls_back_when_browser_is_missing() {
    let ws = TempWorkspace::new("p10-app-window-missing");
    let missing = ws.path("missing-browser.exe");
    let profile = ws.path("app-profile");
    let mut child = spawn_cli(&ws, &missing.to_string_lossy(), &profile);
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut stdout_reader = BufReader::new(stdout);
    let mut stderr_reader = BufReader::new(stderr);

    let url_line = read_line(&mut stdout_reader);
    assert!(
        url_line.starts_with("Pixora Desktop UI: http://127.0.0.1:"),
        "url line {url_line:?}"
    );
    assert!(url_line.contains("#token="), "url line {url_line:?}");
    let warning = read_line(&mut stderr_reader);
    assert!(
        warning.contains("app window unavailable"),
        "stderr warning {warning:?}"
    );
    assert!(
        warning.contains("PIXORA_DESKTOP_BROWSER"),
        "stderr warning {warning:?}"
    );
    assert!(
        warning.contains("open the URL above in a browser"),
        "stderr warning {warning:?}"
    );
    let serving = read_line(&mut stderr_reader);
    assert!(
        serving.contains("serving loopback UI"),
        "stderr serving line {serving:?}"
    );
    // No profile directory is created when the browser executable is unusable.
    assert!(!profile.exists(), "profile dir created on fallback");

    let response = http_get(&url_line, TOKEN);
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.contains("\"ok\":true"));
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn cli_app_window_spawns_explicit_browser_and_serves_ui() {
    let harmless: Option<PathBuf> = if cfg!(windows) {
        std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32").join("where.exe"))
    } else {
        ["/bin/true", "/usr/bin/true"]
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    };
    let Some(harmless) = harmless.filter(|path| path.is_file()) else {
        return;
    };
    let ws = TempWorkspace::new("p10-app-window-launch");
    let profile = ws.path("app-profile");
    let mut child = spawn_cli(&ws, &harmless.to_string_lossy(), &profile);
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut stdout_reader = BufReader::new(stdout);
    let mut stderr_reader = BufReader::new(stderr);

    let url_line = read_line(&mut stdout_reader);
    assert!(
        url_line.starts_with("Pixora Desktop UI: http://127.0.0.1:"),
        "url line {url_line:?}"
    );
    // The attach line is omitted with --no-mcp-attach; the next stdout line
    // reports the app window launch.
    let launch_line = read_line(&mut stdout_reader);
    assert_eq!(
        launch_line,
        format!("Pixora Desktop app window: launched via {}", harmless.display())
    );
    let serving = read_line(&mut stderr_reader);
    assert!(
        serving.contains("serving loopback UI"),
        "stderr serving line {serving:?}"
    );
    assert!(profile.is_dir(), "profile directory was not created");

    let response = http_get(&url_line, TOKEN);
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.contains("\"ok\":true"));
    let _ = child.kill();
    let _ = child.wait();
}
