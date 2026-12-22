//! `pixora-mcp` CLI: embedded headless MCP server (stdio and loopback HTTP).

use std::collections::BTreeMap;
use std::process::ExitCode;

use pixora_app::{JsonValue, PixoraApp, Policy};
use pixora_mcp::http::validate_loopback_bind;
use pixora_mcp::{
    process_stdio, serve, AttachedClient, HttpConfig, HttpServer, McpServer, Profile, ServerConfig,
    DEFAULT_MAX_LINE_BYTES,
};
use pixora_observability::{LogLevel, Logger, StderrLogSink};

const USAGE: &str = "\
pixora-mcp - Pixora MCP adapter (MCP 2026-07-28, stdio + loopback HTTP)

USAGE:
    pixora-mcp --transport stdio [--headless] [--profile <viewer|editor|exporter|admin|artist>]
               [--read-only] [--workspace <dir>] [--log-level <debug|info|warn|error>]
    pixora-mcp --transport stdio --attach <instance-id|auto|discovery.json>
               [--profile <viewer|editor|exporter|admin|artist>] [--read-only]
               [--log-level <debug|info|warn|error>]
    pixora-mcp --transport http [--bind <127.0.0.1|[::1]>] [--port <0..65535>] [--headless]
               [--profile <viewer|editor|exporter|admin|artist>] [--read-only] [--workspace <dir>]
               [--log-level <debug|info|warn|error>]

OPTIONS:
    --transport <stdio|http>  Transport (default: stdio).
    --headless                Run with an embedded in-memory AppHost (default).
    --attach <instance>       Attach to a running Pixora Desktop AppHost instead of an
                              embedded headless AppHost. Accepts an instance id, a
                              discovery JSON path or `auto`/`latest` (newest published
                              instance, following Desktop restarts). When Desktop is
                              not running yet the server still starts and reconnects
                              automatically on later tool calls.
    --instance <instance>     Alias of --attach.
    --profile <name>          Launch profile: viewer (read-only), editor (read/create/write/export),
                              exporter (read/export), admin (full MCP capability);
                              artist is a legacy alias for editor and remains the default name.
    --read-only               Narrow the selected profile to read-only scopes.
    --workspace <dir>         Configure a writable workspace root for file operations.
    --bind <addr>             Loopback bind address for HTTP (default: 127.0.0.1).
    --port <port>             TCP port for HTTP (0 = ephemeral, default: 0).
    --log-level <level>       stderr structured log level (default: info).
    --version                 Print version.
    --help                    Print this help.

HTTP authentication reads the bearer token from the PIXORA_MCP_TOKEN environment
variable (at least 32 characters); tokens are never accepted from argv or query strings.
Attached mode discovers a per-run Desktop instance via its local discovery file
(override the directory with PIXORA_DESKTOP_INSTANCE_DIR). With `--attach auto`
the MCP server starts even if Desktop is not running, retries discovery on each
tool call, and reconnects automatically when Desktop starts or restarts; while
Desktop is unavailable tools return ATTACHED_UNAVAILABLE (retryable=true) with
structured recovery hints instead of terminating the server.
";

enum CliTransport {
    Stdio,
    Http { bind: String, port: u16 },
}

struct Cli {
    config: ServerConfig,
    log_level: LogLevel,
    transport: CliTransport,
    attach: Option<String>,
}

fn parse_log_level(value: &str) -> Result<LogLevel, String> {
    match value {
        "debug" => Ok(LogLevel::Debug),
        "info" => Ok(LogLevel::Info),
        "warn" => Ok(LogLevel::Warn),
        "error" => Ok(LogLevel::Error),
        other => Err(format!(
            "Unknown log level {other:?}; expected debug, info, warn or error"
        )),
    }
}

fn parse_args(args: &[String]) -> Result<Option<Cli>, String> {
    let mut transport = "stdio".to_string();
    let mut profile = Profile::Artist;
    let mut read_only = false;
    let mut workspace: Option<String> = None;
    let mut log_level = LogLevel::Info;
    let mut headless = false;
    let mut attached: Option<String> = None;
    let mut bind = "127.0.0.1".to_string();
    let mut port: u16 = 0;
    let mut index = 0usize;
    while index < args.len() {
        let raw = &args[index];
        let (flag, inline_value) = match raw.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => (raw.as_str(), None),
        };
        let take_value = |index: &mut usize, inline: Option<String>, name: &str| -> Result<String, String> {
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
                println!("pixora-mcp {}", pixora_mcp::SERVER_VERSION);
                return Ok(None);
            }
            "--transport" => {
                transport = take_value(&mut index, inline_value, "--transport")?;
            }
            "--headless" => {
                if inline_value.is_some() {
                    return Err("--headless does not take a value".into());
                }
                headless = true;
            }
            "--attach" | "--instance" => {
                let value = take_value(&mut index, inline_value, flag)?;
                if value.trim().is_empty() {
                    return Err(format!("{flag} requires a non-empty instance id, path or 'auto'"));
                }
                attached = Some(value);
            }
            "--legacy-compat" => {
                let value = take_value(&mut index, inline_value, "--legacy-compat")?;
                if value != "2025-11-25" {
                    return Err(format!(
                        "Unsupported legacy protocol version {value:?}; expected 2025-11-25"
                    ));
                }
                return Err(
                    "Legacy protocol 2025-11-25 is negotiated automatically via the standard initialize handshake; --legacy-compat is not required".into(),
                );
            }
            "--profile" => {
                let value = take_value(&mut index, inline_value, "--profile")?;
                profile = Profile::parse(&value)?;
            }
            "--read-only" => {
                if inline_value.is_some() {
                    return Err("--read-only does not take a value".into());
                }
                read_only = true;
            }
            "--workspace" => {
                let value = take_value(&mut index, inline_value, "--workspace")?;
                if value.is_empty() {
                    return Err("--workspace must not be empty".into());
                }
                workspace = Some(value);
            }
            "--bind" => {
                let value = take_value(&mut index, inline_value, "--bind")?;
                validate_loopback_bind(&value)?;
                bind = value;
            }
            "--port" => {
                let value = take_value(&mut index, inline_value, "--port")?;
                port = value
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid --port value {value:?}"))?;
            }
            "--log-level" => {
                let value = take_value(&mut index, inline_value, "--log-level")?;
                log_level = parse_log_level(&value)?;
            }
            other => {
                return Err(format!(
                    "Unknown argument {other:?}; run pixora-mcp --help for usage"
                ));
            }
        }
        index += 1;
    }
    let transport = match transport.as_str() {
        "stdio" => CliTransport::Stdio,
        "http" => CliTransport::Http { bind, port },
        other => {
            return Err(format!(
                "Transport {other:?} is not supported; expected stdio or http"
            ));
        }
    };
    if attached.is_some() {
        if workspace.is_some() {
            return Err(
                "--workspace cannot be combined with --attach/--instance (workspace roots are owned by the attached Pixora Desktop)"
                    .into(),
            );
        }
        if headless {
            return Err("--headless cannot be combined with --attach/--instance".into());
        }
    }
    let policy = Policy::production_defaults();
    policy
        .validate()
        .map_err(|error| format!("Invalid policy: {error}"))?;
    let config = ServerConfig::new(policy)
        .with_profile(profile)
        .with_read_only(read_only)
        .with_workspace_root(workspace)
        .with_max_line_bytes(DEFAULT_MAX_LINE_BYTES);
    Ok(Some(Cli {
        config,
        log_level,
        transport,
        attach: attached,
    }))
}

fn build_app(config: &ServerConfig) -> Result<PixoraApp, String> {
    let mut app = PixoraApp::new(config.policy.clone());
    if let Some(root) = &config.workspace_root {
        app.set_workspace_root(root.clone())
            .map_err(|error| format!("Cannot configure workspace root: {}", error.message))?;
    }
    Ok(app)
}

enum PreparedBackend {
    Local(Box<PixoraApp>),
    Attached(Box<AttachedClient>),
}

fn prepare_backend(config: &ServerConfig, attach: Option<&str>) -> Result<PreparedBackend, String> {
    match attach {
        Some(reference) => AttachedClient::lazy_with_profile(reference, config.profile.capability_name())
            .map(|client| PreparedBackend::Attached(Box::new(client)))
            .map_err(|error| format!("Cannot attach to Pixora Desktop: {error}")),
        None => build_app(config).map(|app| PreparedBackend::Local(Box::new(app))),
    }
}

fn log_started(
    logger: &Logger,
    transport: &str,
    config: &ServerConfig,
    attach: Option<(&str, Option<&str>, bool)>,
    extra: Vec<(&str, JsonValue)>,
) {
    let mut fields: BTreeMap<String, JsonValue> = BTreeMap::new();
    fields.insert("transport".into(), transport.into());
    fields.insert("profile".into(), config.profile.as_str().into());
    fields.insert("read_only".into(), config.read_only.into());
    fields.insert("server".into(), pixora_mcp::SERVER_NAME.into());
    if let Some((reference, instance_id, connected)) = attach {
        fields.insert("attached".into(), true.into());
        fields.insert("attach_reference".into(), reference.into());
        fields.insert("attached_connected".into(), connected.into());
        if let Some(instance_id) = instance_id {
            fields.insert("instance_id".into(), instance_id.into());
        }
    }
    for (key, value) in extra {
        fields.insert(key.into(), value);
    }
    logger.log(LogLevel::Info, "pixora-mcp", "server_started", fields);
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cli) = parse_args(&args)? else {
        return Ok(());
    };
    let prepared = prepare_backend(&cli.config, cli.attach.as_deref())?;
    let attach_meta = match &prepared {
        PreparedBackend::Attached(client) => Some((
            client.reference().to_string(),
            client.instance().map(|instance| instance.instance_id.clone()),
            client.is_connected(),
        )),
        PreparedBackend::Local(_) => None,
    };
    let attach_fields = attach_meta
        .as_ref()
        .map(|(reference, instance_id, connected)| (reference.as_str(), instance_id.as_deref(), *connected));
    let logger = Logger::new(StderrLogSink, cli.log_level);
    match cli.transport {
        CliTransport::Stdio => {
            let max_line_bytes = cli.config.max_line_bytes;
            log_started(&logger, "stdio", &cli.config, attach_fields, Vec::new());
            let mut server = match prepared {
                PreparedBackend::Local(app) => McpServer::with_logger(cli.config, *app, logger),
                PreparedBackend::Attached(client) => {
                    McpServer::attached_with_logger(cli.config, *client, logger)
                }
            };
            let mut transport = process_stdio(max_line_bytes);
            serve(&mut server, &mut transport).map_err(|error| format!("stdio transport error: {error}"))
        }
        CliTransport::Http { bind, port } => {
            let token = std::env::var("PIXORA_MCP_TOKEN")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    "PIXORA_MCP_TOKEN environment variable is required for --transport http".to_string()
                })?;
            if token.len() < 32 {
                return Err("PIXORA_MCP_TOKEN must be at least 32 characters (256-bit bearer token)".into());
            }
            let http = HttpServer::bind_loopback(&bind, port, HttpConfig::new(token))
                .map_err(|error| format!("HTTP bind error: {error}"))?;
            let local = http
                .local_addr()
                .map_err(|error| format!("HTTP local address error: {error}"))?;
            log_started(
                &logger,
                "http",
                &cli.config,
                attach_fields,
                vec![
                    ("bind", local.ip().to_string().into()),
                    ("port", i64::from(local.port()).into()),
                ],
            );
            let mut server = match prepared {
                PreparedBackend::Local(app) => McpServer::with_logger(cli.config, *app, logger),
                PreparedBackend::Attached(client) => {
                    McpServer::attached_with_logger(cli.config, *client, logger)
                }
            };
            http.serve(&mut server)
                .map_err(|error| format!("http transport error: {error}"))
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pixora-mcp: {error}");
            ExitCode::from(2)
        }
    }
}
