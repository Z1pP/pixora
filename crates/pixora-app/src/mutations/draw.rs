//! Pixel drawing primitives, fill/erase, cel placement moves and the
//! read-only eyedropper (`sample_color`).

use std::sync::Arc;

use pixora_core::color::{
    composite_pixel, gray_to_rgba, indexed_to_rgba, rgba_to_gray, rgba_to_index, BlendMode, ColorMode,
    ColorValue, Palette, PixelFormat, PixelValue, Rgba8,
};
use pixora_core::geometry::{BitMask, IntRect, Point, Rect};
use pixora_core::history::{CelPlacement, DocumentMutator};
use pixora_core::model::{Cel, Document, Layer};
use pixora_core::pixel::{CelContent, PixelBuffer, TileArena};
use pixora_core::render::{Compositor, RenderRequest};
use pixora_core::tools::{
    ellipse_runs, flood_fill_mask, line_points, paint_value, pixel_perfect_filter, pixels_to_runs,
    polygon_runs, rect_runs, rgba_within_tolerance, values_within_tolerance, Brush, BrushShape, Ink,
    PixelRun, MAX_BRUSH_SIZE,
};
use pixora_core::util::{ContentId, CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId, ToJson};

use super::{
    allowed_mask, canvas_int_rect, ensure_drawable_layer, int_to_u8, layer_from_id, resolve_frame_in,
    resolve_layer_id, resolve_target_frame, OpEnv,
};
use crate::app::PixoraApp;
use crate::params::{
    as_i32, bool_or, field_error, missing, opt_i64, opt_str, parse_color, parse_point, parse_rect, req_i64,
    warning_json,
};
use crate::types::{scope, CallOptions};

const MAX_COORD: i64 = 1_000_000;
const MAX_LINE_STEPS: i64 = 2_000_000;

// ----------------------------------------------------------------------
// Target and color resolution
// ----------------------------------------------------------------------

pub(crate) struct PixelTarget {
    pub layer: Layer,
    pub frame_id: FrameId,
    pub frame_index: usize,
    pub cel: Option<Cel>,
    pub base_content: Option<Arc<CelContent>>,
    pub format: PixelFormat,
    pub palette: Option<Palette>,
    pub transparent_index: u8,
    pub background: bool,
}

pub(crate) fn load_target(
    doc: &Document,
    layer_id: &LayerId,
    frame_id: &FrameId,
    frame_index: usize,
) -> CoreResult<PixelTarget> {
    let layer = layer_from_id(doc, layer_id)?;
    let cel = doc.sprite.cel(layer_id, frame_id).cloned();
    let base_content = match &cel {
        Some(cel) => {
            let content = doc.contents.get(&cel.content_id).cloned().ok_or_else(|| {
                CoreError::new(
                    ErrorCode::NotFound,
                    format!("Cel content {} is missing", cel.content_id),
                )
                .with_details(JsonValue::object([(
                    "content_id",
                    cel.content_id.as_str().into(),
                )]))
            })?;
            Some(content)
        }
        None => None,
    };
    let palette = doc.sprite.active_palette(frame_id).cloned();
    let transparent_index = palette.as_ref().and_then(|p| p.transparent_index).unwrap_or(0);
    Ok(PixelTarget {
        background: layer.flags.background,
        layer,
        frame_id: frame_id.clone(),
        frame_index,
        cel,
        base_content,
        format: doc.sprite.pixel_format(),
        palette,
        transparent_index,
    })
}

pub(crate) fn paint_target_from_params(
    env: &OpEnv,
    m: &DocumentMutator,
    params: &JsonValue,
) -> CoreResult<PixelTarget> {
    let doc = m.document();
    let layer_id = resolve_layer_id(doc, env, params)?;
    ensure_drawable_layer(doc, &layer_id)?;
    let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
    load_target(doc, &layer_id, &frame_id, frame_index)
}

pub(crate) struct ResolvedColor {
    pub value: PixelValue,
    pub rgba: Rgba8,
    pub palette_index: Option<u8>,
    pub warnings: Vec<JsonValue>,
}

pub(crate) fn resolve_draw_color(
    doc: &Document,
    frame_id: &FrameId,
    color_json: &JsonValue,
    field: &str,
) -> CoreResult<ResolvedColor> {
    let color = parse_color(color_json, field)?;
    resolve_color_value(doc, frame_id, &color)
}

pub(crate) fn resolve_color_value(
    doc: &Document,
    frame_id: &FrameId,
    color: &ColorValue,
) -> CoreResult<ResolvedColor> {
    match doc.sprite.color_mode {
        ColorMode::Rgba => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "RGBA documents require a color with hex or rgba components",
                ));
            };
            Ok(ResolvedColor {
                value: PixelValue::Rgba(rgba),
                rgba,
                palette_index: None,
                warnings: Vec::new(),
            })
        }
        ColorMode::Grayscale => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "Grayscale documents require a color with hex or rgba components",
                ));
            };
            let (value, alpha) = rgba_to_gray(rgba);
            Ok(ResolvedColor {
                value: PixelValue::GrayA(value, alpha),
                rgba: gray_to_rgba(value, alpha),
                palette_index: None,
                warnings: Vec::new(),
            })
        }
        ColorMode::Indexed => {
            let palette = super::require_palette(doc, frame_id)?;
            if let Some(index) = color.palette_index {
                if usize::from(index) >= palette.entries.len() {
                    return Err(CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        format!(
                            "Palette index {index} is out of range for {} entries",
                            palette.entries.len()
                        ),
                    )
                    .with_details(JsonValue::object([
                        ("palette_index", i64::from(index).into()),
                        ("entry_count", palette.entries.len().into()),
                    ])));
                }
                let effective = indexed_to_rgba(index, palette);
                if let Some(rgba) = color.rgba {
                    if rgba != effective {
                        return Err(CoreError::new(
                            ErrorCode::ColorMismatch,
                            "Color rgba/hex does not match the palette entry at palette_index",
                        )
                        .with_details(JsonValue::object([
                            ("palette_index", i64::from(index).into()),
                            ("expected_hex", effective.to_hex().into()),
                            ("actual_hex", rgba.to_hex().into()),
                        ])));
                    }
                }
                return Ok(ResolvedColor {
                    value: PixelValue::Indexed(index),
                    rgba: effective,
                    palette_index: Some(index),
                    warnings: Vec::new(),
                });
            }
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "Indexed documents require palette_index or an rgba/hex color",
                ));
            };
            let index = rgba_to_index(rgba, palette)
                .ok_or_else(|| CoreError::new(ErrorCode::InvalidPalette, "Active palette is empty"))?;
            let effective = indexed_to_rgba(index, palette);
            let exact = if rgba.a == 0 && palette.transparent_index == Some(index) {
                true
            } else {
                palette
                    .entries
                    .get(usize::from(index))
                    .is_some_and(|entry| entry.color == rgba)
            };
            let mut warnings = Vec::new();
            if !exact {
                warnings.push(warning_json(
                    "COLOR_APPROXIMATED",
                    "Color was approximated to the nearest palette entry",
                    Some(JsonValue::object([
                        ("requested_hex", rgba.to_hex().into()),
                        ("palette_index", i64::from(index).into()),
                        ("used_hex", effective.to_hex().into()),
                    ])),
                ));
            }
            Ok(ResolvedColor {
                value: PixelValue::Indexed(index),
                rgba: effective,
                palette_index: Some(index),
                warnings,
            })
        }
    }
}

fn context_pixel(
    format: PixelFormat,
    palette: Option<&Palette>,
    color: &ColorValue,
    opaque: bool,
) -> CoreResult<PixelValue> {
    match format {
        PixelFormat::Rgba8 => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "Color must contain hex or rgba components",
                ));
            };
            Ok(PixelValue::Rgba(if opaque { rgba.with_alpha(255) } else { rgba }))
        }
        PixelFormat::Gray8a => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "Color must contain hex or rgba components",
                ));
            };
            let (value, alpha) = rgba_to_gray(rgba);
            Ok(PixelValue::GrayA(value, if opaque { 255 } else { alpha }))
        }
        PixelFormat::Indexed8 => {
            let palette = palette.ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidPalette,
                    "No active palette for indexed document",
                )
            })?;
            if let Some(index) = color.palette_index {
                if usize::from(index) >= palette.entries.len() {
                    return Err(CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        format!("Palette index {index} is out of range"),
                    ));
                }
                return Ok(PixelValue::Indexed(index));
            }
            let rgba = color.rgba.ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidColor,
                    "Indexed color requires palette_index or hex/rgba",
                )
            })?;
            let index = rgba_to_index(rgba, palette)
                .ok_or_else(|| CoreError::new(ErrorCode::InvalidPalette, "Palette is empty"))?;
            Ok(PixelValue::Indexed(index))
        }
    }
}

/// Context background colour as a pixel value of the target format.
pub(crate) fn context_background_pixel(target: &PixelTarget, env: &OpEnv) -> CoreResult<PixelValue> {
    context_pixel(
        target.format,
        target.palette.as_ref(),
        &env.context.background,
        true,
    )
}

/// Pixel value of the target cel at a canvas position (empty when absent).
fn base_canvas_pixel(target: &PixelTarget, x: i32, y: i32) -> PixelValue {
    let empty = empty_pixel_for_format(target.format, target.transparent_index);
    let (Some(cel), Some(content)) = (&target.cel, &target.base_content) else {
        return empty;
    };
    let lx = i64::from(x) - i64::from(cel.x);
    let ly = i64::from(y) - i64::from(cel.y);
    if lx < 0 || ly < 0 || lx >= i64::from(content.width()) || ly >= i64::from(content.height()) {
        return empty;
    }
    content.buffer().get_pixel(lx as u32, ly as u32).unwrap_or(empty)
}

pub(crate) fn empty_pixel_for_format(format: PixelFormat, transparent_index: u8) -> PixelValue {
    match format {
        PixelFormat::Rgba8 => PixelValue::Rgba(Rgba8::TRANSPARENT),
        PixelFormat::Gray8a => PixelValue::GrayA(0, 0),
        PixelFormat::Indexed8 => PixelValue::Indexed(transparent_index),
    }
}

/// Reads one cel pixel in canvas coordinates (no drawing restrictions).
pub(crate) fn read_cel_pixel(
    doc: &Document,
    layer_id: &LayerId,
    frame_id: &FrameId,
    x: i64,
    y: i64,
) -> CoreResult<PixelValue> {
    let palette = doc.sprite.active_palette(frame_id);
    let transparent_index = palette.and_then(|p| p.transparent_index).unwrap_or(0);
    let empty = empty_pixel_for_format(doc.sprite.pixel_format(), transparent_index);
    let Some(cel) = doc.sprite.cel(layer_id, frame_id) else {
        return Ok(empty);
    };
    let Some(content) = doc.contents.get(&cel.content_id) else {
        return Ok(empty);
    };
    let lx = x - i64::from(cel.x);
    let ly = y - i64::from(cel.y);
    if lx < 0 || ly < 0 || lx >= i64::from(content.width()) || ly >= i64::from(content.height()) {
        return Ok(empty);
    }
    Ok(content.buffer().get_pixel(lx as u32, ly as u32).unwrap_or(empty))
}

pub(crate) fn pixel_is_empty(format: PixelFormat, value: PixelValue, transparent_index: u8) -> bool {
    match (format, value) {
        (PixelFormat::Rgba8, PixelValue::Rgba(c)) => c.a == 0,
        (PixelFormat::Gray8a, PixelValue::GrayA(_, a)) => a == 0,
        (PixelFormat::Indexed8, PixelValue::Indexed(index)) => index == transparent_index,
        _ => true,
    }
}

// ----------------------------------------------------------------------
// Canvas editor
// ----------------------------------------------------------------------

pub(crate) struct CelCanvasEditor {
    region: IntRect,
    width: usize,
    height: usize,
    format: PixelFormat,
    transparent_index: u8,
    arena: Arc<TileArena>,
    base: Vec<PixelValue>,
    pixels: Vec<PixelValue>,
    changed: Vec<bool>,
}

impl CelCanvasEditor {
    pub(crate) fn new(
        doc: &Document,
        target: &PixelTarget,
        op_bounds: Option<IntRect>,
    ) -> CoreResult<Option<Self>> {
        let canvas = canvas_int_rect(doc);
        let base_bounds = match (&target.cel, &target.base_content) {
            (Some(cel), Some(content)) => IntRect::new(
                i64::from(cel.x),
                i64::from(cel.y),
                i64::from(cel.x) + i64::from(content.width()),
                i64::from(cel.y) + i64::from(content.height()),
            )
            .and_then(|r| r.intersection(&canvas)),
            _ => None,
        };
        let op_bounds = op_bounds.and_then(|b| b.intersection(&canvas));
        let region = match (base_bounds, op_bounds) {
            (Some(a), Some(b)) => a.union(&b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return Ok(None),
        };
        let width = region.width() as usize;
        let height = region.height() as usize;
        let mut pixels = Vec::with_capacity(width * height);
        for row in 0..height {
            for col in 0..width {
                let x = (region.x0 + col as i64) as i32;
                let y = (region.y0 + row as i64) as i32;
                pixels.push(base_canvas_pixel(target, x, y));
            }
        }
        let base = pixels.clone();
        Ok(Some(Self {
            region,
            width,
            height,
            format: target.format,
            transparent_index: target.transparent_index,
            arena: Arc::clone(&doc.tile_arena),
            changed: vec![false; pixels.len()],
            base,
            pixels,
        }))
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let lx = i64::from(x) - self.region.x0;
        let ly = i64::from(y) - self.region.y0;
        if lx < 0 || ly < 0 || lx >= self.width as i64 || ly >= self.height as i64 {
            return None;
        }
        Some(ly as usize * self.width + lx as usize)
    }

    pub(crate) fn get_base(&self, x: i32, y: i32) -> PixelValue {
        self.index(x, y)
            .map(|i| self.base[i])
            .unwrap_or_else(|| empty_pixel_for_format(self.format, self.transparent_index))
    }

    pub(crate) fn get(&self, x: i32, y: i32) -> PixelValue {
        self.index(x, y)
            .map(|i| self.pixels[i])
            .unwrap_or_else(|| empty_pixel_for_format(self.format, self.transparent_index))
    }

    pub(crate) fn set(&mut self, x: i32, y: i32, value: PixelValue) -> bool {
        let Some(i) = self.index(x, y) else {
            return false;
        };
        if self.pixels[i] == value {
            return false;
        }
        self.pixels[i] = value;
        self.changed[i] = value != self.base[i];
        true
    }

    /// Applies `ink`/`opacity` paint and returns `(changed, approximated)`.
    pub(crate) fn paint_at(
        &mut self,
        x: i32,
        y: i32,
        source: PixelValue,
        ink: Ink,
        opacity: u8,
    ) -> (bool, bool) {
        let current = self.get(x, y);
        let (out, approx) = paint_value(self.format, current, source, ink, opacity);
        (self.set(x, y, out), approx)
    }

    /// Sets a pre-computed pixel value (used by erase/background fill/move).
    pub(crate) fn assign(&mut self, x: i32, y: i32, value: PixelValue) -> bool {
        self.set(x, y, value)
    }

    pub(crate) fn stats(&self) -> (u64, Option<IntRect>) {
        let mut count = 0u64;
        let mut bounds: Option<IntRect> = None;
        for row in 0..self.height {
            for col in 0..self.width {
                let idx = row * self.width + col;
                if !self.changed[idx] {
                    continue;
                }
                count += 1;
                let x = self.region.x0 + col as i64;
                let y = self.region.y0 + row as i64;
                let cell = IntRect {
                    x0: x,
                    y0: y,
                    x1: x + 1,
                    y1: y + 1,
                };
                bounds = Some(match bounds {
                    Some(b) => b.union(&cell),
                    None => cell,
                });
            }
        }
        (count, bounds)
    }

    fn build_content(&self, env: &OpEnv) -> CoreResult<Option<(Arc<CelContent>, i32, i32)>> {
        let any_non_empty = self
            .pixels
            .iter()
            .any(|value| !pixel_is_empty(self.format, *value, self.transparent_index));
        if !any_non_empty {
            return Ok(None);
        }
        let bpp = self.format.bytes_per_pixel() as usize;
        let mut raw = vec![0u8; self.width * self.height * bpp];
        for (idx, value) in self.pixels.iter().enumerate() {
            let start = idx * bpp;
            let written = value.write_to(self.format, &mut raw[start..start + bpp]);
            debug_assert_eq!(written, bpp);
        }
        let empty_value = if self.format == PixelFormat::Indexed8 {
            self.transparent_index
        } else {
            0
        };
        let buffer = PixelBuffer::from_raw(
            self.format,
            self.width as u32,
            self.height as u32,
            empty_value,
            &raw,
            Arc::clone(&self.arena),
        )?;
        let trimmed = buffer.trimmed()?;
        let new_x = (self.region.x0 + trimmed.dx) as i32;
        let new_y = (self.region.y0 + trimmed.dy) as i32;
        let content = Arc::new(CelContent::new(env.ids.next_content_id(), trimmed.buffer));
        Ok(Some((content, new_x, new_y)))
    }
}

pub(crate) struct PixelEditOutcome {
    pub changed: bool,
    pub content_id: Option<ContentId>,
    pub dirty_region: Option<Rect>,
    pub pixels_changed: u64,
}

impl PixelEditOutcome {
    pub(crate) fn unchanged() -> Self {
        Self {
            changed: false,
            content_id: None,
            dirty_region: None,
            pixels_changed: 0,
        }
    }

    pub(crate) fn changed_json(&self, layer_id: &LayerId, frame_id: &FrameId) -> JsonValue {
        JsonValue::object([
            ("layer_id", layer_id.as_str().to_string().into()),
            ("frame_id", frame_id.as_str().to_string().into()),
            (
                "content_id",
                self.content_id
                    .as_ref()
                    .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
            ),
            (
                "dirty_region",
                self.dirty_region.map_or(JsonValue::Null, |r| r.to_json()),
            ),
            ("pixels_changed", self.pixels_changed.into()),
        ])
    }
}

/// Finalizes an edited canvas: writes content/placement changes to `m`.
pub(crate) fn finish_edit(
    env: &OpEnv,
    m: &mut DocumentMutator,
    target: &PixelTarget,
    editor: CelCanvasEditor,
) -> CoreResult<PixelEditOutcome> {
    let (pixels_changed, bounds) = editor.stats();
    if pixels_changed == 0 {
        return Ok(PixelEditOutcome::unchanged());
    }
    let new_content = editor.build_content(env)?;
    let layer_id = target.layer.id.clone();
    let frame_id = target.frame_id.clone();
    match (&target.cel, new_content) {
        (Some(base_cel), Some((content, new_x, new_y))) => {
            let content_id = content.id().clone();
            if new_x != base_cel.x || new_y != base_cel.y {
                m.set_cel_placement(
                    &layer_id,
                    &frame_id,
                    CelPlacement {
                        x: new_x,
                        y: new_y,
                        opacity: base_cel.opacity,
                        z_index: base_cel.z_index,
                    },
                )?;
            }
            m.set_cel_content_with_delta(&layer_id, &frame_id, content)?;
            Ok(PixelEditOutcome {
                changed: true,
                content_id: Some(content_id),
                dirty_region: bounds.and_then(|b| b.to_rect()),
                pixels_changed,
            })
        }
        (Some(_), None) => {
            m.remove_cel(&layer_id, &frame_id)?;
            Ok(PixelEditOutcome {
                changed: true,
                content_id: None,
                dirty_region: bounds.and_then(|b| b.to_rect()),
                pixels_changed,
            })
        }
        (None, Some((content, new_x, new_y))) => {
            let content_id = content.id().clone();
            let cel = Cel {
                layer_id: layer_id.clone(),
                frame_id: frame_id.clone(),
                content_id: content_id.clone(),
                x: new_x,
                y: new_y,
                opacity: 255,
                z_index: 0,
            };
            m.add_cel(cel, Some(content))?;
            Ok(PixelEditOutcome {
                changed: true,
                content_id: Some(content_id),
                dirty_region: bounds.and_then(|b| b.to_rect()),
                pixels_changed,
            })
        }
        (None, None) => Ok(PixelEditOutcome::unchanged()),
    }
}

// ----------------------------------------------------------------------
// Paint helpers
// ----------------------------------------------------------------------

pub(crate) struct PaintSpec {
    pub color: ResolvedColor,
    pub ink: Ink,
    pub opacity: u8,
}

pub(crate) fn parse_paint_spec(
    env: &OpEnv,
    m: &DocumentMutator,
    target: &PixelTarget,
    params: &JsonValue,
) -> CoreResult<PaintSpec> {
    let _ = env;
    let doc = m.document();
    let ink = match opt_str(params, "ink")? {
        Some(raw) => Ink::parse(raw)?,
        None => Ink::Normal,
    };
    let opacity = int_to_u8(opt_i64(params, "opacity")?.unwrap_or(255), "opacity")?;
    let Some(color_json) = params.get("color") else {
        return Err(missing("color"));
    };
    let color = resolve_draw_color(doc, &target.frame_id, color_json, "color")?;
    Ok(PaintSpec { color, ink, opacity })
}

/// Prepares the effective source value (background layers compose over the
/// context background colour and stay opaque).
fn prepare_paint_source(
    target: &PixelTarget,
    spec: &PaintSpec,
    background_pixel: &PixelValue,
) -> (PixelValue, u8) {
    if !target.background {
        return (spec.color.value, spec.opacity);
    }
    match (target.format, background_pixel, spec.color.value) {
        (PixelFormat::Rgba8, PixelValue::Rgba(bg), PixelValue::Rgba(src)) => match spec.ink {
            // Normal blending over an opaque destination keeps the layer opaque.
            Ink::Normal => (PixelValue::Rgba(src), spec.opacity),
            // Copy replaces the pixel; precompose over the background colour so
            // the background layer never becomes translucent.
            Ink::Copy => {
                let effective = composite_pixel(BlendMode::Normal, *bg, src, spec.opacity).with_alpha(255);
                (PixelValue::Rgba(effective), 255)
            }
        },
        (PixelFormat::Gray8a, PixelValue::GrayA(bg_v, _), PixelValue::GrayA(src_v, src_a)) => {
            match spec.ink {
                Ink::Normal => (PixelValue::GrayA(src_v, src_a), spec.opacity),
                Ink::Copy => {
                    let alpha = u32::from(pixora_core::color::mul8(src_a, spec.opacity));
                    let value =
                        ((u32::from(src_v) * alpha + u32::from(*bg_v) * (255 - alpha) + 127) / 255) as u8;
                    (PixelValue::GrayA(value, 255), 255)
                }
            }
        }
        (PixelFormat::Indexed8, PixelValue::Indexed(bg), PixelValue::Indexed(src)) => {
            let effective = if src == target.transparent_index { *bg } else { src };
            (PixelValue::Indexed(effective), spec.opacity)
        }
        _ => (spec.color.value, spec.opacity),
    }
}

fn runs_bbox(runs: &[PixelRun], allowed: &BitMask) -> Option<IntRect> {
    let mut bounds: Option<IntRect> = None;
    for run in runs {
        for x in run.x0..run.x1 {
            if !allowed.get(x as u32, run.y as u32) {
                continue;
            }
            let cell = IntRect {
                x0: i64::from(x),
                y0: i64::from(run.y),
                x1: i64::from(x) + 1,
                y1: i64::from(run.y) + 1,
            };
            bounds = Some(match bounds {
                Some(b) => b.union(&cell),
                None => cell,
            });
        }
    }
    bounds
}

pub(crate) fn apply_paint_runs(
    env: &OpEnv,
    m: &mut DocumentMutator,
    target: &PixelTarget,
    runs: &[PixelRun],
    allowed: &BitMask,
    spec: &PaintSpec,
) -> CoreResult<(PixelEditOutcome, Vec<JsonValue>)> {
    let mut warnings = spec.color.warnings.clone();
    let Some(op_bbox) = runs_bbox(runs, allowed) else {
        return Ok((PixelEditOutcome::unchanged(), warnings));
    };
    let background_pixel = if target.background {
        context_background_pixel(target, env)?
    } else {
        empty_pixel_for_format(target.format, target.transparent_index)
    };
    let (source, effective_opacity) = prepare_paint_source(target, spec, &background_pixel);
    let mut approximated = false;
    let outcome = {
        let doc = m.document();
        let Some(mut editor) = CelCanvasEditor::new(doc, target, Some(op_bbox))? else {
            return Ok((PixelEditOutcome::unchanged(), warnings));
        };
        for run in runs {
            for x in run.x0..run.x1 {
                if !allowed.get(x as u32, run.y as u32) {
                    continue;
                }
                let (_, approx) = editor.paint_at(x, run.y, source, spec.ink, effective_opacity);
                approximated |= approx;
            }
        }
        finish_edit(env, m, target, editor)?
    };
    if approximated && target.format == PixelFormat::Indexed8 && spec.opacity < 255 {
        warnings.push(warning_json(
            "INDEXED_OPACITY_APPROXIMATED",
            "Opacity < 255 on indexed documents replaces the palette index without partial transparency",
            Some(JsonValue::object([("opacity", i64::from(spec.opacity).into())])),
        ));
    }
    Ok((outcome, warnings))
}

pub(crate) fn paint_data(
    target: &PixelTarget,
    outcome: &PixelEditOutcome,
    spec: Option<&PaintSpec>,
    warnings: Vec<JsonValue>,
) -> JsonValue {
    let mut obj = JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(warnings)),
    ]);
    if let Some(spec) = spec {
        let mut color_used = JsonValue::object([("hex", spec.color.rgba.to_hex().into())]);
        if let Some(index) = spec.color.palette_index {
            color_used.insert("palette_index", i64::from(index));
        }
        obj.insert("color_used", color_used);
    }
    obj
}

pub(crate) fn mask_runs(mask: &BitMask) -> Vec<PixelRun> {
    let mut runs = Vec::new();
    for y in 0..mask.height() {
        let mut start: Option<u32> = None;
        for x in 0..mask.width() {
            let set = mask.get(x, y);
            match (set, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if let Some(run) = PixelRun::new(y as i32, s as i32, x as i32) {
                        runs.push(run);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            if let Some(run) = PixelRun::new(y as i32, s as i32, mask.width() as i32) {
                runs.push(run);
            }
        }
    }
    runs
}

// ----------------------------------------------------------------------
// Geometry helpers
// ----------------------------------------------------------------------

fn validate_coord_range(point: Point) -> CoreResult<()> {
    if i64::from(point.x).abs() > MAX_COORD || i64::from(point.y).abs() > MAX_COORD {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!("Coordinates must be within +-{MAX_COORD}"),
        )
        .with_details(JsonValue::object([
            ("x", i64::from(point.x).into()),
            ("y", i64::from(point.y).into()),
            ("limit", MAX_COORD.into()),
        ])));
    }
    Ok(())
}

fn reject_unsupported_enums(params: &JsonValue, keys: &[&str]) -> CoreResult<()> {
    for key in keys {
        if let Some(value) = params.get(key) {
            if value.is_null() {
                continue;
            }
            let is_zero = match value {
                JsonValue::Int(0) => true,
                JsonValue::Float(f) if *f == 0.0 => true,
                _ => false,
            };
            if !is_zero {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedParameter,
                    format!("Parameter '{key}' is not supported in v1.0"),
                )
                .with_details(JsonValue::object([
                    ("field", (*key).into()),
                    ("value", value.clone()),
                ])));
            }
        }
    }
    Ok(())
}

/// Resolves `rect {x,y,width,height}` or `from`+`to` into a normalized rect.
fn resolve_rect_param(params: &JsonValue) -> CoreResult<Rect> {
    let rect_value = params.get("rect").filter(|v| !v.is_null());
    let from_value = params.get("from").filter(|v| !v.is_null());
    let to_value = params.get("to").filter(|v| !v.is_null());
    let has_from_to = from_value.is_some() || to_value.is_some();
    match (rect_value, has_from_to) {
        (Some(_), true) => Err(field_error("rect", "rect and from/to are mutually exclusive")),
        (Some(rect_value), false) => parse_rect(rect_value, "rect"),
        (None, true) => {
            let from_v = from_value.ok_or_else(|| missing("from"))?;
            let to_v = to_value.ok_or_else(|| missing("to"))?;
            let from = parse_point(from_v, "from")?;
            let to = parse_point(to_v, "to")?;
            validate_coord_range(from)?;
            validate_coord_range(to)?;
            let x0 = from.x.min(to.x);
            let y0 = from.y.min(to.y);
            let x1 = from.x.max(to.x);
            let y1 = from.y.max(to.y);
            let width = (i64::from(x1) - i64::from(x0) + 1) as u32;
            let height = (i64::from(y1) - i64::from(y0) + 1) as u32;
            Ok(Rect::new(x0, y0, width, height))
        }
        (None, false) => Err(field_error("rect", "Provide either rect or from/to coordinates")),
    }
}

fn parse_brush_object(raw: &JsonValue) -> CoreResult<Brush> {
    let Some(obj) = raw.as_object() else {
        return Err(field_error("brush", "brush must be an object {size?, shape?}"));
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "size" | "width" | "shape") {
            return Err(field_error(
                &format!("brush.{key}"),
                "Unknown brush field (expected size, width or shape)",
            ));
        }
    }
    let size = match raw
        .get("size")
        .or_else(|| raw.get("width"))
        .filter(|v| !v.is_null())
    {
        Some(value) => value
            .as_i64()
            .ok_or_else(|| field_error("brush.size", "brush size must be an integer"))?,
        None => 1,
    };
    let shape = match raw.get("shape").filter(|v| !v.is_null()) {
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| field_error("brush.shape", "brush shape must be a string"))?;
            BrushShape::parse(text)?
        }
        None => BrushShape::Square,
    };
    let size_u32 = u32::try_from(size).map_err(|_| field_error("brush.size", "brush size must be >= 1"))?;
    let brush = Brush {
        size: size_u32,
        shape,
    };
    brush.validate()?;
    Ok(brush)
}

/// Resolves a brush from `brush {size?, shape?}`, legacy `size`/`width` and
/// top-level `shape` parameters (used by lines, polylines and erase strokes).
pub(crate) fn parse_brush(params: &JsonValue, default_size: i64) -> CoreResult<Brush> {
    if let Some(raw) = params.get("brush").filter(|value| !value.is_null()) {
        return parse_brush_object(raw);
    }
    let size = if let Some(value) = params.get("size").filter(|value| !value.is_null()) {
        value
            .as_i64()
            .ok_or_else(|| field_error("size", "size must be an integer"))?
    } else if let Some(value) = params.get("width").filter(|value| !value.is_null()) {
        value
            .as_i64()
            .ok_or_else(|| field_error("width", "width must be an integer"))?
    } else {
        default_size
    };
    let shape = match params.get("shape").filter(|value| !value.is_null()) {
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| field_error("shape", "shape must be a string"))?;
            BrushShape::parse(text)?
        }
        None => BrushShape::Square,
    };
    let size_u32 = u32::try_from(size).map_err(|_| field_error("width", "width must be >= 1"))?;
    let brush = Brush {
        size: size_u32,
        shape,
    };
    brush.validate()?;
    Ok(brush)
}

fn brush_is_single_pixel(brush: &Brush) -> bool {
    brush.shape == BrushShape::Pixel || brush.size <= 1
}

fn line_brush_points(points: &[Point], brush: &Brush, canvas: &IntRect) -> Vec<(i32, i32)> {
    let mut pixels = Vec::new();
    let offsets = brush.stamp_offsets();
    for point in points {
        for &(dx, dy) in &offsets {
            let x = i64::from(point.x) + i64::from(dx);
            let y = i64::from(point.y) + i64::from(dy);
            if x >= canvas.x0 && x < canvas.x1 && y >= canvas.y0 && y < canvas.y1 {
                pixels.push((x as i32, y as i32));
            }
        }
    }
    pixels
}

fn parse_points_array(
    params: &JsonValue,
    key: &str,
    min: usize,
    policy: &pixora_core::policy::Policy,
) -> CoreResult<Vec<Point>> {
    let Some(value) = params.get(key) else {
        return Err(missing(key));
    };
    let Some(items) = value.as_array() else {
        return Err(field_error(key, format!("{key} must be an array of points")));
    };
    if items.len() < min {
        return Err(field_error(
            key,
            format!("{key} must contain at least {min} points"),
        ));
    }
    let max = policy.limits.max_polygon_points as usize;
    if items.len() > max {
        return Err(CoreError::limit_exceeded(format!(
            "{key} contains {} points, limit is {max}",
            items.len()
        ))
        .with_details(JsonValue::object([
            ("field", key.into()),
            ("limit", (max as u64).into()),
            ("actual", (items.len() as u64).into()),
        ])));
    }
    let mut points = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let point = parse_point(item, &format!("{key}[{index}]"))?;
        validate_coord_range(point)?;
        points.push(point);
    }
    Ok(points)
}

// ----------------------------------------------------------------------
// Primitive operations
// ----------------------------------------------------------------------

pub(crate) fn op_draw_pixel(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let doc = m.document();
    let width = i64::from(doc.sprite.canvas.width);
    let height = i64::from(doc.sprite.canvas.height);
    let x = req_i64(params, "x")?;
    let y = req_i64(params, "y")?;
    if x < 0 || y < 0 || x >= width || y >= height {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            format!("Pixel ({x}, {y}) is outside the {width}x{height} canvas"),
        )
        .with_details(JsonValue::object([("x", x.into()), ("y", y.into())])));
    }
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let runs = if allowed.get(x as u32, y as u32) {
        vec![PixelRun {
            y: y as i32,
            x0: x as i32,
            x1: x as i32 + 1,
        }]
    } else {
        Vec::new()
    };
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn parse_batch_color(value: &JsonValue, field: &str) -> CoreResult<ColorValue> {
    if let Some(hex) = value.as_str() {
        let wrapped = JsonValue::object([("hex", hex.to_string().into())]);
        parse_color(&wrapped, field)
    } else {
        parse_color(value, field)
    }
}

enum BatchActionKind {
    Pixel { x: i32, y: i32 },
    Run { y: i32, x0: i32, x1: i32 },
}

struct BatchAction {
    kind: BatchActionKind,
    color_index: usize,
}

const MAX_BATCH_ITEMS: usize = 65536;

/// Batch pixel/runs paint operation: applies many colored pixels or horizontal
/// spans in a single cel edit (one undo/staging change per target cel).
///
/// Accepted input (at least one non-empty array):
/// * `pixels: [{x, y, color}]` — individual pixels inside the canvas;
/// * `runs: [{y, x0, x1, color}]` — half-open horizontal spans `[x0, x1)`.
///
/// `color` is a ColorValue object or a `#RRGGBB`/`#RRGGBBAA` string. The whole
/// batch is clipped to the canvas (runs) and optional selection; one
/// `finish_edit` produces one `PixelContentDelta`, which keeps staging budgets
/// and history small compared to thousands of separate draw calls.
pub(crate) fn op_draw_pixels(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let ink = match opt_str(params, "ink")? {
        Some(raw) => Ink::parse(raw)?,
        None => Ink::Normal,
    };
    let opacity = int_to_u8(opt_i64(params, "opacity")?.unwrap_or(255), "opacity")?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let (canvas_w, canvas_h) = {
        let doc = m.document();
        (
            i64::from(doc.sprite.canvas.width),
            i64::from(doc.sprite.canvas.height),
        )
    };
    let mut colors: Vec<ColorValue> = Vec::new();
    let mut color_lookup: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut actions: Vec<BatchAction> = Vec::new();
    let mut bbox: Option<IntRect> = None;
    let mut intern_color = |value: &JsonValue, field: &str| -> CoreResult<usize> {
        let color = parse_batch_color(value, field)?;
        let key = format!("{color:?}");
        if let Some(index) = color_lookup.get(&key) {
            return Ok(*index);
        }
        let index = colors.len();
        colors.push(color);
        color_lookup.insert(key, index);
        Ok(index)
    };
    let add_bounds = |bounds: &mut Option<IntRect>, x0: i64, y0: i64, x1: i64, y1: i64| {
        let cell = IntRect { x0, y0, x1, y1 };
        *bounds = Some(match bounds.take() {
            Some(existing) => existing.union(&cell),
            None => cell,
        });
    };
    if let Some(pixels_value) = params.get("pixels").filter(|value| !value.is_null()) {
        let Some(items) = pixels_value.as_array() else {
            return Err(field_error("pixels", "pixels must be an array"));
        };
        if items.len() > MAX_BATCH_ITEMS {
            return Err(CoreError::limit_exceeded(format!(
                "pixels contains {} items, limit is {MAX_BATCH_ITEMS}",
                items.len()
            )));
        }
        for (index, item) in items.iter().enumerate() {
            let field = format!("pixels[{index}]");
            if item.as_object().is_none() {
                return Err(field_error(&field, "pixel entry must be an object"));
            }
            let x = req_i64(item, "x")?;
            let y = req_i64(item, "y")?;
            if x < 0 || y < 0 || x >= canvas_w || y >= canvas_h {
                return Err(CoreError::new(
                    ErrorCode::OutOfBounds,
                    format!("Pixel ({x}, {y}) is outside the {canvas_w}x{canvas_h} canvas"),
                )
                .with_details(JsonValue::object([
                    ("x", x.into()),
                    ("y", y.into()),
                    ("pixel_index", index.into()),
                ])));
            }
            let color_value = item
                .get("color")
                .ok_or_else(|| field_error(&format!("{field}.color"), "Missing pixel color"))?;
            let color_index = intern_color(color_value, &format!("{field}.color"))?;
            actions.push(BatchAction {
                kind: BatchActionKind::Pixel {
                    x: x as i32,
                    y: y as i32,
                },
                color_index,
            });
            add_bounds(&mut bbox, x, y, x + 1, y + 1);
        }
    }
    if let Some(runs_value) = params.get("runs").filter(|value| !value.is_null()) {
        let Some(items) = runs_value.as_array() else {
            return Err(field_error("runs", "runs must be an array"));
        };
        if items.len() > MAX_BATCH_ITEMS {
            return Err(CoreError::limit_exceeded(format!(
                "runs contains {} items, limit is {MAX_BATCH_ITEMS}",
                items.len()
            )));
        }
        for (index, item) in items.iter().enumerate() {
            let field = format!("runs[{index}]");
            if item.as_object().is_none() {
                return Err(field_error(&field, "run entry must be an object"));
            }
            let y = req_i64(item, "y")?;
            if y < 0 || y >= canvas_h {
                return Err(CoreError::new(
                    ErrorCode::OutOfBounds,
                    format!("Run row {y} is outside the {canvas_w}x{canvas_h} canvas"),
                )
                .with_details(JsonValue::object([("y", y.into()), ("run_index", index.into())])));
            }
            let x0 = req_i64(item, "x0")?;
            let x1 = req_i64(item, "x1")?;
            if x0 < -MAX_COORD || x1 > MAX_COORD || x1 <= x0 {
                return Err(field_error(
                    &field,
                    "run requires x1 > x0 within coordinate bounds",
                ));
            }
            let clipped_x0 = x0.max(0);
            let clipped_x1 = x1.min(canvas_w);
            if clipped_x1 <= clipped_x0 {
                continue;
            }
            let color_value = item
                .get("color")
                .ok_or_else(|| field_error(&format!("{field}.color"), "Missing run color"))?;
            let color_index = intern_color(color_value, &format!("{field}.color"))?;
            actions.push(BatchAction {
                kind: BatchActionKind::Run {
                    y: y as i32,
                    x0: clipped_x0 as i32,
                    x1: clipped_x1 as i32,
                },
                color_index,
            });
            add_bounds(&mut bbox, clipped_x0, y, clipped_x1, y + 1);
        }
    }
    if actions.is_empty() {
        return Err(field_error(
            "pixels",
            "draw_pixels requires a non-empty pixels or runs array",
        ));
    }
    let Some(bbox) = bbox else {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("pixels_applied", 0i64.into()),
        ]));
    };
    let background_pixel = if target.background {
        context_background_pixel(&target, env)?
    } else {
        empty_pixel_for_format(target.format, target.transparent_index)
    };
    let (allowed, resolved, warnings) = {
        let doc = m.document();
        let allowed = allowed_mask(doc, clip_selection);
        let mut resolved: Vec<(PixelValue, u8)> = Vec::with_capacity(colors.len());
        let mut warnings: std::collections::BTreeMap<String, JsonValue> = std::collections::BTreeMap::new();
        for color in &colors {
            let item = resolve_color_value(doc, &target.frame_id, color)?;
            for warning in &item.warnings {
                let key = warning.to_json_string();
                warnings.entry(key).or_insert_with(|| warning.clone());
            }
            let spec = PaintSpec {
                color: item,
                ink,
                opacity,
            };
            let (source, effective_opacity) = prepare_paint_source(&target, &spec, &background_pixel);
            resolved.push((source, effective_opacity));
        }
        (allowed, resolved, warnings)
    };
    let mut painted: i64 = 0;
    let mut approximated = false;
    let outcome = {
        let Some(mut editor) = CelCanvasEditor::new(m.document(), &target, Some(bbox))? else {
            return Ok(JsonValue::object([
                (
                    "changed",
                    PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
                ),
                ("no_change", true.into()),
                ("warnings", JsonValue::Array(Vec::new())),
                ("pixels_applied", 0i64.into()),
            ]));
        };
        for action in &actions {
            let (source, effective_opacity) = resolved[action.color_index];
            match action.kind {
                BatchActionKind::Pixel { x, y } => {
                    if !allowed.get(x as u32, y as u32) {
                        continue;
                    }
                    let (_, approx) = editor.paint_at(x, y, source, ink, effective_opacity);
                    approximated |= approx;
                    painted += 1;
                }
                BatchActionKind::Run { y, x0, x1 } => {
                    for x in x0..x1 {
                        if !allowed.get(x as u32, y as u32) {
                            continue;
                        }
                        let (_, approx) = editor.paint_at(x, y, source, ink, effective_opacity);
                        approximated |= approx;
                        painted += 1;
                    }
                }
            }
        }
        finish_edit(env, m, &target, editor)?
    };
    let mut warnings = warnings;
    if approximated && target.format == PixelFormat::Indexed8 && opacity < 255 {
        let warning = warning_json(
            "INDEXED_OPACITY_APPROXIMATED",
            "Opacity < 255 on indexed documents replaces the palette index without partial transparency",
            Some(JsonValue::object([("opacity", i64::from(opacity).into())])),
        );
        warnings.insert(warning.to_json_string(), warning);
    }
    Ok(JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(warnings.into_values().collect())),
        ("pixels_applied", painted.into()),
    ]))
}

pub(crate) fn op_draw_line(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let from_v = params.get("from").ok_or_else(|| missing("from"))?;
    let to_v = params.get("to").ok_or_else(|| missing("to"))?;
    let from = parse_point(from_v, "from")?;
    let to = parse_point(to_v, "to")?;
    validate_coord_range(from)?;
    validate_coord_range(to)?;
    let steps = (i64::from(to.x) - i64::from(from.x))
        .abs()
        .max((i64::from(to.y) - i64::from(from.y)).abs());
    if steps > MAX_LINE_STEPS {
        return Err(CoreError::limit_exceeded(format!(
            "Line length {steps} exceeds the limit {MAX_LINE_STEPS}"
        )));
    }
    let brush = parse_brush(params, 1)?;
    let pixel_perfect = bool_or(params, "pixel_perfect", false)?;
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let mut points = line_points(from, to);
    let mut warnings = Vec::new();
    if pixel_perfect {
        if brush_is_single_pixel(&brush) {
            points = pixel_perfect_filter(&points);
        } else {
            warnings.push(warning_json(
                "PIXEL_PERFECT_IGNORED",
                "pixel_perfect is ignored when brush size > 1",
                None,
            ));
        }
    }
    let pixels = line_brush_points(&points, &brush, &canvas);
    let runs = pixels_to_runs(&pixels, &canvas);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let (outcome, paint_warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    warnings.extend(paint_warnings);
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn op_draw_rectangle(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let rect = resolve_rect_param(params)?;
    let filled = bool_or(params, "filled", false)?;
    let width = opt_i64(params, "width")?.unwrap_or(1);
    let width_u32 = u32::try_from(width)
        .ok()
        .filter(|w| (1..=MAX_BRUSH_SIZE).contains(w))
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("width must be in 1..={MAX_BRUSH_SIZE}"),
            )
            .with_details(JsonValue::object([("field", "width".into())]))
        })?;
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let runs = rect_runs(rect, filled, width_u32, &canvas);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn op_draw_ellipse(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let rect = resolve_rect_param(params)?;
    let filled = bool_or(params, "filled", false)?;
    let width = opt_i64(params, "width")?.unwrap_or(1);
    let width_u32 = u32::try_from(width)
        .ok()
        .filter(|w| (1..=MAX_BRUSH_SIZE).contains(w))
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("width must be in 1..={MAX_BRUSH_SIZE}"),
            )
            .with_details(JsonValue::object([("field", "width".into())]))
        })?;
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let runs = ellipse_runs(rect, filled, width_u32, &canvas);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn op_draw_polygon(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let points = parse_points_array(params, "points", 3, &env.policy)?;
    let closed = bool_or(params, "closed", true)?;
    let filled = bool_or(params, "filled", true)?;
    let width = opt_i64(params, "width")?.unwrap_or(1);
    let width_u32 = u32::try_from(width)
        .ok()
        .filter(|w| (1..=MAX_BRUSH_SIZE).contains(w))
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("width must be in 1..={MAX_BRUSH_SIZE}"),
            )
            .with_details(JsonValue::object([("field", "width".into())]))
        })?;
    if !filled {
        let segment_count = if closed {
            points.len()
        } else {
            points.len().saturating_sub(1)
        };
        let mut total_steps = 0i64;
        for index in 0..segment_count {
            let a = points[index];
            let b = points[(index + 1) % points.len()];
            total_steps += (i64::from(b.x) - i64::from(a.x))
                .abs()
                .max((i64::from(b.y) - i64::from(a.y)).abs());
            if total_steps > MAX_LINE_STEPS {
                return Err(CoreError::limit_exceeded(
                    "Polygon outline exceeds the maximum stroke length",
                ));
            }
        }
    }
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let runs = polygon_runs(&points, closed, filled, width_u32, &canvas);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn op_draw_polyline(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let points = parse_points_array(params, "points", 2, &env.policy)?;
    let brush = parse_brush(params, 1)?;
    let pixel_perfect = bool_or(params, "pixel_perfect", false)?;
    let mut total_steps = 0i64;
    for pair in points.windows(2) {
        total_steps += (i64::from(pair[1].x) - i64::from(pair[0].x))
            .abs()
            .max((i64::from(pair[1].y) - i64::from(pair[0].y)).abs());
        if total_steps > MAX_LINE_STEPS {
            return Err(CoreError::limit_exceeded(
                "Polyline exceeds the maximum stroke length",
            ));
        }
    }
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let mut pixels = Vec::new();
    let mut warnings = Vec::new();
    let mut warned_ignored = false;
    let pixel_perfect_ok = brush_is_single_pixel(&brush);
    for pair in points.windows(2) {
        let mut segment = line_points(pair[0], pair[1]);
        if pixel_perfect {
            if pixel_perfect_ok {
                segment = pixel_perfect_filter(&segment);
            } else if !warned_ignored {
                warnings.push(warning_json(
                    "PIXEL_PERFECT_IGNORED",
                    "pixel_perfect is ignored when brush size > 1",
                    None,
                ));
                warned_ignored = true;
            }
        }
        pixels.extend(line_brush_points(&segment, &brush, &canvas));
    }
    let runs = pixels_to_runs(&pixels, &canvas);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let (outcome, paint_warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    warnings.extend(paint_warnings);
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

enum FillSource {
    ActiveLayer,
    VisibleComposite,
}

pub(crate) fn op_fill_area(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    let target = paint_target_from_params(env, m, params)?;
    let doc = m.document();
    let width = i64::from(doc.sprite.canvas.width);
    let height = i64::from(doc.sprite.canvas.height);
    let start_x = req_i64(params, "x")?;
    let start_y = req_i64(params, "y")?;
    if start_x < 0 || start_y < 0 || start_x >= width || start_y >= height {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            format!("Fill start ({start_x}, {start_y}) is outside the canvas"),
        )
        .with_details(JsonValue::object([("x", start_x.into()), ("y", start_y.into())])));
    }
    let tolerance = int_to_u8(opt_i64(params, "tolerance")?.unwrap_or(0), "tolerance")?;
    let contiguous = bool_or(params, "contiguous", true)?;
    let connectivity = opt_i64(params, "connectivity")?.unwrap_or(4);
    if connectivity != 4 && connectivity != 8 {
        return Err(field_error("connectivity", "connectivity must be 4 or 8"));
    }
    let source = match opt_str(params, "source")?.unwrap_or("active_layer") {
        "active_layer" => FillSource::ActiveLayer,
        "visible_composite" => FillSource::VisibleComposite,
        other => {
            return Err(field_error(
                "source",
                format!("Unsupported fill source: {other:?}"),
            ));
        }
    };
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let start = (start_x as u32, start_y as u32);
    let format = target.format;
    // Snapshot of the target base pixels (used by the active_layer source).
    let target_snapshot = load_target(doc, &target.layer.id, &target.frame_id, target.frame_index)?;
    let composite_surface = match source {
        FillSource::VisibleComposite => Some(Compositor::render(
            doc,
            &RenderRequest::scene(target.frame_id.clone()),
        )?),
        FillSource::ActiveLayer => None,
    };
    let matches = |x: u32, y: u32| -> bool {
        match source {
            FillSource::ActiveLayer => {
                let px = base_canvas_pixel(&target_snapshot, x as i32, y as i32);
                let start_px = base_canvas_pixel(&target_snapshot, start_x as i32, start_y as i32);
                values_within_tolerance(format, start_px, px, tolerance)
            }
            FillSource::VisibleComposite => {
                let surface = composite_surface.as_ref().expect("composite exists");
                let start_rgba = surface
                    .get_pixel(start_x as u32, start_y as u32)
                    .unwrap_or(Rgba8::TRANSPARENT);
                let px_rgba = surface.get_pixel(x, y).unwrap_or(Rgba8::TRANSPARENT);
                rgba_within_tolerance(start_rgba, px_rgba, tolerance)
            }
        }
    };
    let mask = flood_fill_mask(
        doc.sprite.canvas.width,
        doc.sprite.canvas.height,
        start,
        &allowed,
        contiguous,
        connectivity as u8,
        &matches,
    );
    let runs = mask_runs(&mask);
    let spec = parse_paint_spec(env, m, &target, params)?;
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

pub(crate) fn op_erase_area(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    if let Some(mode) = opt_str(params, "mode")? {
        if mode != "clear" {
            return Err(CoreError::new(
                ErrorCode::UnsupportedParameter,
                format!("Erase mode {mode:?} is not supported in v1.0"),
            )
            .with_details(JsonValue::object([("field", "mode".into())])));
        }
    }
    let target = paint_target_from_params(env, m, params)?;
    let rect = if params.get("rect").is_some_and(|v| !v.is_null()) {
        parse_rect(params.get("rect").unwrap(), "rect")?
    } else if params.get("x").is_some()
        && params.get("y").is_some()
        && params.get("width").is_some()
        && params.get("height").is_some()
    {
        let x = as_i32(req_i64(params, "x")?, "x")?;
        let y = as_i32(req_i64(params, "y")?, "y")?;
        let w = req_i64(params, "width")?;
        let h = req_i64(params, "height")?;
        if w < 1 || h < 1 || w > i64::from(i32::MAX) || h > i64::from(i32::MAX) {
            return Err(field_error("rect", "width and height must be >= 1"));
        }
        Rect::new(x, y, w as u32, h as u32)
    } else {
        return Err(missing("rect"));
    };
    let opacity = int_to_u8(opt_i64(params, "opacity")?.unwrap_or(255), "opacity")?;
    if target.background && opacity != 255 {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Erasing the background layer requires opacity=255",
        )
        .with_details(JsonValue::object([("field", "opacity".into())])));
    }
    if target.format == PixelFormat::Indexed8 && opacity != 255 {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Erase opacity < 255 is not supported for indexed documents",
        )
        .with_details(JsonValue::object([("field", "opacity".into())])));
    }
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let clip_rect = IntRect::new(
        i64::from(rect.x),
        i64::from(rect.y),
        i64::from(rect.x) + i64::from(rect.width),
        i64::from(rect.y) + i64::from(rect.height),
    )
    .and_then(|r| r.intersection(&canvas));
    let Some(clip_rect) = clip_rect else {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
        ]));
    };
    let bg_value = if target.background {
        Some(context_background_pixel(&target, env)?)
    } else {
        None
    };
    let outcome = {
        let doc = m.document();
        let Some(mut editor) = CelCanvasEditor::new(doc, &target, Some(clip_rect))? else {
            return Ok(JsonValue::object([
                (
                    "changed",
                    PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
                ),
                ("no_change", true.into()),
                ("warnings", JsonValue::Array(Vec::new())),
            ]));
        };
        for y in clip_rect.y0..clip_rect.y1 {
            for x in clip_rect.x0..clip_rect.x1 {
                if !allowed.get(x as u32, y as u32) {
                    continue;
                }
                let current = editor.get(x as i32, y as i32);
                let new_value = match &bg_value {
                    Some(bg) => *bg,
                    None => pixora_core::tools::erase_value(
                        target.format,
                        current,
                        opacity,
                        target.transparent_index,
                    )?,
                };
                if new_value != current {
                    editor.assign(x as i32, y as i32, new_value);
                }
            }
        }
        finish_edit(env, m, &target, editor)?
    };
    Ok(JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}

/// Freehand eraser stroke: stamps a square/circle/pixel brush along a polyline,
/// clearing pixels (or filling the background color on a background layer).
///
/// API extension used by interactive eraser sessions; semantics of `opacity`
/// and background/indexed restrictions match `erase_area`.
pub(crate) fn op_erase_stroke(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let reject = ["corner_radius", "rotation", "gradient", "dither"];
    reject_unsupported_enums(params, &reject)?;
    if let Some(mode) = opt_str(params, "mode")? {
        if mode != "clear" {
            return Err(CoreError::new(
                ErrorCode::UnsupportedParameter,
                format!("Erase mode {mode:?} is not supported in v1.0"),
            )
            .with_details(JsonValue::object([("field", "mode".into())])));
        }
    }
    let target = paint_target_from_params(env, m, params)?;
    let points = parse_points_array(params, "points", 1, &env.policy)?;
    let brush = parse_brush(params, 1)?;
    let opacity = int_to_u8(opt_i64(params, "opacity")?.unwrap_or(255), "opacity")?;
    if target.background && opacity != 255 {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Erasing the background layer requires opacity=255",
        )
        .with_details(JsonValue::object([("field", "opacity".into())])));
    }
    if target.format == PixelFormat::Indexed8 && opacity != 255 {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Erase opacity < 255 is not supported for indexed documents",
        )
        .with_details(JsonValue::object([("field", "opacity".into())])));
    }
    let mut total_steps = 0i64;
    for pair in points.windows(2) {
        total_steps += (i64::from(pair[1].x) - i64::from(pair[0].x))
            .abs()
            .max((i64::from(pair[1].y) - i64::from(pair[0].y)).abs());
        if total_steps > MAX_LINE_STEPS {
            return Err(CoreError::limit_exceeded(
                "Erase stroke exceeds the maximum stroke length",
            ));
        }
    }
    let doc = m.document();
    let canvas = canvas_int_rect(doc);
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let allowed = allowed_mask(doc, clip_selection);
    let mut pixels: Vec<(i32, i32)> = Vec::new();
    if points.len() == 1 {
        pixels.extend(line_brush_points(&points, &brush, &canvas));
    } else {
        for pair in points.windows(2) {
            let segment = line_points(pair[0], pair[1]);
            pixels.extend(line_brush_points(&segment, &brush, &canvas));
        }
    }
    pixels.retain(|&(x, y)| allowed.get(x as u32, y as u32));
    let unchanged_json = |target: &PixelTarget| {
        JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
        ])
    };
    let Some((first_x, first_y)) = pixels.first().copied() else {
        return Ok(unchanged_json(&target));
    };
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (first_x, first_x, first_y, first_y);
    for &(x, y) in &pixels {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let clip_rect = IntRect {
        x0: i64::from(min_x),
        y0: i64::from(min_y),
        x1: i64::from(max_x) + 1,
        y1: i64::from(max_y) + 1,
    }
    .intersection(&canvas)
    .ok_or_else(|| CoreError::new(ErrorCode::OutOfBounds, "Erase stroke is outside the canvas"))?;
    let bg_value = if target.background {
        Some(context_background_pixel(&target, env)?)
    } else {
        None
    };
    let outcome = {
        let doc = m.document();
        let Some(mut editor) = CelCanvasEditor::new(doc, &target, Some(clip_rect))? else {
            return Ok(unchanged_json(&target));
        };
        for &(x, y) in &pixels {
            let current = editor.get(x, y);
            let new_value = match &bg_value {
                Some(bg) => *bg,
                None => pixora_core::tools::erase_value(
                    target.format,
                    current,
                    opacity,
                    target.transparent_index,
                )?,
            };
            if new_value != current {
                editor.assign(x, y, new_value);
            }
        }
        finish_edit(env, m, &target, editor)?
    };
    Ok(JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}

pub(crate) fn op_move_layer_content(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let layer_id = resolve_layer_id(doc, env, params)?;
    let layer = ensure_drawable_layer(doc, &layer_id)?;
    if layer.flags.background {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            "The background layer placement cannot be moved",
        )
        .with_details(JsonValue::object([("reason", "background_layer".into())])));
    }
    let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
    let dx_i64 = req_i64(params, "dx")?;
    let dy_i64 = req_i64(params, "dy")?;
    let dx = i32::try_from(dx_i64).map_err(|_| field_error("dx", "dx is out of range"))?;
    let dy = i32::try_from(dy_i64).map_err(|_| field_error("dy", "dy is out of range"))?;
    let target = load_target(doc, &layer_id, &frame_id, frame_index)?;
    let Some(cel) = target.cel.clone() else {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            format!("No cel exists for layer {layer_id} in frame {frame_id}"),
        )
        .with_details(JsonValue::object([("reason", "no_cel".into())])));
    };
    let new_x = cel
        .x
        .checked_add(dx)
        .ok_or_else(|| CoreError::limit_exceeded("Cel x placement overflows i32"))?;
    let new_y = cel
        .y
        .checked_add(dy)
        .ok_or_else(|| CoreError::limit_exceeded("Cel y placement overflows i32"))?;
    let canvas = canvas_int_rect(doc);
    let (w, h) = target
        .base_content
        .as_ref()
        .map(|c| (i64::from(c.width()), i64::from(c.height())))
        .unwrap_or((0, 0));
    let old_bounds = IntRect::new(
        i64::from(cel.x),
        i64::from(cel.y),
        i64::from(cel.x) + w,
        i64::from(cel.y) + h,
    )
    .and_then(|r| r.intersection(&canvas));
    let new_bounds = IntRect::new(
        i64::from(new_x),
        i64::from(new_y),
        i64::from(new_x) + w,
        i64::from(new_y) + h,
    )
    .and_then(|r| r.intersection(&canvas));
    let dirty = match (old_bounds, new_bounds) {
        (Some(a), Some(b)) => Some(a.union(&b).to_rect()),
        (Some(a), None) => Some(a.to_rect()),
        (None, Some(b)) => Some(b.to_rect()),
        (None, None) => None,
    };
    let no_change = dx == 0 && dy == 0;
    if !no_change {
        m.set_cel_placement(
            &layer_id,
            &frame_id,
            CelPlacement {
                x: new_x,
                y: new_y,
                opacity: cel.opacity,
                z_index: cel.z_index,
            },
        )?;
    }
    Ok(JsonValue::object([
        (
            "cel",
            JsonValue::object([
                ("layer_id", layer_id.as_str().to_string().into()),
                ("frame_id", frame_id.as_str().to_string().into()),
                ("content_id", cel.content_id.as_str().to_string().into()),
                ("x", (if no_change { cel.x } else { new_x }).into()),
                ("y", (if no_change { cel.y } else { new_y }).into()),
            ]),
        ),
        (
            "dirty_region",
            if no_change {
                JsonValue::Null
            } else {
                dirty.map_or(JsonValue::Null, |r| r.to_json())
            },
        ),
        ("no_change", no_change.into()),
    ]))
}

// ----------------------------------------------------------------------
// Read-only eyedropper
// ----------------------------------------------------------------------

pub(crate) fn op_sample_color(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let context_id = app.combine_context_id(params, options)?;
    let context = app.context_for(&options.principal, &doc_id, context_id.as_ref())?;
    let env = OpEnv {
        policy: Arc::clone(&app.policy),
        ids: Arc::clone(&app.ids),
        principal_kind: options.principal.kind,
        context: context.clone(),
        workspace_roots: app.workspace_roots.clone(),
    };
    // Composite reads the committed snapshot (no staging), as specified for sample_color.
    let (doc, revision, _) = app.read_view(&doc_id, None, &options.principal)?;
    let canvas_w = i64::from(doc.sprite.canvas.width);
    let canvas_h = i64::from(doc.sprite.canvas.height);
    let x = req_i64(params, "x")?;
    let y = req_i64(params, "y")?;
    if x < 0 || y < 0 || x >= canvas_w || y >= canvas_h {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            format!("Pixel ({x}, {y}) is outside the {canvas_w}x{canvas_h} canvas"),
        )
        .with_details(JsonValue::object([("x", x.into()), ("y", y.into())])));
    }
    let source = opt_str(params, "source")?.unwrap_or("composite");
    let (frame_id, _frame_index) = resolve_frame_in(doc, params, context.active_frame_id.as_ref(), true)?
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    match source {
        "composite" => {
            let surface = Compositor::render(doc, &RenderRequest::scene(frame_id.clone()))?;
            let rgba = surface
                .get_pixel(x as u32, y as u32)
                .unwrap_or(Rgba8::TRANSPARENT);
            let picked = JsonValue::object([
                (
                    "color",
                    JsonValue::object([("hex", rgba.to_hex().into()), ("rgba", rgba.to_json_components())]),
                ),
                ("format", "rgba8".into()),
                ("alpha", i64::from(rgba.a).into()),
                ("transparent", (rgba.a == 0).into()),
                ("source", "composite".into()),
                ("frame_id", frame_id.as_str().to_string().into()),
                ("pixel", JsonValue::object([("x", x.into()), ("y", y.into())])),
            ]);
            Ok(JsonValue::object([
                ("picked", picked),
                ("revision", revision.into()),
            ]))
        }
        "active_layer" => {
            let layer_id = resolve_layer_id(doc, &env, params)?;
            let layer = layer_from_id(doc, &layer_id)?;
            if layer.kind == pixora_core::model::LayerKind::Group {
                return Err(
                    CoreError::new(ErrorCode::Conflict, format!("Layer {layer_id} is a group"))
                        .with_details(JsonValue::object([("reason", "layer_is_group".into())])),
                );
            }
            let palette = doc.sprite.active_palette(&frame_id).cloned();
            let transparent_index = palette.as_ref().and_then(|p| p.transparent_index).unwrap_or(0);
            let empty = empty_pixel_for_format(doc.sprite.pixel_format(), transparent_index);
            let value = match doc.sprite.cel(&layer_id, &frame_id) {
                Some(cel) => match doc.contents.get(&cel.content_id) {
                    Some(content) => {
                        let lx = x - i64::from(cel.x);
                        let ly = y - i64::from(cel.y);
                        if lx >= 0
                            && ly >= 0
                            && lx < i64::from(content.width())
                            && ly < i64::from(content.height())
                        {
                            content.buffer().get_pixel(lx as u32, ly as u32).unwrap_or(empty)
                        } else {
                            empty
                        }
                    }
                    None => empty,
                },
                None => empty,
            };
            let mut rgba = value.to_rgba(palette.as_ref());
            let palette_index = match value {
                PixelValue::Indexed(index) => Some(index),
                _ => None,
            };
            if value.is_transparent(palette.as_ref()) {
                // Canonical transparent reporting for the picked pixel.
                if palette_index.is_none() {
                    rgba = Rgba8::TRANSPARENT;
                }
            }
            let mut color =
                JsonValue::object([("hex", rgba.to_hex().into()), ("rgba", rgba.to_json_components())]);
            if let Some(index) = palette_index {
                color.insert("palette_index", i64::from(index));
            }
            let picked = JsonValue::object([
                ("color", color),
                ("format", doc.sprite.pixel_format().as_str().into()),
                ("alpha", i64::from(rgba.a).into()),
                ("transparent", (rgba.a == 0).into()),
                ("source", "active_layer".into()),
                ("layer_id", layer_id.as_str().to_string().into()),
                ("frame_id", frame_id.as_str().to_string().into()),
                ("pixel", JsonValue::object([("x", x.into()), ("y", y.into())])),
            ]);
            Ok(JsonValue::object([
                ("picked", picked),
                ("revision", revision.into()),
            ]))
        }
        other => Err(field_error(
            "source",
            format!("Unsupported sample source: {other:?}"),
        )),
    }
}
