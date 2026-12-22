//! Visual feedback operations: `inspect_region` and `get_image_diff`.

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::color::Rgba8;
use pixora_core::geometry::Rect;
use pixora_core::model::Document;
use pixora_core::policy::Policy;
use pixora_core::util::{
    CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId, TransactionId,
};

use crate::app::PixoraApp;
use crate::base64::base64_encode;
use crate::context::{format_rgba8_hex, CapturedDocument, AI_CONTEXT_VERSION};
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_str, parse_frame_id, parse_layer_id, parse_transaction_id,
    req_i64,
};
use crate::preview::{
    layer_filtered_document, pixels_to_png_bytes, render_surface, surface_pixels, surface_to_png_bytes,
};
use crate::two_phase::{PendingImage, PendingImageTarget, PreparedData};
use crate::types::CallOptions;

/// Raw region requested by a visual call (not yet clipped/validated).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestedRegion {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// Captured side of a visual comparison or inspection.
pub struct PreparedSide {
    pub document: CapturedDocument,
    pub frame_id: Option<FrameId>,
    pub frame_index: Option<i64>,
    pub layer_id: Option<LayerId>,
}

/// Phase A captured `get_image_diff` request.
pub struct PreparedImageDiff {
    pub base: PreparedSide,
    pub target: PreparedSide,
    pub region: Option<RequestedRegion>,
    pub include_changed_regions: bool,
    pub max_changed_regions: u32,
    pub include_preview: bool,
    pub active_frame_id: Option<FrameId>,
    pub policy: Arc<Policy>,
}

/// Phase A captured `inspect_region` request.
pub struct PreparedInspectRegion {
    pub side: PreparedSide,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub include_image: bool,
    pub max_colors: u32,
    pub active_frame_id: Option<FrameId>,
    pub policy: Arc<Policy>,
}

fn value_out_of_range(field: &str, message: impl Into<String>, value: i64) -> CoreError {
    CoreError::new(ErrorCode::ValueOutOfRange, message).with_details(JsonValue::object([
        ("field", field.into()),
        ("value", value.into()),
    ]))
}

fn parse_optional_revision(params: &JsonValue, key: &str, field: &str) -> CoreResult<Option<u64>> {
    match opt_i64(params, key)? {
        None => Ok(None),
        Some(v) if v >= 1 => Ok(Some(v as u64)),
        Some(v) => Err(value_out_of_range(field, "revision must be >= 1", v)),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_side(
    app: &mut PixoraApp,
    doc_id: &DocumentId,
    principal: &crate::types::Principal,
    side_label: &str,
    revision: Option<u64>,
    revision_epoch: Option<&str>,
    transaction_id: Option<TransactionId>,
    frame_id: Option<FrameId>,
    frame_index: Option<i64>,
    layer_id: Option<LayerId>,
) -> CoreResult<PreparedSide> {
    let document = crate::context::resolve_captured_side(
        app,
        doc_id,
        principal,
        side_label,
        revision,
        revision_epoch,
        transaction_id.as_ref(),
        false,
    )?;
    Ok(PreparedSide {
        document,
        frame_id,
        frame_index,
        layer_id,
    })
}

struct SideArgs {
    revision: Option<u64>,
    revision_epoch: Option<String>,
    transaction_id: Option<TransactionId>,
    frame_id: Option<FrameId>,
    frame_index: Option<i64>,
    layer_id: Option<LayerId>,
}

fn parse_side_args(value: Option<&JsonValue>, side_label: &str) -> CoreResult<SideArgs> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(SideArgs {
            revision: None,
            revision_epoch: None,
            transaction_id: None,
            frame_id: None,
            frame_index: None,
            layer_id: None,
        });
    };
    if value.as_object().is_none() {
        return Err(field_error(side_label, format!("{side_label} must be an object")));
    }
    let prefix = |key: &str| format!("{side_label}.{key}");
    let revision = parse_optional_revision(value, "revision", &prefix("revision"))?;
    let revision_epoch = opt_str(value, "revision_epoch")?.map(str::to_string);
    let transaction_id = match opt_str(value, "transaction_id")? {
        Some(raw) => Some(parse_transaction_id(raw)?),
        None => None,
    };
    if revision.is_some() && transaction_id.is_some() {
        return Err(field_error(
            &prefix("revision"),
            "revision and transaction_id are mutually exclusive",
        ));
    }
    let frame_id = match opt_str(value, "frame_id")? {
        Some(raw) => Some(parse_frame_id(raw)?),
        None => None,
    };
    let frame_index = opt_i64(value, "frame_index")?;
    if frame_id.is_some() && frame_index.is_some() {
        return Err(field_error(
            &prefix("frame_id"),
            "frame_id and frame_index are mutually exclusive",
        ));
    }
    let layer_id = match opt_str(value, "layer_id")? {
        Some(raw) => Some(parse_layer_id(raw)?),
        None => None,
    };
    Ok(SideArgs {
        revision,
        revision_epoch,
        transaction_id,
        frame_id,
        frame_index,
        layer_id,
    })
}

fn parse_region_arg(value: Option<&JsonValue>) -> CoreResult<Option<RequestedRegion>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if value.as_object().is_none() {
        return Err(field_error("region", "region must be an object"));
    }
    let x = opt_i64(value, "x")?.ok_or_else(|| missing("region.x"))?;
    let y = opt_i64(value, "y")?.ok_or_else(|| missing("region.y"))?;
    let width = opt_i64(value, "width")?.ok_or_else(|| missing("region.width"))?;
    let height = opt_i64(value, "height")?.ok_or_else(|| missing("region.height"))?;
    if width < 1 || height < 1 {
        return Err(field_error(
            "region",
            "region width and height must be integers >= 1",
        ));
    }
    Ok(Some(RequestedRegion { x, y, width, height }))
}

/// Phase A: validates and captures `get_image_diff`.
pub(crate) fn prepare_image_diff(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<PreparedImageDiff> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context_id = app.combine_context_id(params, options)?;
    let context = app.context_for(&options.principal, &doc_id, context_id.as_ref())?;
    let active_frame_id = context.active_frame_id.clone();
    let base_args = parse_side_args(params.get("base"), "base")?;
    let target_args = parse_side_args(params.get("target"), "target")?;
    let base_present = params.get("base").is_some_and(|v| !v.is_null());
    let target = resolve_side(
        app,
        &doc_id,
        &options.principal,
        "target",
        target_args.revision,
        target_args.revision_epoch.as_deref(),
        target_args.transaction_id.clone(),
        target_args.frame_id.clone(),
        target_args.frame_index,
        target_args.layer_id.clone(),
    )?;
    let base = if base_present {
        resolve_side(
            app,
            &doc_id,
            &options.principal,
            "base",
            base_args.revision,
            base_args.revision_epoch.as_deref(),
            base_args.transaction_id.clone(),
            base_args.frame_id.clone(),
            base_args.frame_index,
            base_args.layer_id.clone(),
        )?
    } else if let Some(staged) = &target.document.staged {
        resolve_side(
            app,
            &doc_id,
            &options.principal,
            "base",
            Some(staged.base_revision),
            Some(target.document.revision_epoch.as_str()),
            None,
            None,
            None,
            None,
        )?
    } else {
        resolve_side(
            app,
            &doc_id,
            &options.principal,
            "base",
            None,
            None,
            None,
            None,
            None,
            None,
        )?
    };
    let region = parse_region_arg(params.get("region"))?;
    let include_changed_regions = bool_or(params, "include_changed_regions", true)?;
    let policy = Arc::clone(&app.policy);
    let max_changed_regions = match opt_i64(params, "max_changed_regions")? {
        None => policy.ai_context.default_max_changed_regions,
        Some(v) if v >= 1 && v <= i64::from(policy.ai_context.max_changed_regions) => v as u32,
        Some(v) => {
            return Err(value_out_of_range(
                "max_changed_regions",
                format!(
                    "max_changed_regions must be in 1..={}",
                    policy.ai_context.max_changed_regions
                ),
                v,
            ));
        }
    };
    let include_preview = bool_or(params, "include_preview", false)?;
    Ok(PreparedImageDiff {
        base,
        target,
        region,
        include_changed_regions,
        max_changed_regions,
        include_preview,
        active_frame_id,
        policy,
    })
}

/// Phase A: validates and captures `inspect_region`.
pub(crate) fn prepare_inspect_region(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<PreparedInspectRegion> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let context_id = app.combine_context_id(params, options)?;
    let context = app.context_for(&options.principal, &doc_id, context_id.as_ref())?;
    let x = req_i64(params, "x")?;
    let y = req_i64(params, "y")?;
    let width = req_i64(params, "width")?;
    let height = req_i64(params, "height")?;
    if width < 1 || height < 1 {
        return Err(field_error("width", "width and height must be integers >= 1"));
    }
    let frame_id = match opt_str(params, "frame_id")? {
        Some(raw) => Some(parse_frame_id(raw)?),
        None => None,
    };
    let frame_index = opt_i64(params, "frame_index")?;
    if frame_id.is_some() && frame_index.is_some() {
        return Err(field_error(
            "frame_id",
            "frame_id and frame_index are mutually exclusive",
        ));
    }
    let layer_id = match opt_str(params, "layer_id")? {
        Some(raw) => Some(parse_layer_id(raw)?),
        None => None,
    };
    let revision = parse_optional_revision(params, "revision", "revision")?;
    let revision_epoch = opt_str(params, "revision_epoch")?.map(str::to_string);
    let transaction_id = app.combine_tx_id(params, options)?;
    if revision.is_some() && transaction_id.is_some() {
        return Err(field_error(
            "revision",
            "revision and transaction_id are mutually exclusive",
        ));
    }
    let side = resolve_side(
        app,
        &doc_id,
        &options.principal,
        "side",
        revision,
        revision_epoch.as_deref(),
        transaction_id,
        frame_id,
        frame_index,
        layer_id,
    )?;
    let include_image = bool_or(params, "include_image", true)?;
    let policy = Arc::clone(&app.policy);
    let max_colors = match opt_i64(params, "max_colors")? {
        None => policy.ai_context.default_region_colors,
        Some(v) if v >= 1 && v <= i64::from(policy.ai_context.max_region_colors) => v as u32,
        Some(v) => {
            return Err(value_out_of_range(
                "max_colors",
                format!(
                    "max_colors must be in 1..={}",
                    policy.ai_context.max_region_colors
                ),
                v,
            ));
        }
    };
    Ok(PreparedInspectRegion {
        side,
        x,
        y,
        width,
        height,
        include_image,
        max_colors,
        active_frame_id: context.active_frame_id.clone(),
        policy,
    })
}

fn resolve_frame_in_doc(
    doc: &Document,
    frame_id: Option<&FrameId>,
    frame_index: Option<i64>,
    active: Option<&FrameId>,
) -> CoreResult<(FrameId, usize)> {
    if let Some(frame_id) = frame_id {
        let index = doc
            .sprite
            .frame_index(frame_id)
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, format!("Frame {frame_id} not found")))?;
        return Ok((frame_id.clone(), index));
    }
    if let Some(index) = frame_index {
        if index < 0 || (index as usize) >= doc.sprite.frames.len() {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame index {index} is out of range"),
            ));
        }
        let idx = index as usize;
        return Ok((doc.sprite.frames[idx].id.clone(), idx));
    }
    if let Some(active) = active {
        if let Some(index) = doc.sprite.frame_index(active) {
            return Ok((active.clone(), index));
        }
    }
    doc.sprite
        .frames
        .first()
        .map(|f| (f.id.clone(), 0))
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))
}

fn rect_json_i64(x: i64, y: i64, width: u64, height: u64) -> JsonValue {
    JsonValue::object([
        ("x", x.into()),
        ("y", y.into()),
        ("width", width.into()),
        ("height", height.into()),
    ])
}

struct RenderedSide {
    surface: pixora_core::render::Surface,
    info: JsonValue,
}

fn render_side(
    side: &PreparedSide,
    active_frame: Option<&FrameId>,
    region: Option<Rect>,
) -> CoreResult<RenderedSide> {
    let doc = side.document.document();
    let (frame_id, frame_index) =
        resolve_frame_in_doc(doc, side.frame_id.as_ref(), side.frame_index, active_frame)?;
    let layer_id_string = match &side.layer_id {
        Some(layer_id) => {
            if doc.sprite.layer(layer_id).is_none() {
                return Err(CoreError::new(
                    ErrorCode::LayerNotFound,
                    format!("Layer {layer_id} not found"),
                ));
            }
            Some(layer_id.as_str().to_string())
        }
        None => None,
    };
    let surface = if let Some(layer_id) = &side.layer_id {
        let temp = layer_filtered_document(doc, layer_id)?;
        render_surface(&temp, frame_id.clone(), region, false, None)?
    } else {
        render_surface(doc, frame_id.clone(), region, false, None)?
    };
    let state_hash = side.document.state_hash();
    let info = JsonValue::object([
        ("revision", side.document.revision().into()),
        (
            "revision_epoch",
            side.document.revision_epoch.as_str().to_string().into(),
        ),
        ("state_hash", state_hash.into()),
        ("staged", side.document.is_staged().into()),
        (
            "base_revision",
            side.document.base_revision().map_or(JsonValue::Null, Into::into),
        ),
        ("frame_id", frame_id.as_str().to_string().into()),
        ("frame_index", frame_index.into()),
        ("layer_id", layer_id_string.map_or(JsonValue::Null, Into::into)),
    ]);
    Ok(RenderedSide { surface, info })
}

fn check_pixels_limit(pixels: u64, max_pixels: u64, checked_bytes: Option<u64>) -> CoreResult<()> {
    if pixels == 0 || checked_bytes.is_none() || pixels > max_pixels {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!("Requested pixel area {pixels} exceeds the configured limit {max_pixels}"),
        )
        .with_details(JsonValue::object([
            ("limit", max_pixels.into()),
            ("actual", pixels.into()),
        ])));
    }
    Ok(())
}

/// Phase B: renders, compares and reports visual differences.
pub(crate) fn build_image_diff(capture: &PreparedImageDiff) -> CoreResult<PreparedData> {
    let base_doc = capture.base.document.document();
    let target_doc = capture.target.document.document();
    let base_canvas = (base_doc.sprite.canvas.width, base_doc.sprite.canvas.height);
    let target_canvas = (target_doc.sprite.canvas.width, target_doc.sprite.canvas.height);
    let effective_rect: Option<Rect> = if let Some(region) = capture.region {
        let base_x1 = region
            .x
            .checked_add(region.width)
            .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "region x + width overflows"))?;
        let base_y1 = region
            .y
            .checked_add(region.height)
            .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "region y + height overflows"))?;
        let fits = |canvas: (u32, u32)| -> bool {
            region.x >= 0 && region.y >= 0 && base_x1 <= i64::from(canvas.0) && base_y1 <= i64::from(canvas.1)
        };
        if !fits(base_canvas) || !fits(target_canvas) {
            return Err(CoreError::new(
                ErrorCode::OutOfBounds,
                "Region must lie within both canvases",
            ));
        }
        let x = i32::try_from(region.x)
            .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.x out of range"))?;
        let y = i32::try_from(region.y)
            .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.y out of range"))?;
        let width = u32::try_from(region.width)
            .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.width out of range"))?;
        let height = u32::try_from(region.height)
            .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.height out of range"))?;
        Some(Rect::new(x, y, width, height))
    } else {
        if base_canvas != target_canvas {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Canvas sizes differ between base and target; specify region",
            )
            .with_details(JsonValue::object([("reason", "canvas_size_changed".into())])));
        }
        None
    };
    let effective = effective_rect.unwrap_or_else(|| Rect::new(0, 0, base_canvas.0, base_canvas.1));
    let pixels = u64::from(effective.width)
        .checked_mul(u64::from(effective.height))
        .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "Region area overflows"))?;
    let byte_len = pixels.checked_mul(4);
    check_pixels_limit(pixels, capture.policy.ai_context.max_diff_pixels, byte_len)?;
    let usize_ok = usize::try_from(byte_len.unwrap_or(u64::MAX)).is_ok();
    if !usize_ok {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "Region is too large for this platform",
        ));
    }
    let base_rendered = render_side(&capture.base, capture.active_frame_id.as_ref(), effective_rect)?;
    let target_rendered = render_side(&capture.target, capture.active_frame_id.as_ref(), effective_rect)?;
    let base_surface = base_rendered.surface;
    let target_surface = target_rendered.surface;
    if base_surface.width() != effective.width
        || base_surface.height() != effective.height
        || target_surface.width() != effective.width
        || target_surface.height() != effective.height
    {
        return Err(CoreError::new(
            ErrorCode::InternalError,
            "Rendered surface size does not match the effective region",
        ));
    }
    let base_bytes = base_surface.bytes();
    let target_bytes = target_surface.bytes();
    let width = effective.width as usize;
    let height = effective.height as usize;
    let mut changed_pixels = 0u64;
    let mut min_x = i64::MAX;
    let mut min_y = i64::MAX;
    let mut max_x = i64::MIN;
    let mut max_y = i64::MIN;
    let mut tile_counts: BTreeMap<(u32, u32), u64> = BTreeMap::new();
    for y in 0..height {
        for x in 0..width {
            let offset = (y * width + x) * 4;
            let a = [
                base_bytes[offset],
                base_bytes[offset + 1],
                base_bytes[offset + 2],
                base_bytes[offset + 3],
            ];
            let b = [
                target_bytes[offset],
                target_bytes[offset + 1],
                target_bytes[offset + 2],
                target_bytes[offset + 3],
            ];
            let norm = |p: [u8; 4]| -> [u8; 4] {
                if p[3] == 0 {
                    [0, 0, 0, 0]
                } else {
                    p
                }
            };
            if norm(a) != norm(b) {
                changed_pixels += 1;
                let abs_x = i64::from(effective.x) + x as i64;
                let abs_y = i64::from(effective.y) + y as i64;
                min_x = min_x.min(abs_x);
                min_y = min_y.min(abs_y);
                max_x = max_x.max(abs_x);
                max_y = max_y.max(abs_y);
                *tile_counts.entry(((x / 16) as u32, (y / 16) as u32)).or_insert(0) += 1;
            }
        }
    }
    let total_pixels = pixels;
    let unchanged_pixels = total_pixels - changed_pixels;
    let changed_ratio = if total_pixels > 0 {
        ((changed_pixels as f64 / total_pixels as f64) * 1_000_000.0).round() / 1_000_000.0
    } else {
        0.0
    };
    let identical = changed_pixels == 0;
    let bbox = if identical {
        JsonValue::Null
    } else {
        rect_json_i64(
            min_x,
            min_y,
            (max_x - min_x + 1) as u64,
            (max_y - min_y + 1) as u64,
        )
    };
    let mut changed_regions = Vec::new();
    let mut regions_truncated = false;
    if capture.include_changed_regions {
        let max_tx = (width as u32).div_ceil(16);
        let max_ty = (height as u32).div_ceil(16);
        for ty in 0..max_ty {
            let mut tx = 0u32;
            while tx < max_tx {
                if !tile_counts.contains_key(&(tx, ty)) {
                    tx += 1;
                    continue;
                }
                let start = tx;
                let mut count = 0u64;
                while tx < max_tx {
                    match tile_counts.get(&(tx, ty)) {
                        Some(c) => {
                            count += *c;
                            tx += 1;
                        }
                        None => break,
                    }
                }
                let end = tx - 1;
                let cells = u64::from(end - start + 1);
                let region_w = (cells * 16).min(u64::from(effective.width) - u64::from(start) * 16);
                let region_h = 16u64.min(u64::from(effective.height) - u64::from(ty) * 16);
                changed_regions.push(JsonValue::object([
                    ("x", (i64::from(effective.x) + i64::from(start) * 16).into()),
                    ("y", (i64::from(effective.y) + i64::from(ty) * 16).into()),
                    ("width", region_w.into()),
                    ("height", region_h.into()),
                    ("changed_pixels", count.into()),
                ]));
            }
        }
        if changed_regions.len() > capture.max_changed_regions as usize {
            changed_regions.truncate(capture.max_changed_regions as usize);
            regions_truncated = true;
        }
    }
    let target_hash = capture.target.document.state_hash();
    let mut data = JsonValue::object([
        ("context_version", AI_CONTEXT_VERSION.into()),
        (
            "document_id",
            capture.target.document.document_id.as_str().to_string().into(),
        ),
        ("revision", capture.target.document.revision().into()),
        (
            "revision_epoch",
            capture.target.document.revision_epoch.as_str().to_string().into(),
        ),
        ("state_hash", target_hash.into()),
        ("identical", identical.into()),
        ("changed_pixels", changed_pixels.into()),
        ("unchanged_pixels", unchanged_pixels.into()),
        ("total_pixels", total_pixels.into()),
        ("changed_ratio", JsonValue::Float(changed_ratio)),
        ("bbox", bbox),
        (
            "changed_regions",
            if capture.include_changed_regions {
                JsonValue::Array(changed_regions)
            } else {
                JsonValue::Null
            },
        ),
        ("changed_regions_truncated", regions_truncated.into()),
        ("changed_regions_included", capture.include_changed_regions.into()),
        (
            "region",
            rect_json_i64(
                i64::from(effective.x),
                i64::from(effective.y),
                u64::from(effective.width),
                u64::from(effective.height),
            ),
        ),
        ("base", base_rendered.info),
        ("target", target_rendered.info),
        ("preview", JsonValue::Null),
        ("warnings", JsonValue::Array(Vec::new())),
    ]);
    let mut pending_image = None;
    if capture.include_preview {
        let png_bytes = surface_to_png_bytes(&target_surface);
        let max_bytes = capture.policy.preview.max_bytes;
        if png_bytes.len() as u64 > max_bytes {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                format!("Preview PNG exceeds the byte limit ({max_bytes} bytes); reduce region size"),
            )
            .with_details(JsonValue::object([
                ("limit", max_bytes.into()),
                ("actual", (png_bytes.len() as u64).into()),
            ])));
        }
        let png_len = png_bytes.len() as u64;
        let preview_obj = JsonValue::object([
            ("media_type", "image/png".into()),
            ("bytes_base64", base64_encode(&png_bytes).into()),
            ("width", u64::from(target_surface.width()).into()),
            ("height", u64::from(target_surface.height()).into()),
            ("png_bytes", png_len.into()),
        ]);
        data.insert("preview", preview_obj);
        pending_image = Some(PendingImage {
            label: "image_diff.png".to_string(),
            bytes: png_bytes,
            width: target_surface.width(),
            height: target_surface.height(),
            target: PendingImageTarget::PreviewField,
        });
    }
    Ok(PreparedData { data, pending_image })
}

fn clip_inspect_region(
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    canvas_w: u32,
    canvas_h: u32,
) -> CoreResult<(Rect, bool)> {
    let x1 = x
        .checked_add(width)
        .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "x + width overflows"))?;
    let y1 = y
        .checked_add(height)
        .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "y + height overflows"))?;
    let left = x.max(0);
    let top = y.max(0);
    let right = x1.min(i64::from(canvas_w));
    let bottom = y1.min(i64::from(canvas_h));
    if left >= right || top >= bottom {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            "Region does not intersect the canvas",
        ));
    }
    let rect_x = i32::try_from(left)
        .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.x out of range"))?;
    let rect_y = i32::try_from(top)
        .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.y out of range"))?;
    let rect_w = u32::try_from(right - left)
        .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.width out of range"))?;
    let rect_h = u32::try_from(bottom - top)
        .map_err(|_| CoreError::new(ErrorCode::ValueOutOfRange, "region.height out of range"))?;
    let clipped = left != x || top != y || right != x1 || bottom != y1;
    Ok((Rect::new(rect_x, rect_y, rect_w, rect_h), clipped))
}

/// Phase B: renders and analyzes the requested region.
pub(crate) fn build_inspect_region(capture: &PreparedInspectRegion) -> CoreResult<PreparedData> {
    let doc = capture.side.document.document();
    let canvas_w = doc.sprite.canvas.width;
    let canvas_h = doc.sprite.canvas.height;
    let (rect, clipped) = clip_inspect_region(
        capture.x,
        capture.y,
        capture.width,
        capture.height,
        canvas_w,
        canvas_h,
    )?;
    let pixels = u64::from(rect.width)
        .checked_mul(u64::from(rect.height))
        .ok_or_else(|| CoreError::new(ErrorCode::ValueOutOfRange, "Region area overflows"))?;
    let byte_len = pixels.checked_mul(4);
    check_pixels_limit(pixels, capture.policy.ai_context.max_region_pixels, byte_len)?;
    if usize::try_from(byte_len.unwrap_or(u64::MAX)).is_err() {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "Region is too large for this platform",
        ));
    }
    let rendered = render_side(&capture.side, capture.active_frame_id.as_ref(), Some(rect))?;
    let surface = rendered.surface;
    if surface.width() != rect.width || surface.height() != rect.height {
        return Err(CoreError::new(
            ErrorCode::InternalError,
            "Rendered surface size does not match the requested region",
        ));
    }
    let width = rect.width as usize;
    let height = rect.height as usize;
    let mut opaque_pixels = 0u64;
    let mut semi_transparent_pixels = 0u64;
    let mut transparent_pixels = 0u64;
    let mut opaque_bbox = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    let mut content_bbox = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    let mut any_opaque = false;
    let mut any_content = false;
    let mut color_counts: BTreeMap<Rgba8, u64> = BTreeMap::new();
    let bytes = surface.bytes();
    for y in 0..height {
        for x in 0..width {
            let offset = (y * width + x) * 4;
            let pixel = Rgba8::new(
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            );
            let abs_x = i64::from(rect.x) + x as i64;
            let abs_y = i64::from(rect.y) + y as i64;
            match pixel.a {
                0 => transparent_pixels += 1,
                255 => {
                    opaque_pixels += 1;
                    any_opaque = true;
                    opaque_bbox.0 = opaque_bbox.0.min(abs_x);
                    opaque_bbox.1 = opaque_bbox.1.min(abs_y);
                    opaque_bbox.2 = opaque_bbox.2.max(abs_x);
                    opaque_bbox.3 = opaque_bbox.3.max(abs_y);
                    any_content = true;
                    content_bbox.0 = content_bbox.0.min(abs_x);
                    content_bbox.1 = content_bbox.1.min(abs_y);
                    content_bbox.2 = content_bbox.2.max(abs_x);
                    content_bbox.3 = content_bbox.3.max(abs_y);
                    *color_counts.entry(pixel).or_insert(0) += 1;
                }
                _ => {
                    semi_transparent_pixels += 1;
                    any_content = true;
                    content_bbox.0 = content_bbox.0.min(abs_x);
                    content_bbox.1 = content_bbox.1.min(abs_y);
                    content_bbox.2 = content_bbox.2.max(abs_x);
                    content_bbox.3 = content_bbox.3.max(abs_y);
                    *color_counts.entry(pixel).or_insert(0) += 1;
                }
            }
        }
    }
    let non_transparent = opaque_pixels + semi_transparent_pixels;
    let total_pixels = pixels;
    let coverage_ratio = ((non_transparent as f64 / total_pixels as f64) * 1_000_000.0).round() / 1_000_000.0;
    let bbox_or_null = |present: bool, b: (i64, i64, i64, i64)| -> JsonValue {
        if !present {
            return JsonValue::Null;
        }
        rect_json_i64(b.0, b.1, (b.2 - b.0 + 1) as u64, (b.3 - b.1 + 1) as u64)
    };
    let mut colors: Vec<(Rgba8, u64)> = color_counts.iter().map(|(c, n)| (*c, *n)).collect();
    colors.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| format_rgba8_hex(a.0).cmp(&format_rgba8_hex(b.0)))
    });
    let unique_colors = colors.len();
    colors.truncate(capture.max_colors as usize);
    let colors_json: Vec<JsonValue> = colors
        .iter()
        .map(|(color, count)| {
            JsonValue::object([
                ("hex", format_rgba8_hex(*color).into()),
                ("pixels", (*count).into()),
            ])
        })
        .collect();
    let colors_truncated = unique_colors > colors.len();
    let mut data = JsonValue::object([
        ("context_version", AI_CONTEXT_VERSION.into()),
        (
            "document_id",
            capture.side.document.document_id.as_str().to_string().into(),
        ),
        ("revision", capture.side.document.revision().into()),
        (
            "revision_epoch",
            capture.side.document.revision_epoch.as_str().to_string().into(),
        ),
        ("state_hash", capture.side.document.state_hash().into()),
        ("staged", capture.side.document.is_staged().into()),
        (
            "base_revision",
            capture
                .side
                .document
                .base_revision()
                .map_or(JsonValue::Null, Into::into),
        ),
        (
            "frame_id",
            rendered.info.get("frame_id").cloned().unwrap_or(JsonValue::Null),
        ),
        (
            "frame_index",
            rendered
                .info
                .get("frame_index")
                .cloned()
                .unwrap_or(JsonValue::Null),
        ),
        (
            "layer_id",
            rendered.info.get("layer_id").cloned().unwrap_or(JsonValue::Null),
        ),
        (
            "requested_region",
            rect_json_i64(capture.x, capture.y, capture.width as u64, capture.height as u64),
        ),
        (
            "region",
            rect_json_i64(
                i64::from(rect.x),
                i64::from(rect.y),
                u64::from(rect.width),
                u64::from(rect.height),
            ),
        ),
        ("clipped", clipped.into()),
        (
            "size",
            JsonValue::object([("width", rect.width.into()), ("height", rect.height.into())]),
        ),
        ("total_pixels", total_pixels.into()),
        ("opaque_pixels", opaque_pixels.into()),
        ("semi_transparent_pixels", semi_transparent_pixels.into()),
        ("transparent_pixels", transparent_pixels.into()),
        ("non_transparent_pixels", non_transparent.into()),
        ("coverage_ratio", JsonValue::Float(coverage_ratio)),
        ("opaque_bbox", bbox_or_null(any_opaque, opaque_bbox)),
        ("content_bbox", bbox_or_null(any_content, content_bbox)),
        ("unique_colors", unique_colors.into()),
        ("colors", JsonValue::Array(colors_json)),
        ("colors_truncated", colors_truncated.into()),
        ("image", JsonValue::Null),
        ("warnings", JsonValue::Array(Vec::new())),
    ]);
    let mut pending_image = None;
    if capture.include_image {
        let png_bytes = pixels_to_png_bytes(&surface_pixels(&surface), width, height);
        let max_bytes = capture.policy.preview.max_bytes;
        if png_bytes.len() as u64 > max_bytes {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                format!("Region PNG exceeds the byte limit ({max_bytes} bytes); reduce region size"),
            )
            .with_details(JsonValue::object([
                ("limit", max_bytes.into()),
                ("actual", (png_bytes.len() as u64).into()),
            ])));
        }
        let png_len = png_bytes.len() as u64;
        data.insert(
            "image",
            JsonValue::object([
                ("media_type", "image/png".into()),
                ("bytes_base64", base64_encode(&png_bytes).into()),
                ("width", rect.width.into()),
                ("height", rect.height.into()),
                ("png_bytes", png_len.into()),
            ]),
        );
        pending_image = Some(PendingImage {
            label: "region.png".to_string(),
            bytes: png_bytes,
            width: rect.width,
            height: rect.height,
            target: PendingImageTarget::ImageField,
        });
    }
    Ok(PreparedData { data, pending_image })
}
