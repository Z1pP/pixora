//! Interactive render tiles API (`get_render_tiles`) for Canvas View / UI.
//!
//! Scene tiles come from the shared `SceneTileCache`; onion-skin tiles come
//! from the ephemeral `PreviewTileCache`; transaction overlays are rendered
//! directly and never pollute caches.

use pixora_core::document::DocumentSnapshot;
use pixora_core::geometry::IntRect;
use pixora_core::model::Document;
use pixora_core::pixel::{TileGeometry, TileKey};
use pixora_core::render::{
    preview_options_hash, preview_token, CacheStats, OnionSkinOptions, RenderBackground, RenderRequest,
    SceneTileOptions,
};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue};

use crate::app::PixoraApp;
use crate::base64::base64_encode;
use crate::ops_preview::{parse_background, parse_onion_value};
use crate::params::{bool_or, field_error, parse_rect};
use crate::types::{scope, CallOptions};

/// Maximum number of tiles returned by one `get_render_tiles` call.
pub const MAX_RENDER_TILES: usize = 256;
/// Maximum tile coordinate accepted in requests.
const MAX_TILE_COORD: i64 = 1_000_000;

fn frame_from_ids(
    doc: &Document,
    params: &JsonValue,
    active: Option<&FrameId>,
) -> CoreResult<(FrameId, usize)> {
    crate::mutations::resolve_frame_in(doc, params, active, true)?
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))
}

fn cache_stats_json(stats: &CacheStats) -> JsonValue {
    JsonValue::object([
        ("hits", stats.hits.into()),
        ("misses", stats.misses.into()),
        ("inserts", stats.inserts.into()),
        ("evictions", stats.evictions.into()),
        ("stale_invalidations", stats.stale_invalidations.into()),
        ("explicit_invalidations", stats.explicit_invalidations.into()),
        ("skipped_oversize", stats.skipped_oversize.into()),
        ("entries", (stats.entries as u64).into()),
        ("bytes", stats.bytes.into()),
    ])
}

fn parse_tiles(value: &JsonValue, canvas_w: u32, canvas_h: u32) -> CoreResult<Vec<TileKey>> {
    let Some(items) = value.as_array() else {
        return Err(field_error("tiles", "tiles must be an array"));
    };
    if items.is_empty() {
        return Err(field_error("tiles", "tiles must not be empty"));
    }
    if items.len() > MAX_RENDER_TILES {
        return Err(CoreError::limit_exceeded(format!(
            "At most {MAX_RENDER_TILES} tiles may be requested at once"
        ))
        .with_details(JsonValue::object([
            ("limit", (MAX_RENDER_TILES as u64).into()),
            ("actual", (items.len() as u64).into()),
        ])));
    }
    let mut out: Vec<TileKey> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else {
            return Err(field_error(
                &format!("tiles[{index}]"),
                "tile must be an object {tx, ty}",
            ));
        };
        for key in object.keys() {
            if key != "tx" && key != "ty" {
                return Err(field_error(
                    &format!("tiles[{index}].{key}"),
                    "unknown tile field",
                ));
            }
        }
        let tx = item
            .get("tx")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| field_error(&format!("tiles[{index}].tx"), "tx must be an integer"))?;
        let ty = item
            .get("ty")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| field_error(&format!("tiles[{index}].ty"), "ty must be an integer"))?;
        if !(0..=MAX_TILE_COORD).contains(&tx) || !(0..=MAX_TILE_COORD).contains(&ty) {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("Tile ({tx}, {ty}) is out of range"),
            )
            .with_details(JsonValue::object([("field", format!("tiles[{index}]").into())])));
        }
        let x0 = (tx as u64).saturating_mul(u64::from(TileGeometry::TILE_SIZE));
        let y0 = (ty as u64).saturating_mul(u64::from(TileGeometry::TILE_SIZE));
        if x0 >= u64::from(canvas_w) || y0 >= u64::from(canvas_h) {
            return Err(field_error(
                &format!("tiles[{index}]"),
                format!("tile ({tx}, {ty}) lies outside the canvas"),
            ));
        }
        let key = TileKey {
            tx: tx as u32,
            ty: ty as u32,
        };
        if !out.contains(&key) {
            out.push(key);
        }
    }
    Ok(out)
}

fn tiles_for_region(region: &IntRect, canvas_w: u32, canvas_h: u32) -> CoreResult<Vec<TileKey>> {
    let canvas = IntRect {
        x0: 0,
        y0: 0,
        x1: i64::from(canvas_w),
        y1: i64::from(canvas_h),
    };
    let Some(clipped) = region.intersection(&canvas) else {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            "Region does not intersect the canvas",
        ));
    };
    let tile_size = i64::from(TileGeometry::TILE_SIZE);
    let first_tx = clipped.x0 / tile_size;
    let first_ty = clipped.y0 / tile_size;
    let last_tx = (clipped.x1 - 1) / tile_size;
    let last_ty = (clipped.y1 - 1) / tile_size;
    let cols = (last_tx - first_tx + 1) as usize;
    let rows = (last_ty - first_ty + 1) as usize;
    let total = cols.saturating_mul(rows);
    if total > MAX_RENDER_TILES {
        return Err(CoreError::limit_exceeded(format!(
            "Region covers {total} tiles, limit is {MAX_RENDER_TILES}"
        ))
        .with_details(JsonValue::object([
            ("limit", (MAX_RENDER_TILES as u64).into()),
            ("actual", (total as u64).into()),
        ])));
    }
    let mut out = Vec::with_capacity(total);
    for ty in first_ty..=last_ty {
        for tx in first_tx..=last_tx {
            out.push(TileKey {
                tx: tx as u32,
                ty: ty as u32,
            });
        }
    }
    Ok(out)
}

fn tile_json(tile_key: TileKey, surface: &pixora_core::render::Surface, token: &str) -> JsonValue {
    let x = u64::from(tile_key.tx) * u64::from(TileGeometry::TILE_SIZE);
    let y = u64::from(tile_key.ty) * u64::from(TileGeometry::TILE_SIZE);
    JsonValue::object([
        ("tx", i64::from(tile_key.tx).into()),
        ("ty", i64::from(tile_key.ty).into()),
        ("x", (x as i64).into()),
        ("y", (y as i64).into()),
        ("width", i64::from(surface.width()).into()),
        ("height", i64::from(surface.height()).into()),
        ("rgba_base64", base64_encode(surface.bytes()).into()),
        ("token", token.into()),
    ])
}

fn render_tiles(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, false)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(CoreError::new(
            ErrorCode::DocumentNotFound,
            format!("Document {doc_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "document".into()),
            ("id", doc_id.as_str().into()),
        ])));
    }
    let context = app.context_for(
        &options.principal,
        &doc_id,
        app.combine_context_id(params, options)?.as_ref(),
    )?;
    let tx_id = app.combine_tx_id(params, options)?;
    let allow_ui_staged = bool_or(params, "include_staged", false)?;
    let (doc, revision, staged) = {
        let (doc_ref, revision, staged) =
            app.read_view_scoped(&doc_id, tx_id.as_ref(), &options.principal, allow_ui_staged)?;
        (doc_ref.clone(), revision, staged)
    };
    let (frame_id, frame_index) = frame_from_ids(&doc, params, context.active_frame_id.as_ref())?;
    let canvas_w = doc.sprite.canvas.width;
    let canvas_h = doc.sprite.canvas.height;

    let empty = JsonValue::empty_object();
    let options_obj = match params.get("options") {
        None | Some(JsonValue::Null) => &empty,
        Some(value @ JsonValue::Object(_)) => value,
        Some(_) => return Err(field_error("options", "options must be an object")),
    };
    if let Some(map) = options_obj.as_object() {
        for key in map.keys() {
            if !matches!(
                key.as_str(),
                "background" | "include_reference_layers" | "allow_pass_through" | "onion_skin"
            ) {
                return Err(field_error(&format!("options.{key}"), "Unknown render option"));
            }
        }
    }
    let background = parse_background(options_obj)?;
    let include_reference = bool_or(options_obj, "include_reference_layers", false)?;
    let allow_pass_through = bool_or(options_obj, "allow_pass_through", true)?;
    let onion: Option<OnionSkinOptions> =
        parse_onion_value(&app.policy, &doc, options_obj.get("onion_skin"), "frame")?;

    let has_tiles = params.get("tiles").is_some_and(|v| !v.is_null());
    let has_region = params.get("region").is_some_and(|v| !v.is_null());
    if has_tiles && has_region {
        return Err(field_error("tiles", "tiles and region are mutually exclusive"));
    }
    let tile_keys: Vec<TileKey> = if has_tiles {
        parse_tiles(params.get("tiles").expect("checked"), canvas_w, canvas_h)?
    } else if has_region {
        let rect = parse_rect(params.get("region").expect("checked"), "region")?;
        let region = rect
            .to_int_rect()
            .ok_or_else(|| CoreError::new(ErrorCode::OutOfBounds, "Region is empty or out of range"))?;
        tiles_for_region(&region, canvas_w, canvas_h)?
    } else {
        return Err(field_error("tiles", "Provide either tiles or region"));
    };

    let request = RenderRequest {
        frame_id: frame_id.clone(),
        region: None,
        background,
        include_reference_layers: include_reference,
        allow_pass_through,
        onion_skin: onion.clone(),
    };
    let mut tiles = Vec::with_capacity(tile_keys.len());
    let (scene_token_value, render_token) = if staged {
        let committed_like = DocumentSnapshot::new(doc.clone());
        let scene_tok = committed_like.state_hash().to_string();
        let tx_label = tx_id.as_ref().map_or("", |id| id.as_str());
        let effective = format!(
            "staged:{tx_label}:{scene_tok}:{:016x}",
            preview_options_hash(&request)
        );
        for tile_key in &tile_keys {
            let (_, surface) = app.render.render_tile_uncached(&doc, &request, *tile_key)?;
            tiles.push(tile_json(*tile_key, &surface, &effective));
        }
        (scene_tok, effective)
    } else {
        let snapshot = app
            .documents
            .get(&doc_id)
            .ok_or_else(|| {
                CoreError::new(
                    ErrorCode::DocumentNotFound,
                    format!("Document {doc_id} not found"),
                )
            })?
            .engine
            .snapshot();
        let scene_tok = pixora_core::render::scene_token(&snapshot, &frame_id)?;
        if onion.as_ref().is_some_and(|options| options.enabled) {
            let effective = preview_token(&snapshot, &request)?;
            let now_ms = app.clock.now_unix_ms();
            for tile_key in &tile_keys {
                let tile = app
                    .render
                    .get_preview_tile(&snapshot, &request, *tile_key, now_ms)?;
                tiles.push(tile_json(*tile_key, &tile.surface, &effective));
            }
            (scene_tok, effective)
        } else {
            let scene_options = SceneTileOptions {
                background,
                include_reference_layers: include_reference,
                allow_pass_through,
            };
            let default_scene_options =
                background == RenderBackground::Transparent && !include_reference && allow_pass_through;
            let effective = if default_scene_options {
                scene_tok.clone()
            } else {
                format!("{scene_tok}:{:016x}", preview_options_hash(&request))
            };
            for tile_key in &tile_keys {
                let tile = app
                    .render
                    .get_scene_tile(&snapshot, &frame_id, *tile_key, scene_options)?;
                tiles.push(tile_json(*tile_key, &tile.surface, &effective));
            }
            (scene_tok, effective)
        }
    };

    let cache = JsonValue::object([
        ("scene", cache_stats_json(&app.render.cache_stats())),
        ("preview", app.render.preview_cache_stats().to_json()),
    ]);
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("frame_id", frame_id.as_str().to_string().into()),
        ("frame_index", frame_index.into()),
        ("tile_size", i64::from(TileGeometry::TILE_SIZE).into()),
        ("staged", staged.into()),
        (
            "preview",
            onion.as_ref().is_some_and(|options| options.enabled).into(),
        ),
        ("scene_token", scene_token_value.into()),
        ("render_token", render_token.into()),
        ("tiles", JsonValue::array(tiles)),
        ("cache", cache),
        ("warnings", JsonValue::array([])),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "get_render_tiles" => render_tiles(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown render operation: {other}"),
        )),
    }
}

/// Exposes current render cache counters as JSON (diagnostics/tests/benchmarks).
pub fn render_cache_stats(app: &PixoraApp) -> JsonValue {
    JsonValue::object([
        ("scene", cache_stats_json(&app.render.cache_stats())),
        ("preview", app.render.preview_cache_stats().to_json()),
    ])
}

/// Exposes the `PreviewTileCache` size/budget for diagnostics.
pub fn render_cache_limits(app: &PixoraApp) -> JsonValue {
    let scene = app.render.cache();
    let preview = app.render.preview_cache();
    JsonValue::object([
        ("scene_max_bytes", scene.max_bytes().into()),
        ("preview_max_bytes", preview.max_bytes().into()),
        ("preview_ttl_ms", preview.ttl_ms().into()),
    ])
}
