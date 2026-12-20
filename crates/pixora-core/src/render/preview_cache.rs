//! Ephemeral preview tile cache (onion skin and other preview-only renders).
//!
//! Preview tiles never mix with [`crate::render::SceneTileCache`]: they have a
//! separate byte budget, a short TTL and their own dependency tokens covering
//! all frames (so onion ghost edits invalidate cached tiles fail-safely).

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::geometry::IntRect;
use crate::history::DirtySummary;
use crate::pixel::TileKey;
use crate::render::cache::{CelDependency, SceneTileDeps};
use crate::render::surface::Surface;
use crate::util::{DocumentId, FrameId, JsonValue};

/// Default lifetime of a cached preview tile in milliseconds.
pub const DEFAULT_PREVIEW_TILE_TTL_MS: u64 = 5_000;

/// Cache key for an ephemeral preview tile.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PreviewTileKey {
    /// Document identifier.
    pub document_id: DocumentId,
    /// Target frame identifier.
    pub frame_id: FrameId,
    /// Tile coordinates.
    pub tile_key: TileKey,
    /// Hash of preview render options (onion/background/reference settings).
    pub options_hash: u64,
}

/// Fail-safe dependency tokens of one frame that can contribute to a preview
/// tile (onion skin may draw any frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameTileDeps {
    /// Frame identifier.
    pub frame_id: FrameId,
    /// Palette version of that frame.
    pub palette_version: u64,
    /// Cel versions/content ids of cels intersecting the tile.
    pub cels: Vec<CelDependency>,
}

/// Complete dependency token set for one cached preview tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewTileDeps {
    /// Scene dependencies of the target frame.
    pub scene: SceneTileDeps,
    /// Preview option hash.
    pub options_hash: u64,
    /// Per-frame dependencies (all frames, sorted by frame id).
    pub frames: Vec<FrameTileDeps>,
}

/// Immutable cached preview tile.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedPreviewTile {
    /// Rendered RGBA8 surface.
    pub surface: Surface,
    /// Dependency tokens at render time.
    pub deps: PreviewTileDeps,
    /// LRU weight in bytes.
    pub weight: u64,
}

/// Preview tile cache counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewCacheStats {
    /// Valid, non-expired hits.
    pub hits: u64,
    /// Lookups that produced no valid tile.
    pub misses: u64,
    /// Tiles inserted.
    pub inserts: u64,
    /// LRU evictions due to the byte budget.
    pub evictions: u64,
    /// Entries dropped because dependency tokens changed.
    pub stale_invalidations: u64,
    /// Entries dropped because their TTL expired.
    pub expired: u64,
    /// Entries removed by explicit invalidation.
    pub explicit_invalidations: u64,
    /// Inserts skipped because one tile exceeded the budget.
    pub skipped_oversize: u64,
    /// Current number of entries.
    pub entries: usize,
    /// Current bytes held.
    pub bytes: u64,
}

impl PreviewCacheStats {
    /// JSON representation for diagnostics/API responses.
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("hits", self.hits.into()),
            ("misses", self.misses.into()),
            ("inserts", self.inserts.into()),
            ("evictions", self.evictions.into()),
            ("stale_invalidations", self.stale_invalidations.into()),
            ("expired", self.expired.into()),
            ("explicit_invalidations", self.explicit_invalidations.into()),
            ("skipped_oversize", self.skipped_oversize.into()),
            ("entries", (self.entries as u64).into()),
            ("bytes", self.bytes.into()),
        ])
    }
}

#[derive(Clone, Debug)]
struct CacheEntry {
    tile: Arc<CachedPreviewTile>,
    last_used: u64,
    expires_at_ms: u64,
}

/// Byte-bounded LRU + TTL cache of preview tiles.
#[derive(Clone, Debug)]
pub struct PreviewTileCache {
    entries: BTreeMap<PreviewTileKey, CacheEntry>,
    max_bytes: u64,
    current_bytes: u64,
    ttl_ms: u64,
    tick: u64,
    stats: PreviewCacheStats,
}

impl Default for PreviewTileCache {
    fn default() -> Self {
        Self::new(1024 * 1024, DEFAULT_PREVIEW_TILE_TTL_MS)
    }
}

fn tile_cell_rect(tile_key: TileKey) -> IntRect {
    let x0 = i64::from(tile_key.tx) * i64::from(crate::pixel::TileGeometry::TILE_SIZE);
    let y0 = i64::from(tile_key.ty) * i64::from(crate::pixel::TileGeometry::TILE_SIZE);
    IntRect {
        x0,
        y0,
        x1: x0 + i64::from(crate::pixel::TileGeometry::TILE_SIZE),
        y1: y0 + i64::from(crate::pixel::TileGeometry::TILE_SIZE),
    }
}

impl PreviewTileCache {
    /// Creates a preview cache with a byte budget and TTL in milliseconds.
    pub fn new(max_bytes: u64, ttl_ms: u64) -> Self {
        Self {
            entries: BTreeMap::new(),
            max_bytes,
            current_bytes: 0,
            ttl_ms,
            tick: 0,
            stats: PreviewCacheStats::default(),
        }
    }

    /// Maximum byte budget.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Current bytes held.
    pub fn bytes(&self) -> u64 {
        self.current_bytes
    }

    /// TTL in milliseconds.
    pub fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Statistics snapshot.
    pub fn stats(&self) -> PreviewCacheStats {
        let mut stats = self.stats;
        stats.entries = self.entries.len();
        stats.bytes = self.current_bytes;
        stats
    }

    fn record_removal(&mut self, key: &PreviewTileKey, explicit: bool) -> Option<Arc<CachedPreviewTile>> {
        let entry = self.entries.remove(key)?;
        self.current_bytes = self.current_bytes.saturating_sub(entry.tile.weight);
        if explicit {
            self.stats.explicit_invalidations = self.stats.explicit_invalidations.saturating_add(1);
        }
        Some(entry.tile)
    }

    /// Clears all entries.
    pub fn clear(&mut self) {
        let removed = self.entries.len() as u64;
        self.entries.clear();
        self.current_bytes = 0;
        self.stats.explicit_invalidations = self.stats.explicit_invalidations.saturating_add(removed);
    }

    /// Looks up a tile, rejecting expired or stale entries.
    pub fn get(
        &mut self,
        key: &PreviewTileKey,
        expected_deps: &PreviewTileDeps,
        now_ms: u64,
    ) -> Option<Arc<CachedPreviewTile>> {
        let Some(entry) = self.entries.get(key) else {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        };
        if now_ms >= entry.expires_at_ms {
            self.record_removal(key, false);
            self.stats.expired = self.stats.expired.saturating_add(1);
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        }
        if &entry.tile.deps != expected_deps {
            self.record_removal(key, false);
            self.stats.stale_invalidations = self.stats.stale_invalidations.saturating_add(1);
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        }
        self.tick = self.tick.saturating_add(1);
        let tick = self.tick;
        let tile = {
            let entry = self.entries.get_mut(key)?;
            entry.last_used = tick;
            Arc::clone(&entry.tile)
        };
        self.stats.hits = self.stats.hits.saturating_add(1);
        Some(tile)
    }

    fn evict_lru(&mut self) {
        let candidate = self
            .entries
            .iter()
            .min_by_key(|(key, entry)| (entry.last_used, (*key).clone()))
            .map(|(key, _)| key.clone());
        if let Some(key) = candidate {
            if self.record_removal(&key, false).is_some() {
                self.stats.evictions = self.stats.evictions.saturating_add(1);
            }
        }
    }

    /// Inserts a tile, evicting LRU entries as needed. Returns `true` if stored.
    pub fn put(&mut self, key: PreviewTileKey, tile: Arc<CachedPreviewTile>, now_ms: u64) -> bool {
        let weight = tile.weight;
        if weight > self.max_bytes {
            self.stats.skipped_oversize = self.stats.skipped_oversize.saturating_add(1);
            return false;
        }
        if self.entries.contains_key(&key) {
            self.record_removal(&key, false);
        }
        while self.current_bytes.saturating_add(weight) > self.max_bytes && !self.entries.is_empty() {
            self.evict_lru();
        }
        self.tick = self.tick.saturating_add(1);
        self.current_bytes = self.current_bytes.saturating_add(weight);
        self.entries.insert(
            key,
            CacheEntry {
                tile,
                last_used: self.tick,
                expires_at_ms: now_ms.saturating_add(self.ttl_ms),
            },
        );
        self.stats.inserts = self.stats.inserts.saturating_add(1);
        true
    }

    /// Invalidates one tile.
    pub fn invalidate_key(&mut self, key: &PreviewTileKey) -> bool {
        self.record_removal(key, true).is_some()
    }

    /// Invalidates all preview tiles of one frame.
    pub fn invalidate_frame(&mut self, document_id: &DocumentId, frame_id: &FrameId) -> usize {
        let keys: Vec<PreviewTileKey> = self
            .entries
            .keys()
            .filter(|key| &key.document_id == document_id && &key.frame_id == frame_id)
            .cloned()
            .collect();
        let mut removed = 0;
        for key in keys {
            if self.record_removal(&key, true).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// Invalidates all preview tiles of one document.
    pub fn invalidate_document(&mut self, document_id: &DocumentId) -> usize {
        let keys: Vec<PreviewTileKey> = self
            .entries
            .keys()
            .filter(|key| &key.document_id == document_id)
            .cloned()
            .collect();
        let mut removed = 0;
        for key in keys {
            if self.record_removal(&key, true).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// Invalidates preview tiles of `document_id`/`frame_id` intersecting `region`.
    pub fn invalidate_region(
        &mut self,
        document_id: &DocumentId,
        frame_id: &FrameId,
        region: &crate::geometry::Region,
    ) -> usize {
        if region.is_empty() {
            return 0;
        }
        let keys: Vec<PreviewTileKey> = self
            .entries
            .keys()
            .filter(|key| {
                if &key.document_id != document_id || &key.frame_id != frame_id {
                    return false;
                }
                let cell = tile_cell_rect(key.tile_key);
                region.rects().iter().any(|dirty| dirty.intersects(&cell))
            })
            .cloned()
            .collect();
        let mut removed = 0;
        for key in keys {
            if self.record_removal(&key, true).is_some() {
                removed += 1;
            }
        }
        removed
    }

    /// Region-aware explicit invalidation based on a commit/undo dirty summary.
    ///
    /// Onion ghosts can reference other frames, so frame/layer/palette/structural
    /// changes conservatively invalidate the whole document.
    pub fn invalidate_dirty(&mut self, document_id: &DocumentId, dirty: &DirtySummary) {
        if dirty.is_empty() {
            return;
        }
        if dirty.structure_changed || dirty.palette_changed || dirty.frame_ids.len() > 1 {
            self.invalidate_document(document_id);
            return;
        }
        if !dirty.region.is_empty() {
            if dirty.frame_ids.is_empty() {
                self.invalidate_document(document_id);
            } else {
                for frame_id in &dirty.frame_ids {
                    self.invalidate_region(document_id, frame_id, &dirty.region);
                }
            }
            return;
        }
        if dirty.frame_ids.is_empty() {
            self.invalidate_document(document_id);
        } else {
            for frame_id in &dirty.frame_ids {
                self.invalidate_frame(document_id, frame_id);
            }
        }
    }
}

/// Computes fail-safe dependency tokens for one preview tile.
pub fn compute_preview_tile_deps(
    snapshot: &DocumentSnapshot,
    frame_id: &FrameId,
    tile_rect: IntRect,
    scene: SceneTileDeps,
    options_hash: u64,
) -> PreviewTileDeps {
    let document = snapshot.document();
    let versions = snapshot.versions();
    let mut frames = Vec::with_capacity(document.sprite.frames.len());
    for frame in &document.sprite.frames {
        let mut cels = Vec::new();
        for cel in &document.sprite.cels {
            if cel.frame_id != frame.id {
                continue;
            }
            let intersects = match document.contents.get(&cel.content_id) {
                Some(content) => {
                    let x0 = i64::from(cel.x);
                    let y0 = i64::from(cel.y);
                    let bounds = IntRect::new(
                        x0,
                        y0,
                        x0 + i64::from(content.width()),
                        y0 + i64::from(content.height()),
                    );
                    bounds.is_some_and(|bounds| bounds.intersects(&tile_rect))
                }
                None => true,
            };
            if intersects {
                cels.push(CelDependency {
                    version: versions.cel_version(&cel.key()),
                    key: cel.key(),
                    content_id: cel.content_id.clone(),
                });
            }
        }
        cels.sort_by(|a, b| a.key.cmp(&b.key));
        frames.push(FrameTileDeps {
            frame_id: frame.id.clone(),
            palette_version: versions.palette_version(&frame.id),
            cels,
        });
    }
    frames.sort_by(|a, b| a.frame_id.cmp(&b.frame_id));
    let _ = frame_id;
    PreviewTileDeps {
        scene,
        options_hash,
        frames,
    }
}
