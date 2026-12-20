//! P5 rendering cache tests: scene tokens, ephemeral preview tile cache
//! (TTL/LRU/deps isolation), cache-aware onion rendering and tile assembly.

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;

use pixora_core::color::ColorMode;
use pixora_core::document::{compute_state_hash, DocumentSnapshot, DocumentVersions};
use pixora_core::geometry::Region;
use pixora_core::history::DirtySummary;
use pixora_core::model::{CelKey, Frame, FrameTag, Layer, LayerKind, TagDirection};
use pixora_core::pixel::TileKey;
use pixora_core::ports::SystemClock;
use pixora_core::render::cache::{compute_scene_tile_deps, SceneTileOptions};
use pixora_core::render::preview_cache::{
    CachedPreviewTile, PreviewTileCache, PreviewTileDeps, PreviewTileKey,
};
use pixora_core::render::{
    preview_options_hash, preview_token, scene_token, Compositor, OnionSkinOptions, OnionSkinPosition,
    OnionSkinType, RenderBackground, RenderRequest, RenderService, SceneTileDeps, Surface,
};
use pixora_core::util::{ContentId, DocumentId, FrameId, JsonValue, LayerId, TagId};
use support::p2::*;

fn fid(name: &str) -> FrameId {
    FrameId::parse(name).unwrap()
}

fn lid(name: &str) -> LayerId {
    LayerId::parse(name).unwrap()
}

fn render_doc() -> pixora_core::model::Document {
    let mut doc = empty_doc(ColorMode::Rgba, 150, 100);
    insert_rgba_solid(&mut doc, "cnt_1", 80, 80, pixora_core::Rgba8::opaque(255, 40, 40));
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 0, 0, 255, 0);
    let mut top = Layer::new(lid("lyr_2"), LayerKind::Image, "Top", 1);
    top.parent_id = None;
    doc.sprite.layers.push(top);
    insert_rgba_solid(
        &mut doc,
        "cnt_2",
        90,
        50,
        pixora_core::Rgba8::new(40, 200, 255, 180),
    );
    doc.sprite.frames.push(Frame::new(fid("frm_2"), 100));
    doc.sprite.frames.push(Frame::new(fid("frm_3"), 150));
    push_cel(&mut doc, "lyr_1", "frm_2", "cnt_1", 55, 20, 255, 0);
    push_cel(&mut doc, "lyr_2", "frm_2", "cnt_2", 20, 30, 220, 0);
    insert_rgba_solid(&mut doc, "cnt_3", 40, 40, pixora_core::Rgba8::opaque(40, 220, 90));
    push_cel(&mut doc, "lyr_2", "frm_3", "cnt_3", 95, 45, 255, 0);
    push_cel(&mut doc, "lyr_1", "frm_3", "cnt_1", 10, 10, 180, 0);
    let mut tag = FrameTag::new(
        TagId::parse("tag_walk").unwrap(),
        "walk",
        fid("frm_1"),
        fid("frm_3"),
    );
    tag.direction = TagDirection::Forward;
    tag.repeat = 0;
    doc.sprite.tags.push(tag);
    doc
}

fn snapshot_with_versions(
    doc: &pixora_core::model::Document,
    versions: DocumentVersions,
) -> DocumentSnapshot {
    let hash = compute_state_hash(doc);
    DocumentSnapshot::from_parts(doc.clone(), versions, hash)
}

fn survey_doc() -> RenderRequest {
    RenderRequest::scene(fid("frm_2")).with_background(RenderBackground::Checker)
}

#[test]
fn scene_tokens_cache_hits_region_invalidation_and_tile_assembly() {
    let doc = render_doc();
    let snapshot = DocumentSnapshot::new(doc.clone());
    let mut service = RenderService::with_cache_budgets(
        p2_policy(),
        Arc::new(SystemClock::new()),
        4 * 1024 * 1024,
        1024 * 1024,
        5_000,
    );
    let request = survey_doc();
    let direct = Compositor::render(&doc, &request).unwrap();

    // Cold render fills the scene cache; second render is served from cache.
    let first = service.render(&snapshot, &request).unwrap();
    assert_eq!(first, direct);
    let stats = service.cache_stats();
    assert_eq!((stats.misses, stats.inserts, stats.hits), (6, 6, 0));
    let second = service.render(&snapshot, &request).unwrap();
    assert_eq!(second, direct);
    let stats = service.cache_stats();
    assert_eq!((stats.misses, stats.inserts, stats.hits), (6, 6, 6));
    assert_eq!(service.preview_cache_stats().entries, 0);

    // Deterministic scene token, unstable when content changes.
    let token = scene_token(&snapshot, &fid("frm_2")).unwrap();
    assert_eq!(token.len(), 16);
    assert_eq!(token, service.scene_token(&snapshot, &fid("frm_2")).unwrap());
    let mut changed_doc = doc.clone();
    insert_rgba_solid(
        &mut changed_doc,
        "cnt_4",
        20,
        20,
        pixora_core::Rgba8::opaque(1, 2, 3),
    );
    push_cel(&mut changed_doc, "lyr_2", "frm_2", "cnt_4", 0, 0, 255, 0);
    let mut versions = snapshot.versions().clone();
    versions.bump_cel(&CelKey::new(lid("lyr_2"), fid("frm_2")));
    let changed_snapshot = snapshot_with_versions(&changed_doc, versions);
    let changed_token = scene_token(&changed_snapshot, &fid("frm_2")).unwrap();
    assert_ne!(token, changed_token);
    assert_eq!(
        scene_token(&snapshot, &FrameId::parse("frm_missing").unwrap())
            .unwrap_err()
            .code,
        pixora_core::util::ErrorCode::FrameNotFound
    );

    // Applying the changed snapshot with bumped versions invalidates stale tiles on lookup.
    let changed_request = survey_doc();
    let changed_direct = Compositor::render(&changed_doc, &changed_request).unwrap();
    let updated = service.render(&changed_snapshot, &changed_request).unwrap();
    assert_eq!(updated, changed_direct);
    let stats = service.cache_stats();
    // The changed cel belonged to layer 2 of frame 2, intersecting four tiles.
    assert_eq!(stats.stale_invalidations, 4);
    assert_eq!(stats.hits, 8);
    assert_eq!(stats.misses, 10);

    // Region invalidation only drops intersecting tiles (region touches tile 0,0).
    let mut dirty = DirtySummary::empty();
    dirty.frame_ids.insert(fid("frm_2"));
    dirty.region = Region::from_int_rect(pixora_core::IntRect {
        x0: 0,
        y0: 0,
        x1: 64,
        y1: 64,
    });
    service.invalidate_dirty(&DocumentId::parse("doc_1").unwrap(), &dirty);
    let stats = service.cache_stats();
    assert_eq!(stats.entries, 5);
    assert!(stats.explicit_invalidations >= 1);
    assert_eq!(
        service.render(&changed_snapshot, &changed_request).unwrap(),
        changed_direct
    );
    let stats = service.cache_stats();
    assert_eq!(stats.hits, 13);
    assert_eq!(stats.misses, 11);

    // Full-frame dirty summary invalidates the whole frame.
    let mut full = DirtySummary::empty();
    full.frame_ids.insert(fid("frm_2"));
    full.full_frames.insert(fid("frm_2"));
    service.invalidate_dirty(&DocumentId::parse("doc_1").unwrap(), &full);
    assert_eq!(service.cache_stats().entries, 0);

    // Per-tile assembly equals the full-canvas render (edge tiles are clipped).
    let options = SceneTileOptions {
        background: RenderBackground::Checker,
        include_reference_layers: false,
        allow_pass_through: true,
    };
    let mut assembled = Surface::empty(150, 100);
    for ty in 0..2u32 {
        for tx in 0..3u32 {
            let tile = service
                .get_scene_tile(&snapshot, &fid("frm_2"), TileKey { tx, ty }, options)
                .unwrap();
            let expected_w = (150 - tx * 64).min(64);
            let expected_h = (100 - ty * 64).min(64);
            assert_eq!(
                (tile.surface.width(), tile.surface.height()),
                (expected_w, expected_h)
            );
            for y in 0..expected_h {
                for x in 0..expected_w {
                    if let Some(pixel) = tile.surface.get_pixel(x, y) {
                        assembled.set_pixel(tx * 64 + x, ty * 64 + y, pixel);
                    }
                }
            }
        }
    }
    assert_eq!(assembled, direct);
    let deps = compute_scene_tile_deps(
        &snapshot,
        &fid("frm_2"),
        pixora_core::IntRect {
            x0: 0,
            y0: 0,
            x1: 64,
            y1: 64,
        },
        options,
    )
    .unwrap();
    assert_eq!(deps.background, RenderBackground::Checker);

    // Region render matches the corresponding sub-rect of the full render.
    let region_request = RenderRequest::scene(fid("frm_2"))
        .with_background(RenderBackground::Checker)
        .with_region(pixora_core::Rect::new(50, 40, 80, 50));
    let region_surface = service.render(&snapshot, &region_request).unwrap();
    let region_direct = Compositor::render(&doc, &region_request).unwrap();
    assert_eq!(region_surface, region_direct);
}

#[test]
fn preview_tile_cache_onion_matches_direct_and_is_isolated() {
    let doc = render_doc();
    let snapshot = DocumentSnapshot::new(doc.clone());
    let mut service = RenderService::with_cache_budgets(
        p2_policy(),
        Arc::new(SystemClock::new()),
        2 * 1024 * 1024,
        512 * 1024,
        2_000,
    );
    let onion = OnionSkinOptions::enabled()
        .with_frames(1, 1)
        .with_kind(OnionSkinType::RedBlueTint)
        .with_position(OnionSkinPosition::Behind);
    let request = RenderRequest::scene(fid("frm_2"))
        .with_background(RenderBackground::Transparent)
        .with_onion_skin(onion.clone());
    let direct = Compositor::render(&doc, &request).unwrap();
    assert_eq!(service.render_direct(&snapshot, &request).unwrap(), direct);
    assert_eq!(Compositor::render_parallel(&doc, &request, 3).unwrap(), direct);

    // Onion render uses only the preview cache; scene cache stays empty.
    let first = service.render(&snapshot, &request).unwrap();
    assert_eq!(first, direct);
    let scene_stats = service.cache_stats();
    assert_eq!(
        (scene_stats.entries, scene_stats.hits, scene_stats.misses),
        (0, 0, 0)
    );
    let preview_stats = service.preview_cache_stats();
    assert_eq!((preview_stats.misses, preview_stats.inserts), (6, 6));
    assert_eq!(service.preview_cache_stats().entries, 6);
    assert!(service.preview_cache().bytes() > 0);
    assert!(service.preview_cache().bytes() <= service.preview_cache_stats().bytes);
    assert_eq!(service.preview_cache().ttl_ms(), 2_000);

    let second = service.render(&snapshot, &request).unwrap();
    assert_eq!(second, direct);
    let preview_stats = service.preview_cache_stats();
    assert_eq!((preview_stats.hits, preview_stats.misses), (6, 6));
    assert_eq!(service.cache_stats().entries, 0);

    // Preview options change both the hash and the preview token; scene token is stable.
    let token_a = preview_token(&snapshot, &request).unwrap();
    let scene_tok = scene_token(&snapshot, &fid("frm_2")).unwrap();
    let mut merged_request = request.clone();
    merged_request.onion_skin = Some(onion.clone().with_kind(OnionSkinType::Merge));
    assert_ne!(
        preview_options_hash(&request),
        preview_options_hash(&merged_request)
    );
    assert_ne!(token_a, preview_token(&snapshot, &merged_request).unwrap());
    assert_eq!(scene_token(&snapshot, &fid("frm_2")).unwrap(), scene_tok);
    let mut positioned = request.clone();
    positioned.onion_skin = Some(onion.clone().with_position(OnionSkinPosition::InFront));
    assert_ne!(
        preview_token(&snapshot, &request).unwrap(),
        preview_token(&snapshot, &positioned).unwrap()
    );

    // Editing a ghost frame (previous frame 1, not the target frame 2) invalidates
    // preview tiles fail-safely on the next lookup and produces the fresh image.
    let mut ghost_doc = doc.clone();
    let ghost_content = ContentId::parse("cnt_4").unwrap();
    insert_rgba_solid(
        &mut ghost_doc,
        "cnt_4",
        30,
        30,
        pixora_core::Rgba8::opaque(255, 255, 0),
    );
    let cel = ghost_doc
        .sprite
        .cels
        .iter_mut()
        .find(|cel| cel.layer_id == lid("lyr_1") && cel.frame_id == fid("frm_1"))
        .unwrap();
    cel.content_id = ghost_content;
    let mut versions = snapshot.versions().clone();
    versions.bump_cel(&CelKey::new(lid("lyr_1"), fid("frm_1")));
    let ghost_snapshot = snapshot_with_versions(&ghost_doc, versions);
    let ghost_direct = Compositor::render(&ghost_doc, &request).unwrap();
    assert_ne!(ghost_direct, direct);
    let updated = service.render(&ghost_snapshot, &request).unwrap();
    assert_eq!(updated, ghost_direct);
    let preview_stats = service.preview_cache_stats();
    // The edited ghost cel intersects four tiles; the two right tiles stay cached.
    assert_eq!(preview_stats.stale_invalidations, 4);
    assert_eq!(preview_stats.hits, 8);

    // TTL expiry is evaluated against the passed wall-clock time.
    let now = 10_000u64;
    let tile_key = TileKey { tx: 0, ty: 1 };
    let tile = service
        .get_preview_tile(&snapshot, &request, tile_key, now)
        .unwrap();
    assert_eq!(tile.surface.width(), 64);
    assert_eq!(tile.surface.height(), 36);
    // Same entry at now + ttl - 1 hits; at now + ttl it expires.
    assert!(service
        .get_preview_tile(&snapshot, &request, tile_key, now + 1_999)
        .is_ok());
    let before_expired = service.preview_cache_stats().expired;
    service
        .get_preview_tile(&snapshot, &request, tile_key, now + 2_000)
        .unwrap();
    assert_eq!(service.preview_cache_stats().expired, before_expired + 1);

    // Scene-cache request after onion requests is still a cold miss (caches are separate).
    let mut fresh = RenderService::with_cache_budgets(
        p2_policy(),
        Arc::new(SystemClock::new()),
        2 * 1024 * 1024,
        1,
        2_000,
    );
    // Tiny preview budget: oversized preview tiles are skipped, scene cache still works.
    let scene_request = survey_doc();
    assert_eq!(
        fresh.render(&snapshot, &scene_request).unwrap(),
        Compositor::render(&doc, &scene_request).unwrap()
    );
    assert_eq!(fresh.cache_stats().entries, 6);
    fresh.render(&snapshot, &request).unwrap();
    assert!(fresh.preview_cache_stats().skipped_oversize >= 1);
    assert_eq!(fresh.preview_cache_stats().entries, 0);
    assert_eq!(fresh.cache_stats().entries, 6);
    let _ = JsonValue::Null;
}

fn dummy_deps(seed: u64) -> PreviewTileDeps {
    PreviewTileDeps {
        scene: SceneTileDeps {
            tree_version: seed,
            frame_order_version: 1,
            palette_version: 1,
            background: RenderBackground::Transparent,
            include_reference_layers: false,
            allow_pass_through: true,
            layer_versions: Vec::new(),
            cels: Vec::new(),
        },
        options_hash: seed,
        frames: Vec::new(),
    }
}

fn dummy_tile(seed: u64, weight: u64) -> Arc<CachedPreviewTile> {
    Arc::new(CachedPreviewTile {
        surface: Surface::empty(8, 8),
        deps: dummy_deps(seed),
        weight,
    })
}

fn dummy_key(tx: u32, ty: u32, options_hash: u64) -> PreviewTileKey {
    PreviewTileKey {
        document_id: DocumentId::parse("doc_1").unwrap(),
        frame_id: fid("frm_1"),
        tile_key: TileKey { tx, ty },
        options_hash,
    }
}

#[test]
fn preview_cache_lru_ttl_stale_and_explicit_invalidation_units() {
    let mut cache = PreviewTileCache::new(512, 1_000);
    assert_eq!(cache.ttl_ms(), 1_000);
    assert_eq!(cache.max_bytes(), 512);
    let k0 = dummy_key(0, 0, 1);
    let k1 = dummy_key(1, 0, 1);
    let k2 = dummy_key(2, 0, 1);

    // Insert two tiles (256 bytes each) and touch k0 so k1 becomes LRU.
    assert!(cache.put(k0.clone(), dummy_tile(1, 256), 100));
    assert!(cache.put(k1.clone(), dummy_tile(1, 256), 100));
    assert!(cache.get(&k0, &dummy_deps(1), 150).is_some());
    // Third tile evicts k1.
    assert!(cache.put(k2.clone(), dummy_tile(1, 256), 150));
    let stats = cache.stats();
    assert_eq!(
        (stats.hits, stats.misses, stats.evictions, stats.entries),
        (1, 0, 1, 2)
    );
    assert_eq!(stats.bytes, 512);
    assert!(cache.get(&k1, &dummy_deps(1), 150).is_none());
    assert_eq!(cache.stats().misses, 1);

    // Dependency mismatch drops the entry as stale.
    assert!(cache.get(&k0, &dummy_deps(2), 150).is_none());
    assert_eq!(cache.stats().stale_invalidations, 1);
    assert_eq!(cache.len(), 1);

    // TTL expiry.
    assert!(cache.get(&k2, &dummy_deps(1), 1_149).is_some());
    assert!(cache.get(&k2, &dummy_deps(1), 1_150).is_none());
    assert_eq!(cache.stats().expired, 1);
    assert!(cache.is_empty());

    // Oversize rejection and explicit invalidation APIs.
    assert!(!cache.put(k0.clone(), dummy_tile(1, 600), 200));
    assert_eq!(cache.stats().skipped_oversize, 1);
    let k3 = dummy_key(0, 1, 1);
    let k4 = dummy_key(3, 0, 2);
    cache.put(k0.clone(), dummy_tile(1, 200), 200);
    cache.put(k3.clone(), dummy_tile(1, 200), 200);
    cache.put(k4.clone(), dummy_tile(1, 200), 200);
    assert_eq!(cache.len(), 2); // budget 512: third insert evicted LRU (k0)
    cache.put(k0.clone(), dummy_tile(1, 100), 200);
    cache.clear();
    assert!(cache.is_empty());
    let _ = cache.invalidate_key(&dummy_key(9, 9, 9));

    // Dirty invalidation: document-wide for structural/palette changes, frame-wide otherwise.
    let mut big = PreviewTileCache::new(10_000, 1_000);
    big.put(dummy_key(0, 0, 1), dummy_tile(1, 100), 0);
    big.put(dummy_key(0, 0, 2), dummy_tile(2, 100), 0);
    big.put(dummy_key(1, 0, 1), dummy_tile(3, 100), 0);
    let doc_id = DocumentId::parse("doc_1").unwrap();
    let mut dirty = DirtySummary::empty();
    dirty.frame_ids = BTreeSet::from([fid("frm_1")]);
    big.invalidate_dirty(&doc_id, &dirty);
    assert!(big.is_empty());
    big.put(dummy_key(0, 0, 1), dummy_tile(1, 100), 0);
    big.put(dummy_key(0, 0, 2), dummy_tile(2, 100), 0);
    let mut structural = DirtySummary::empty();
    structural.structure_changed = true;
    structural.frame_ids = BTreeSet::from([fid("frm_1")]);
    big.invalidate_dirty(&doc_id, &structural);
    assert!(big.is_empty());
    let _ = (fid("frm_9"), lid("lyr_x"));
}
