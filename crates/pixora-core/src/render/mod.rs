//! CPU reference rendering: plan, compositor, reference renderer, cache and backend port.

pub mod backend;
pub mod cache;
pub mod compositor;
pub mod plan;
pub mod preview_cache;
pub mod reference;
pub mod request;
pub mod service;
pub mod surface;

pub use backend::{CpuRenderBackend, RenderBackend};
pub use cache::{
    compute_scene_tile_deps, scene_token, CacheStats, CachedSceneTile, CelDependency, SceneTileCache,
    SceneTileDeps, SceneTileKey, SceneTileOptions,
};
pub use compositor::Compositor;
pub use plan::{PlanClipGroup, PlanGroup, PlanItem, PlanItemKind, PlanLayer, RenderPlan};
pub use preview_cache::{
    compute_preview_tile_deps, CachedPreviewTile, FrameTileDeps, PreviewCacheStats, PreviewTileCache,
    PreviewTileDeps, PreviewTileKey, DEFAULT_PREVIEW_TILE_TTL_MS,
};
pub use reference::ReferenceCompositor;
pub use request::{OnionSkinOptions, OnionSkinPosition, OnionSkinType, RenderBackground, RenderRequest};
pub use service::{preview_options_hash, preview_token, RenderService};
pub use surface::Surface;
