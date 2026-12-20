//! # Pixora Core
//!
//! Headless domain core of Pixora 1.0. This crate is independent of the
//! Desktop UI, MCP adapter, HTTP/JSON-RPC transports and operating-system
//! windows.
//!
//! ## Implemented scope
//!
//! * **P0 foundation** — [`util`] (errors, response envelopes, prefixed IDs,
//!   canonical JSON), [`geometry`] ([`Point`], [`Rect`], [`IntRect`], [`Region`],
//!   [`BitMask`]), [`ports`] ([`Clock`], [`IdGenerator`], [`Scheduler`],
//!   [`CancelToken`], [`ProgressSink`], [`ByteSource`], [`ByteSink`]) and
//!   [`policy`] ([`Policy`]).
//! * **P1 core data model, pixel engine and color** — [`model`] (documents,
//!   layers, frames, cels, tags, palettes, selection, invariants and `ModelIr`),
//!   [`pixel`] (tiled copy-on-write [`PixelBuffer`], [`TileArena`],
//!   [`PixelDraft`], [`TileDeltaSet`], content store) and [`color`]
//!   ([`Rgba8`], [`ColorValue`], palettes, canonical [`BlendMode`] math and
//!   median-cut quantization).
//! * **P2 history/transactions and rendering core** — [`document`] (immutable
//!   [`DocumentSnapshot`], version stamps, state hash), [`history`]
//!   ([`Change`]/[`ChangeSet`], staging [`DocumentMutator`] and
//!   [`TransactionScope`], [`HistoryEngine`] with undo/redo, branching,
//!   coalescing, checkpoints and memory budgets) and [`render`] (CPU
//!   [`Compositor`], independent [`ReferenceCompositor`], [`RenderRequest`],
//!   [`RenderService`], [`SceneTileCache`] with fail-safe dependency tokens).
//!
//! Tools, file formats, Application API, MCP and UI arrive in later stages.

pub mod animation;
pub mod color;
pub mod document;
pub mod formats;
pub mod geometry;
pub mod history;
pub mod model;
pub mod pixel;
pub mod policy;
pub mod ports;
pub mod render;
pub mod tools;
pub mod util;

pub use color::{BlendMode, ColorMode, ColorValue, Palette, PaletteSet, PixelFormat, PixelValue, Rgba8};
pub use document::{DocumentSnapshot, DocumentStore, DocumentVersions};
pub use geometry::{BitMask, IntRect, Point, Rect, Region};
pub use history::{
    Change, ChangeSet, CommitOptions, CommitOutcome, DocumentMutator, HistoryEngine, HistoryEntry,
    HistoryMemoryPolicy, HistoryOrigin, TransactionScope, TransactionState,
};
pub use model::{
    CanvasSpec, Cel, CelKey, Document, Frame, FrameTag, Layer, LayerFlags, LayerKind, ModelIr, Sprite,
};
pub use pixel::{
    CelContent, ContentStore, PixelBuffer, PixelDraft, PixelView, TileArena, TileDeltaSet, TileRef,
};
pub use policy::{ConfirmationPolicy, Policy};
pub use ports::{
    ByteSink, ByteSource, CancelToken, Clock, IdGenerator, ProgressSink, Scheduler, SystemClock,
    SystemIdGenerator,
};
pub use render::{
    CacheStats, CachedSceneTile, Compositor, OnionSkinOptions, ReferenceCompositor, RenderBackground,
    RenderPlan, RenderRequest, RenderService, SceneTileCache, Surface,
};
pub use util::{
    ApiMeta, CoreError, CoreResult, DocumentId, DocumentSelector, ErrorCode, ErrorEnvelope, JsonValue,
    ResultEnvelope, ToJson, API_VERSION,
};
