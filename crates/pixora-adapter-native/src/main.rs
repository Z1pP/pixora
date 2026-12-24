//! `pixora-desktop-native` — Pixora Desktop in a native OS window (P10-02).
//!
//! A thin adapter shell over the existing `pixora-desktop` stack: it starts
//! the in-process `DesktopApp` + loopback `WebServer` (with attached MCP RPC
//! and crash-recovery journal) and presents the embedded SPA inside a native
//! window using the system WebView:
//!
//! * Windows — Microsoft Edge WebView2 (`wry` + `tao`);
//! * macOS — WKWebView;
//! * Linux — WebKitGTK (X11/Wayland via tao's GTK window).
//!
//! External crate dependencies (`tao`, `wry`) are intentionally isolated to
//! this adapter crate; `pixora-core`, `pixora-app`, `pixora-mcp` and
//! `pixora-desktop` remain dependency-free and `#![forbid(unsafe_code)]`.
//! This crate also keeps `#![forbid(unsafe_code)]` and only calls the safe
//! WebView/windowing APIs.
//!
//! Closing the window asks the page to confirm unsaved documents before
//! stopping the loopback server thread and removing the attached-RPC
//! discovery file cleanly. Release Windows builds use the GUI subsystem so
//! launching from Explorer does not open a console window.

#![forbid(unsafe_code)]
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use pixora_app::Policy;
use pixora_desktop::{DesktopApp, SingleInstanceLock, WebServer};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const WINDOW_TITLE: &str = "Pixora Desktop";
const WINDOW_WIDTH: f64 = 1440.0;
const WINDOW_HEIGHT: f64 = 900.0;
const WINDOW_MIN_WIDTH: f64 = 800.0;
const WINDOW_MIN_HEIGHT: f64 = 600.0;
const IPC_CLOSE_MESSAGE: &str = "pixora:close";
const WEBVIEW_DATA_DIR_ENV: &str = "PIXORA_DESKTOP_WEBVIEW_DATA_DIR";
const IPC_SMOKE_OK: &str = "pixora:smoke-ok";
const IPC_SMOKE_FAIL: &str = "pixora:smoke-fail";
const SMOKE_TIMEOUT_SECS: u64 = 45;
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../assets/icon_128.rgba");
const WINDOW_ICON_SIDE: u32 = 128;
const CLOSE_REQUEST_SCRIPT: &str = r#"(function () {
  if (typeof window.pixoraRequestClose === "function") {
    try { window.pixoraRequestClose(); return "handled"; } catch (_) {}
  }
  return "fallback";
})()"#;
const SMOKE_SCRIPT: &str = r##"(async () => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const report = (message) => {
    try { window.ipc.postMessage(message); } catch (_) {}
  };
  try {
    let ready = false;
    for (let i = 0; i < 200; i++) {
      if (document.title === "Pixora"
          && document.querySelector('[data-action="dialog-new"]')
          && typeof S !== "undefined" && S.snap && typeof api === "function") {
        ready = true;
        break;
      }
      await sleep(100);
    }
    if (!ready) { report("pixora:smoke-fail"); return; }
    document.querySelector('[data-action="dialog-new"]').click();
    let form = null;
    for (let i = 0; i < 60; i++) {
      form = document.getElementById("modalForm");
      if (form) break;
      await sleep(50);
    }
    if (!form) { report("pixora:smoke-fail"); return; }
    form.elements.width.value = "16";
    form.elements.height.value = "16";
    form.elements.name.value = "Native Smoke";
    form.querySelector("button.primary").click();
    let doc = null;
    for (let i = 0; i < 200; i++) {
      const canvas = document.getElementById("canvasImg");
      if (!document.getElementById("modalForm") && S.snap && S.snap.document
          && S.snap.document.document_id && canvas && canvas.width > 1) {
        doc = S.snap.document;
        break;
      }
      await sleep(100);
    }
    if (!doc) { report("pixora:smoke-fail"); return; }
    await api("tool/select", { tool: "filled_rectangle" });
    await api("palette/color", { document_id: doc.document_id, hex: "#FF0000", foreground: true });
    const view = doc.view || {};
    const zoom = view.zoom || 4;
    const panX = view.pan_x != null ? view.pan_x : 32;
    const panY = view.pan_y != null ? view.pan_y : 32;
    const x0 = panX + zoom * 0.5;
    const y0 = panY + zoom * 0.5;
    const x1 = panX + zoom * 15.5;
    const y1 = panY + zoom * 15.5;
    await api("pointer/down", { document_id: doc.document_id, screen_x: x0, screen_y: y0 });
    await api("pointer/move", { document_id: doc.document_id, screen_x: x1, screen_y: y1 });
    await api("pointer/up", { document_id: doc.document_id, screen_x: x1, screen_y: y1 });
    await refreshState(true);
    for (let i = 0; i < 120; i++) {
      const canvas = document.getElementById("canvasImg");
      if (canvas && canvas.width > 1) {
        const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
        let red = 0;
        for (let p = 0; p < data.length; p += 4) {
          if (data[p] > 200 && data[p + 1] < 60 && data[p + 2] < 60 && data[p + 3] > 200) red++;
        }
        if (red > 50) { report("pixora:smoke-ok"); return; }
      }
      await sleep(50);
    }
    report("pixora:smoke-fail");
  } catch (_) {
    report("pixora:smoke-fail");
  }
})()"##;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeEvent {
    Close,
    SmokeOk,
    SmokeFail,
}

fn write_stdout(text: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(text.as_bytes());
}

fn write_stdout_line(text: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{text}");
}

fn resolve_webview_data_dir(override_dir: Option<PathBuf>) -> PathBuf {
    override_dir
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop").join("webview-data"))
}

fn load_window_icon() -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(WINDOW_ICON_RGBA.to_vec(), WINDOW_ICON_SIDE, WINDOW_ICON_SIDE).ok()
}

fn write_stderr_line(text: &str) {
    let mut err = std::io::stderr();
    let _ = writeln!(err, "{text}");
}

const USAGE: &str = "\
pixora-desktop-native - Pixora Desktop in a native OS window (WebView2 / WKWebView / WebKitGTK)

USAGE:
    pixora-desktop-native [--workspace <dir>] [--bind <127.0.0.1|[::1]>] [--port <0..65535>]
                          [--token <token>] [--no-mcp-attach] [--recovery-dir <dir>]
                          [--allow-multiple] [--smoke]

OPTIONS:
    --workspace <dir>    Writable workspace root to register at startup (default: current directory).
    --bind <addr>        Loopback bind address (default: 127.0.0.1).
    --port <port>        TCP port (0 = ephemeral, default: 0).
    --token <token>      Override the generated UI access token (>= 16 characters).
    --no-mcp-attach      Disable the loopback attached AppHost RPC endpoint used by
                         `pixora-mcp --attach <instance>` (enabled by default).
    --recovery-dir <dir> Crash-recovery journal directory (default: PIXORA_RECOVERY_DIR
                         or <temp>/pixora-desktop/recovery).
    --allow-multiple     Allow multiple native Desktop instances (disables the
                         default single-instance lock).
    --smoke              Open the native window and run an interactive native smoke:
                         wait for the embedded SPA, create a 16x16 document through
                         the real dialog, draw a filled rectangle via the tool/pointer
                         API, verify red pixels on the canvas, print a smoke result and
                         exit (0 on success, 2 on failure/timeout). Intended for CI.
    --version            Print version.
    --help               Print this help.

The window hosts the same embedded UI SPA as `pixora-desktop`; the loopback
server stays bound to 127.0.0.1/[::1] and the token is carried in the URL
fragment. The printed URL and `pixora-mcp --attach <instance>` line can still
be used from other tools (for example a separate browser or an MCP client).

By default only one native Desktop instance may run per user; a second launch
prints a message to stderr and exits successfully. The lock file lives in
<temp>/pixora-desktop (override directory with
PIXORA_DESKTOP_SINGLE_INSTANCE_DIR). WebView data lives in
<temp>/pixora-desktop/webview-data (override with
PIXORA_DESKTOP_WEBVIEW_DATA_DIR), never next to the executable.
";

#[derive(Debug)]
struct Cli {
    bind: String,
    port: u16,
    workspace: Option<String>,
    token: Option<String>,
    attach_rpc: bool,
    recovery_dir: Option<String>,
    single_instance: bool,
    smoke: bool,
}

fn parse_args(args: &[String]) -> Result<Option<Cli>, String> {
    let mut cli = Cli {
        bind: "127.0.0.1".into(),
        port: 0,
        workspace: None,
        token: None,
        attach_rpc: true,
        recovery_dir: None,
        single_instance: true,
        smoke: false,
    };
    let mut index = 0usize;
    while index < args.len() {
        let raw = &args[index];
        let (flag, inline) = match raw.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => (raw.as_str(), None),
        };
        let take = |index: &mut usize, inline: Option<String>, name: &str| -> Result<String, String> {
            if let Some(value) = inline {
                return Ok(value);
            }
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("Option {name} requires a value"))
        };
        match flag {
            "--help" | "-h" => {
                write_stdout(USAGE);
                return Ok(None);
            }
            "--version" | "-V" => {
                write_stdout_line(&format!("pixora-desktop-native {}", env!("CARGO_PKG_VERSION")));
                return Ok(None);
            }
            "--workspace" => {
                let value = take(&mut index, inline, "--workspace")?;
                if value.is_empty() {
                    return Err("--workspace must not be empty".into());
                }
                cli.workspace = Some(value);
            }
            "--bind" => {
                let value = take(&mut index, inline, "--bind")?;
                let parsed: IpAddr = value
                    .parse()
                    .map_err(|_| format!("Invalid --bind address {value:?}"))?;
                let allowed = matches!(parsed, IpAddr::V4(v4) if v4 == Ipv4Addr::LOCALHOST)
                    || matches!(parsed, IpAddr::V6(v6) if v6 == Ipv6Addr::LOCALHOST);
                if !allowed {
                    return Err(format!(
                        "--bind {value:?} is not a loopback address; use 127.0.0.1 or [::1]"
                    ));
                }
                cli.bind = value;
            }
            "--port" => {
                let value = take(&mut index, inline, "--port")?;
                cli.port = value
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid --port value {value:?}"))?;
            }
            "--token" => {
                let value = take(&mut index, inline, "--token")?;
                if value.len() < 16 {
                    return Err("--token must contain at least 16 characters".into());
                }
                cli.token = Some(value);
            }
            "--no-mcp-attach" => {
                if inline.is_some() {
                    return Err("--no-mcp-attach does not take a value".into());
                }
                cli.attach_rpc = false;
            }
            "--recovery-dir" => {
                let value = take(&mut index, inline, "--recovery-dir")?;
                if value.trim().is_empty() {
                    return Err("--recovery-dir must not be empty".into());
                }
                cli.recovery_dir = Some(value);
            }
            "--allow-multiple" => {
                if inline.is_some() {
                    return Err("--allow-multiple does not take a value".into());
                }
                cli.single_instance = false;
            }
            "--smoke" => {
                if inline.is_some() {
                    return Err("--smoke does not take a value".into());
                }
                cli.smoke = true;
            }
            other => {
                return Err(format!(
                    "Unknown argument {other:?}; run pixora-desktop-native --help for usage"
                ));
            }
        }
        index += 1;
    }
    Ok(Some(cli))
}

/// Origin prefix (`scheme://host:port/`) of the loopback UI URL.
fn origin_prefix(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return String::new();
    };
    let authority = rest.split('/').next().unwrap_or("");
    format!("{scheme}://{authority}/")
}

/// Allows only navigation within the loopback UI origin (and `about:blank`).
fn is_allowed_navigation(target: &str, origin: &str) -> bool {
    if target == "about:blank" {
        return true;
    }
    !origin.is_empty() && target.starts_with(origin)
}

fn build_webview<'a>(
    builder: WebViewBuilder<'a>,
    window: &'a tao::window::Window,
) -> Result<wry::WebView, String> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        builder
            .build(window)
            .map_err(|error| format!("Cannot create webview: {error}"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| "Native window has no default GTK container".to_string())?;
        builder
            .build_gtk(vbox)
            .map_err(|error| format!("Cannot create webview: {error}"))
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cli) = parse_args(&args)? else {
        return Ok(());
    };
    // Keep the lock alive for the whole window lifetime; the OS releases it on
    // exit or crash (no stale-lock cleanup required).
    let _instance_lock = if cli.single_instance {
        match SingleInstanceLock::try_acquire_native()
            .map_err(|error| format!("Cannot acquire single-instance lock: {error}"))?
        {
            Some(mut lock) => {
                let _ = lock.write_pid(std::process::id());
                Some(lock)
            }
            None => {
                write_stderr_line("pixora-desktop-native: Pixora Desktop is already running.");
                return Ok(());
            }
        }
    } else {
        None
    };
    let policy = Policy::production_defaults();
    policy
        .validate()
        .map_err(|error| format!("Invalid policy: {error}"))?;
    let mut desktop = DesktopApp::new(policy);
    let recovery_dir = cli
        .recovery_dir
        .or_else(|| {
            std::env::var("PIXORA_RECOVERY_DIR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop").join("recovery"));
    desktop
        .enable_recovery_journal(recovery_dir)
        .map_err(|error| format!("Cannot enable recovery journal: {}", error.message))?;
    let workspace = match cli.workspace {
        Some(path) => path,
        None => std::env::current_dir()
            .map_err(|error| format!("Cannot resolve current directory: {error}"))?
            .to_string_lossy()
            .into_owned(),
    };
    desktop
        .add_workspace_root(&workspace, None, true)
        .map_err(|error| format!("Cannot configure workspace root: {}", error.message))?;
    let server =
        WebServer::bind_loopback_with_attached(&cli.bind, cli.port, desktop, cli.token, cli.attach_rpc, None)
            .map_err(|error| format!("Cannot bind UI server: {error}"))?;
    let url = server.url();
    write_stdout_line(&format!("Pixora Desktop UI: {url}"));
    if let Some(attached) = server.attached_info() {
        write_stdout_line(&format!(
            "Pixora Desktop MCP attach: pixora-mcp --attach {}",
            attached.instance_id
        ));
    }
    write_stdout_line(&format!("Pixora Desktop native window: {WINDOW_TITLE}"));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_server = Arc::clone(&stop);
    let server_thread = thread::Builder::new()
        .name("pixora-web-shell".into())
        .spawn(move || server.serve_until(stop_server))
        .map_err(|error| format!("Cannot start UI server thread: {error}"))?;

    let mut event_loop: EventLoop<NativeEvent> = EventLoopBuilder::with_user_event().build();
    let window_icon = load_window_icon();
    let window_builder = WindowBuilder::new()
        .with_title(WINDOW_TITLE)
        .with_inner_size(LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
        .with_min_inner_size(LogicalSize::new(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT))
        .with_window_icon(window_icon.clone());
    #[cfg(target_os = "windows")]
    let window_builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        window_builder.with_taskbar_icon(window_icon)
    };
    let window = match window_builder.build(&event_loop) {
        Ok(window) => window,
        Err(error) => {
            stop.store(true, Ordering::SeqCst);
            let _ = server_thread.join();
            return Err(format!("Cannot create native window: {error}"));
        }
    };
    let origin = origin_prefix(&url);
    let webview_data_dir = resolve_webview_data_dir(
        std::env::var_os(WEBVIEW_DATA_DIR_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
    );
    std::fs::create_dir_all(&webview_data_dir).map_err(|error| {
        format!(
            "Cannot create WebView data directory {}: {error}",
            webview_data_dir.display()
        )
    })?;
    let mut web_context = wry::WebContext::new(Some(webview_data_dir));
    let ipc_proxy = event_loop.create_proxy();
    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(&url)
        .with_navigation_handler(move |target| is_allowed_navigation(&target, &origin))
        .with_new_window_req_handler(|_url, _features| wry::NewWindowResponse::Deny)
        .with_general_autofill_enabled(false)
        .with_hotkeys_zoom(false)
        .with_ipc_handler(move |request| {
            let body = request.body().as_str();
            if body == IPC_CLOSE_MESSAGE {
                let _ = ipc_proxy.send_event(NativeEvent::Close);
            } else if body == IPC_SMOKE_OK {
                let _ = ipc_proxy.send_event(NativeEvent::SmokeOk);
            } else if body == IPC_SMOKE_FAIL {
                let _ = ipc_proxy.send_event(NativeEvent::SmokeFail);
            }
        });
    let webview = match build_webview(builder, &window) {
        Ok(webview) => webview,
        Err(error) => {
            stop.store(true, Ordering::SeqCst);
            let _ = server_thread.join();
            return Err(error);
        }
    };

    let smoke_mode = cli.smoke;
    let smoke_ok = Arc::new(AtomicBool::new(false));
    let smoke_failed = Arc::new(AtomicBool::new(false));
    if smoke_mode {
        let smoke_proxy = event_loop.create_proxy();
        if webview
            .evaluate_script_with_callback(SMOKE_SCRIPT, |_| {})
            .is_err()
        {
            let _ = smoke_proxy.send_event(NativeEvent::SmokeFail);
        }
        let timeout_proxy = event_loop.create_proxy();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(SMOKE_TIMEOUT_SECS));
            let _ = timeout_proxy.send_event(NativeEvent::SmokeFail);
        });
    }
    let close_proxy = event_loop.create_proxy();
    let smoke_ok_flag = Arc::clone(&smoke_ok);
    let smoke_failed_flag = Arc::clone(&smoke_failed);
    let _exit_code = event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        // Keep the webview alive for the whole event loop lifetime.
        let _keep_webview = &webview;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if smoke_mode {
                    smoke_failed_flag.store(true, Ordering::SeqCst);
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                // Let the page show its unsaved-changes confirmation; it replies
                // through `window.ipc.postMessage("pixora:close")` when closing
                // is safe (or immediately if nothing is unsaved).
                let fallback_proxy = close_proxy.clone();
                if webview
                    .evaluate_script_with_callback(CLOSE_REQUEST_SCRIPT, move |result| {
                        if !result.contains("handled") {
                            let _ = fallback_proxy.send_event(NativeEvent::Close);
                        }
                    })
                    .is_err()
                {
                    let _ = close_proxy.send_event(NativeEvent::Close);
                }
            }
            Event::UserEvent(NativeEvent::Close) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(NativeEvent::SmokeOk) if smoke_mode => {
                smoke_ok_flag.store(true, Ordering::SeqCst);
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(NativeEvent::SmokeFail) if smoke_mode => {
                smoke_failed_flag.store(true, Ordering::SeqCst);
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
    drop(window);
    drop(web_context);
    stop.store(true, Ordering::SeqCst);
    match server_thread.join() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => write_stderr_line(&format!("pixora-desktop-native: UI server error: {error}")),
        Err(_) => write_stderr_line("pixora-desktop-native: UI server thread panicked"),
    }
    if smoke_mode {
        if smoke_ok.load(Ordering::SeqCst) && !smoke_failed.load(Ordering::SeqCst) {
            write_stdout_line("Pixora Desktop native smoke: ok");
            return Ok(());
        }
        return Err("native window smoke check failed (SPA load or interactive draw timed out)".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            write_stderr_line(&format!("pixora-desktop-native: {error}"));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_prefix_handles_loopback_urls() {
        assert_eq!(
            origin_prefix("http://127.0.0.1:59814/#token=abc"),
            "http://127.0.0.1:59814/"
        );
        assert_eq!(
            origin_prefix("http://[::1]:40000/#token=abc"),
            "http://[::1]:40000/"
        );
    }

    #[test]
    fn navigation_stays_within_loopback_origin() {
        let origin = origin_prefix("http://127.0.0.1:59814/#token=abc");
        assert!(is_allowed_navigation(
            "http://127.0.0.1:59814/#token=abc",
            &origin
        ));
        assert!(is_allowed_navigation(
            "http://127.0.0.1:59814/favicon.ico",
            &origin
        ));
        assert!(is_allowed_navigation("about:blank", &origin));
        assert!(!is_allowed_navigation("https://example.com/", &origin));
        assert!(!is_allowed_navigation("http://127.0.0.2:59814/", &origin));
        assert!(!is_allowed_navigation("file:///C:/Windows/win.ini", &origin));
    }

    #[test]
    fn bundled_window_icon_has_expected_rgba_dimensions() {
        assert_eq!(
            WINDOW_ICON_RGBA.len(),
            (WINDOW_ICON_SIDE * WINDOW_ICON_SIDE * 4) as usize
        );
        assert!(WINDOW_ICON_RGBA.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
    }

    #[test]
    fn close_request_script_calls_page_hook_and_has_fallback() {
        assert!(CLOSE_REQUEST_SCRIPT.contains("window.pixoraRequestClose"));
        assert!(CLOSE_REQUEST_SCRIPT.contains("fallback"));
        assert_eq!(IPC_CLOSE_MESSAGE, "pixora:close");
        assert!(SMOKE_SCRIPT.contains("pixora:smoke-ok"));
        assert!(SMOKE_SCRIPT.contains("pixora:smoke-fail"));
        assert!(SMOKE_SCRIPT.contains("dialog-new"));
        assert!(SMOKE_SCRIPT.contains("modalForm"));
        assert!(SMOKE_SCRIPT.contains("filled_rectangle"));
        assert!(SMOKE_SCRIPT.contains("pointer/down"));
        assert!(SMOKE_SCRIPT.contains("pointer/up"));
        assert!(SMOKE_SCRIPT.contains("getImageData"));
        assert_eq!(IPC_SMOKE_OK, "pixora:smoke-ok");
        assert_eq!(IPC_SMOKE_FAIL, "pixora:smoke-fail");
    }

    #[test]
    fn webview_data_dir_uses_override_or_temp_default() {
        let custom = PathBuf::from("custom-webview-data");
        assert_eq!(resolve_webview_data_dir(Some(custom.clone())), custom);
        assert_eq!(
            resolve_webview_data_dir(Some(PathBuf::new())),
            std::env::temp_dir().join("pixora-desktop").join("webview-data")
        );
        assert_eq!(
            resolve_webview_data_dir(None),
            std::env::temp_dir().join("pixora-desktop").join("webview-data")
        );
    }

    #[test]
    fn cli_parses_loopback_defaults_and_version_help() {
        let cli = parse_args(&[]).expect("defaults").expect("some cli");
        assert_eq!(cli.bind, "127.0.0.1");
        assert_eq!(cli.port, 0);
        assert!(cli.attach_rpc);
        assert!(cli.single_instance);
        let multiple = parse_args(&["--allow-multiple".into()])
            .expect("allow multiple")
            .expect("some cli");
        assert!(!multiple.single_instance);
        let err = parse_args(&["--allow-multiple=1".into()]).expect_err("inline value");
        assert!(err.contains("does not take a value"), "{err}");
        let smoke = parse_args(&["--smoke".into()]).expect("smoke").expect("some cli");
        assert!(smoke.smoke);
        assert!(!cli.smoke);
        let err = parse_args(&["--smoke=1".into()]).expect_err("inline smoke value");
        assert!(err.contains("does not take a value"), "{err}");
        assert!(parse_args(&["--help".into()]).expect("help").is_none());
        assert!(parse_args(&["--version".into()]).expect("version").is_none());
        let err = parse_args(&["--bind".into(), "0.0.0.0".into()]).expect_err("non-loopback");
        assert!(err.contains("not a loopback address"), "{err}");
        let err = parse_args(&["--no-mcp-attach=1".into()]).expect_err("inline value");
        assert!(err.contains("does not take a value"), "{err}");
        let err = parse_args(&["--recovery-dir".into(), "  ".into()]).expect_err("empty dir");
        assert!(err.contains("must not be empty"), "{err}");
    }
}
