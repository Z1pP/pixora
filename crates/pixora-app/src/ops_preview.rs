//! Preview / Render facade: deterministic PNG previews for document, frame,
//! layer, region and spritesheet targets, with limits/downscale and staged
//! transaction previews.

use pixora_core::color::{composite_pixel, BlendMode, Rgba8};
use pixora_core::geometry::{IntRect, Rect};
use pixora_core::model::Document;
use pixora_core::render::{
    Compositor, OnionSkinOptions, OnionSkinPosition, OnionSkinType, RenderBackground, RenderRequest, Surface,
};
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId, ToJson};

use crate::app::PixoraApp;
use crate::base64::base64_encode;
use crate::events::EventCategory;
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_str, parse_frame_id, parse_layer_id, parse_rect, parse_tag_id,
};
use crate::support::encode_png_rgba;
use crate::types::{scope, Artifact, CallOptions};

pub(crate) fn parse_background(params: &JsonValue) -> CoreResult<RenderBackground> {
    let Some(value) = params.get("background").filter(|v| !v.is_null()) else {
        return Ok(RenderBackground::Transparent);
    };
    if let Some(text) = value.as_str() {
        return match text {
            "transparent" => Ok(RenderBackground::Transparent),
            "checker" => Ok(RenderBackground::Checker),
            other if other.starts_with('#') => {
                let rgba = Rgba8::parse_hex(other).map_err(|mut e| {
                    if let Some(JsonValue::Object(map)) = &mut e.details {
                        map.insert("field".to_string(), "background".into());
                    }
                    e
                })?;
                Ok(RenderBackground::Color(rgba))
            }
            other => Err(field_error(
                "background",
                format!("Unsupported background value: {other:?}"),
            )),
        };
    }
    Err(field_error(
        "background",
        "background must be transparent, checker or a hex color",
    ))
}

fn frame_from_ids(
    doc: &Document,
    params: &JsonValue,
    active: Option<&FrameId>,
) -> CoreResult<(FrameId, usize)> {
    crate::mutations::resolve_frame_in(doc, params, active, true)?
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))
}

fn parse_onion(
    app: &PixoraApp,
    doc: &Document,
    params: &JsonValue,
    target: &str,
) -> CoreResult<Option<OnionSkinOptions>> {
    parse_onion_value(app, doc, params.get("onion_skin"), target)
}

pub(crate) fn parse_onion_value(
    app: &PixoraApp,
    doc: &Document,
    raw: Option<&JsonValue>,
    target: &str,
) -> CoreResult<Option<OnionSkinOptions>> {
    let Some(value) = raw.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if value.as_object().is_none() {
        return Err(field_error("onion_skin", "onion_skin must be an object"));
    }
    let enabled = bool_or(value, "enabled", true)?;
    if target == "spritesheet" && enabled {
        return Err(field_error(
            "onion_skin",
            "onion_skin is not supported for target=spritesheet",
        ));
    }
    let kind = match opt_str(value, "type")?.unwrap_or("merge") {
        "merge" => OnionSkinType::Merge,
        "red_blue_tint" => OnionSkinType::RedBlueTint,
        other => {
            return Err(field_error(
                "onion_skin.type",
                format!("Unsupported onion skin type: {other:?}"),
            ));
        }
    };
    let position = match opt_str(value, "position")?.unwrap_or("behind") {
        "behind" => OnionSkinPosition::Behind,
        "in_front" => OnionSkinPosition::InFront,
        other => {
            return Err(field_error(
                "onion_skin.position",
                format!("Unsupported onion skin position: {other:?}"),
            ));
        }
    };
    let prev_frames = opt_i64(value, "prev_frames")?.unwrap_or(1);
    let next_frames = opt_i64(value, "next_frames")?.unwrap_or(1);
    if !(0..=8).contains(&prev_frames) || !(0..=8).contains(&next_frames) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "prev_frames/next_frames must be in 0..=8",
        ));
    }
    let opacity_base = opt_i64(value, "opacity_base")?.unwrap_or(68);
    let opacity_step = opt_i64(value, "opacity_step")?.unwrap_or(28);
    if !(0..=255).contains(&opacity_base) || !(0..=255).contains(&opacity_step) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "opacity_base/opacity_step must be in 0..=255",
        ));
    }
    let loop_tag = bool_or(value, "loop_tag", true)?;
    let current_layer_only = bool_or(value, "current_layer_only", false)?;
    let scope_tag_id = match opt_str(value, "tag_id")? {
        Some(raw) => {
            let id = parse_tag_id(raw)?;
            if !doc.sprite.tags.iter().any(|tag| tag.id == id) {
                return Err(CoreError::new(
                    ErrorCode::TagNotFound,
                    format!("Tag {id} not found"),
                ));
            }
            Some(id)
        }
        None => None,
    };
    if current_layer_only && target != "layer" {
        return Err(field_error(
            "onion_skin.current_layer_only",
            "current_layer_only requires target=layer (scope layer is the previewed layer)",
        ));
    }
    if !enabled {
        return Ok(None);
    }
    let total = prev_frames as u32 + next_frames as u32;
    if total > app.policy.preview.max_onion_ghosts {
        return Err(CoreError::limit_exceeded(format!(
            "Onion skin requested {total} ghost frames, limit is {}",
            app.policy.preview.max_onion_ghosts
        ))
        .with_details(JsonValue::object([
            ("limit", u64::from(app.policy.preview.max_onion_ghosts).into()),
            ("actual", u64::from(total).into()),
        ])));
    }
    Ok(Some(OnionSkinOptions {
        enabled: true,
        kind,
        position,
        prev_frames: prev_frames as u8,
        next_frames: next_frames as u8,
        opacity_base: opacity_base as u8,
        opacity_step: opacity_step as u8,
        loop_tag,
        current_layer_only,
        scope_tag_id,
        scope_layer_id: None,
    }))
}

fn surface_pixels(surface: &Surface) -> Vec<Rgba8> {
    let mut pixels = Vec::with_capacity((surface.width() * surface.height()) as usize);
    for y in 0..surface.height() {
        for x in 0..surface.width() {
            pixels.push(surface.get_pixel(x, y).unwrap_or(Rgba8::TRANSPARENT));
        }
    }
    pixels
}

fn upscale_nearest(
    pixels: &[Rgba8],
    width: usize,
    height: usize,
    factor: usize,
) -> (Vec<Rgba8>, usize, usize) {
    if factor <= 1 {
        return (pixels.to_vec(), width, height);
    }
    let out_w = width * factor;
    let out_h = height * factor;
    let mut out = vec![Rgba8::TRANSPARENT; out_w * out_h];
    for y in 0..out_h {
        let sy = y / factor;
        for x in 0..out_w {
            let sx = x / factor;
            out[y * out_w + x] = pixels[sy * width + sx];
        }
    }
    (out, out_w, out_h)
}

fn downsample_nearest(
    pixels: &[Rgba8],
    width: usize,
    height: usize,
    factor: usize,
) -> (Vec<Rgba8>, usize, usize) {
    if factor <= 1 {
        return (pixels.to_vec(), width, height);
    }
    let out_w = width.div_ceil(factor);
    let out_h = height.div_ceil(factor);
    let mut out = vec![Rgba8::TRANSPARENT; out_w * out_h];
    for y in 0..out_h {
        let sy = (y * factor).min(height - 1);
        for x in 0..out_w {
            let sx = (x * factor).min(width - 1);
            out[y * out_w + x] = pixels[sy * width + sx];
        }
    }
    (out, out_w, out_h)
}

fn apply_background(
    pixels: &[Rgba8],
    width: usize,
    height: usize,
    background: RenderBackground,
) -> Vec<Rgba8> {
    match background {
        RenderBackground::Transparent => pixels.to_vec(),
        RenderBackground::Color(color) => pixels
            .iter()
            .map(|&pixel| composite_pixel(BlendMode::Normal, color, pixel, 255))
            .collect(),
        RenderBackground::Checker => {
            let light = Rgba8::new(255, 255, 255, 255);
            let dark = Rgba8::new(204, 204, 204, 255);
            let mut out = vec![Rgba8::TRANSPARENT; width * height];
            for y in 0..height {
                for x in 0..width {
                    let bg = if ((x / 8) + (y / 8)) % 2 == 0 { light } else { dark };
                    out[y * width + x] = composite_pixel(BlendMode::Normal, bg, pixels[y * width + x], 255);
                }
            }
            out
        }
    }
}

fn pixels_to_png_bytes(pixels: &[Rgba8], width: usize, height: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        raw.extend_from_slice(&pixel.to_array());
    }
    encode_png_rgba(width as u32, height as u32, &raw)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn store_artifact(
    app: &mut PixoraApp,
    principal_id: &str,
    document_id: Option<DocumentId>,
    label: Option<String>,
    media_type: &str,
    bytes: Vec<u8>,
    width: Option<u32>,
    height: Option<u32>,
) -> CoreResult<Artifact> {
    let now = app.now_ms();
    let total: u64 = app
        .artifacts
        .values()
        .filter(|a| a.expires_at_ms > now)
        .map(|a| a.bytes.len() as u64)
        .sum();
    let new_total = total + bytes.len() as u64;
    if new_total > app.policy.artifacts.max_total_bytes {
        return Err(CoreError::limit_exceeded(format!(
            "Artifact Store byte limit {} exceeded ({new_total} bytes)",
            app.policy.artifacts.max_total_bytes
        ))
        .with_details(JsonValue::object([
            ("limit", app.policy.artifacts.max_total_bytes.into()),
            ("actual", new_total.into()),
        ])));
    }
    let artifact = Artifact {
        id: app.ids.next_artifact_id(),
        owner_id: principal_id.to_string(),
        document_id: document_id.clone(),
        label,
        media_type: media_type.to_string(),
        bytes,
        width,
        height,
        created_at_ms: now,
        expires_at_ms: now + app.policy.artifacts.ttl_ms,
    };
    app.artifacts.insert(artifact.id.clone(), artifact.clone());
    Ok(artifact)
}

/// Collects the subtree (root + descendants) of a layer id.
fn collect_subtree(doc: &Document, root: &LayerId) -> Vec<LayerId> {
    let mut ids = vec![root.clone()];
    let mut cursor = 0usize;
    while cursor < ids.len() {
        let current = ids[cursor].clone();
        for layer in &doc.sprite.layers {
            if layer.parent_id.as_ref() == Some(&current) && !ids.contains(&layer.id) {
                ids.push(layer.id.clone());
            }
        }
        cursor += 1;
    }
    ids
}

/// Returns a temporary document containing only the requested layer subtree,
/// with the requested layer forced visible (preview semantics).
fn layer_filtered_document(doc: &Document, layer_id: &LayerId) -> CoreResult<Document> {
    let Some(layer) = doc.sprite.layer(layer_id) else {
        return Err(
            CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")).with_details(
                JsonValue::object([("entity", "layer".into()), ("id", layer_id.as_str().into())]),
            ),
        );
    };
    let subtree = collect_subtree(doc, layer_id);
    let mut temp = doc.clone();
    temp.sprite.layers.retain(|l| subtree.contains(&l.id));
    for l in &mut temp.sprite.layers {
        if &l.id == layer_id {
            l.flags.visible = true;
        }
    }
    temp.sprite.cels.retain(|cel| subtree.contains(&cel.layer_id));
    let _ = layer;
    Ok(temp)
}

fn parse_sheet(params: &JsonValue, doc: &Document) -> CoreResult<SerdeSheet> {
    let sheet = match params.get("sheet") {
        None | Some(JsonValue::Null) => JsonValue::empty_object(),
        Some(value @ JsonValue::Object(_)) => value.clone(),
        Some(_) => return Err(field_error("sheet", "sheet must be an object")),
    };
    let sheet_type = opt_str(&sheet, "type")?.unwrap_or("horizontal").to_string();
    if !matches!(
        sheet_type.as_str(),
        "horizontal" | "vertical" | "rows" | "columns"
    ) {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            format!("Spritesheet preview type {sheet_type:?} is not supported in P3"),
        )
        .with_details(JsonValue::object([
            ("field", "sheet.type".into()),
            ("value", sheet_type.into()),
        ])));
    }
    let columns = opt_i64(&sheet, "columns")?;
    let rows = opt_i64(&sheet, "rows")?;
    if columns.is_some() && rows.is_some() {
        return Err(field_error("sheet", "columns and rows are mutually exclusive"));
    }
    for (key, value) in [("columns", columns), ("rows", rows)] {
        if let Some(v) = value {
            if v < 1 || v > doc.sprite.frames.len().max(1) as i64 {
                return Err(field_error(
                    key,
                    format!("sheet.{key} must be in 1..={}", doc.sprite.frames.len().max(1)),
                ));
            }
        }
    }
    let padding_range = |key: &str, value: i64| -> CoreResult<u32> {
        if !(0..=1024).contains(&value) {
            return Err(field_error(key, format!("{key} must be in 0..=1024")));
        }
        Ok(value as u32)
    };
    let border_padding = padding_range(
        "sheet.border_padding",
        opt_i64(&sheet, "border_padding")?.unwrap_or(0),
    )?;
    let shape_padding = padding_range(
        "sheet.shape_padding",
        opt_i64(&sheet, "shape_padding")?.unwrap_or(0),
    )?;
    let inner_padding = padding_range(
        "sheet.inner_padding",
        opt_i64(&sheet, "inner_padding")?.unwrap_or(0),
    )?;
    let extrude_value = opt_i64(&sheet, "extrude")?.unwrap_or(0);
    if !(0..=16).contains(&extrude_value) {
        return Err(field_error("sheet.extrude", "sheet.extrude must be in 0..=16"));
    }
    let extrude = extrude_value as u32;
    if extrude > shape_padding {
        return Err(field_error(
            "sheet.extrude",
            "sheet.extrude must not exceed sheet.shape_padding",
        ));
    }
    if bool_or(&sheet, "trim", false)? {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Spritesheet preview trim is not supported in P3",
        )
        .with_details(JsonValue::object([("field", "sheet.trim".into())])));
    }
    if bool_or(&sheet, "power_of_two", false)? {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Spritesheet preview power_of_two is not supported in P3",
        )
        .with_details(JsonValue::object([("field", "sheet.power_of_two".into())])));
    }
    let ignore_empty = bool_or(&sheet, "ignore_empty", false)?;
    let use_tag_repeat = bool_or(&sheet, "use_tag_repeat", false)?;
    let layer_id = match opt_str(&sheet, "layer_id")? {
        Some(raw) => Some(parse_layer_id(raw)?),
        None => None,
    };
    // Frame selection.
    let frame_ids_present = sheet.get("frame_ids").is_some_and(|v| !v.is_null());
    let frame_indices_present = sheet.get("frame_indices").is_some_and(|v| !v.is_null());
    let tag_present = opt_str(&sheet, "tag_id")?.is_some();
    let selectors =
        usize::from(frame_ids_present) + usize::from(frame_indices_present) + usize::from(tag_present);
    if selectors > 1 {
        return Err(field_error(
            "sheet",
            "frame_ids, frame_indices and tag_id are mutually exclusive",
        ));
    }
    let frames: Vec<(FrameId, usize)> = if frame_ids_present {
        let items = sheet
            .get("frame_ids")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| field_error("sheet.frame_ids", "frame_ids must be an array"))?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let raw = item
                .as_str()
                .ok_or_else(|| field_error("sheet.frame_ids", "frame_ids items must be strings"))?;
            let id = parse_frame_id(raw)?;
            let Some(index) = doc.sprite.frame_index(&id) else {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame {id} not found"),
                ));
            };
            out.push((id, index));
        }
        out
    } else if frame_indices_present {
        let items = sheet
            .get("frame_indices")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| field_error("sheet.frame_indices", "frame_indices must be an array"))?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let Some(index) = item.as_i64() else {
                return Err(field_error(
                    "sheet.frame_indices",
                    "frame_indices items must be integers",
                ));
            };
            if index < 0 || index as usize >= doc.sprite.frames.len() {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame index {index} is out of range"),
                ));
            }
            let idx = index as usize;
            out.push((doc.sprite.frames[idx].id.clone(), idx));
        }
        out
    } else if let Some(raw) = opt_str(&sheet, "tag_id")? {
        let tag_id = parse_tag_id(raw)?;
        let Some(tag) = doc.sprite.tags.iter().find(|tag| tag.id == tag_id) else {
            return Err(CoreError::new(
                ErrorCode::TagNotFound,
                format!("Tag {tag_id} not found"),
            ));
        };
        crate::mutations::animation::tag_frame_indices(doc, tag)
            .into_iter()
            .map(|idx| (doc.sprite.frames[idx].id.clone(), idx))
            .collect()
    } else {
        doc.sprite
            .frames
            .iter()
            .enumerate()
            .map(|(idx, frame)| (frame.id.clone(), idx))
            .collect()
    };
    Ok(SerdeSheet {
        sheet_type,
        columns: columns.map(|v| v as usize),
        rows: rows.map(|v| v as usize),
        border_padding,
        shape_padding,
        inner_padding,
        extrude,
        ignore_empty,
        use_tag_repeat,
        layer_id,
        frames,
    })
}

struct SerdeSheet {
    sheet_type: String,
    columns: Option<usize>,
    rows: Option<usize>,
    border_padding: u32,
    shape_padding: u32,
    inner_padding: u32,
    extrude: u32,
    ignore_empty: bool,
    use_tag_repeat: bool,
    layer_id: Option<LayerId>,
    frames: Vec<(FrameId, usize)>,
}

#[allow(clippy::too_many_arguments)]
fn finalize_preview(
    app: &mut PixoraApp,
    options: &CallOptions,
    doc_id: &DocumentId,
    revision: u64,
    staged: bool,
    target: &str,
    base_pixels: Vec<Rgba8>,
    base_width: usize,
    base_height: usize,
    rendered_region: Rect,
    source_size: (u32, u32),
    requested_scale: u32,
    max_width: u32,
    max_height: u32,
    background: RenderBackground,
    warnings: Vec<JsonValue>,
) -> CoreResult<JsonValue> {
    if base_width == 0 || base_height == 0 {
        return Err(CoreError::new(
            ErrorCode::InvalidArgument,
            "Preview source has zero size",
        ));
    }
    let max_w = max_width as usize;
    let max_h = max_height as usize;
    let req_scale = requested_scale as usize;
    let mut up = req_scale;
    up = up.min((max_w / base_width).max(1));
    up = up.min((max_h / base_height).max(1));
    up = up.max(1).min(req_scale);
    let (mut pixels, mut width, mut height) = upscale_nearest(&base_pixels, base_width, base_height, up);
    let mut effective_scale = up as f64;
    let mut truncated = false;
    if width > max_w || height > max_h {
        let down = width.div_ceil(max_w).max(height.div_ceil(max_h)).max(1);
        let (new_pixels, new_w, new_h) = downsample_nearest(&pixels, width, height, down);
        pixels = new_pixels;
        width = new_w;
        height = new_h;
        effective_scale /= down as f64;
        truncated = true;
    }
    // Encode (with background baked at final output coordinates); shrink by ×2
    // if PNG bytes exceed the preview byte budget.
    let max_bytes = app.policy.preview.max_bytes as usize;
    let (png_bytes, final_pixels, final_w, final_h) = loop {
        let composited = apply_background(&pixels, width, height, background);
        let png = pixels_to_png_bytes(&composited, width, height);
        if png.len() <= max_bytes {
            break (png, composited, width, height);
        }
        if width <= 1 && height <= 1 {
            return Err(CoreError::limit_exceeded(format!(
                "Preview PNG exceeds the byte limit ({max_bytes} bytes)"
            ))
            .with_details(JsonValue::object([
                ("limit", (max_bytes as u64).into()),
                ("actual", (png.len() as u64).into()),
            ])));
        }
        let (new_pixels, new_w, new_h) = downsample_nearest(&pixels, width, height, 2);
        pixels = new_pixels;
        width = new_w;
        height = new_h;
        effective_scale /= 2.0;
        truncated = true;
    };
    let png_len = png_bytes.len();
    let artifact = store_artifact(
        app,
        &options.principal.id,
        Some(doc_id.clone()),
        Some("preview.png".to_string()),
        "image/png",
        png_bytes.clone(),
        Some(final_w as u32),
        Some(final_h as u32),
    )?;
    let artifact_id = artifact.id.clone();
    let now = app.now_ms();
    app.events.emit(
        "ArtifactCreated",
        EventCategory::Document,
        now,
        Some(doc_id.clone()),
        Some(revision),
        None,
        None,
        JsonValue::object([
            ("artifact_id", artifact_id.as_str().to_string().into()),
            ("media_type", "image/png".into()),
        ]),
    );
    let _ = final_pixels;
    let resource_uri = format!("pixora://artifacts/{artifact_id}");
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("target", target.into()),
        (
            "preview",
            JsonValue::object([
                ("media_type", "image/png".into()),
                ("bytes_base64", base64_encode(&png_bytes).into()),
                ("width", (final_w as u64).into()),
                ("height", (final_h as u64).into()),
                ("png_bytes", (png_len as u64).into()),
            ]),
        ),
        ("width", (final_w as u64).into()),
        ("height", (final_h as u64).into()),
        ("effective_scale", JsonValue::Float(effective_scale)),
        (
            "source_size",
            JsonValue::object([
                ("width", i64::from(source_size.0).into()),
                ("height", i64::from(source_size.1).into()),
            ]),
        ),
        ("rendered_region", rendered_region.to_json()),
        ("staged", staged.into()),
        ("artifact_id", artifact_id.as_str().to_string().into()),
        ("resource_uri", resource_uri.into()),
        ("truncated", truncated.into()),
        ("warnings", JsonValue::Array(warnings)),
        ("no_change", false.into()),
    ]))
}

#[allow(clippy::too_many_lines)]
pub(crate) fn document_preview(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let context = app.context_for(
        &options.principal,
        &doc_id,
        app.combine_context_id(params, options)?.as_ref(),
    )?;
    let tx_id = app.combine_tx_id(params, options)?;
    let allow_ui_staged = bool_or(params, "include_staged", false)?;
    let (snapshot_doc, revision, staged) =
        app.read_view_scoped(&doc_id, tx_id.as_ref(), &options.principal, allow_ui_staged)?;
    let mut doc = snapshot_doc.clone();
    let target = opt_str(params, "target")?.unwrap_or("document");
    if !matches!(target, "document" | "frame" | "layer" | "region" | "spritesheet") {
        return Err(field_error(
            "target",
            format!("Unsupported preview target: {target:?}"),
        ));
    }
    let background = parse_background(params)?;
    let requested_scale = opt_i64(params, "scale")?.unwrap_or(1);
    if !(1..=16).contains(&requested_scale) {
        return Err(
            CoreError::new(ErrorCode::ValueOutOfRange, "scale must be in 1..=16")
                .with_details(JsonValue::object([("field", "scale".into())])),
        );
    }
    let requested_scale = requested_scale as u32;
    let preview_policy = &app.policy.preview;
    let parse_max = |key: &str| -> CoreResult<u32> {
        match opt_i64(params, key)? {
            Some(value)
                if (i64::from(preview_policy.min_side)..=i64::from(preview_policy.max_side_limit))
                    .contains(&value) =>
            {
                Ok(value as u32)
            }
            Some(value) => Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!(
                    "{key} must be in {}..={}, got {value}",
                    preview_policy.min_side, preview_policy.max_side_limit
                ),
            )
            .with_details(JsonValue::object([("field", key.into())]))),
            None => Ok(preview_policy.default_max_side),
        }
    };
    let max_width = parse_max("max_width")?;
    let max_height = parse_max("max_height")?;
    let include_reference = bool_or(params, "include_reference_layers", false)?;
    let onion = parse_onion(app, &doc, params, target)?;
    let canvas_w = doc.sprite.canvas.width;
    let canvas_h = doc.sprite.canvas.height;
    let active_frame = context.active_frame_id.clone();
    let warnings: Vec<JsonValue> = Vec::new();

    match target {
        "document" | "frame" | "region" => {
            let (frame_id, _) = frame_from_ids(&doc, params, active_frame.as_ref())?;
            let (region, rendered_region, source_size) = if target == "region" {
                let Some(region_value) = params.get("region").filter(|v| !v.is_null()) else {
                    return Err(missing("region"));
                };
                let requested = parse_rect(region_value, "region")?;
                let canvas_int = IntRect {
                    x0: 0,
                    y0: 0,
                    x1: i64::from(canvas_w),
                    y1: i64::from(canvas_h),
                };
                let requested_int = requested
                    .to_int_rect()
                    .ok_or_else(|| CoreError::new(ErrorCode::OutOfBounds, "Region is empty"))?;
                let clipped = requested_int.intersection(&canvas_int).ok_or_else(|| {
                    CoreError::new(ErrorCode::OutOfBounds, "Region does not intersect the canvas")
                })?;
                let rect = clipped
                    .to_rect()
                    .ok_or_else(|| CoreError::new(ErrorCode::InvalidArgument, "Region does not fit"))?;
                (Some(rect), rect, (rect.width, rect.height))
            } else {
                (None, Rect::new(0, 0, canvas_w, canvas_h), (canvas_w, canvas_h))
            };
            let request = RenderRequest {
                frame_id,
                region,
                background: RenderBackground::Transparent,
                include_reference_layers: include_reference,
                allow_pass_through: true,
                onion_skin: onion,
            };
            let surface = if staged {
                // Staged overlays must never pollute the mainline scene/preview caches.
                Compositor::render(&doc, &request)?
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
                app.render.render(&snapshot, &request)?
            };
            let pixels = surface_pixels(&surface);
            finalize_preview(
                app,
                options,
                &doc_id,
                revision,
                staged,
                target,
                pixels,
                surface.width() as usize,
                surface.height() as usize,
                rendered_region,
                source_size,
                requested_scale,
                max_width,
                max_height,
                background,
                warnings,
            )
        }
        "layer" => {
            let Some(raw) = opt_str(params, "layer_id")? else {
                return Err(missing("layer_id"));
            };
            let layer_id = parse_layer_id(raw)?;
            let temp = layer_filtered_document(&doc, &layer_id)?;
            let (frame_id, _) = frame_from_ids(&temp, params, active_frame.as_ref())?;
            let mut onion = onion;
            if let Some(options) = onion.as_mut() {
                if options.current_layer_only {
                    options.scope_layer_id = Some(layer_id.clone());
                }
            }
            let request = RenderRequest {
                frame_id,
                region: None,
                background: RenderBackground::Transparent,
                include_reference_layers: include_reference,
                allow_pass_through: true,
                onion_skin: onion,
            };
            let surface = Compositor::render(&temp, &request)?;
            let pixels = surface_pixels(&surface);
            finalize_preview(
                app,
                options,
                &doc_id,
                revision,
                staged,
                target,
                pixels,
                surface.width() as usize,
                surface.height() as usize,
                Rect::new(0, 0, canvas_w, canvas_h),
                (canvas_w, canvas_h),
                requested_scale,
                max_width,
                max_height,
                background,
                warnings,
            )
        }
        "spritesheet" => {
            let sheet = parse_sheet(params, &doc)?;
            let _ = sheet.use_tag_repeat;
            if let Some(layer_id) = &sheet.layer_id {
                doc = layer_filtered_document(&doc, layer_id)?;
            }
            if sheet.frames.is_empty() {
                return Err(CoreError::new(
                    ErrorCode::InvalidArgument,
                    "Spritesheet preview selection is empty",
                ));
            }
            if sheet.frames.len() > preview_policy.max_sheet_frames as usize {
                return Err(CoreError::limit_exceeded(format!(
                    "Spritesheet preview supports at most {} frames",
                    preview_policy.max_sheet_frames
                )));
            }
            let mut rendered: Vec<(usize, Surface)> = Vec::new();
            for (frame_id, frame_index) in &sheet.frames {
                let request = RenderRequest {
                    frame_id: frame_id.clone(),
                    region: None,
                    background: RenderBackground::Transparent,
                    include_reference_layers: include_reference,
                    allow_pass_through: true,
                    onion_skin: None,
                };
                let surface = Compositor::render(&doc, &request)?;
                if sheet.ignore_empty && surface_pixels(&surface).iter().all(|p| p.a == 0) {
                    continue;
                }
                rendered.push((*frame_index, surface));
            }
            if rendered.is_empty() {
                return Err(CoreError::new(
                    ErrorCode::InvalidArgument,
                    "No non-empty frames remain after ignore_empty",
                ));
            }
            let n = rendered.len();
            let (cols, rows) = match sheet.sheet_type.as_str() {
                "horizontal" => (n, 1usize),
                "vertical" => (1usize, n),
                "columns" => {
                    let cols = sheet.columns.unwrap_or(n).clamp(1, n);
                    (cols, n.div_ceil(cols))
                }
                "rows" => {
                    let rows = sheet.rows.unwrap_or(n).clamp(1, n);
                    (n.div_ceil(rows), rows)
                }
                _ => unreachable!(),
            };
            let frame_w = canvas_w as usize;
            let frame_h = canvas_h as usize;
            let shape_pad = sheet.shape_padding as usize;
            let border = sheet.border_padding as usize;
            let inner = sheet.inner_padding as usize;
            let cell_w = frame_w + 2 * shape_pad;
            let cell_h = frame_h + 2 * shape_pad;
            let sheet_w = 2 * border + cols * cell_w + cols.saturating_sub(1) * inner;
            let sheet_h = 2 * border + rows * cell_h + rows.saturating_sub(1) * inner;
            if (sheet_w as u64) * (sheet_h as u64) > preview_policy.sheet_max_pixels {
                return Err(CoreError::limit_exceeded(format!(
                    "Spritesheet preview area {}x{} exceeds the pixel limit",
                    sheet_w, sheet_h
                )));
            }
            let mut sheet_pixels = vec![Rgba8::TRANSPARENT; sheet_w * sheet_h];
            let extrude = sheet.extrude as isize;
            for (slot, (_, surface)) in rendered.iter().enumerate() {
                let col = slot % cols;
                let row = slot / cols;
                let origin_x = border + col * (cell_w + inner) + shape_pad;
                let origin_y = border + row * (cell_h + inner) + shape_pad;
                let x_min = origin_x as isize - extrude;
                let y_min = origin_y as isize - extrude;
                let x_max = origin_x as isize + frame_w as isize + extrude;
                let y_max = origin_y as isize + frame_h as isize + extrude;
                for py in y_min..y_max {
                    let sy = (py - origin_y as isize).clamp(0, frame_h as isize - 1) as u32;
                    for px in x_min..x_max {
                        if px < 0 || py < 0 || px >= sheet_w as isize || py >= sheet_h as isize {
                            continue;
                        }
                        let sx = (px - origin_x as isize).clamp(0, frame_w as isize - 1) as u32;
                        if let Some(pixel) = surface.get_pixel(sx, sy) {
                            sheet_pixels[py as usize * sheet_w + px as usize] = pixel;
                        }
                    }
                }
            }
            finalize_preview(
                app,
                options,
                &doc_id,
                revision,
                staged,
                target,
                sheet_pixels,
                sheet_w,
                sheet_h,
                Rect::new(0, 0, sheet_w as u32, sheet_h as u32),
                (sheet_w as u32, sheet_h as u32),
                requested_scale,
                max_width,
                max_height,
                background,
                warnings,
            )
        }
        _ => unreachable!(),
    }
}
