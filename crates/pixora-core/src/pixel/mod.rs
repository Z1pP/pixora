//! Pixel engine: immutable tiled buffers, arena, copy-on-write drafts, deltas and content store.

pub mod buffer;
pub mod content;
pub mod draft;
pub mod tile;

pub use buffer::{PixelBuffer, PixelView, TrimResult};
pub use content::{CelContent, ContentStore};
pub use draft::{DraftResult, PixelDraft, TileDelta, TileDeltaSet, WritableTile};
pub use tile::{ArenaStats, Tile, TileArena, TileGeometry, TileKey, TileRef, TILE_SIZE};
