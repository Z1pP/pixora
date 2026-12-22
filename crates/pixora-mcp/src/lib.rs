//! # Pixora MCP adapter (`pixora-mcp`)
//!
//! Thin stateless MCP adapter over the Pixora Application API (`pixora-app`):
//!
//! * modern MCP revision `2026-07-28` (`server/discover`, `tools/*`,
//!   `resources/*`, `prompts/*`, `subscriptions/listen`, MRTR confirmations,
//!   Tasks extension APIs, progress/cancellation);
//! * full 63-tool catalog, newline-delimited JSON-RPC stdio transport, a
//!   loopback Streamable HTTP transport and an in-memory transport for
//!   protocol/parity tests; tool scopes and confirmation classification come
//!   from the `pixora-app` unified operation registry, and adapter security
//!   events (scope denials, confirmations, rate limits) are recorded in the
//!   AppHost audit trail;
//! * launch profiles (`viewer`, `editor`, `exporter`, `admin`; `artist` is a
//!   legacy alias for `editor`) that only narrow the Application API scopes
//!   (never `lease:revoke`);
//! * secure, resilient attached mode (`--attach`): private per-user discovery
//!   files with per-profile capability tokens, lazy discovery/connect when
//!   Desktop starts later, automatic reconnect after Desktop restarts,
//!   per-request timeouts and response-id validation, retryable
//!   `SERVER_BUSY`/`REQUEST_TIMEOUT` handling, and structured
//!   `ATTACHED_UNAVAILABLE` errors with recovery hints while offline.
//!
//! The adapter contains no geometry, rendering, history or file-format logic:
//! every tool call maps to `PixoraApp::execute`.

#![forbid(unsafe_code)]

pub mod attached;
pub mod catalog;
pub mod config;
pub mod confirm;
pub mod crypto;
pub mod http;
pub mod jsonrpc;
mod prompts;
mod resources;
pub mod schema;
mod server;
pub mod transport;
pub mod util;

pub use attached::{
    AttachedClient, AttachedInstance, ATTACHED_UNAVAILABLE, ATTACH_PROTOCOL, INSTANCE_DIR_ENV,
};
pub use catalog::{catalog, catalog_len, find_tool, ToolDef};
pub use config::{Profile, ServerConfig, DEFAULT_CONFIRMATION_STATE_TTL_MS, DEFAULT_MAX_LINE_BYTES};
pub use http::{
    handle_http_request, HttpConfig, HttpRequest, HttpResponse, HttpServer, DEFAULT_HTTP_MAX_BODY_BYTES,
    DEFAULT_HTTP_MAX_HEADER_BYTES, HTTP_ENDPOINT_PATH,
};
pub use jsonrpc::{
    CATALOG_VERSION, JSONRPC_VERSION, PROTOCOL_VERSION, SERVER_NAME, SERVER_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};
pub use server::McpServer;
pub use transport::{process_stdio, serve, MemoryTransport, ReadOutcome, StdioTransport, Transport};
