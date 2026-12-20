//! `pixora-desktop` CLI: embeds the Pixora Application API and serves the
//! Desktop UI shell on a loopback HTTP endpoint.

use std::net::IpAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use pixora_app::Policy;
use pixora_desktop::{app_window, DesktopApp, WebServer};
use pixora_observability::LogLevel;

const USAGE: &str = "\
pixora-desktop - Pixora Desktop UI (in-process Application API + loopback shell)

USAGE:
    pixora-desktop [--workspace <dir>] [--bind <127.0.0.1|[::1]>] [--port <0..65535>]
                   [--token <token>] [--log-level <warn|info|error>] [--no-mcp-attach]
                   [--recovery-dir <dir>] [--app-window]

OPTIONS:
    --workspace <dir>   Writable workspace root to register at startup (default: current directory).
    --bind <addr>       Loopback bind address (default: 127.0.0.1).
    --port <port>       TCP port (0 = ephemeral, default: 0).
    --token <token>     Override the generated UI access token (>= 16 characters).
    --log-level <level> Diagnostic log level (default: warn).
    --no-mcp-attach     Disable the loopback attached AppHost RPC endpoint used by
                        `pixora-mcp --attach <instance>` (enabled by default).
    --recovery-dir <dir> Crash-recovery journal directory (default: PIXORA_RECOVERY_DIR
                        or <temp>/pixora-desktop/recovery).
    --app-window        Launch the UI in a standalone Chromium app window (Edge/Chrome
                        `--app=<url>` with a dedicated profile) instead of only printing
                        the URL. PIXORA_DESKTOP_BROWSER overrides the browser executable;
                        PIXORA_DESKTOP_APP_PROFILE_DIR overrides the profile directory.
                        Falls back to printing the URL when no Chromium browser is found.
    --version           Print version.
    --help              Print this help.

Open the printed URL in a browser; the token is carried in the URL fragment
(#token=...) and sent only via the X-Pixora-Token header on loopback API calls.
When attached RPC is enabled, a second line prints the instance id for
`pixora-mcp --attach <instance>`; a per-run token is written only to the local
discovery file under the OS temp directory.
";

struct Cli {
    bind: String,
    port: u16,
    workspace: Option<String>,
    token: Option<String>,
    attach_rpc: bool,
    recovery_dir: Option<String>,
    app_window: bool,
}

fn parse_args(args: &[String]) -> Result<Option<Cli>, String> {
    let mut cli = Cli {
        bind: "127.0.0.1".into(),
        port: 0,
        workspace: None,
        token: None,
        attach_rpc: true,
        recovery_dir: None,
        app_window: false,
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
                print!("{USAGE}");
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("pixora-desktop {}", env!("CARGO_PKG_VERSION"));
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
                if !parsed.is_loopback() {
                    return Err(format!(
                        "--bind {value:?} is not a loopback address; use 127.0.0.1 or [::1]"
                    ));
                }
                if !matches!(
                    parsed,
                    IpAddr::V4(v4) if v4 == std::net::Ipv4Addr::LOCALHOST
                ) && !matches!(parsed, IpAddr::V6(v6) if v6 == std::net::Ipv6Addr::LOCALHOST)
                {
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
            "--app-window" => {
                if inline.is_some() {
                    return Err("--app-window does not take a value".into());
                }
                cli.app_window = true;
            }
            "--log-level" => {
                let value = take(&mut index, inline, "--log-level")?;
                let _ = match value.as_str() {
                    "error" => LogLevel::Error,
                    "warn" => LogLevel::Warn,
                    "info" => LogLevel::Info,
                    other => return Err(format!("Unknown log level {other:?}")),
                };
            }
            other => {
                return Err(format!(
                    "Unknown argument {other:?}; run pixora-desktop --help for usage"
                ));
            }
        }
        index += 1;
    }
    Ok(Some(cli))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cli) = parse_args(&args)? else {
        return Ok(());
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
    println!("Pixora Desktop UI: {}", server.url());
    if let Some(attached) = server.attached_info() {
        println!(
            "Pixora Desktop MCP attach: pixora-mcp --attach {}",
            attached.instance_id
        );
    }
    if cli.app_window {
        match app_window::launch(&server.url()) {
            app_window::LaunchOutcome::Launched { browser, .. } => {
                println!("Pixora Desktop app window: launched via {}", browser.display());
            }
            app_window::LaunchOutcome::Unavailable { reason } => {
                eprintln!(
                    "pixora-desktop: app window unavailable ({reason}); open the URL above in a browser"
                );
            }
        }
    }
    eprintln!("Pixora Desktop: serving loopback UI; press Ctrl+C to stop");
    server
        .serve()
        .map_err(|error| format!("UI server error: {error}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pixora-desktop: {error}");
            ExitCode::from(2)
        }
    }
}
