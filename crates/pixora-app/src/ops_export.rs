//! Export operations: `export_png`, `export_gif`, `export_spritesheet`,
//! `export_json_metadata` and `export_ase`.
//!
//! All exports read only the committed snapshot (staging of other
//! transactions never leaks), never modify the document or history, and
//! write output either atomically inside a workspace root (temp+rename) or
//! into the in-memory Artifact Store.

use std::collections::{BTreeMap, BTreeSet};

use pixora_core::animation::{export_sequence, FrameSelection, Timeline};
use pixora_core::color::{BlendMode, ColorMode, Palette, Rgba8};
use pixora_core::document::DocumentSnapshot;
use pixora_core::formats::ase::{write_ase, AseWriteOptions};
use pixora_core::formats::gif::{encode_gif, GifDitherMode, GifFrameInput, GifOptions, GifPaletteMode};
use pixora_core::formats::png::{encode_png_gray, encode_png_indexed, encode_png_rgb, encode_png_rgba};
use pixora_core::formats::spritesheet::{
    build_sheet, build_sheet_json, SheetDataFormat, SheetFrameInput, SheetLayerMeta, SheetMeta, SheetOptions,
    SheetPlacement, SheetTagMeta, SheetType,
};
use pixora_core::geometry::{IntRect, Rect};
use pixora_core::model::{Document, LayerKind};
use pixora_core::render::{Compositor, RenderBackground, RenderRequest, Surface};
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId, TagId};

use crate::app::PixoraApp;
use crate::files;
use crate::ops_files::{export_output_for_path, store_artifact_output};
use crate::params::{
    bool_or, field_error, opt_array, opt_i64, opt_object, opt_str, parse_frame_id, parse_layer_id,
    parse_rect, parse_tag_id, warning_json,
};
use crate::types::{scope, CallOptions};

fn unsupported_parameter(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::UnsupportedParameter, message.into())
        .with_details(JsonValue::object([("field", field.to_string().into())]))
}

fn value_out_of_range(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::ValueOutOfRange, message.into())
        .with_details(JsonValue::object([("field", field.to_string().into())]))
}

fn warning(code: &str, message: impl Into<String>) -> JsonValue {
    warning_json(code, &message.into(), None)
}

fn require_export_scope(app: &PixoraApp, options: &CallOptions) -> CoreResult<()> {
    app.require_scope(&options.principal, scope::EXPORT)
}

fn committed_snapshot(
    app: &PixoraApp,
    doc_id: &DocumentId,
) -> CoreResult<(std::sync::Arc<DocumentSnapshot>, u64)> {
    let entry = app.doc(doc_id)?;
    let snapshot = entry.engine.snapshot();
    let revision = snapshot.revision();
    Ok((snapshot, revision))
}

fn parse_scale(params: &JsonValue) -> CoreResult<u32> {
    let scale = opt_i64(params, "scale")?.unwrap_or(1);
    if !(1..=16).contains(&scale) {
        return Err(value_out_of_range("scale", "scale must be in 1..=16"));
    }
    Ok(scale as u32)
}

fn parse_compression_level(params: &JsonValue) -> CoreResult<u8> {
    let level = opt_i64(params, "compression_level")?.unwrap_or(6);
    if !(0..=9).contains(&level) {
        return Err(value_out_of_range(
            "compression_level",
            "compression_level must be in 0..=9",
        ));
    }
    Ok(level as u8)
}

fn parse_export_background(params: &JsonValue, allow_alpha: bool) -> CoreResult<RenderBackground> {
    let Some(value) = params.get("background").filter(|v| !v.is_null()) else {
        return Ok(RenderBackground::Transparent);
    };
    let Some(text) = value.as_str() else {
        return Err(field_error(
            "background",
            "background must be 'transparent' or a hex color",
        ));
    };
    if text == "transparent" {
        return Ok(RenderBackground::Transparent);
    }
    if !text.starts_with('#') {
        return Err(field_error(
            "background",
            format!("Unsupported background value: {text:?}"),
        ));
    }
    let rgba = Rgba8::parse_hex(text).map_err(|mut error| {
        if let Some(JsonValue::Object(map)) = &mut error.details {
            map.insert("field".to_string(), JsonValue::String("background".into()));
        } else {
            error.details = Some(JsonValue::object([("field", "background".into())]));
        }
        error
    })?;
    if !allow_alpha && rgba.a != 255 {
        return Err(field_error(
            "background",
            "GIF background must be opaque (#RRGGBB) or transparent",
        ));
    }
    Ok(RenderBackground::Color(rgba))
}

fn parse_sheet_background(params: &JsonValue) -> CoreResult<Option<Rgba8>> {
    match parse_export_background(params, true)? {
        RenderBackground::Transparent => Ok(None),
        RenderBackground::Color(rgba) => Ok(Some(rgba)),
        RenderBackground::Checker => Ok(None),
    }
}

fn render_surface(
    doc: &Document,
    frame_id: &FrameId,
    region: Option<Rect>,
    background: RenderBackground,
) -> CoreResult<Surface> {
    let request = RenderRequest {
        frame_id: frame_id.clone(),
        region,
        background,
        include_reference_layers: false,
        allow_pass_through: true,
        onion_skin: None,
    };
    Compositor::render(doc, &request)
}

fn scale_rgba_nearest(rgba: &[u8], width: u32, height: u32, scale: u32) -> Vec<u8> {
    if scale <= 1 {
        return rgba.to_vec();
    }
    let w = width as usize;
    let h = height as usize;
    let s = scale as usize;
    let out_w = w * s;
    let out_h = h * s;
    let mut out = vec![0u8; out_w * out_h * 4];
    for y in 0..out_h {
        let sy = y / s;
        for x in 0..out_w {
            let sx = x / s;
            let src = (sy * w + sx) * 4;
            let dst = (y * out_w + x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

fn check_output_bytes_limit(app: &PixoraApp, bytes: usize) -> CoreResult<()> {
    let limit = app.policy.limits.max_file_bytes;
    if bytes as u64 > limit {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!("Export size {bytes} bytes exceeds limit {limit}"),
        )
        .with_details(JsonValue::object([
            ("limit", limit.into()),
            ("actual", (bytes as u64).into()),
        ])));
    }
    Ok(())
}

fn check_output_pixels_limit(app: &PixoraApp, width: u32, height: u32) -> CoreResult<()> {
    let pixels = u64::from(width) * u64::from(height);
    let max_bytes = app.policy.limits.max_uncompressed_bytes;
    if pixels.saturating_mul(4) > max_bytes {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "Output {}x{} ({} pixels) exceeds policy limits",
                width, height, pixels
            ),
        )
        .with_details(JsonValue::object([
            ("limit", max_bytes.into()),
            ("actual", pixels.saturating_mul(4).into()),
        ])));
    }
    Ok(())
}

fn active_frame_from_context(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
    doc_id: &DocumentId,
) -> CoreResult<Option<FrameId>> {
    let context_id = app.combine_context_id(params, options)?;
    let context = app.context_for(&options.principal, doc_id, context_id.as_ref())?;
    Ok(context.active_frame_id)
}

fn file_output(path: &str, bytes: usize, media_type: &str) -> JsonValue {
    JsonValue::object([
        ("kind", "file".into()),
        ("path", path.to_string().into()),
        ("bytes", (bytes as u64).into()),
        ("media_type", media_type.to_string().into()),
    ])
}

fn replace_extension_with_json(relative: &str) -> String {
    let segment_start = relative.rfind('/').map(|i| i + 1).unwrap_or(0);
    match relative[segment_start..].rfind('.') {
        Some(dot) => format!("{}.json", &relative[..segment_start + dot]),
        None => format!("{relative}.json"),
    }
}

fn basename(relative: &str) -> &str {
    relative.rsplit('/').next().unwrap_or(relative)
}

fn tag_index_in(doc: &Document, frame_id: &FrameId) -> Option<usize> {
    doc.sprite.frame_index(frame_id)
}

// ----------------------------------------------------------------------
// export_png
// ----------------------------------------------------------------------

fn parse_png_region(doc: &Document, params: &JsonValue) -> CoreResult<Option<Rect>> {
    let Some(value) = params.get("region").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let requested = parse_rect(value, "region")?;
    let canvas = IntRect {
        x0: 0,
        y0: 0,
        x1: i64::from(doc.sprite.canvas.width),
        y1: i64::from(doc.sprite.canvas.height),
    };
    let requested_int = requested
        .to_int_rect()
        .ok_or_else(|| CoreError::new(ErrorCode::OutOfBounds, "Region is empty"))?;
    let clipped = requested_int
        .intersection(&canvas)
        .ok_or_else(|| CoreError::new(ErrorCode::OutOfBounds, "Region does not intersect the canvas"))?;
    let rect = clipped
        .to_rect()
        .ok_or_else(|| CoreError::new(ErrorCode::InvalidArgument, "Region does not fit"))?;
    Ok(Some(rect))
}

fn palette_for_frame<'a>(doc: &'a Document, frame_id: &FrameId) -> Option<&'a Palette> {
    let frame_index = doc.sprite.frame_index(frame_id)?;
    let mut best: Option<&Palette> = None;
    let mut best_index: Option<usize> = None;
    for palette in &doc.sprite.palette_set.palettes {
        if let Some(pi) = doc.sprite.frame_index(&palette.frame_id) {
            if pi <= frame_index && best_index.is_none_or(|current| pi >= current) {
                best = Some(palette);
                best_index = Some(pi);
            }
        }
    }
    best.or_else(|| doc.sprite.palette_set.palettes.first())
}

fn indexed_composite_is_exact(doc: &Document, frame_id: &FrameId) -> bool {
    if doc.sprite.color_mode != ColorMode::Indexed {
        return false;
    }
    let cels: Vec<_> = doc
        .sprite
        .cels
        .iter()
        .filter(|cel| &cel.frame_id == frame_id)
        .collect();
    for layer in &doc.sprite.layers {
        if layer.kind == LayerKind::Group {
            continue;
        }
        if !layer.flags.visible {
            continue;
        }
        let has_cel = cels.iter().any(|cel| cel.layer_id == layer.id);
        if !has_cel {
            continue;
        }
        if layer.opacity == 0 {
            continue;
        }
        if layer.opacity != 255 || layer.blend_mode != BlendMode::Normal || layer.clipping {
            return false;
        }
        if cels
            .iter()
            .any(|cel| cel.layer_id == layer.id && cel.opacity != 255 && cel.opacity != 0)
        {
            return false;
        }
    }
    true
}

fn index_rgba_with_palette(rgba: &[u8], palette: &Palette) -> Option<(Vec<u8>, Vec<Rgba8>, Option<u8>)> {
    let colors: Vec<Rgba8> = palette.entries.iter().map(|entry| entry.color).collect();
    if colors.is_empty() || colors.len() > 256 {
        return None;
    }
    let transparent_index = palette.transparent_index;
    let mut lookup: BTreeMap<[u8; 4], u8> = BTreeMap::new();
    for (index, color) in colors.iter().enumerate() {
        if Some(index as u8) == transparent_index {
            continue;
        }
        lookup.entry(color.to_array()).or_insert(index as u8);
    }
    let mut indices = Vec::with_capacity(rgba.len() / 4);
    let mut used_transparent = false;
    for pixel in rgba.as_chunks::<4>().0 {
        if pixel[3] == 0 {
            let t = transparent_index?;
            indices.push(t);
            used_transparent = true;
            continue;
        }
        let key = [pixel[0], pixel[1], pixel[2], pixel[3]];
        let index = *lookup.get(&key)?;
        indices.push(index);
    }
    let transparent = if used_transparent { transparent_index } else { None };
    Some((indices, colors, transparent))
}

#[allow(clippy::too_many_lines)]
fn export_png(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    require_export_scope(app, options)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let active_frame = active_frame_from_context(app, params, options, &doc_id)?;
    let (snapshot, revision) = committed_snapshot(app, &doc_id)?;
    let doc = snapshot.document();
    let (frame_id, frame_index) =
        crate::mutations::resolve_frame_in(doc, params, active_frame.as_ref(), true)?
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let region = parse_png_region(doc, params)?;
    let background = parse_export_background(params, true)?;
    let scale = parse_scale(params)?;
    let level = parse_compression_level(params)?;
    let color_mode_param = opt_str(params, "color_mode")?.unwrap_or("auto");
    if !matches!(
        color_mode_param,
        "auto" | "rgba" | "rgb" | "indexed" | "grayscale"
    ) {
        return Err(field_error(
            "color_mode",
            format!("Unsupported color_mode {color_mode_param:?}"),
        ));
    }
    let surface = render_surface(doc, &frame_id, region, background)?;
    let (src_w, src_h) = (surface.width(), surface.height());
    let out_w = src_w
        .checked_mul(scale)
        .ok_or_else(|| CoreError::new(ErrorCode::LimitExceeded, "Output width overflow"))?;
    let out_h = src_h
        .checked_mul(scale)
        .ok_or_else(|| CoreError::new(ErrorCode::LimitExceeded, "Output height overflow"))?;
    check_output_pixels_limit(app, out_w, out_h)?;
    let scaled = scale_rgba_nearest(surface.bytes(), src_w, src_h, scale);

    let mut warnings: Vec<JsonValue> = Vec::new();
    let (bytes, color_mode_used) = match color_mode_param {
        "auto" | "rgba" => {
            let bytes = encode_png_rgba(out_w, out_h, &scaled, level)?;
            (bytes, "rgba")
        }
        "rgb" => {
            let mut rgb = Vec::with_capacity(scaled.len() / 4 * 3);
            let mut had_alpha = false;
            for pixel in scaled.as_chunks::<4>().0 {
                if pixel[3] != 255 {
                    had_alpha = true;
                }
                rgb.extend_from_slice(&pixel[0..3]);
            }
            if had_alpha {
                warnings.push(warning(
                    "TRANSPARENCY_DROPPED",
                    "RGB export discarded alpha; transparent pixels were flattened",
                ));
            }
            let bytes = encode_png_rgb(out_w, out_h, &rgb, level)?;
            (bytes, "rgb")
        }
        "grayscale" => {
            let mut values = Vec::with_capacity(scaled.len() / 4);
            let mut alphas = Vec::with_capacity(scaled.len() / 4);
            let mut any_alpha = false;
            let mut hue_lost = false;
            for pixel in scaled.as_chunks::<4>().0 {
                if pixel[3] < 255 {
                    any_alpha = true;
                }
                if pixel[3] > 0 && (pixel[0] != pixel[1] || pixel[1] != pixel[2]) {
                    hue_lost = true;
                }
                let luma = ((77u32 * u32::from(pixel[0])
                    + 150u32 * u32::from(pixel[1])
                    + 29u32 * u32::from(pixel[2])
                    + 128)
                    >> 8) as u8;
                values.push(luma);
                alphas.push(pixel[3]);
            }
            if hue_lost {
                warnings.push(warning(
                    "HUE_LOST",
                    "Grayscale export converted colored pixels to luma",
                ));
            }
            let bytes = if any_alpha {
                encode_png_gray(out_w, out_h, &values, Some(&alphas), level)?
            } else {
                encode_png_gray(out_w, out_h, &values, None, level)?
            };
            (bytes, "grayscale")
        }
        "indexed" => {
            if !indexed_composite_is_exact(doc, &frame_id) {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    "Indexed PNG export requires an indexed document with exact unblended composite",
                )
                .with_details(JsonValue::object([("color_mode", "indexed".into())])));
            }
            let Some(palette) = palette_for_frame(doc, &frame_id) else {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    "Indexed document has no palette for the frame",
                ));
            };
            let Some((indices, colors, transparent)) = index_rgba_with_palette(&scaled, palette) else {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    "Composite colors cannot be represented exactly in the document palette",
                )
                .with_details(JsonValue::object([("color_mode", "indexed".into())])));
            };
            let bytes = encode_png_indexed(out_w, out_h, &indices, &colors, transparent, level)?;
            (bytes, "indexed")
        }
        _ => unreachable!(),
    };
    check_output_bytes_limit(app, bytes.len())?;
    let path = opt_str(params, "path")?;
    let overwrite = bool_or(params, "overwrite", false)?;
    let root = match path {
        Some(_) => Some(files::select_root(app, opt_str(params, "root_id")?)?.clone()),
        None => None,
    };
    let output = export_output_for_path(
        app,
        options,
        root.as_ref(),
        path,
        &bytes,
        "image/png",
        "image.png",
        Some(out_w),
        Some(out_h),
        overwrite,
        &doc_id,
    )?;
    let mut data = JsonValue::object([
        ("output", output),
        ("width", i64::from(out_w).into()),
        ("height", i64::from(out_h).into()),
        ("effective_scale", i64::from(scale).into()),
        ("frame_id", frame_id.as_str().to_string().into()),
        ("frame_index", (frame_index as u64).into()),
        ("color_mode_used", color_mode_used.into()),
        ("revision", revision.into()),
        ("warnings", JsonValue::Array(warnings)),
    ]);
    if let Some(region) = region {
        data.insert(
            "region",
            JsonValue::object([
                ("x", i64::from(region.x).into()),
                ("y", i64::from(region.y).into()),
                ("width", i64::from(region.width).into()),
                ("height", i64::from(region.height).into()),
            ]),
        );
    }
    Ok(data)
}

// ----------------------------------------------------------------------
// Frame selection helpers (GIF / spritesheet)
// ----------------------------------------------------------------------

fn frame_indices_from_array(doc: &Document, items: &[JsonValue]) -> CoreResult<Vec<usize>> {
    if items.is_empty() {
        return Err(field_error("frame_indices", "frame_indices must not be empty"));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(index) = item.as_i64() else {
            return Err(field_error(
                "frame_indices",
                "frame_indices items must be integers",
            ));
        };
        if index < 0 || index as usize >= doc.sprite.frames.len() {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame index {index} is out of range"),
            ));
        }
        out.push(index as usize);
    }
    Ok(out)
}

fn frame_indices_from_ids(doc: &Document, items: &[JsonValue]) -> CoreResult<Vec<usize>> {
    if items.is_empty() {
        return Err(field_error("frame_ids", "frame_ids must not be empty"));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(raw) = item.as_str() else {
            return Err(field_error("frame_ids", "frame_ids items must be strings"));
        };
        let id = parse_frame_id(raw)?;
        let Some(index) = doc.sprite.frame_index(&id) else {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame {id} not found"),
            ));
        };
        out.push(index);
    }
    Ok(out)
}

fn parse_tag_selector(doc: &Document, raw: &str) -> CoreResult<TagId> {
    let id = parse_tag_id(raw)?;
    if !doc.sprite.tags.iter().any(|tag| tag.id == id) {
        return Err(CoreError::new(
            ErrorCode::TagNotFound,
            format!("Tag {id} not found"),
        ));
    }
    Ok(id)
}

fn selection_from_params(
    doc: &Document,
    tag: Option<TagId>,
    frame_ids: Option<&[JsonValue]>,
    frame_indices: Option<&[JsonValue]>,
    field: &str,
) -> CoreResult<FrameSelection> {
    let selectors =
        usize::from(tag.is_some()) + usize::from(frame_ids.is_some()) + usize::from(frame_indices.is_some());
    if selectors > 1 {
        return Err(field_error(
            field,
            "tag_id, frame_ids and frame_indices are mutually exclusive",
        ));
    }
    if let Some(tag_id) = tag {
        return Ok(FrameSelection::Tag(tag_id));
    }
    if let Some(items) = frame_ids {
        return Ok(FrameSelection::Indices(frame_indices_from_ids(doc, items)?));
    }
    if let Some(items) = frame_indices {
        return Ok(FrameSelection::Indices(frame_indices_from_array(doc, items)?));
    }
    Ok(FrameSelection::All)
}

// ----------------------------------------------------------------------
// export_gif
// ----------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn export_gif(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    require_export_scope(app, options)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let (snapshot, revision) = committed_snapshot(app, &doc_id)?;
    let doc = snapshot.document();

    let tag = match opt_str(params, "tag_id")? {
        Some(raw) => Some(parse_tag_selector(doc, raw)?),
        None => None,
    };
    let frame_ids = opt_array(params, "frame_ids")?;
    let frame_indices = opt_array(params, "frame_indices")?;
    let selection = selection_from_params(doc, tag.clone(), frame_ids, frame_indices, "frames")?;
    let use_tag_repeat = bool_or(params, "use_tag_repeat", false)?;
    let loop_count = opt_i64(params, "loop")?.unwrap_or(0);
    if !(0..=65535).contains(&loop_count) {
        return Err(value_out_of_range("loop", "loop must be in 0..=65535"));
    }
    let loop_count = loop_count as u16;
    let scale = parse_scale(params)?;
    let background = parse_export_background(params, false)?;
    let palette_mode = GifPaletteMode::parse(opt_str(params, "palette")?.unwrap_or("auto"))?;
    let max_colors = opt_i64(params, "max_colors")?.unwrap_or(256);
    if !(2..=256).contains(&max_colors) {
        return Err(value_out_of_range("max_colors", "max_colors must be in 2..=256"));
    }
    let max_colors = max_colors as u16;
    let dither = GifDitherMode::parse(opt_str(params, "dither")?.unwrap_or("none"))?;
    let optimize_frames = bool_or(params, "optimize_frames", false)?;

    let timeline = Timeline::from_document(doc);
    let sequence = export_sequence(&timeline, &selection, use_tag_repeat)?;
    let max_frames = app.policy.limits.max_gif_frames as usize;
    if sequence.frames.len() > max_frames {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "GIF export requested {} frames, limit is {max_frames}",
                sequence.frames.len()
            ),
        )
        .with_details(JsonValue::object([
            ("limit", (max_frames as u64).into()),
            ("actual", (sequence.frames.len() as u64).into()),
        ])));
    }
    let out_w = doc
        .sprite
        .canvas
        .width
        .checked_mul(scale)
        .ok_or_else(|| CoreError::new(ErrorCode::LimitExceeded, "Output width overflow"))?;
    let out_h = doc
        .sprite
        .canvas
        .height
        .checked_mul(scale)
        .ok_or_else(|| CoreError::new(ErrorCode::LimitExceeded, "Output height overflow"))?;
    if out_w > 65535 || out_h > 65535 {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "GIF dimensions exceed 65535 pixels",
        ));
    }
    check_output_pixels_limit(app, out_w, out_h)?;

    let mut inputs = Vec::with_capacity(sequence.frames.len());
    for frame in &sequence.frames {
        let surface = render_surface(doc, &frame.frame_id, None, background)?;
        let scaled = scale_rgba_nearest(surface.bytes(), surface.width(), surface.height(), scale);
        inputs.push(GifFrameInput {
            duration_ms: frame.duration_ms,
            rgba: scaled,
        });
    }
    let encoded = encode_gif(
        &inputs,
        out_w,
        out_h,
        &GifOptions {
            loop_count,
            max_colors,
            palette_mode,
            dither,
            optimize_frames,
        },
    )?;
    check_output_bytes_limit(app, encoded.bytes.len())?;

    // Merge warnings without duplicating codes; encoder warnings carry details.
    let mut warnings = Vec::new();
    let mut seen_codes: BTreeSet<String> = BTreeSet::new();
    for item in &encoded.warnings {
        if let Some(code) = item.get("code").and_then(JsonValue::as_str) {
            if seen_codes.insert(code.to_string()) {
                warnings.push(item.clone());
            }
        }
    }
    for code in &sequence.warnings {
        if seen_codes.insert(code.clone()) {
            let message = match code.as_str() {
                "TAG_REPEAT_ZERO_AS_ONE" => {
                    "Tag repeat=0 was treated as a single pass for export".to_string()
                }
                "GIF_DELAY_ROUNDED" => "Frame delays were rounded to 1/100 s".to_string(),
                other => other.to_string(),
            };
            warnings.push(warning(code, message));
        }
    }

    let path = opt_str(params, "path")?;
    let overwrite = bool_or(params, "overwrite", false)?;
    let root = match path {
        Some(_) => Some(files::select_root(app, opt_str(params, "root_id")?)?.clone()),
        None => None,
    };
    let output = export_output_for_path(
        app,
        options,
        root.as_ref(),
        path,
        &encoded.bytes,
        "image/gif",
        "image.gif",
        Some(out_w),
        Some(out_h),
        overwrite,
        &doc_id,
    )?;
    let frames_used = JsonValue::array(sequence.frames.iter().map(|frame| {
        JsonValue::object([
            ("frame_id", frame.frame_id.as_str().to_string().into()),
            ("frame_index", (frame.frame_index as u64).into()),
            ("duration_ms", i64::from(frame.duration_ms).into()),
            ("delay_cs", i64::from(frame.delay_cs).into()),
        ])
    }));
    let mut data = JsonValue::object([
        ("output", output),
        ("frame_count", (encoded.frame_count as u64).into()),
        ("width", i64::from(encoded.width).into()),
        ("height", i64::from(encoded.height).into()),
        ("loop", i64::from(loop_count).into()),
        ("total_duration_ms", encoded.total_duration_ms.into()),
        ("effective_scale", i64::from(scale).into()),
        ("frames_used", frames_used),
        (
            "color_handling",
            JsonValue::object([
                ("global_palette", encoded.global_palette.into()),
                ("per_frame_palettes", i64::from(encoded.per_frame_palettes).into()),
                ("colors_reduced", encoded.colors_reduced.into()),
                ("dither", encoded.dither.as_str().into()),
                ("optimized_frames", encoded.optimized_frames.into()),
            ]),
        ),
        ("revision", revision.into()),
        ("warnings", JsonValue::Array(warnings)),
    ]);
    if let Some(tag_id) = tag {
        data.insert("tag_id", JsonValue::String(tag_id.as_str().to_string()));
    }
    Ok(data)
}

// ----------------------------------------------------------------------
// export_spritesheet
// ----------------------------------------------------------------------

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

fn layer_filtered_document(doc: &Document, layer_id: &LayerId) -> CoreResult<Document> {
    if doc.sprite.layer(layer_id).is_none() {
        return Err(
            CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")).with_details(
                JsonValue::object([("entity", "layer".into()), ("id", layer_id.as_str().into())]),
            ),
        );
    }
    let subtree = collect_subtree(doc, layer_id);
    let mut temp = doc.clone();
    temp.sprite.layers.retain(|layer| subtree.contains(&layer.id));
    for layer in &mut temp.sprite.layers {
        if &layer.id == layer_id {
            layer.flags.visible = true;
        }
    }
    temp.sprite.cels.retain(|cel| subtree.contains(&cel.layer_id));
    Ok(temp)
}

fn placement_json(placement: &SheetPlacement) -> JsonValue {
    JsonValue::object([
        ("frame_id", placement.frame_id.clone().into()),
        ("frame_index", (placement.frame_index as u64).into()),
        ("name", placement.name.clone().into()),
        (
            "frame",
            JsonValue::object([
                ("x", i64::from(placement.frame.x).into()),
                ("y", i64::from(placement.frame.y).into()),
                ("w", i64::from(placement.frame.width).into()),
                ("h", i64::from(placement.frame.height).into()),
            ]),
        ),
        ("duration_ms", i64::from(placement.duration_ms).into()),
        ("trimmed", placement.trimmed.into()),
        (
            "sprite_source_size",
            JsonValue::object([
                ("x", i64::from(placement.sprite_source.x).into()),
                ("y", i64::from(placement.sprite_source.y).into()),
                ("w", i64::from(placement.sprite_source.width).into()),
                ("h", i64::from(placement.sprite_source.height).into()),
            ]),
        ),
        (
            "source_size",
            JsonValue::object([
                ("w", i64::from(placement.source_size.0).into()),
                ("h", i64::from(placement.source_size.1).into()),
            ]),
        ),
    ])
}

fn parse_optional_padding(params: &JsonValue, key: &str) -> CoreResult<u32> {
    let value = opt_i64(params, key)?.unwrap_or(0);
    if !(0..=1024).contains(&value) {
        return Err(value_out_of_range(key, format!("{key} must be in 0..=1024")));
    }
    Ok(value as u32)
}

fn reject_p1_sheet_param(params: &JsonValue, key: &str) -> CoreResult<()> {
    if bool_or(params, key, false)? {
        return Err(unsupported_parameter(
            key,
            format!("Spritesheet export parameter {key:?} is reserved for a future version"),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn export_spritesheet(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    require_export_scope(app, options)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let (snapshot, revision) = committed_snapshot(app, &doc_id)?;
    let doc = snapshot.document();

    for key in ["split_layers", "split_tags", "merge_duplicates", "trim_by_grid"] {
        reject_p1_sheet_param(params, key)?;
    }

    let path = opt_str(params, "path")?.map(str::to_string);
    let sheet_path_param = opt_str(params, "sheet_path")?.map(str::to_string);
    let data_path_param = opt_str(params, "data_path")?.map(str::to_string);
    let overwrite = bool_or(params, "overwrite", false)?;
    let level = parse_compression_level(params)?;

    let sheet_type = SheetType::parse(opt_str(params, "type")?.unwrap_or("horizontal"))?;
    let columns = match opt_i64(params, "columns")? {
        Some(v) if (1..=1024).contains(&v) => Some(v as u32),
        Some(_) => return Err(value_out_of_range("columns", "columns must be in 1..=1024")),
        None => None,
    };
    let rows = match opt_i64(params, "rows")? {
        Some(v) if (1..=1024).contains(&v) => Some(v as u32),
        Some(_) => return Err(value_out_of_range("rows", "rows must be in 1..=1024")),
        None => None,
    };
    if columns.is_some() && rows.is_some() {
        return Err(field_error("columns", "columns and rows are mutually exclusive"));
    }
    let border_padding = parse_optional_padding(params, "border_padding")?;
    let shape_padding = parse_optional_padding(params, "shape_padding")?;
    let inner_padding = parse_optional_padding(params, "inner_padding")?;
    let trim = bool_or(params, "trim", false)?;
    let extrude_value = opt_i64(params, "extrude")?.unwrap_or(0);
    if !(0..=16).contains(&extrude_value) {
        return Err(value_out_of_range("extrude", "extrude must be in 0..=16"));
    }
    let extrude = extrude_value as u32;
    if extrude > shape_padding {
        return Err(field_error("extrude", "extrude must not exceed shape_padding"));
    }
    let ignore_empty = bool_or(params, "ignore_empty", false)?;
    let scale = parse_scale(params)?;
    let power_of_two = bool_or(params, "power_of_two", false)?;
    let data_format = SheetDataFormat::parse(opt_str(params, "data_format")?.unwrap_or("hash"))?;
    let background = parse_sheet_background(params)?;
    let image_filename_param = opt_str(params, "image_filename")?.map(str::to_string);
    if let Some(name) = &image_filename_param {
        if name.is_empty() || name.len() > 512 || name.contains('\0') {
            return Err(field_error(
                "image_filename",
                "image_filename must contain 1..=512 characters",
            ));
        }
    }

    let layer_filter = match opt_str(params, "layer_id")? {
        Some(raw) => {
            let id = parse_layer_id(raw)?;
            if doc.sprite.layer(&id).is_none() {
                return Err(CoreError::new(
                    ErrorCode::LayerNotFound,
                    format!("Layer {id} not found"),
                ));
            }
            Some(id)
        }
        None => None,
    };

    let frames_obj = opt_object(params, "frames")?;
    let tag_raw = opt_str(params, "tag_id")?.or(match frames_obj {
        Some(obj) => opt_str(obj, "tag_id")?,
        None => None,
    });
    let tag_id = match tag_raw {
        Some(raw) => Some(parse_tag_selector(doc, raw)?),
        None => None,
    };
    let frame_ids = match frames_obj {
        Some(obj) => opt_array(obj, "frame_ids")?,
        None => None,
    }
    .or(opt_array(params, "frame_ids")?);
    let frame_indices = match frames_obj {
        Some(obj) => opt_array(obj, "frame_indices")?,
        None => None,
    }
    .or(opt_array(params, "frame_indices")?);
    let selection = selection_from_params(doc, tag_id.clone(), frame_ids, frame_indices, "frames")?;
    let use_tag_repeat = bool_or(params, "use_tag_repeat", false)?;
    let timeline = Timeline::from_document(doc);
    let sequence = export_sequence(&timeline, &selection, use_tag_repeat)?;
    let max_frames = app.policy.limits.max_gif_frames as usize;
    if sequence.frames.len() > max_frames {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "Spritesheet export requested {} frames, limit is {max_frames}",
                sequence.frames.len()
            ),
        )
        .with_details(JsonValue::object([
            ("limit", (max_frames as u64).into()),
            ("actual", (sequence.frames.len() as u64).into()),
        ])));
    }

    let render_doc = match &layer_filter {
        Some(layer_id) => layer_filtered_document(doc, layer_id)?,
        None => doc.clone(),
    };
    let mut inputs = Vec::with_capacity(sequence.frames.len());
    for frame in &sequence.frames {
        let surface = render_surface(&render_doc, &frame.frame_id, None, RenderBackground::Transparent)?;
        inputs.push(SheetFrameInput {
            frame_id: frame.frame_id.as_str().to_string(),
            frame_index: frame.frame_index,
            duration_ms: frame.duration_ms,
            width: surface.width(),
            height: surface.height(),
            rgba: surface.bytes().to_vec(),
        });
    }
    let sheet_options = SheetOptions {
        sheet_type,
        columns,
        rows,
        border_padding,
        shape_padding,
        inner_padding,
        trim,
        extrude,
        ignore_empty,
        scale,
        power_of_two,
        background,
        data_format,
    };
    let mut result = build_sheet(&inputs, &sheet_options)?;
    let sheet_pixels = u64::from(result.width) * u64::from(result.height);
    if sheet_pixels > app.policy.limits.max_sprite_sheet_pixels {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "Spritesheet {}x{} ({} pixels) exceeds limit {}",
                result.width, result.height, sheet_pixels, app.policy.limits.max_sprite_sheet_pixels
            ),
        )
        .with_details(JsonValue::object([
            ("limit", app.policy.limits.max_sprite_sheet_pixels.into()),
            ("actual", sheet_pixels.into()),
        ])));
    }

    let title = doc
        .metadata
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "spritesheet".to_string());
    for (position, placement) in result.placements.iter_mut().enumerate() {
        placement.name = format!("{title} {position}.png");
    }
    let image_filename = match (&image_filename_param, &sheet_path_param, &path) {
        (Some(name), _, _) => name.clone(),
        (None, Some(sheet_path), _) => basename(sheet_path).to_string(),
        (None, None, Some(base_path)) => basename(base_path).to_string(),
        (None, None, None) => format!("{title}.png"),
    };

    // Tag metadata visible in the JSON.
    let mut sheet_tags: Vec<SheetTagMeta> = Vec::new();
    if let Some(tag_id) = &tag_id {
        if let Some(tag) = doc.sprite.tags.iter().find(|tag| &tag.id == tag_id) {
            sheet_tags.push(SheetTagMeta {
                name: tag.name.clone(),
                from: 0,
                to: result.placements.len().saturating_sub(1),
                direction: tag.direction.as_str().to_string(),
                color: tag.color.to_hex(),
            });
        }
    } else if frame_ids.is_none() && frame_indices.is_none() {
        for tag in &doc.sprite.tags {
            let (Some(from), Some(to)) = (
                tag_index_in(doc, &tag.start_frame_id),
                tag_index_in(doc, &tag.end_frame_id),
            ) else {
                continue;
            };
            sheet_tags.push(SheetTagMeta {
                name: tag.name.clone(),
                from,
                to,
                direction: tag.direction.as_str().to_string(),
                color: tag.color.to_hex(),
            });
        }
    }
    let sheet_layers: Vec<SheetLayerMeta> = crate::app::ordered_layers_bottom_up(doc)
        .into_iter()
        .map(|layer| SheetLayerMeta {
            name: layer.name.clone(),
            opacity: layer.opacity,
            blend_mode: layer.blend_mode.as_str().to_string(),
        })
        .collect();
    let meta = SheetMeta {
        image_filename: image_filename.clone(),
        scale,
        format: "RGBA8888".to_string(),
        tags: sheet_tags,
        layers: sheet_layers,
    };
    let json_value = build_sheet_json(&result, &sheet_options, &meta);
    let json_bytes = json_value.to_json_string().into_bytes();
    let png_bytes = encode_png_rgba(result.width, result.height, &result.rgba, level)?;
    check_output_bytes_limit(app, png_bytes.len())?;
    check_output_bytes_limit(app, json_bytes.len())?;

    let mut warnings: Vec<JsonValue> = Vec::new();
    let mut seen_codes: BTreeSet<String> = BTreeSet::new();
    for code in &sequence.warnings {
        if code == "TAG_REPEAT_ZERO_AS_ONE" && seen_codes.insert(code.clone()) {
            warnings.push(warning(
                code,
                "Tag repeat=0 was treated as a single pass for export",
            ));
        }
    }

    let has_any_path = path.is_some() || sheet_path_param.is_some() || data_path_param.is_some();
    let outputs = if !has_any_path {
        let sheet_output_base = store_artifact_output(
            app,
            options,
            &png_bytes,
            "image/png",
            &image_filename,
            Some(result.width),
            Some(result.height),
            &doc_id,
        )?;
        let mut sheet_output = sheet_output_base;
        if let Some(map) = sheet_output.as_object_mut() {
            map.insert("width".to_string(), i64::from(result.width).into());
            map.insert("height".to_string(), i64::from(result.height).into());
        }
        let data_output = store_artifact_output(
            app,
            options,
            &json_bytes,
            "application/json",
            "spritesheet.json",
            None,
            None,
            &doc_id,
        )?;
        JsonValue::object([("sheet", sheet_output), ("data", data_output)])
    } else {
        let root = files::select_root(app, opt_str(params, "root_id")?)?.clone();
        let sheet_relative = match sheet_path_param.clone().or_else(|| path.clone()) {
            Some(relative) => relative,
            None => {
                return Err(field_error(
                    "path",
                    "path or sheet_path is required when exporting to files",
                ))
            }
        };
        let data_relative = match data_path_param.clone() {
            Some(relative) => relative,
            None => replace_extension_with_json(
                path.as_deref()
                    .or(sheet_path_param.as_deref())
                    .unwrap_or(&sheet_relative),
            ),
        };
        let sheet_rel = files::normalize_relative_path(&sheet_relative)?;
        let data_rel = files::normalize_relative_path(&data_relative)?;
        if sheet_rel == data_rel {
            return Err(field_error(
                "data_path",
                "sheet and data outputs must use different paths",
            ));
        }
        if !root.writable {
            return Err(CoreError::new(
                ErrorCode::PermissionDenied,
                "Workspace root is read-only",
            ));
        }
        let written = files::write_files_atomic(
            &root,
            &[
                (&sheet_rel, &png_bytes, overwrite),
                (&data_rel, &json_bytes, overwrite),
            ],
        )?;
        let sheet_written = written.first().cloned().unwrap_or(sheet_rel);
        let data_written = written.get(1).cloned().unwrap_or(data_rel);
        let mut sheet_output = file_output(&sheet_written, png_bytes.len(), "image/png");
        if let Some(map) = sheet_output.as_object_mut() {
            map.insert("width".to_string(), i64::from(result.width).into());
            map.insert("height".to_string(), i64::from(result.height).into());
        }
        let data_output = file_output(&data_written, json_bytes.len(), "application/json");
        JsonValue::object([("sheet", sheet_output), ("data", data_output)])
    };

    let frames_json = JsonValue::array(result.placements.iter().map(placement_json));
    let mut data = JsonValue::object([
        ("outputs", outputs),
        ("frame_count", (result.placements.len() as u64).into()),
        ("frames", frames_json),
        (
            "sheet",
            JsonValue::object([
                ("width", i64::from(result.width).into()),
                ("height", i64::from(result.height).into()),
                ("format", "RGBA8888".into()),
            ]),
        ),
        ("revision", revision.into()),
        ("warnings", JsonValue::Array(warnings)),
    ]);
    if let Some(tag_id) = tag_id {
        if let Some(tag) = doc.sprite.tags.iter().find(|tag| tag.id == tag_id) {
            data.insert(
                "tag_filter",
                JsonValue::object([
                    ("tag_id", tag.id.as_str().to_string().into()),
                    ("name", tag.name.clone().into()),
                    ("direction", tag.direction.as_str().into()),
                    ("repeat", i64::from(tag.repeat).into()),
                    ("from", 0u64.into()),
                    ("to", (result.placements.len().saturating_sub(1) as u64).into()),
                ]),
            );
        }
    }
    if let Some(layer_id) = layer_filter {
        data.insert("layer_id", JsonValue::String(layer_id.as_str().to_string()));
    }
    Ok(data)
}

// ----------------------------------------------------------------------
// export_json_metadata
// ----------------------------------------------------------------------

fn write_pretty_json(value: &JsonValue, indent: usize, out: &mut String) {
    match value {
        JsonValue::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let child = indent + 2;
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                for _ in 0..child {
                    out.push(' ');
                }
                out.push_str(&JsonValue::String(key.clone()).to_json_string());
                out.push_str(": ");
                write_pretty_json(item, child, out);
            }
            out.push('\n');
            for _ in 0..indent {
                out.push(' ');
            }
            out.push('}');
        }
        JsonValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            let child = indent + 2;
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                for _ in 0..child {
                    out.push(' ');
                }
                write_pretty_json(item, child, out);
            }
            out.push('\n');
            for _ in 0..indent {
                out.push(' ');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_json_string()),
    }
}

fn pretty_json(value: &JsonValue) -> String {
    let mut out = String::new();
    write_pretty_json(value, 0, &mut out);
    out.push('\n');
    out
}

fn opt_into_json(value: &Option<JsonValue>) -> JsonValue {
    value.clone().unwrap_or(JsonValue::Null)
}

fn metadata_json_value(
    doc: &Document,
    revision: u64,
    include_cels: bool,
    include_palette_entries: bool,
    include_user_data: bool,
    include_settings: bool,
) -> (JsonValue, JsonValue) {
    let sprite = &doc.sprite;
    let active_palette_id = sprite.palette_set.active_palette_id.as_ref();

    let layers_json: Vec<JsonValue> = sprite
        .layers
        .iter()
        .map(|layer| {
            let mut obj = JsonValue::object([
                ("layer_id", layer.id.as_str().to_string().into()),
                (
                    "parent_id",
                    layer
                        .parent_id
                        .as_ref()
                        .map_or(JsonValue::Null, |id| JsonValue::String(id.as_str().to_string())),
                ),
                ("name", layer.name.clone().into()),
                ("kind", layer.kind.as_str().into()),
                ("order", u64::from(layer.order).into()),
                ("visible", layer.flags.visible.into()),
                ("locked", layer.flags.locked.into()),
                ("background", layer.flags.background.into()),
                ("continuous", layer.flags.continuous.into()),
                ("collapsed", layer.flags.collapsed.into()),
                ("clipping", layer.clipping.into()),
                ("opacity", i64::from(layer.opacity).into()),
                ("blend_mode", layer.blend_mode.as_str().into()),
            ]);
            if include_user_data {
                if let Some(user_data) = &layer.user_data {
                    obj.insert("user_data", user_data.clone());
                }
            }
            obj
        })
        .collect();

    let frames_json: Vec<JsonValue> = sprite
        .frames
        .iter()
        .enumerate()
        .map(|(index, frame)| {
            JsonValue::object([
                ("frame_id", frame.id.as_str().to_string().into()),
                ("index", (index as u64).into()),
                ("duration_ms", i64::from(frame.duration_ms).into()),
            ])
        })
        .collect();

    let tags_json: Vec<JsonValue> = sprite
        .tags
        .iter()
        .map(|tag| {
            let mut obj = JsonValue::object([
                ("tag_id", tag.id.as_str().to_string().into()),
                ("name", tag.name.clone().into()),
                ("start_frame_id", tag.start_frame_id.as_str().to_string().into()),
                ("end_frame_id", tag.end_frame_id.as_str().to_string().into()),
                (
                    "start_frame_index",
                    tag_index_in(doc, &tag.start_frame_id).map_or(JsonValue::Null, |i| (i as u64).into()),
                ),
                (
                    "end_frame_index",
                    tag_index_in(doc, &tag.end_frame_id).map_or(JsonValue::Null, |i| (i as u64).into()),
                ),
                ("direction", tag.direction.as_str().into()),
                ("repeat", i64::from(tag.repeat).into()),
                ("color", tag.color.to_hex().into()),
            ]);
            if include_user_data {
                if let Some(user_data) = &tag.user_data {
                    obj.insert("user_data", user_data.clone());
                }
            }
            obj
        })
        .collect();

    let mut palette_entries_total = 0usize;
    let palettes_json: Vec<JsonValue> = sprite
        .palette_set
        .palettes
        .iter()
        .enumerate()
        .map(|(position, palette)| {
            palette_entries_total += palette.entries.len();
            let active = active_palette_id
                .map(|id| id == &palette.id)
                .unwrap_or(position == 0);
            let mut obj = JsonValue::object([
                ("palette_id", palette.id.as_str().to_string().into()),
                ("frame_id", palette.frame_id.as_str().to_string().into()),
                (
                    "frame_index",
                    sprite
                        .frame_index(&palette.frame_id)
                        .map_or(JsonValue::Null, |i| (i as u64).into()),
                ),
                (
                    "name",
                    palette.name.clone().map_or(JsonValue::Null, JsonValue::String),
                ),
                ("active", active.into()),
                (
                    "transparent_index",
                    palette
                        .transparent_index
                        .map_or(JsonValue::Null, |i| i64::from(i).into()),
                ),
                ("entry_count", (palette.entries.len() as u64).into()),
            ]);
            if include_palette_entries {
                let entries = palette
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let mut e = JsonValue::object([
                            ("index", (index as u64).into()),
                            ("color", entry.color.to_hex().into()),
                        ]);
                        if let Some(name) = &entry.name {
                            e.insert("name", JsonValue::String(name.clone()));
                        }
                        e
                    })
                    .collect();
                obj.insert("entries", JsonValue::Array(entries));
            }
            obj
        })
        .collect();

    let mut cels_json: Vec<JsonValue> = Vec::new();
    if include_cels {
        let ordered_layers = crate::app::ordered_layers_bottom_up(doc);
        let layer_positions: BTreeMap<&str, usize> = ordered_layers
            .iter()
            .enumerate()
            .map(|(position, layer)| (layer.id.as_str(), position))
            .collect();
        let mut cels: Vec<_> = sprite.cels.iter().collect();
        cels.sort_by(|a, b| {
            let a_frame = sprite.frame_index(&a.frame_id).unwrap_or(usize::MAX);
            let b_frame = sprite.frame_index(&b.frame_id).unwrap_or(usize::MAX);
            let a_layer = layer_positions
                .get(a.layer_id.as_str())
                .copied()
                .unwrap_or(usize::MAX);
            let b_layer = layer_positions
                .get(b.layer_id.as_str())
                .copied()
                .unwrap_or(usize::MAX);
            (a_frame, a_layer, a.layer_id.as_str()).cmp(&(b_frame, b_layer, b.layer_id.as_str()))
        });
        for cel in cels {
            cels_json.push(JsonValue::object([
                ("layer_id", cel.layer_id.as_str().to_string().into()),
                ("frame_id", cel.frame_id.as_str().to_string().into()),
                ("content_id", cel.content_id.as_str().to_string().into()),
                ("x", i64::from(cel.x).into()),
                ("y", i64::from(cel.y).into()),
                ("opacity", i64::from(cel.opacity).into()),
                ("z_index", i64::from(cel.z_index).into()),
            ]));
        }
    }

    let mut document_json = JsonValue::object([
        (
            "title",
            doc.metadata
                .title
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        (
            "canvas",
            JsonValue::object([
                ("width", i64::from(sprite.canvas.width).into()),
                ("height", i64::from(sprite.canvas.height).into()),
                (
                    "pixel_ratio",
                    JsonValue::object([
                        ("w", i64::from(sprite.canvas.pixel_ratio.w).into()),
                        ("h", i64::from(sprite.canvas.pixel_ratio.h).into()),
                    ]),
                ),
            ]),
        ),
        ("color_mode", sprite.color_mode.as_str().into()),
        ("color_space", sprite.color_space.as_str().into()),
        ("revision", revision.into()),
    ]);
    if let Some(created) = &doc.metadata.created_at {
        document_json.insert("created_at", JsonValue::String(created.clone()));
    }
    if let Some(modified) = &doc.metadata.modified_at {
        document_json.insert("modified_at", JsonValue::String(modified.clone()));
    }

    let mut root = JsonValue::object([
        (
            "app",
            JsonValue::object([("name", "Pixora".into()), ("version", "1.0.0".into())]),
        ),
        ("schema_version", "1.0".into()),
        ("document", document_json),
        ("layers", JsonValue::Array(layers_json)),
        ("frames", JsonValue::Array(frames_json)),
        ("tags", JsonValue::Array(tags_json)),
        ("palettes", JsonValue::Array(palettes_json)),
    ]);
    if include_cels {
        root.insert("cels", JsonValue::Array(cels_json));
    }
    if include_settings {
        let mut settings = JsonValue::object([
            (
                "grid",
                JsonValue::object([
                    ("width", i64::from(sprite.grid.width).into()),
                    ("height", i64::from(sprite.grid.height).into()),
                    ("origin_x", i64::from(sprite.grid.origin_x).into()),
                    ("origin_y", i64::from(sprite.grid.origin_y).into()),
                ]),
            ),
            ("snap_to_grid", doc.settings.snap_to_grid.into()),
            (
                "background_preference",
                doc.settings.background_preference.to_wire_string().into(),
            ),
        ]);
        if include_user_data {
            if let Some(user_data) = &doc.settings.user_data {
                settings.insert("user_data", user_data.clone());
            }
        }
        root.insert("settings", settings);
    }
    let metadata = JsonValue::object([
        (
            "title",
            doc.metadata
                .title
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        (
            "app_version",
            doc.metadata
                .app_version
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        (
            "created_at",
            doc.metadata
                .created_at
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        (
            "modified_at",
            doc.metadata
                .modified_at
                .clone()
                .map_or(JsonValue::Null, JsonValue::String),
        ),
        ("custom", opt_into_json(&doc.metadata.custom)),
        ("extensions", opt_into_json(&doc.metadata.extensions)),
    ]);
    root.insert("metadata", metadata);

    let counts = JsonValue::object([
        ("layers", (sprite.layers.len() as u64).into()),
        ("frames", (sprite.frames.len() as u64).into()),
        ("tags", (sprite.tags.len() as u64).into()),
        ("cels", (sprite.cels.len() as u64).into()),
        ("palettes", (sprite.palette_set.palettes.len() as u64).into()),
        ("palette_entries", (palette_entries_total as u64).into()),
    ]);
    (root, counts)
}

#[allow(clippy::too_many_lines)]
fn export_json_metadata(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    require_export_scope(app, options)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let (snapshot, revision) = committed_snapshot(app, &doc_id)?;
    let doc = snapshot.document();
    let include_cels = bool_or(params, "include_cels", true)?;
    let include_palette_entries = bool_or(params, "include_palette_entries", true)?;
    let include_user_data = bool_or(params, "include_user_data", false)?;
    let include_settings = bool_or(params, "include_settings", true)?;
    let pretty = bool_or(params, "pretty", true)?;
    let overwrite = bool_or(params, "overwrite", false)?;

    let (value, counts) = metadata_json_value(
        doc,
        revision,
        include_cels,
        include_palette_entries,
        include_user_data,
        include_settings,
    );
    let text = if pretty {
        pretty_json(&value)
    } else {
        value.to_json_string()
    };
    let bytes = text.into_bytes();
    check_output_bytes_limit(app, bytes.len())?;
    let max_uncompressed = app.policy.limits.max_uncompressed_bytes;
    if bytes.len() as u64 > max_uncompressed {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "JSON metadata size {} exceeds limit {max_uncompressed}",
                bytes.len()
            ),
        )
        .with_details(JsonValue::object([
            ("limit", max_uncompressed.into()),
            ("actual", (bytes.len() as u64).into()),
        ])));
    }
    let path = opt_str(params, "path")?;
    let root = match path {
        Some(_) => Some(files::select_root(app, opt_str(params, "root_id")?)?.clone()),
        None => None,
    };
    let output = export_output_for_path(
        app,
        options,
        root.as_ref(),
        path,
        &bytes,
        "application/json",
        "metadata.json",
        None,
        None,
        overwrite,
        &doc_id,
    )?;
    Ok(JsonValue::object([
        ("output", output),
        ("schema_version", "1.0".into()),
        ("revision", revision.into()),
        ("counts", counts),
        ("warnings", JsonValue::array([])),
    ]))
}

// ----------------------------------------------------------------------
// export_ase
// ----------------------------------------------------------------------

fn export_ase(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    require_export_scope(app, options)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    for key in ["frame_ids", "frame_indices", "frames"] {
        if params.get(key).is_some_and(|value| !value.is_null()) {
            return Err(unsupported_parameter(
                key,
                format!("ASE export parameter {key:?} is reserved for a future version"),
            ));
        }
    }
    let _level = parse_compression_level(params)?;
    let skip_unsupported_layers = bool_or(params, "skip_unsupported_layers", false)?;
    let overwrite = bool_or(params, "overwrite", false)?;
    let (snapshot, revision) = committed_snapshot(app, &doc_id)?;
    let doc = snapshot.document();
    let export = write_ase(
        doc,
        &AseWriteOptions {
            skip_unsupported_layers,
        },
    )?;
    check_output_bytes_limit(app, export.bytes.len())?;
    let path = opt_str(params, "path")?;
    let root = match path {
        Some(_) => Some(files::select_root(app, opt_str(params, "root_id")?)?.clone()),
        None => None,
    };
    let output = export_output_for_path(
        app,
        options,
        root.as_ref(),
        path,
        &export.bytes,
        "application/x-aseprite",
        "sprite.aseprite",
        None,
        None,
        overwrite,
        &doc_id,
    )?;
    Ok(JsonValue::object([
        ("output", output),
        ("frame_count", (export.frame_count as u64).into()),
        ("layer_count", (export.layer_count as u64).into()),
        ("cel_count", (export.cel_count as u64).into()),
        (
            "written_chunks",
            JsonValue::object([
                ("layers", (export.layers_written as u64).into()),
                ("cels", (export.cels_written as u64).into()),
                ("tags", (export.tags_written as u64).into()),
                ("palettes", (export.palettes_written as u64).into()),
            ]),
        ),
        ("revision", revision.into()),
        ("warnings", JsonValue::Array(export.warnings)),
    ]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "export_png" => export_png(app, params, options),
        "export_gif" => export_gif(app, params, options),
        "export_spritesheet" => export_spritesheet(app, params, options),
        "export_json_metadata" => export_json_metadata(app, params, options),
        "export_ase" => export_ase(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown export operation: {other}"),
        )),
    }
}
