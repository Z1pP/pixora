//! Render service: cache-aware scene rendering, ephemeral preview tile cache
//! and direct onion/preview paths.

use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::geometry::IntRect;
use crate::history::DirtySummary;
use crate::pixel::{TileGeometry, TileKey};
use crate::policy::Policy;
use crate::ports::{Clock, SystemClock};
use crate::render::cache::{
    compute_scene_tile_deps, fnv1a_str, fnv1a_update, scene_token, CacheStats, CachedSceneTile,
    SceneTileCache, SceneTileDeps, SceneTileKey, SceneTileOptions,
};
use crate::render::compositor::{
    ensure_frame, for_each_tile_in_region, render_scene_tile, render_tile_direct, resolve_region,
};
use crate::render::preview_cache::{
    compute_preview_tile_deps, CachedPreviewTile, PreviewCacheStats, PreviewTileCache, PreviewTileKey,
    DEFAULT_PREVIEW_TILE_TTL_MS,
};
use crate::render::request::{OnionSkinPosition, OnionSkinType, RenderBackground, RenderRequest};
use crate::render::surface::Surface;
use crate::util::{CoreError, CoreResult, DocumentId, ErrorCode, FrameId};

/// Cache-aware render facade.
#[derive(Clone)]
pub struct RenderService {
    policy: Policy,
    cache: SceneTileCache,
    preview: PreviewTileCache,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for RenderService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderService")
            .field("cache", &self.cache.stats())
            .field("preview", &self.preview.stats())
            .finish()
    }
}

/// Hash of onion-skin option fields (part of preview cache keys/tokens).
fn hash_onion_options(mut hash: u64, request: &RenderRequest) -> u64 {
    let Some(options) = &request.onion_skin else {
        return fnv1a_update(hash, &[0]);
    };
    hash = fnv1a_update(hash, &[1, u8::from(options.enabled)]);
    hash = fnv1a_update(
        hash,
        &[
            match options.kind {
                OnionSkinType::Merge => 0,
                OnionSkinType::RedBlueTint => 1,
            },
            match options.position {
                OnionSkinPosition::Behind => 0,
                OnionSkinPosition::InFront => 1,
            },
            options.prev_frames,
            options.next_frames,
            options.opacity_base,
            options.opacity_step,
            u8::from(options.loop_tag),
            u8::from(options.current_layer_only),
        ],
    );
    hash = fnv1a_str(hash, options.scope_tag_id.as_ref().map_or("", |id| id.as_str()));
    hash = fnv1a_str(hash, options.scope_layer_id.as_ref().map_or("", |id| id.as_str()));
    hash
}

/// Deterministic hash of all preview-only render options.
pub fn preview_options_hash(request: &RenderRequest) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let background = match request.background {
        RenderBackground::Transparent => [0u8, 0, 0, 0, 0],
        RenderBackground::Checker => [1, 0, 0, 0, 0],
        RenderBackground::Color(color) => {
            let [r, g, b, a] = color.to_array();
            [2, r, g, b, a]
        }
    };
    hash = fnv1a_update(hash, &background);
    hash = fnv1a_update(
        hash,
        &[
            u8::from(request.include_reference_layers),
            u8::from(request.allow_pass_through),
        ],
    );
    hash_onion_options(hash, request)
}

/// Deterministic preview token for a frame/request (scene + options + tags).
pub fn preview_token(snapshot: &DocumentSnapshot, request: &RenderRequest) -> CoreResult<String> {
    let scene = scene_token(snapshot, &request.frame_id)?;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash = fnv1a_str(hash, &scene);
    hash = fnv1a_update(hash, &preview_options_hash(request).to_le_bytes());
    let document = snapshot.document();
    for tag in &document.sprite.tags {
        hash = fnv1a_str(hash, tag.id.as_str());
        hash = fnv1a_str(hash, tag.start_frame_id.as_str());
        hash = fnv1a_str(hash, tag.end_frame_id.as_str());
        hash = fnv1a_str(hash, tag.direction.as_str());
        hash = fnv1a_update(hash, &tag.repeat.to_le_bytes());
    }
    Ok(format!("{hash:016x}"))
}

fn tile_rect_for(snapshot: &DocumentSnapshot, tile_key: TileKey) -> CoreResult<IntRect> {
    let document = snapshot.document();
    let canvas = &document.sprite.canvas;
    let cell_x0 = i64::from(tile_key.tx) * i64::from(TileGeometry::TILE_SIZE);
    let cell_y0 = i64::from(tile_key.ty) * i64::from(TileGeometry::TILE_SIZE);
    IntRect::new(
        cell_x0,
        cell_y0,
        (cell_x0 + i64::from(TileGeometry::TILE_SIZE)).min(i64::from(canvas.width)),
        (cell_y0 + i64::from(TileGeometry::TILE_SIZE)).min(i64::from(canvas.height)),
    )
    .ok_or_else(|| {
        CoreError::new(
            ErrorCode::InvalidArgument,
            format!("Tile ({}, {}) lies outside the canvas", tile_key.tx, tile_key.ty),
        )
    })
}

impl RenderService {
    /// Creates a render service with the cache budgets from `Policy.cache`.
    pub fn new(policy: Policy) -> Self {
        Self::with_clock(policy, Arc::new(SystemClock::new()))
    }

    /// Creates a render service with an explicit clock (deterministic preview TTL).
    pub fn with_clock(policy: Policy, clock: Arc<dyn Clock>) -> Self {
        let scene_bytes = policy.cache.scene_tile_bytes;
        let preview_bytes = policy.cache.preview_tile_bytes;
        Self {
            policy,
            cache: SceneTileCache::new(scene_bytes),
            preview: PreviewTileCache::new(preview_bytes, DEFAULT_PREVIEW_TILE_TTL_MS),
            clock,
        }
    }

    /// Creates a render service with explicit budgets/TTL (tests/diagnostics).
    pub fn with_cache_budgets(
        policy: Policy,
        clock: Arc<dyn Clock>,
        scene_bytes: u64,
        preview_bytes: u64,
        preview_ttl_ms: u64,
    ) -> Self {
        Self {
            policy,
            cache: SceneTileCache::new(scene_bytes),
            preview: PreviewTileCache::new(preview_bytes, preview_ttl_ms),
            clock,
        }
    }

    /// Creates a render service with an explicit scene-tile cache budget.
    pub fn with_cache_bytes(policy: Policy, max_cache_bytes: u64) -> Self {
        let mut service = Self::new(policy);
        service.cache = SceneTileCache::new(max_cache_bytes);
        service
    }

    /// Policy used for onion limits and cache budget defaults.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Scene tile cache.
    pub fn cache(&self) -> &SceneTileCache {
        &self.cache
    }

    /// Mutable scene tile cache access (diagnostics/tests).
    pub fn cache_mut(&mut self) -> &mut SceneTileCache {
        &mut self.cache
    }

    /// Preview tile cache.
    pub fn preview_cache(&self) -> &PreviewTileCache {
        &self.preview
    }

    /// Mutable preview tile cache access (diagnostics/tests).
    pub fn preview_cache_mut(&mut self) -> &mut PreviewTileCache {
        &mut self.preview
    }

    /// Scene cache statistics.
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Preview cache statistics.
    pub fn preview_cache_stats(&self) -> PreviewCacheStats {
        self.preview.stats()
    }

    /// Explicit invalidation from a commit/undo dirty summary (scene + preview).
    pub fn invalidate_dirty(&mut self, document_id: &DocumentId, dirty: &DirtySummary) {
        self.cache.invalidate_dirty(document_id, dirty);
        self.preview.invalidate_dirty(document_id, dirty);
    }

    /// Scene token for a frame (see [`scene_token`]).
    pub fn scene_token(&self, snapshot: &DocumentSnapshot, frame_id: &FrameId) -> CoreResult<String> {
        scene_token(snapshot, frame_id)
    }

    /// Preview token for a render request (see [`preview_token`]).
    pub fn preview_token(&self, snapshot: &DocumentSnapshot, request: &RenderRequest) -> CoreResult<String> {
        preview_token(snapshot, request)
    }

    /// Returns a cached scene tile or renders and caches it.
    ///
    /// The cache key is `(documentId, frameId, tileKey)`; the tile covers the
    /// intersection of the global 64×64 tile cell with the canvas. Stale entries
    /// are rejected by comparing dependency tokens (fail-safe).
    pub fn get_scene_tile(
        &mut self,
        snapshot: &DocumentSnapshot,
        frame_id: &FrameId,
        tile_key: TileKey,
        options: SceneTileOptions,
    ) -> CoreResult<Arc<CachedSceneTile>> {
        ensure_frame(snapshot.document(), frame_id)?;
        let tile_rect = tile_rect_for(snapshot, tile_key)?;
        let key = SceneTileKey {
            document_id: snapshot.document().id.clone(),
            frame_id: frame_id.clone(),
            tile_key,
        };
        let deps: SceneTileDeps = compute_scene_tile_deps(snapshot, frame_id, tile_rect, options)?;
        if let Some(hit) = self.cache.get(&key, &deps) {
            return Ok(hit);
        }
        let surface = render_scene_tile(
            snapshot.document(),
            frame_id,
            tile_rect,
            options.background,
            options.include_reference_layers,
            options.allow_pass_through,
        )?;
        let weight = surface.bytes().len() as u64;
        let tile = Arc::new(CachedSceneTile {
            surface,
            deps,
            weight,
        });
        self.cache.put(key, Arc::clone(&tile));
        Ok(tile)
    }

    /// Returns an ephemeral preview tile (onion/overlay options) from
    /// [`PreviewTileCache`] or renders it directly (never stored in the scene cache).
    pub fn get_preview_tile(
        &mut self,
        snapshot: &DocumentSnapshot,
        request: &RenderRequest,
        tile_key: TileKey,
        now_ms: u64,
    ) -> CoreResult<Arc<CachedPreviewTile>> {
        ensure_frame(snapshot.document(), &request.frame_id)?;
        request.validate_onion(self.policy.preview.max_onion_ghosts)?;
        let tile_rect = tile_rect_for(snapshot, tile_key)?;
        let options_hash = preview_options_hash(request);
        let scene_options = SceneTileOptions {
            background: request.background,
            include_reference_layers: request.include_reference_layers,
            allow_pass_through: request.allow_pass_through,
        };
        let scene_deps = compute_scene_tile_deps(snapshot, &request.frame_id, tile_rect, scene_options)?;
        let deps =
            compute_preview_tile_deps(snapshot, &request.frame_id, tile_rect, scene_deps, options_hash);
        let key = PreviewTileKey {
            document_id: snapshot.document().id.clone(),
            frame_id: request.frame_id.clone(),
            tile_key,
            options_hash,
        };
        if let Some(hit) = self.preview.get(&key, &deps, now_ms) {
            return Ok(hit);
        }
        let surface = render_tile_direct(snapshot.document(), request, tile_rect)?;
        let weight = surface.bytes().len() as u64;
        let tile = Arc::new(CachedPreviewTile {
            surface,
            deps,
            weight,
        });
        self.preview.put(key, Arc::clone(&tile), now_ms);
        Ok(tile)
    }

    /// Renders one tile directly without caching (staged/transaction overlays).
    pub fn render_tile_uncached(
        &self,
        document: &crate::model::Document,
        request: &RenderRequest,
        tile_key: TileKey,
    ) -> CoreResult<(TileKey, Surface)> {
        ensure_frame(document, &request.frame_id)?;
        request.validate_onion(self.policy.preview.max_onion_ghosts)?;
        let canvas = &document.sprite.canvas;
        let cell_x0 = i64::from(tile_key.tx) * i64::from(TileGeometry::TILE_SIZE);
        let cell_y0 = i64::from(tile_key.ty) * i64::from(TileGeometry::TILE_SIZE);
        let tile_rect = IntRect::new(
            cell_x0,
            cell_y0,
            (cell_x0 + i64::from(TileGeometry::TILE_SIZE)).min(i64::from(canvas.width)),
            (cell_y0 + i64::from(TileGeometry::TILE_SIZE)).min(i64::from(canvas.height)),
        )
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::InvalidArgument,
                format!("Tile ({}, {}) lies outside the canvas", tile_key.tx, tile_key.ty),
            )
        })?;
        let surface = render_tile_direct(document, request, tile_rect)?;
        Ok((tile_key, surface))
    }

    /// Renders a request.
    ///
    /// Scene-only requests use the scene tile cache; onion-skin previews use
    /// the ephemeral preview tile cache and never pollute scene tiles.
    pub fn render(&mut self, snapshot: &DocumentSnapshot, request: &RenderRequest) -> CoreResult<Surface> {
        ensure_frame(snapshot.document(), &request.frame_id)?;
        request.validate_onion(self.policy.preview.max_onion_ghosts)?;
        if request.has_onion_skin() {
            return self.render_tiled_preview(snapshot, request);
        }
        let region = resolve_region(snapshot.document(), request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let mut output = Surface::empty(width, height);
        let options = SceneTileOptions {
            background: request.background,
            include_reference_layers: request.include_reference_layers,
            allow_pass_through: request.allow_pass_through,
        };
        for_each_tile_in_region(region, |tile_region| {
            let tx = u32::try_from(tile_region.x0 / i64::from(TileGeometry::TILE_SIZE)).unwrap_or(0);
            let ty = u32::try_from(tile_region.y0 / i64::from(TileGeometry::TILE_SIZE)).unwrap_or(0);
            let tile_key = TileKey { tx, ty };
            let tile = self.get_scene_tile(snapshot, &request.frame_id, tile_key, options)?;
            blit_tile_region(&mut output, region, tile_region, &tile.surface);
            Ok(())
        })?;
        Ok(output)
    }

    fn render_tiled_preview(
        &mut self,
        snapshot: &DocumentSnapshot,
        request: &RenderRequest,
    ) -> CoreResult<Surface> {
        let region = resolve_region(snapshot.document(), request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let mut output = Surface::empty(width, height);
        let now_ms = self.clock.now_unix_ms();
        for_each_tile_in_region(region, |tile_region| {
            let tx = u32::try_from(tile_region.x0 / i64::from(TileGeometry::TILE_SIZE)).unwrap_or(0);
            let ty = u32::try_from(tile_region.y0 / i64::from(TileGeometry::TILE_SIZE)).unwrap_or(0);
            let tile_key = TileKey { tx, ty };
            let tile = self.get_preview_tile(snapshot, request, tile_key, now_ms)?;
            blit_tile_region(&mut output, region, tile_region, &tile.surface);
            Ok(())
        })?;
        Ok(output)
    }

    /// Renders a sub-rectangle directly (no cache), mainly for diagnostics/tests.
    pub fn render_direct(&self, snapshot: &DocumentSnapshot, request: &RenderRequest) -> CoreResult<Surface> {
        ensure_frame(snapshot.document(), &request.frame_id)?;
        request.validate_onion(self.policy.preview.max_onion_ghosts)?;
        let region = resolve_region(snapshot.document(), request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let mut output = Surface::empty(width, height);
        for_each_tile_in_region(region, |tile_rect| {
            let tile = render_tile_direct(snapshot.document(), request, tile_rect)?;
            let dx = (tile_rect.x0 - region.x0) as u32;
            let dy = (tile_rect.y0 - region.y0) as u32;
            for row in 0..tile.height() {
                for col in 0..tile.width() {
                    if let Some(pixel) = tile.get_pixel(col, row) {
                        output.set_pixel(dx + col, dy + row, pixel);
                    }
                }
            }
            Ok(())
        })?;
        Ok(output)
    }
}

/// Copies `tile_region` (canvas coordinates) from a tile surface into `output`
/// whose origin is `output_region` (canvas coordinates). Tile surfaces start at
/// their global 64×64 cell origin (edge cells are clipped to the canvas).
fn blit_tile_region(output: &mut Surface, output_region: IntRect, tile_region: IntRect, tile: &Surface) {
    let cell_x0 = (tile_region.x0 / i64::from(TileGeometry::TILE_SIZE)) * i64::from(TileGeometry::TILE_SIZE);
    let cell_y0 = (tile_region.y0 / i64::from(TileGeometry::TILE_SIZE)) * i64::from(TileGeometry::TILE_SIZE);
    let sx0 = u32::try_from(tile_region.x0 - cell_x0).unwrap_or(0);
    let sy0 = u32::try_from(tile_region.y0 - cell_y0).unwrap_or(0);
    let dst_x0 = u32::try_from(tile_region.x0 - output_region.x0).unwrap_or(0);
    let dst_y0 = u32::try_from(tile_region.y0 - output_region.y0).unwrap_or(0);
    let copy_w = u32::try_from(tile_region.width()).unwrap_or(0);
    let copy_h = u32::try_from(tile_region.height()).unwrap_or(0);
    for row in 0..copy_h {
        for col in 0..copy_w {
            if let Some(pixel) = tile.get_pixel(sx0 + col, sy0 + row) {
                output.set_pixel(dst_x0 + col, dst_y0 + row, pixel);
            }
        }
    }
}
