//! # Pixora Desktop UI (`pixora-desktop`)
//!
//! In-process Desktop UI layer over the Pixora Application API:
//!
//! * UI store/reducer, view state, query cache, localization and settings;
//! * CPU Canvas View with client tile LRU, nearest-neighbor zoom/pan and
//!   deterministic overlays (grid/selection/tool preview/cursor/AI staged);
//! * interactive tool facade (`begin_tool_session`/`tool_pointer`/`tool_end`);
//! * panels data for Layers, Timeline, Palette, Properties, AI Activity,
//!   Status Bar and dialogs;
//! * local loopback browser shell (`web` module + `pixora-desktop` binary);
//! * loopback attached AppHost RPC (`attached_rpc` module) with capability
//!   tokens, bounded worker pool/connection registry, in-flight backpressure,
//!   queue deadlines, idle/write timeouts and graceful shutdown;
//! * optional standalone app-mode window (`app_window` module, P10): launches
//!   an installed Chromium browser in `--app=<loopback-url>` mode.
//!
//! The crate contains no external dependencies, no `unsafe`, no document
//! geometry/rendering/format logic: all editing, history and IO go through
//! `PixoraApp`. Only `app_window` spawns an external process (the local
//! browser executable).

#![forbid(unsafe_code)]

pub mod app_window;
pub mod attached_rpc;
pub mod canvas;
pub mod controller;
pub mod i18n;
pub mod single_instance;
pub mod state;
pub mod web;

pub use controller::{
    CanvasRenderTarget, DesktopApp, FinishedCanvas, PreparedCanvasRender, PreparedUiPreview, RenderedCanvas,
    UiPreviewKind,
};
pub use single_instance::SingleInstanceLock;
pub use state::{UiError, UiSettings, UiState};
pub use web::{handle_web_request, WebConfig, WebRequest, WebResponse, WebServer};
