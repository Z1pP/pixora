//! PNG import into an existing document layer/frame (`import_image`).
//!
//! Supports `mode: "replace"` (replace target cel content with the PNG at
//! `x,y`) and `mode: "overlay"` (stamp non-transparent PNG pixels onto the
//! target cel). Only workspace-relative PNG paths are allowed; JPEG/WebP/GIF
//! must be converted to PNG first.

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::color::{rgba_to_gray, rgba_to_index, PixelFormat, PixelValue, Rgba8};
use pixora_core::formats::png::{decode_png, PNG_SIGNATURE};
use pixora_core::geometry::IntRect;
use pixora_core::history::{CelPlacement, DocumentMutator};
use pixora_core::model::Cel;
use pixora_core::pixel::{CelContent, PixelBuffer};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use super::draw::{
    empty_pixel_for_format, finish_edit, paint_target_from_params, pixel_is_empty, CelCanvasEditor,
    PixelEditOutcome,
};
use super::{allowed_mask, canvas_int_rect, OpEnv};
use crate::params::{as_i32, bool_or, field_error, opt_i64, opt_str, req_str};

fn unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatUnsupported, message.into())
}

fn convert_pixels(
    doc: &pixora_core::model::Document,
    target: &super::draw::PixelTarget,
    decoded: &pixora_core::formats::png::PngDecoded,
) -> CoreResult<Vec<PixelValue>> {
    let count = decoded.width as usize * decoded.height as usize;
    let mut pixels = Vec::with_capacity(count);
    match target.format {
        PixelFormat::Rgba8 => {
            let raw = &decoded.rgba;
            if raw.len() != count * 4 {
                return Err(unsupported(
                    "PNG decoder returned an unexpected RGBA payload size",
                ));
            }
            for index in 0..count {
                let offset = index * 4;
                pixels.push(PixelValue::Rgba(Rgba8::new(
                    raw[offset],
                    raw[offset + 1],
                    raw[offset + 2],
                    raw[offset + 3],
                )));
            }
        }
        PixelFormat::Gray8a => {
            let raw = &decoded.rgba;
            for index in 0..count {
                let offset = index * 4;
                let rgba = Rgba8::new(raw[offset], raw[offset + 1], raw[offset + 2], raw[offset + 3]);
                let (value, alpha) = rgba_to_gray(rgba);
                pixels.push(PixelValue::GrayA(value, alpha));
            }
        }
        PixelFormat::Indexed8 => {
            let palette = super::require_palette(doc, &target.frame_id)?;
            let transparent = palette.transparent_index.unwrap_or(target.transparent_index);
            let mut cache: BTreeMap<Rgba8, u8> = BTreeMap::new();
            let raw = &decoded.rgba;
            for index in 0..count {
                let offset = index * 4;
                let rgba = Rgba8::new(raw[offset], raw[offset + 1], raw[offset + 2], raw[offset + 3]);
                let mapped_index = if rgba.a == 0 {
                    transparent
                } else if let Some(hit) = cache.get(&rgba) {
                    *hit
                } else {
                    let mapped = rgba_to_index(rgba, palette).ok_or_else(|| {
                        CoreError::new(
                            ErrorCode::InvalidPalette,
                            "Cannot map imported pixels to the active indexed palette",
                        )
                    })?;
                    cache.insert(rgba, mapped);
                    mapped
                };
                pixels.push(PixelValue::Indexed(mapped_index));
            }
        }
    }
    Ok(pixels)
}

fn raw_payload(target: &super::draw::PixelTarget, pixels: &[PixelValue]) -> CoreResult<Vec<u8>> {
    let bpp = target.format.bytes_per_pixel() as usize;
    let mut raw = vec![0u8; pixels.len() * bpp];
    for (index, value) in pixels.iter().enumerate() {
        let start = index * bpp;
        let written = value.write_to(target.format, &mut raw[start..start + bpp]);
        if written != bpp {
            return Err(unsupported(
                "Failed to encode imported pixels for the target color mode",
            ));
        }
    }
    Ok(raw)
}

fn unchanged_result(
    layer_id: &pixora_core::util::LayerId,
    frame_id: &pixora_core::util::FrameId,
) -> JsonValue {
    JsonValue::object([
        (
            "changed",
            PixelEditOutcome::unchanged().changed_json(layer_id, frame_id),
        ),
        ("no_change", true.into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ])
}

pub(crate) fn op_import_image(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let root = crate::files::select_root_from(&env.workspace_roots, opt_str(params, "root_id")?)?;
    let (bytes, rel, _state) =
        crate::files::read_file_limited(root, req_str(params, "path")?, env.policy.limits.max_file_bytes)?;
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Err(unsupported(
            "JPEG import is not supported; convert the image to PNG first and retry",
        ));
    }
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err(unsupported(
            "import_image supports PNG files only; convert other formats to PNG first",
        ));
    }
    let decoded = decode_png(&bytes, env.policy.limits.max_uncompressed_bytes)?;
    let width = decoded.width;
    let height = decoded.height;
    if width == 0 || height == 0 {
        return Err(unsupported("PNG image has zero width or height"));
    }
    if width > env.policy.limits.max_canvas_side || height > env.policy.limits.max_canvas_side {
        return Err(CoreError::limit_exceeded(format!(
            "PNG dimensions {width}x{height} exceed max canvas side {}",
            env.policy.limits.max_canvas_side
        )));
    }
    if u64::from(width) * u64::from(height) > env.policy.limits.max_canvas_pixels {
        return Err(CoreError::limit_exceeded(
            "PNG exceeds max canvas pixels for this document",
        ));
    }
    let target = paint_target_from_params(env, m, params)?;
    if target.background {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            "import_image cannot target the background layer",
        )
        .with_details(JsonValue::object([("reason", "background_layer".into())])));
    }
    let mode = opt_str(params, "mode")?.unwrap_or("replace");
    if !matches!(mode, "replace" | "overlay") {
        return Err(field_error(
            "mode",
            format!("Unsupported import mode {mode:?}; expected replace or overlay"),
        ));
    }
    let x = as_i32(opt_i64(params, "x")?.unwrap_or(0), "x")?;
    let y = as_i32(opt_i64(params, "y")?.unwrap_or(0), "y")?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let pixels = convert_pixels(m.document(), &target, &decoded)?;
    let changed = if mode == "replace" {
        let raw = raw_payload(&target, &pixels)?;
        let arena = Arc::clone(&m.document().tile_arena);
        let buffer = PixelBuffer::from_raw(
            target.format,
            width,
            height,
            target.transparent_index,
            &raw,
            arena,
        )?;
        let content = Arc::new(CelContent::new(env.ids.next_content_id(), buffer));
        let content_id = content.id().clone();
        if let Some(cel) = target.cel.as_ref() {
            if cel.x != x || cel.y != y {
                m.set_cel_placement(
                    &target.layer.id,
                    &target.frame_id,
                    CelPlacement {
                        x,
                        y,
                        opacity: cel.opacity,
                        z_index: cel.z_index,
                    },
                )?;
            }
            m.set_cel_content(&target.layer.id, &target.frame_id, content)?;
        } else {
            m.add_cel(
                Cel {
                    layer_id: target.layer.id.clone(),
                    frame_id: target.frame_id.clone(),
                    content_id: content_id.clone(),
                    x,
                    y,
                    opacity: 255,
                    z_index: 0,
                },
                Some(content),
            )?;
        }
        JsonValue::object([
            ("layer_id", target.layer.id.as_str().to_string().into()),
            ("frame_id", target.frame_id.as_str().to_string().into()),
            ("content_id", content_id.as_str().to_string().into()),
            (
                "dirty_region",
                JsonValue::object([
                    ("x", i64::from(x).into()),
                    ("y", i64::from(y).into()),
                    ("width", i64::from(width).into()),
                    ("height", i64::from(height).into()),
                ]),
            ),
            ("pixels_changed", (u64::from(width) * u64::from(height)).into()),
        ])
    } else {
        let (allowed, clip_rect, empty) = {
            let doc = m.document();
            let canvas = canvas_int_rect(doc);
            let clip_rect = IntRect::new(
                i64::from(x),
                i64::from(y),
                i64::from(x) + i64::from(width),
                i64::from(y) + i64::from(height),
            )
            .and_then(|r| r.intersection(&canvas));
            let empty = empty_pixel_for_format(target.format, target.transparent_index);
            (
                allowed_mask(doc, clip_selection),
                clip_rect.map(|r| (i64::from(x), i64::from(y), r)),
                empty,
            )
        };
        let Some((origin_x, origin_y, clip_rect)) = clip_rect else {
            return Ok(unchanged_result(&target.layer.id, &target.frame_id));
        };
        let Some(mut editor) = CelCanvasEditor::new(m.document(), &target, Some(clip_rect))? else {
            return Ok(unchanged_result(&target.layer.id, &target.frame_id));
        };
        let _ = empty;
        for dy in clip_rect.y0..clip_rect.y1 {
            for dx in clip_rect.x0..clip_rect.x1 {
                if !allowed.get(dx as u32, dy as u32) {
                    continue;
                }
                let lx = (dx - origin_x) as usize;
                let ly = (dy - origin_y) as usize;
                let Some(value) = pixels.get(ly * width as usize + lx).copied() else {
                    continue;
                };
                if pixel_is_empty(target.format, value, target.transparent_index) {
                    continue;
                }
                editor.assign(dx as i32, dy as i32, value);
            }
        }
        let outcome = finish_edit(env, m, &target, editor)?;
        outcome.changed_json(&target.layer.id, &target.frame_id)
    };
    let no_change = mode == "overlay" && changed.get("content_id").is_some_and(|value| value.is_null());
    Ok(JsonValue::object([
        ("layer_id", target.layer.id.as_str().to_string().into()),
        ("frame_id", target.frame_id.as_str().to_string().into()),
        ("path", rel.into()),
        ("format", "png".into()),
        ("width", i64::from(width).into()),
        ("height", i64::from(height).into()),
        ("x", i64::from(x).into()),
        ("y", i64::from(y).into()),
        ("mode", mode.into()),
        ("changed", changed),
        ("no_change", no_change.into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}
