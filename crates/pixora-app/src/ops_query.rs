//! Read-only queries: document/sprite inspection, layers, pixels, selection,
//! timeline/animation, palettes and artifacts.

use std::collections::BTreeSet;

use pixora_core::model::Document;
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, JsonValue, LayerId, ToJson};

use crate::app::{ordered_layers_bottom_up, OpEnv, PixoraApp};
use crate::base64::base64_encode;
use crate::mutations::animation::{tag_frame_indices, tag_json};
use crate::mutations::draw::read_cel_pixel;
use crate::mutations::layer_is_hidden;
use crate::mutations::selection::selection_json;
use crate::params::{
    bool_or, field_error, opt_array, opt_i64, opt_str, parse_artifact_id, parse_layer_id, parse_palette_id,
    req_i64, req_str,
};
use crate::types::{scope, CallOptions, EditingContext, PrincipalKind};

fn read_doc<'a>(
    app: &'a PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<(DocumentId, &'a Document, u64, bool)> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let tx_id = app.combine_tx_id(params, options)?;
    let (doc, revision, staged) = app.read_view(&doc_id, tx_id.as_ref(), &options.principal)?;
    Ok((doc_id, doc, revision, staged))
}

fn resolve_context(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
    doc_id: &DocumentId,
) -> CoreResult<EditingContext> {
    let cid = app.combine_context_id(params, options)?;
    app.context_for(&options.principal, doc_id, cid.as_ref())
}

fn op_env_from(app: &PixoraApp, _options: &CallOptions, context: &EditingContext) -> OpEnv {
    OpEnv {
        policy: std::sync::Arc::clone(&app.policy),
        ids: std::sync::Arc::clone(&app.ids),
        principal_kind: _options.principal.kind,
        context: context.clone(),
        workspace_roots: app.workspace_roots.clone(),
    }
}

fn canvas_json(doc: &Document) -> JsonValue {
    JsonValue::object([
        ("width", i64::from(doc.sprite.canvas.width).into()),
        ("height", i64::from(doc.sprite.canvas.height).into()),
        (
            "pixel_ratio",
            JsonValue::object([
                ("w", i64::from(doc.sprite.canvas.pixel_ratio.w).into()),
                ("h", i64::from(doc.sprite.canvas.pixel_ratio.h).into()),
            ]),
        ),
    ])
}

fn frame_start_ms(doc: &Document, frame_index: usize) -> u64 {
    doc.sprite
        .frames
        .iter()
        .take(frame_index)
        .map(|f| u64::from(f.duration_ms))
        .sum()
}

fn document_info(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let _context = resolve_context(app, params, options, &doc_id)?;
    let (doc_id, doc, revision, _staged) = read_doc(app, params, options)?;
    let entry = app.doc(&doc_id)?;
    let counts = JsonValue::object([
        ("layers", doc.sprite.layers.len().into()),
        ("frames", doc.sprite.frames.len().into()),
        ("tags", doc.sprite.tags.len().into()),
        ("palettes", doc.sprite.palette_set.palettes.len().into()),
        (
            "active_transaction",
            entry
                .active
                .as_ref()
                .map_or(JsonValue::Null, |a| a.id.as_str().to_string().into()),
        ),
    ]);
    let saved = entry.engine.saved_state();
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("title", doc.metadata.title.clone().unwrap_or_default().into()),
        ("canvas", canvas_json(doc)),
        ("color_mode", doc.sprite.color_mode.as_str().into()),
        ("color_space", doc.sprite.color_space.as_str().into()),
        ("revision", revision.into()),
        ("counts", counts),
        (
            "selection",
            JsonValue::object([
                ("non_empty", (!doc.selection.is_empty()).into()),
                (
                    "bounds",
                    doc.selection.bounds.map_or(JsonValue::Null, |r| r.to_json()),
                ),
            ]),
        ),
        (
            "saved",
            JsonValue::object([
                ("is_modified", entry.engine.is_modified().into()),
                (
                    "saved_revision",
                    entry.saved_revision.map_or(JsonValue::Null, |r| r.into()),
                ),
                (
                    "saved_entry_id",
                    saved
                        .entry_id
                        .as_ref()
                        .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
                ),
                ("saved_lost", saved.lost.into()),
            ]),
        ),
        ("created_at", entry.created_at_ms.into()),
        ("modified_at", entry.modified_at_ms.into()),
        (
            "metadata",
            JsonValue::object([
                (
                    "title",
                    doc.metadata.title.clone().map_or(JsonValue::Null, Into::into),
                ),
                (
                    "app_version",
                    doc.metadata
                        .app_version
                        .clone()
                        .map_or(JsonValue::Null, Into::into),
                ),
            ]),
        ),
    ]);
    if let Some(active) = &entry.active {
        data.insert(
            "lease",
            JsonValue::object([(
                "holder",
                JsonValue::object([
                    ("kind", active.holder_kind.as_str().into()),
                    ("transaction_id", active.id.as_str().to_string().into()),
                    ("expires_at", active.expires_at_ms.into()),
                    ("label", active.label.clone().into()),
                ]),
            )]),
        );
    }
    if let Some(path) = &entry.source_path {
        data.insert("source_path", path.clone());
    }
    Ok(data)
}

fn layer_summary(doc: &Document, layer: &pixora_core::model::Layer) -> JsonValue {
    let mut obj = JsonValue::object([
        ("id", layer.id.as_str().to_string().into()),
        ("kind", layer.kind.as_str().into()),
        ("name", layer.name.clone().into()),
        ("order", layer.order.into()),
        ("visible", layer.flags.visible.into()),
        ("locked", layer.flags.locked.into()),
        ("background", layer.flags.background.into()),
        ("continuous", layer.flags.continuous.into()),
        ("collapsed", layer.flags.collapsed.into()),
        ("opacity", i64::from(layer.opacity).into()),
        ("blend_mode", layer.blend_mode.as_str().into()),
        ("clipping", layer.clipping.into()),
        (
            "has_children",
            doc.sprite
                .layers
                .iter()
                .any(|child| child.parent_id.as_ref() == Some(&layer.id))
                .into(),
        ),
        (
            "cel_count",
            doc.sprite
                .cels
                .iter()
                .filter(|cel| cel.layer_id == layer.id)
                .count()
                .into(),
        ),
    ]);
    if let Some(parent_id) = &layer.parent_id {
        obj.insert("parent_id", parent_id.as_str().to_string());
    }
    obj
}

fn parse_cursor(cursor: &str, prefix: &str) -> CoreResult<(String, usize)> {
    let Some(rest) = cursor.strip_prefix(prefix) else {
        return Err(field_error("cursor", "Malformed cursor"));
    };
    let Some((token, offset)) = rest.rsplit_once(':') else {
        return Err(field_error("cursor", "Malformed cursor"));
    };
    let offset = offset
        .parse::<usize>()
        .map_err(|_| field_error("cursor", "Malformed cursor offset"))?;
    Ok((token.to_string(), offset))
}

fn page_limit(app: &PixoraApp, params: &JsonValue, key: &str, default: i64) -> CoreResult<usize> {
    let value = opt_i64(params, key)?.unwrap_or(default);
    let max = i64::from(app.policy.limits.max_page_size);
    if value < 1 || value > max {
        return Err(
            CoreError::new(ErrorCode::ValueOutOfRange, format!("{key} must be in 1..={max}"))
                .with_details(JsonValue::object([("field", key.into())])),
        );
    }
    Ok(value as usize)
}

#[allow(clippy::too_many_lines)]
fn document_structure(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let (_doc_id, doc, revision, _staged) = read_doc(app, params, options)?;
    let mut sections: BTreeSet<String> = BTreeSet::new();
    if let Some(items) = opt_array(params, "sections")? {
        for item in items {
            let Some(name) = item.as_str() else {
                return Err(field_error("sections", "sections items must be strings"));
            };
            if !matches!(
                name,
                "canvas" | "layers" | "frames" | "tags" | "palettes" | "cels" | "settings" | "metadata"
            ) {
                return Err(field_error("sections", format!("Unknown section: {name}")));
            }
            sections.insert(name.to_string());
        }
    } else {
        for name in ["canvas", "layers", "frames", "tags", "palettes"] {
            sections.insert(name.to_string());
        }
    }
    let include_cels = bool_or(params, "include_cels", false)? || sections.contains("cels");
    let default_limit = i64::from(app.policy.limits.default_page_size).max(1);
    let layer_limit = page_limit(app, params, "layer_limit", default_limit)?;
    let frame_limit = page_limit(app, params, "frame_limit", default_limit)?;
    let cel_limit = page_limit(app, params, "cel_limit", default_limit)?;
    let frame_from_value = opt_i64(params, "frame_from")?.unwrap_or(0);
    if frame_from_value < 0 {
        return Err(field_error("frame_from", "frame_from must be >= 0"));
    }
    let frame_from = frame_from_value as usize;
    let cursor = opt_str(params, "cursor")?;
    let (cel_offset, layer_offset) = match cursor {
        Some(cursor) => {
            let (token, offset) = parse_cursor(cursor, "cs:")?;
            if token != revision.to_string() {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "Structure cursor is stale; re-read the structure",
                ));
            }
            (offset, 0usize)
        }
        None => (0usize, 0usize),
    };
    let mut truncated = JsonValue::empty_object();
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
    ]);
    if sections.contains("canvas") {
        data.insert("canvas", canvas_json(doc));
    }
    if sections.contains("layers") || sections.contains("cels") {
        let ordered = ordered_layers_bottom_up(doc);
        let page: Vec<JsonValue> = ordered
            .iter()
            .skip(layer_offset)
            .take(layer_limit)
            .map(|layer| layer_summary(doc, layer))
            .collect();
        if ordered.len() > layer_offset + page.len() {
            truncated.insert("layers", true);
        }
        if sections.contains("layers") {
            data.insert("layers", JsonValue::Array(page));
        }
    }
    if sections.contains("frames") {
        let total = doc.sprite.frames.len();
        let items: Vec<JsonValue> = doc
            .sprite
            .frames
            .iter()
            .enumerate()
            .skip(frame_from)
            .take(frame_limit)
            .map(|(index, frame)| {
                JsonValue::object([
                    ("frame_id", frame.id.as_str().to_string().into()),
                    ("index", index.into()),
                    ("duration_ms", i64::from(frame.duration_ms).into()),
                ])
            })
            .collect();
        let next_frame_from = frame_from + items.len();
        let mut frames_obj = JsonValue::object([("items", JsonValue::Array(items)), ("total", total.into())]);
        if next_frame_from < total {
            frames_obj.insert("next_frame_from", next_frame_from);
            truncated.insert("frames", true);
        }
        data.insert("frames", frames_obj);
    }
    if sections.contains("tags") {
        data.insert(
            "tags",
            JsonValue::array(doc.sprite.tags.iter().map(|tag| tag_json(doc, tag))),
        );
    }
    if sections.contains("palettes") {
        let active_frame = doc
            .sprite
            .frames
            .first()
            .map(|f| f.id.clone())
            .unwrap_or_else(|| doc.sprite.frames[0].id.clone());
        let active_id = doc.sprite.active_palette_id(&active_frame).cloned();
        let palettes: Vec<JsonValue> = doc
            .sprite
            .palette_set
            .palettes
            .iter()
            .map(|palette| {
                let mut obj = JsonValue::object([
                    ("palette_id", palette.id.as_str().to_string().into()),
                    ("frame_id", palette.frame_id.as_str().to_string().into()),
                    ("entry_count", palette.entries.len().into()),
                    (
                        "active",
                        active_id.as_ref().is_some_and(|id| id == &palette.id).into(),
                    ),
                ]);
                if let Some(name) = &palette.name {
                    obj.insert("name", name.clone());
                }
                if let Some(ti) = palette.transparent_index {
                    obj.insert("transparent_index", i64::from(ti));
                }
                obj
            })
            .collect();
        data.insert("palettes", JsonValue::Array(palettes));
    }
    if include_cels {
        // Order cels by (frame index, layer rank, layer id).
        let layer_rank: std::collections::BTreeMap<&str, usize> = ordered_layers_bottom_up(doc)
            .iter()
            .enumerate()
            .map(|(index, layer)| (layer.id.as_str(), index))
            .collect();
        let mut cels: Vec<&pixora_core::model::Cel> = doc.sprite.cels.iter().collect();
        cels.sort_by(|a, b| {
            let fa = doc.sprite.frame_index(&a.frame_id).unwrap_or(usize::MAX);
            let fb = doc.sprite.frame_index(&b.frame_id).unwrap_or(usize::MAX);
            let la = layer_rank.get(a.layer_id.as_str()).copied().unwrap_or(usize::MAX);
            let lb = layer_rank.get(b.layer_id.as_str()).copied().unwrap_or(usize::MAX);
            (fa, la, a.layer_id.as_str()).cmp(&(fb, lb, b.layer_id.as_str()))
        });
        let total = cels.len();
        let page: Vec<JsonValue> = cels
            .iter()
            .skip(cel_offset)
            .take(cel_limit)
            .map(|cel| crate::mutations::cel_json(cel))
            .collect();
        let next = cel_offset + page.len();
        let mut cels_obj = JsonValue::object([("items", JsonValue::Array(page))]);
        if next < total {
            cels_obj.insert("next_cursor", format!("cs:{revision}:{next}"));
            truncated.insert("cels", true);
        }
        data.insert("cels", cels_obj);
    }
    if sections.contains("settings") {
        data.insert(
            "settings",
            JsonValue::object([
                ("snap_to_grid", doc.settings.snap_to_grid.into()),
                (
                    "background_preference",
                    doc.settings.background_preference.to_wire_string().into(),
                ),
                (
                    "grid",
                    JsonValue::object([
                        ("width", i64::from(doc.sprite.grid.width).into()),
                        ("height", i64::from(doc.sprite.grid.height).into()),
                        ("origin_x", doc.sprite.grid.origin_x.into()),
                        ("origin_y", doc.sprite.grid.origin_y.into()),
                    ]),
                ),
            ]),
        );
    }
    if sections.contains("metadata") {
        data.insert(
            "metadata",
            JsonValue::object([
                (
                    "title",
                    doc.metadata.title.clone().map_or(JsonValue::Null, Into::into),
                ),
                (
                    "created_at",
                    doc.metadata
                        .created_at
                        .clone()
                        .map_or(JsonValue::Null, Into::into),
                ),
                (
                    "modified_at",
                    doc.metadata
                        .modified_at
                        .clone()
                        .map_or(JsonValue::Null, Into::into),
                ),
                (
                    "app_version",
                    doc.metadata
                        .app_version
                        .clone()
                        .map_or(JsonValue::Null, Into::into),
                ),
            ]),
        );
    }
    if truncated.as_object().is_some_and(|o| !o.is_empty()) {
        data.insert("truncated", truncated);
    }
    data.insert("warnings", JsonValue::Array(Vec::new()));
    Ok(data)
}

fn canvas_info(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (_doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let background = doc
        .sprite
        .layers
        .iter()
        .find(|layer| layer.flags.background && layer.parent_id.is_none());
    let mut data = JsonValue::object([
        ("width", i64::from(doc.sprite.canvas.width).into()),
        ("height", i64::from(doc.sprite.canvas.height).into()),
        (
            "pixel_ratio",
            JsonValue::object([
                ("w", i64::from(doc.sprite.canvas.pixel_ratio.w).into()),
                ("h", i64::from(doc.sprite.canvas.pixel_ratio.h).into()),
            ]),
        ),
        ("color_mode", doc.sprite.color_mode.as_str().into()),
        ("color_space", doc.sprite.color_space.as_str().into()),
        (
            "total_pixels",
            JsonValue::from(i64::from(doc.sprite.canvas.width) * i64::from(doc.sprite.canvas.height)),
        ),
        ("tile_size", 64i64.into()),
        ("frame_count", doc.sprite.frames.len().into()),
        ("has_background_layer", background.is_some().into()),
        ("revision", revision.into()),
    ]);
    if let Some(layer) = background {
        data.insert("background_layer_id", layer.id.as_str().to_string());
    }
    if doc.sprite.color_mode == pixora_core::color::ColorMode::Indexed {
        if let Some(frame) = doc.sprite.frames.first() {
            if let Some(palette) = doc.sprite.active_palette(&frame.id) {
                if let Some(ti) = palette.transparent_index {
                    data.insert("transparent_index", i64::from(ti));
                }
            }
        }
    }
    Ok(data)
}

fn get_layers(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let parent_filter = match opt_str(params, "parent_id")? {
        Some(raw) => {
            let parent_id = parse_layer_id(raw)?;
            if doc.sprite.layer(&parent_id).is_none() {
                return Err(CoreError::new(
                    ErrorCode::LayerNotFound,
                    format!("Parent layer {parent_id} not found"),
                ));
            }
            Some(parent_id)
        }
        None => None,
    };
    let depth = opt_i64(params, "depth")?.unwrap_or(-1);
    if depth != -1 && depth < 1 {
        return Err(field_error("depth", "depth must be -1 or >= 1"));
    }
    let include_hidden = bool_or(params, "include_hidden", true)?;
    let limit = page_limit(
        app,
        params,
        "limit",
        i64::from(app.policy.limits.default_page_size),
    )?;
    let offset = match opt_str(params, "cursor")? {
        Some(cursor) => cursor
            .strip_prefix("l:")
            .and_then(|raw| raw.parse::<usize>().ok())
            .ok_or_else(|| field_error("cursor", "Malformed layers cursor"))?,
        None => 0,
    };
    let ordered = ordered_layers_bottom_up(doc);
    // Compute depths relative to the root (or the requested parent).
    fn walk<'a>(
        doc: &'a Document,
        parent: Option<&LayerId>,
        level: i64,
        out: &mut Vec<(&'a pixora_core::model::Layer, i64)>,
    ) {
        let mut children: Vec<&pixora_core::model::Layer> = doc
            .sprite
            .layers
            .iter()
            .filter(|layer| layer.parent_id.as_ref() == parent)
            .collect();
        children.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
        for child in children {
            out.push((child, level));
            walk(doc, Some(&child.id), level + 1, out);
        }
    }
    let mut listed: Vec<(&pixora_core::model::Layer, i64)> = Vec::new();
    if let Some(parent_id) = &parent_filter {
        walk(doc, Some(parent_id), 1, &mut listed);
    } else {
        walk(doc, None, 1, &mut listed);
    }
    let filtered: Vec<&pixora_core::model::Layer> = listed
        .into_iter()
        .filter(|(_, level)| depth == -1 || *level <= depth)
        .map(|(layer, _)| layer)
        .filter(|layer| include_hidden || !layer_is_hidden(doc, layer))
        .collect();
    let total = filtered.len();
    let page: Vec<JsonValue> = filtered
        .iter()
        .skip(offset)
        .take(limit)
        .map(|layer| layer_summary(doc, layer))
        .collect();
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("layers", JsonValue::Array(page)),
        ("total", total.into()),
    ]);
    let next = offset
        + data
            .get("layers")
            .and_then(JsonValue::as_array)
            .map_or(0, |a| a.len());
    if next < total {
        data.insert("next_cursor", format!("l:{next}"));
    }
    let _ = ordered;
    Ok(data)
}

fn get_layer_info(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let Some(layer) = doc.sprite.layer(&layer_id) else {
        return Err(
            CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")).with_details(
                JsonValue::object([("entity", "layer".into()), ("id", layer_id.as_str().into())]),
            ),
        );
    };
    let mut layer_obj = layer_summary(doc, layer);
    if let Some(user_data) = &layer.user_data {
        layer_obj.insert("user_data", user_data.clone());
    }
    let child_count = doc
        .sprite
        .layers
        .iter()
        .filter(|child| child.parent_id.as_ref() == Some(&layer_id))
        .count();
    let cel_count = doc
        .sprite
        .cels
        .iter()
        .filter(|cel| cel.layer_id == layer_id)
        .count();
    layer_obj.insert("child_count", child_count);
    layer_obj.insert("cel_count", cel_count);
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("layer", layer_obj),
        ("warnings", JsonValue::Array(Vec::new())),
    ]);
    let include_cels = bool_or(params, "include_cels", false)?;
    if include_cels {
        let frame_from_value = opt_i64(params, "frame_from")?.unwrap_or(0);
        if frame_from_value < 0 {
            return Err(field_error("frame_from", "frame_from must be >= 0"));
        }
        let frame_from = frame_from_value as usize;
        let frame_limit = page_limit(
            app,
            params,
            "frame_limit",
            i64::from(app.policy.limits.default_page_size)
                .max(50)
                .min(i64::from(app.policy.limits.max_page_size)),
        )?;
        let cursor_offset = match opt_str(params, "cursor")? {
            Some(cursor) => parse_cursor(cursor, "li:")?.1,
            None => frame_from,
        };
        let mut items: Vec<(usize, &pixora_core::model::Cel)> = doc
            .sprite
            .cels
            .iter()
            .filter(|cel| cel.layer_id == layer_id)
            .filter_map(|cel| doc.sprite.frame_index(&cel.frame_id).map(|idx| (idx, cel)))
            .collect();
        items.sort_by_key(|(idx, _)| *idx);
        let total_cels = items.len();
        let start = cursor_offset.min(total_cels);
        let page: Vec<JsonValue> = items
            .iter()
            .skip(start)
            .take(frame_limit)
            .map(|(frame_index, cel)| {
                JsonValue::object([
                    ("frame_id", cel.frame_id.as_str().to_string().into()),
                    ("frame_index", (*frame_index).into()),
                    ("content_id", cel.content_id.as_str().to_string().into()),
                    ("x", cel.x.into()),
                    ("y", cel.y.into()),
                    ("opacity", i64::from(cel.opacity).into()),
                    ("z_index", cel.z_index.into()),
                ])
            })
            .collect();
        let next = start + page.len();
        let mut cels_obj = JsonValue::object([("items", JsonValue::Array(page))]);
        if next < total_cels {
            cels_obj.insert("next_cursor", format!("li:{next}"));
        }
        data.insert("cels", cels_obj);
    }
    Ok(data)
}

fn get_pixel(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context = resolve_context(app, params, options, &doc_id)?;
    let (_, doc, revision, _) = read_doc(app, params, options)?;
    let env = op_env_from(app, options, &context);
    let layer_id = crate::mutations::resolve_layer_id(doc, &env, params)?;
    let layer = doc
        .sprite
        .layer(&layer_id)
        .ok_or_else(|| CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")))?;
    if layer.kind == pixora_core::model::LayerKind::Group {
        return Err(
            CoreError::new(ErrorCode::Conflict, format!("Layer {layer_id} is a group"))
                .with_details(JsonValue::object([("reason", "layer_is_group".into())])),
        );
    }
    let (frame_id, _) =
        crate::mutations::resolve_frame_in(doc, params, context.active_frame_id.as_ref(), true)?
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let width = i64::from(doc.sprite.canvas.width);
    let height = i64::from(doc.sprite.canvas.height);
    let x = req_i64(params, "x")?;
    let y = req_i64(params, "y")?;
    if x < 0 || y < 0 || x >= width || y >= height {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            format!("Pixel ({x}, {y}) is outside the canvas"),
        )
        .with_details(JsonValue::object([("x", x.into()), ("y", y.into())])));
    }
    let value = read_cel_pixel(doc, &layer_id, &frame_id, x, y)?;
    let palette = doc.sprite.active_palette(&frame_id).cloned();
    let transparent_index = palette.as_ref().and_then(|p| p.transparent_index).unwrap_or(0);
    let format = doc.sprite.pixel_format();
    let empty = crate::mutations::draw::pixel_is_empty(format, value, transparent_index);
    let cel = doc.sprite.cel(&layer_id, &frame_id);
    let content_id = cel.map(|c| c.content_id.clone());
    let rgba = value.to_rgba(palette.as_ref());
    let palette_index = match value {
        pixora_core::color::PixelValue::Indexed(index) => Some(index),
        _ => None,
    };
    let mut color = if empty {
        JsonValue::object([
            ("hex", "#00000000".into()),
            (
                "rgba",
                pixora_core::color::Rgba8::TRANSPARENT.to_json_components(),
            ),
        ])
    } else {
        JsonValue::object([("hex", rgba.to_hex().into()), ("rgba", rgba.to_json_components())])
    };
    if empty {
        if format == pixora_core::color::PixelFormat::Indexed8 {
            color.insert("palette_index", i64::from(transparent_index));
        }
    } else if let Some(index) = palette_index {
        color.insert("palette_index", i64::from(index));
    }
    let pixel = JsonValue::object([
        ("x", x.into()),
        ("y", y.into()),
        ("format", format.as_str().into()),
        ("empty", empty.into()),
        ("color", color),
        (
            "alpha",
            if empty {
                0i64.into()
            } else {
                i64::from(rgba.a).into()
            },
        ),
        ("layer_id", layer_id.as_str().to_string().into()),
        ("frame_id", frame_id.as_str().to_string().into()),
        (
            "content_id",
            content_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
    ]);
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("pixel", pixel),
        ("revision", revision.into()),
    ]))
}

fn get_selection(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let mut summary = selection_json(&doc.selection);
    let include_mask = bool_or(params, "include_mask", false)?;
    if include_mask {
        let mask = &doc.selection.mask;
        let width = mask.width();
        let height = mask.height();
        let byte_len = (u64::from(width) * u64::from(height)).div_ceil(8);
        if byte_len > app.policy.limits.max_resource_bytes {
            return Err(
                CoreError::limit_exceeded(format!("Selection mask is too large ({byte_len} bytes)"))
                    .with_details(JsonValue::object([
                        ("limit", app.policy.limits.max_resource_bytes.into()),
                        ("actual", byte_len.into()),
                    ])),
            );
        }
        let mut bytes = vec![0u8; byte_len as usize];
        for y in 0..height {
            for x in 0..width {
                if mask.get(x, y) {
                    let bit = y as usize * width as usize + x as usize;
                    bytes[bit / 8] |= 1 << (bit % 8);
                }
            }
        }
        summary.insert(
            "mask",
            JsonValue::object([
                ("width", i64::from(width).into()),
                ("height", i64::from(height).into()),
                ("encoding", "bits_base64".into()),
                ("data", base64_encode(&bytes).into()),
            ]),
        );
    }
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("selection", summary),
    ]))
}

fn timeline(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let frame_from_value = opt_i64(params, "frame_from")?.unwrap_or(0);
    if frame_from_value < 0 {
        return Err(field_error("frame_from", "frame_from must be >= 0"));
    }
    let frame_from = frame_from_value as usize;
    let frame_limit = page_limit(app, params, "frame_limit", 50)?;
    let include_cels = bool_or(params, "include_cels", true)?;
    let layer_limit = match opt_i64(params, "layer_limit")? {
        Some(v) if (1..=i64::from(app.policy.limits.max_page_size)).contains(&v) => v as usize,
        Some(_) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                "layer_limit out of range",
            ));
        }
        None => 200usize.min(app.policy.limits.max_page_size as usize),
    };
    let mut truncated = JsonValue::empty_object();
    let ordered = ordered_layers_bottom_up(doc);
    let mut selected_layers: Vec<&pixora_core::model::Layer> = Vec::new();
    if let Some(items) = opt_array(params, "layer_ids")? {
        if items.len() > app.policy.limits.max_page_size as usize {
            return Err(CoreError::limit_exceeded("Too many layer_ids requested"));
        }
        for item in items {
            let Some(raw) = item.as_str() else {
                return Err(field_error("layer_ids", "layer_ids items must be strings"));
            };
            let layer_id = parse_layer_id(raw)?;
            let Some(layer) = doc.sprite.layer(&layer_id) else {
                return Err(CoreError::new(
                    ErrorCode::LayerNotFound,
                    format!("Layer {layer_id} not found"),
                ));
            };
            if !selected_layers.iter().any(|l| l.id == layer_id) {
                selected_layers.push(layer);
            }
        }
        if selected_layers.len() > layer_limit {
            selected_layers.truncate(layer_limit);
            truncated.insert("layers", true);
        }
    } else {
        let with_cels: Vec<&pixora_core::model::Layer> = ordered
            .iter()
            .copied()
            .filter(|layer| doc.sprite.cels.iter().any(|cel| cel.layer_id == layer.id))
            .collect();
        if with_cels.len() > layer_limit {
            selected_layers = with_cels.into_iter().take(layer_limit).collect();
            truncated.insert("layers", true);
        } else {
            selected_layers = with_cels;
        }
    }
    let total_frames = doc.sprite.frames.len();
    let frames: Vec<JsonValue> = doc
        .sprite
        .frames
        .iter()
        .enumerate()
        .skip(frame_from)
        .take(frame_limit)
        .map(|(index, frame)| {
            JsonValue::object([
                ("frame_id", frame.id.as_str().to_string().into()),
                ("index", index.into()),
                ("duration_ms", i64::from(frame.duration_ms).into()),
                ("start_ms", frame_start_ms(doc, index).into()),
            ])
        })
        .collect();
    let next_frame_from = frame_from + frames.len();
    let mut frame_range = JsonValue::object([
        ("from", frame_from.into()),
        ("limit", frames.len().into()),
        ("total", total_frames.into()),
    ]);
    if next_frame_from < total_frames {
        frame_range.insert("next_frame_from", next_frame_from);
        truncated.insert("frames", true);
    }
    let frame_ids: BTreeSet<&str> = doc
        .sprite
        .frames
        .iter()
        .skip(frame_from)
        .take(frame_limit)
        .map(|f| f.id.as_str())
        .collect();
    let layer_ids: BTreeSet<&str> = selected_layers.iter().map(|l| l.id.as_str()).collect();
    let cels: Vec<JsonValue> = if include_cels {
        let mut cells: Vec<&pixora_core::model::Cel> = doc
            .sprite
            .cels
            .iter()
            .filter(|cel| {
                frame_ids.contains(cel.frame_id.as_str()) && layer_ids.contains(cel.layer_id.as_str())
            })
            .collect();
        cells.sort_by(|a, b| {
            let fa = doc.sprite.frame_index(&a.frame_id).unwrap_or(0);
            let fb = doc.sprite.frame_index(&b.frame_id).unwrap_or(0);
            let la = ordered.iter().position(|l| l.id == a.layer_id).unwrap_or(0);
            let lb = ordered.iter().position(|l| l.id == b.layer_id).unwrap_or(0);
            (fa, la, a.layer_id.as_str()).cmp(&(fb, lb, b.layer_id.as_str()))
        });
        cells.into_iter().map(crate::mutations::cel_json).collect()
    } else {
        Vec::new()
    };
    let tags: Vec<JsonValue> = doc.sprite.tags.iter().map(|tag| tag_json(doc, tag)).collect();
    let layers: Vec<JsonValue> = selected_layers
        .iter()
        .map(|layer| {
            let mut obj = JsonValue::object([
                ("layer_id", layer.id.as_str().to_string().into()),
                ("name", layer.name.clone().into()),
                ("kind", layer.kind.as_str().into()),
                ("order", layer.order.into()),
            ]);
            if let Some(parent) = &layer.parent_id {
                obj.insert("parent_id", parent.as_str().to_string());
            }
            obj
        })
        .collect();
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("frames", JsonValue::Array(frames)),
        ("frame_range", frame_range),
        ("tags", JsonValue::Array(tags)),
        ("layers", JsonValue::Array(layers)),
        ("cels", JsonValue::Array(cels)),
    ]);
    if truncated.as_object().is_some_and(|o| !o.is_empty()) {
        data.insert("truncated", truncated);
    }
    Ok(data)
}

fn animation_info(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (_doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let frame_count = doc.sprite.frames.len();
    let total_duration: u64 = doc.sprite.frames.iter().map(|f| u64::from(f.duration_ms)).sum();
    let fps_estimate = if total_duration > 0 {
        ((frame_count as f64) * 1000.0 / (total_duration as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };
    let tag_summary = |tag: &pixora_core::model::FrameTag| -> JsonValue {
        let indices = tag_frame_indices(doc, tag);
        let duration: u64 = indices
            .iter()
            .map(|idx| u64::from(doc.sprite.frames[*idx].duration_ms))
            .sum();
        JsonValue::object([
            ("tag_id", tag.id.as_str().to_string().into()),
            ("name", tag.name.clone().into()),
            (
                "start_index",
                doc.sprite
                    .frame_index(&tag.start_frame_id)
                    .map_or(JsonValue::Null, |i| i.into()),
            ),
            (
                "end_index",
                doc.sprite
                    .frame_index(&tag.end_frame_id)
                    .map_or(JsonValue::Null, |i| i.into()),
            ),
            ("frame_count", indices.len().into()),
            ("duration_ms", duration.into()),
            ("direction", tag.direction.as_str().into()),
            ("repeat", i64::from(tag.repeat).into()),
            ("color", tag.color.to_hex().into()),
        ])
    };
    let tags: Vec<JsonValue> = doc.sprite.tags.iter().map(tag_summary).collect();
    let mut data = JsonValue::object([
        ("revision", revision.into()),
        ("frame_count", frame_count.into()),
        ("total_duration_ms", total_duration.into()),
        ("fps_estimate", JsonValue::Float(fps_estimate)),
        ("tags", JsonValue::Array(tags)),
    ]);
    if let Some(raw) = opt_str(params, "tag_id")? {
        let tag_id = crate::params::parse_tag_id(raw)?;
        let Some(tag) = doc.sprite.tags.iter().find(|tag| tag.id == tag_id) else {
            return Err(CoreError::new(
                ErrorCode::TagNotFound,
                format!("Tag {tag_id} not found"),
            ));
        };
        let mut detail = tag_summary(tag);
        let frame_ids: Vec<JsonValue> = tag_frame_indices(doc, tag)
            .into_iter()
            .map(|idx| JsonValue::String(doc.sprite.frames[idx].id.as_str().to_string()))
            .collect();
        detail.insert("frame_ids", JsonValue::Array(frame_ids));
        data.insert("tag", detail);
    }
    Ok(data)
}

fn frame_info(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context = resolve_context(app, params, options, &doc_id)?;
    let (_doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let (frame_id, frame_index) =
        crate::mutations::resolve_frame_in(doc, params, context.active_frame_id.as_ref(), true)?
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let frame = &doc.sprite.frames[frame_index];
    let tags: Vec<JsonValue> = doc
        .sprite
        .tags
        .iter()
        .filter(|tag| {
            let start = doc.sprite.frame_index(&tag.start_frame_id);
            let end = doc.sprite.frame_index(&tag.end_frame_id);
            matches!((start, end), (Some(s), Some(e)) if s <= frame_index && frame_index <= e)
        })
        .map(|tag| {
            JsonValue::object([
                ("tag_id", tag.id.as_str().to_string().into()),
                ("name", tag.name.clone().into()),
            ])
        })
        .collect();
    let frame_json = JsonValue::object([
        ("frame_id", frame_id.as_str().to_string().into()),
        ("index", frame_index.into()),
        ("duration_ms", i64::from(frame.duration_ms).into()),
        ("start_ms", frame_start_ms(doc, frame_index).into()),
        ("tags", JsonValue::Array(tags)),
    ]);
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("frame", frame_json),
    ]);
    if bool_or(params, "include_cels", true)? {
        let mut cels = Vec::new();
        for layer in ordered_layers_bottom_up(doc) {
            if let Some(cel) = doc.sprite.cel(&layer.id, &frame_id) {
                cels.push(JsonValue::object([
                    ("layer_id", cel.layer_id.as_str().to_string().into()),
                    ("layer_name", layer.name.clone().into()),
                    ("content_id", cel.content_id.as_str().to_string().into()),
                    ("x", cel.x.into()),
                    ("y", cel.y.into()),
                    ("opacity", i64::from(cel.opacity).into()),
                    ("z_index", cel.z_index.into()),
                ]));
            }
        }
        data.insert("cels", JsonValue::Array(cels));
    }
    Ok(data)
}

fn palette_entries_json(palette: &pixora_core::color::Palette, from: usize, limit: usize) -> Vec<JsonValue> {
    palette
        .entries
        .iter()
        .enumerate()
        .skip(from)
        .take(limit)
        .map(|(index, entry)| {
            let mut obj = JsonValue::object([
                ("index", index.into()),
                (
                    "color",
                    JsonValue::object([
                        ("hex", entry.color.to_hex().into()),
                        ("rgba", entry.color.to_json_components()),
                    ]),
                ),
            ]);
            if let Some(name) = &entry.name {
                obj.insert("name", name.clone());
            }
            obj
        })
        .collect()
}

fn get_palette(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context = resolve_context(app, params, options, &doc_id)?;
    let (_doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let (frame_id, frame_index) =
        crate::mutations::resolve_frame_in(doc, params, context.active_frame_id.as_ref(), true)?
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let palette = if let Some(raw) = opt_str(params, "palette_id")? {
        let palette_id = parse_palette_id(raw)?;
        doc.sprite.palette_set.by_id(&palette_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::PaletteNotFound,
                format!("Palette {palette_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "palette".into()),
                ("id", palette_id.as_str().into()),
            ]))
        })?
    } else {
        doc.sprite.active_palette(&frame_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::PaletteNotFound,
                "No palette is active for the requested frame",
            )
            .with_details(JsonValue::object([("reason", "no_palettes".into())]))
        })?
    };
    let entry_from_value = opt_i64(params, "entry_from")?.unwrap_or(0);
    if entry_from_value < 0 {
        return Err(field_error("entry_from", "entry_from must be >= 0"));
    }
    let entry_limit_value = opt_i64(params, "entry_limit")?.unwrap_or(256);
    if !(1..=256).contains(&entry_limit_value) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "entry_limit must be in 1..=256",
        ));
    }
    let entries = palette_entries_json(palette, entry_from_value as usize, entry_limit_value as usize);
    let active = doc
        .sprite
        .active_palette_id(&frame_id)
        .is_some_and(|id| id == &palette.id);
    let mut data = JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("frame_id", palette.frame_id.as_str().to_string().into()),
        (
            "frame_index",
            doc.sprite
                .frame_index(&palette.frame_id)
                .map_or(JsonValue::Null, |i| i.into()),
        ),
        ("entry_count", palette.entries.len().into()),
        ("active", active.into()),
        ("entries", JsonValue::Array(entries)),
        ("revision", revision.into()),
        ("request_frame_index", frame_index.into()),
        ("request_frame_id", frame_id.as_str().to_string().into()),
    ]);
    if let Some(name) = &palette.name {
        data.insert("name", name.clone());
    }
    if let Some(source) = &palette.source {
        data.insert("source", source.clone());
    }
    if let Some(ti) = palette.transparent_index {
        data.insert("transparent_index", i64::from(ti));
    }
    Ok(data)
}

fn get_palettes(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context = resolve_context(app, params, options, &doc_id)?;
    let (_doc_id, doc, revision, _) = read_doc(app, params, options)?;
    let active_frame = context
        .active_frame_id
        .clone()
        .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()));
    let active_id = active_frame
        .as_ref()
        .and_then(|frame| doc.sprite.active_palette_id(frame))
        .cloned();
    let palettes: Vec<JsonValue> = doc
        .sprite
        .palette_set
        .palettes
        .iter()
        .map(|palette| {
            let mut obj = JsonValue::object([
                ("palette_id", palette.id.as_str().to_string().into()),
                ("frame_id", palette.frame_id.as_str().to_string().into()),
                (
                    "frame_index",
                    doc.sprite
                        .frame_index(&palette.frame_id)
                        .map_or(JsonValue::Null, |i| i.into()),
                ),
                ("entry_count", palette.entries.len().into()),
                (
                    "active",
                    active_id.as_ref().is_some_and(|id| id == &palette.id).into(),
                ),
            ]);
            if let Some(name) = &palette.name {
                obj.insert("name", name.clone());
            }
            if let Some(ti) = palette.transparent_index {
                obj.insert("transparent_index", i64::from(ti));
            }
            obj
        })
        .collect();
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("palettes", JsonValue::Array(palettes)),
    ]))
}

pub(crate) fn artifact_meta_json(artifact: &crate::types::Artifact) -> JsonValue {
    let mut obj = JsonValue::object([
        ("artifact_id", artifact.id.as_str().to_string().into()),
        ("media_type", artifact.media_type.clone().into()),
        ("bytes", (artifact.bytes.len() as u64).into()),
        ("created_at", artifact.created_at_ms.into()),
        (
            "resource_uri",
            format!("pixora://artifacts/{}", artifact.id).into(),
        ),
    ]);
    if let Some(doc) = &artifact.document_id {
        obj.insert("document_id", doc.as_str().to_string());
    }
    if let Some(label) = &artifact.label {
        obj.insert("label", label.clone());
    }
    if let Some(width) = artifact.width {
        obj.insert("width", i64::from(width));
    }
    if let Some(height) = artifact.height {
        obj.insert("height", i64::from(height));
    }
    obj
}

fn can_access_artifact(options: &CallOptions, artifact: &crate::types::Artifact) -> bool {
    matches!(options.principal.kind, PrincipalKind::Ui | PrincipalKind::System)
        || artifact.owner_id == options.principal.id
}

fn get_artifact(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let artifact_id = parse_artifact_id(req_str(params, "artifact_id")?)?;
    let Some(artifact) = app.artifacts.get(&artifact_id) else {
        return Err(CoreError::new(
            ErrorCode::ArtifactNotFound,
            format!("Artifact {artifact_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "artifact".into()),
            ("id", artifact_id.as_str().into()),
        ])));
    };
    if !can_access_artifact(options, artifact) {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Artifact belongs to another principal",
        ));
    }
    let include_bytes = bool_or(params, "include_bytes", false)?;
    let mut data = JsonValue::object([("artifact", artifact_meta_json(artifact))]);
    if include_bytes {
        let max_bytes = match opt_i64(params, "max_bytes")? {
            Some(v) if v >= 0 => v as u64,
            Some(_) => return Err(field_error("max_bytes", "max_bytes must be >= 0")),
            None => app.policy.limits.max_resource_bytes,
        };
        if artifact.bytes.len() as u64 > max_bytes {
            return Err(CoreError::limit_exceeded(format!(
                "Artifact is too large to include ({} bytes > {max_bytes})",
                artifact.bytes.len()
            )));
        }
        data.insert("bytes_base64", base64_encode(&artifact.bytes));
    }
    Ok(data)
}

fn list_artifacts(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let limit = opt_i64(params, "limit")?.unwrap_or(i64::from(app.policy.limits.default_page_size));
    let max = i64::from(app.policy.limits.max_page_size);
    if limit < 1 || limit > max {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("limit must be in 1..={max}"),
        ));
    }
    let document_filter = match opt_str(params, "document_id")? {
        Some(raw) => Some(app.resolve_doc_id(raw)?),
        None => None,
    };
    let offset = match opt_str(params, "cursor")? {
        Some(cursor) => parse_cursor(cursor, "o:")?.1,
        None => 0,
    };
    let visible: Vec<&crate::types::Artifact> = app
        .artifacts
        .values()
        .filter(|artifact| can_access_artifact(options, artifact))
        .filter(|artifact| {
            document_filter
                .as_ref()
                .is_none_or(|doc| artifact.document_id.as_ref() == Some(doc))
        })
        .collect();
    let total = visible.len();
    let page: Vec<JsonValue> = visible
        .iter()
        .skip(offset)
        .take(limit as usize)
        .map(|artifact| artifact_meta_json(artifact))
        .collect();
    let mut data = JsonValue::object([("artifacts", JsonValue::Array(page))]);
    let next = offset
        + data
            .get("artifacts")
            .and_then(JsonValue::as_array)
            .map_or(0, |a| a.len());
    if next < total {
        data.insert("next_cursor", format!("o:{next}"));
    }
    Ok(data)
}

pub(crate) fn delete_artifact(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let _ = options;
    let artifact_id = parse_artifact_id(req_str(params, "artifact_id")?)?;
    let Some(artifact) = app.artifacts.get(&artifact_id) else {
        return Err(CoreError::new(
            ErrorCode::ArtifactNotFound,
            format!("Artifact {artifact_id} not found"),
        ));
    };
    // Deleting requires ownership (or UI/system handled below by caller scope check).
    let _ = artifact;
    app.artifacts.remove(&artifact_id);
    Ok(JsonValue::object([
        ("artifact_id", artifact_id.as_str().to_string().into()),
        ("deleted", true.into()),
    ]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "get_document_info" => document_info(app, params, options),
        "get_document_structure" => document_structure(app, params, options),
        "get_canvas_info" => canvas_info(app, params, options),
        "get_layers" => get_layers(app, params, options),
        "get_layer_info" => get_layer_info(app, params, options),
        "get_pixel" => get_pixel(app, params, options),
        "get_selection" => get_selection(app, params, options),
        "get_timeline" => timeline(app, params, options),
        "get_animation_info" => animation_info(app, params, options),
        "get_frame_info" => frame_info(app, params, options),
        "get_palette" => get_palette(app, params, options),
        "get_palettes" => get_palettes(app, params, options),
        "get_artifact" => get_artifact(app, params, options),
        "list_artifacts" => list_artifacts(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown query operation: {other}"),
        )),
    }
}
