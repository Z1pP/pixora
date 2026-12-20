//! Scene tile cache with fail-safe dependency tokens, region invalidation and byte LRU.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::geometry::IntRect;
use crate::history::DirtySummary;
use crate::model::CelKey;
use crate::pixel::{TileGeometry, TileKey};
use crate::render::request::RenderBackground;
use crate::render::surface::Surface;
use crate::util::{ContentId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, LayerId};

/// Options that affect a scene tile composite and are therefore part of its deps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneTileOptions {
    /// Background fill.
    pub background: RenderBackground,
    /// Whether reference layers participate.
    pub include_reference_layers: bool,
    /// Whether pass-through group optimization is allowed (result-equivalent, kept for safety).
    pub allow_pass_through: bool,
}

/// Dependency on one cel intersecting a tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CelDependency {
    /// Cel key.
    pub key: CelKey,
    /// Cel version stamp.
    pub version: u64,
    /// Content identifier (immutable content; new content = new id).
    pub content_id: ContentId,
}

/// Complete fail-safe dependency token set for one cached scene tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneTileDeps {
    /// Layer tree version.
    pub tree_version: u64,
    /// Frame list/order version.
    pub frame_order_version: u64,
    /// Palette version for the rendered frame.
    pub palette_version: u64,
    /// Render options affecting the result.
    pub background: RenderBackground,
    /// Reference-layer inclusion flag.
    pub include_reference_layers: bool,
    /// Pass-through flag.
    pub allow_pass_through: bool,
    /// Versions of all layers/groups in the document (sorted by id).
    pub layer_versions: Vec<(LayerId, u64)>,
    /// Cels of the target frame whose content bounds intersect the tile (sorted by key).
    pub cels: Vec<CelDependency>,
}

/// Cache key for a final scene tile (no onion/preview overlays).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SceneTileKey {
    /// Document identifier.
    pub document_id: DocumentId,
    /// Frame identifier.
    pub frame_id: FrameId,
    /// Tile coordinates.
    pub tile_key: TileKey,
}

/// Immutable cached tile with its dependency tokens.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedSceneTile {
    /// Rendered RGBA8 surface (full canvas tile cell, edge cells clipped to canvas).
    pub surface: Surface,
    /// Dependency tokens computed at render time.
    pub deps: SceneTileDeps,
    /// LRU weight in bytes.
    pub weight: u64,
}

/// Cache counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Successful valid-tile hits.
    pub hits: u64,
    /// Lookups that produced no valid tile.
    pub misses: u64,
    /// Entries inserted.
    pub inserts: u64,
    /// LRU evictions due to byte budget.
    pub evictions: u64,
    /// Entries dropped because their dependency tokens no longer matched.
    pub stale_invalidations: u64,
    /// Entries removed by explicit invalidation.
    pub explicit_invalidations: u64,
    /// Inserts skipped because a single tile exceeded the cache budget.
    pub skipped_oversize: u64,
    /// Current number of entries.
    pub entries: usize,
    /// Current bytes held.
    pub bytes: u64,
}

#[derive(Clone, Debug)]
struct CacheEntry {
    tile: Arc<CachedSceneTile>,
    last_used: u64,
}

/// LRU cache of final scene tiles keyed by `(documentId, frameId, tileKey)`.
#[derive(Clone, Debug)]
pub struct SceneTileCache {
    entries: BTreeMap<SceneTileKey, CacheEntry>,
    max_bytes: u64,
    current_bytes: u64,
    tick: u64,
    stats: CacheStats,
}

impl Default for SceneTileCache {
    fn default() -> Self {
        Self::new(16 * 1024 * 1024)
    }
}

fn tile_cell_rect(tile_key: TileKey) -> IntRect {
    let x0 = i64::from(tile_key.tx) * i64::from(TileGeometry::TILE_SIZE);
    let y0 = i64::from(tile_key.ty) * i64::from(TileGeometry::TILE_SIZE);
    IntRect {
        x0,
        y0,
        x1: x0 + i64::from(TileGeometry::TILE_SIZE),
        y1: y0 + i64::from(TileGeometry::TILE_SIZE),
    }
}

impl SceneTileCache {
    /// Creates a cache with a byte budget.
    pub fn new(max_bytes: u64) -> Self {
        Self {
            entries: BTreeMap::new(),
            max_bytes,
            current_bytes: 0,
            tick: 0,
            stats: CacheStats::default(),
        }
    }

    /// Maximum cache budget in bytes.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Current bytes held.
    pub fn bytes(&self) -> u64 {
        self.current_bytes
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
    pub fn stats(&self) -> CacheStats {
        let mut stats = self.stats;
        stats.entries = self.entries.len();
        stats.bytes = self.current_bytes;
        stats
    }

    /// Clears all entries (counts as explicit invalidations).
    pub fn clear(&mut self) {
        let removed = self.entries.len() as u64;
        self.entries.clear();
        self.current_bytes = 0;
        self.stats.explicit_invalidations = self.stats.explicit_invalidations.saturating_add(removed);
    }

    fn record_removal(&mut self, key: &SceneTileKey, explicit: bool) -> Option<Arc<CachedSceneTile>> {
        let entry = self.entries.remove(key)?;
        self.current_bytes = self.current_bytes.saturating_sub(entry.tile.weight);
        if explicit {
            self.stats.explicit_invalidations = self.stats.explicit_invalidations.saturating_add(1);
        }
        Some(Arc::clone(&entry.tile))
    }

    /// Looks up a tile. Returns `None` (and drops the stale entry) when deps differ.
    pub fn get(&mut self, key: &SceneTileKey, expected_deps: &SceneTileDeps) -> Option<Arc<CachedSceneTile>> {
        let Some(entry) = self.entries.get(key) else {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return None;
        };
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
    pub fn put(&mut self, key: SceneTileKey, tile: Arc<CachedSceneTile>) -> bool {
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
            },
        );
        self.stats.inserts = self.stats.inserts.saturating_add(1);
        true
    }

    /// Invalidates one tile.
    pub fn invalidate_key(&mut self, key: &SceneTileKey) -> bool {
        self.record_removal(key, true).is_some()
    }

    /// Invalidates all cached tiles of one frame.
    pub fn invalidate_frame(&mut self, document_id: &DocumentId, frame_id: &FrameId) -> usize {
        let keys: Vec<SceneTileKey> = self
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

    /// Invalidates all cached tiles of one document.
    pub fn invalidate_document(&mut self, document_id: &DocumentId) -> usize {
        let keys: Vec<SceneTileKey> = self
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

    /// Invalidates cached tiles of `document_id`/`frame_id` intersecting `region`.
    pub fn invalidate_region(
        &mut self,
        document_id: &DocumentId,
        frame_id: &FrameId,
        region: &crate::geometry::Region,
    ) -> usize {
        if region.is_empty() {
            return 0;
        }
        let keys: Vec<SceneTileKey> = self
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
    /// This is an optimization on top of fail-safe deps: missing an invalidation
    /// only causes stale entries to be rejected on the next lookup.
    pub fn invalidate_dirty(&mut self, document_id: &DocumentId, dirty: &DirtySummary) {
        if dirty.is_empty() {
            return;
        }
        if dirty.structure_changed
            || dirty.palette_changed
            || (dirty.region.is_empty() && !dirty.layer_ids.is_empty() && dirty.frame_ids.is_empty())
        {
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
        } else if !dirty.frame_ids.is_empty() {
            for frame_id in &dirty.frame_ids {
                self.invalidate_frame(document_id, frame_id);
            }
        }
        for frame_id in &dirty.full_frames {
            self.invalidate_frame(document_id, frame_id);
        }
    }
}

pub(crate) fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn fnv1a_str(hash: u64, text: &str) -> u64 {
    fnv1a_update(fnv1a_update(hash, text.as_bytes()), &[0xff])
}

/// Deterministic scene token for a frame: changes on tree/layer/cel/palette or
/// frame order changes (used by UI tile caching as a cheap invalidation stamp).
pub fn scene_token(snapshot: &DocumentSnapshot, frame_id: &FrameId) -> CoreResult<String> {
    let document = snapshot.document();
    if document.sprite.frame_index(frame_id).is_none() {
        return Err(CoreError::new(
            ErrorCode::FrameNotFound,
            format!("Frame {frame_id} does not exist"),
        ));
    }
    let versions = snapshot.versions();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash = fnv1a_update(hash, &versions.tree_version.to_le_bytes());
    hash = fnv1a_update(hash, &versions.frame_order_version.to_le_bytes());
    hash = fnv1a_update(hash, &versions.palette_version(frame_id).to_le_bytes());
    let mut layers: Vec<(&str, u64)> = document
        .sprite
        .layers
        .iter()
        .map(|layer| (layer.id.as_str(), versions.layer_version(&layer.id)))
        .collect();
    layers.sort_by(|a, b| a.0.cmp(b.0));
    for (id, version) in layers {
        hash = fnv1a_str(hash, id);
        hash = fnv1a_update(hash, &version.to_le_bytes());
    }
    let mut cels: Vec<(String, u64, String)> = document
        .sprite
        .cels
        .iter()
        .filter(|cel| &cel.frame_id == frame_id)
        .map(|cel| {
            (
                format!("{}:{}", cel.layer_id.as_str(), cel.frame_id.as_str()),
                versions.cel_version(&cel.key()),
                cel.content_id.as_str().to_string(),
            )
        })
        .collect();
    cels.sort();
    for (key, version, content_id) in cels {
        hash = fnv1a_str(hash, &key);
        hash = fnv1a_update(hash, &version.to_le_bytes());
        hash = fnv1a_str(hash, &content_id);
    }
    Ok(format!("{hash:016x}"))
}

/// Computes fail-safe dependency tokens for a scene tile.
pub fn compute_scene_tile_deps(
    snapshot: &DocumentSnapshot,
    frame_id: &FrameId,
    tile_rect: IntRect,
    options: SceneTileOptions,
) -> CoreResult<SceneTileDeps> {
    let document = snapshot.document();
    if document.sprite.frame_index(frame_id).is_none() {
        return Err(CoreError::new(
            ErrorCode::FrameNotFound,
            format!("Frame {frame_id} does not exist"),
        ));
    }
    let versions = snapshot.versions();
    let mut layer_versions: Vec<(LayerId, u64)> = document
        .sprite
        .layers
        .iter()
        .map(|layer| (layer.id.clone(), versions.layer_version(&layer.id)))
        .collect();
    layer_versions.sort_by(|a, b| a.0.cmp(&b.0));

    let mut cels: Vec<CelDependency> = Vec::new();
    for cel in &document.sprite.cels {
        if &cel.frame_id != frame_id {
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
            // Missing content: keep dependency so any change invalidates and render can report the error.
            None => true,
        };
        if !intersects {
            continue;
        }
        let key = cel.key();
        cels.push(CelDependency {
            version: versions.cel_version(&key),
            key,
            content_id: cel.content_id.clone(),
        });
    }
    cels.sort_by(|a, b| a.key.cmp(&b.key));

    Ok(SceneTileDeps {
        tree_version: versions.tree_version,
        frame_order_version: versions.frame_order_version,
        palette_version: versions.palette_version(frame_id),
        background: options.background,
        include_reference_layers: options.include_reference_layers,
        allow_pass_through: options.allow_pass_through,
        layer_versions,
        cels,
    })
}
