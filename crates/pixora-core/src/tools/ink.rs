//! Ink modes, brush footprints and pixel-level paint/erase formulas shared by
//! all drawing primitives and interactive tool sessions.

use crate::color::{composite_pixel, mul8, BlendMode, PixelFormat, PixelValue, Rgba8};
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// How a source pixel is combined with the destination pixel (v1.0 set).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ink {
    /// Source-over composition using the requested opacity.
    Normal,
    /// Replaces the destination pixel without blending.
    Copy,
}

impl Ink {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Ink::Normal => "normal",
            Ink::Copy => "copy",
        }
    }

    /// Parses `normal` or `copy`; other names are unsupported in v1.0.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "normal" => Ok(Ink::Normal),
            "copy" => Ok(Ink::Copy),
            other => Err(CoreError::new(
                ErrorCode::UnsupportedParameter,
                format!("Unsupported ink mode: {other:?}"),
            )
            .with_details(JsonValue::object([
                ("field", "ink".into()),
                ("value", other.into()),
                ("supported", JsonValue::array(["normal".into(), "copy".into()])),
            ]))),
        }
    }
}

/// Brush footprint shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BrushShape {
    /// Square footprint (`size × size`).
    #[default]
    Square,
    /// Discrete circle footprint.
    Circle,
    /// Single pixel regardless of `size`.
    Pixel,
}

impl BrushShape {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            BrushShape::Square => "square",
            BrushShape::Circle => "circle",
            BrushShape::Pixel => "pixel",
        }
    }

    /// Parses a brush shape name.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "square" => Ok(BrushShape::Square),
            "circle" => Ok(BrushShape::Circle),
            "pixel" => Ok(BrushShape::Pixel),
            other => Err(
                CoreError::invalid_argument(format!("Unknown brush shape: {other:?}")).with_details(
                    JsonValue::object([("field", "shape".into()), ("value", other.into())]),
                ),
            ),
        }
    }
}

/// Maximum supported brush side (v1.0 policy constant).
pub const MAX_BRUSH_SIZE: u32 = 64;

/// Brush parameters: square/circle/pixel footprint centered on the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brush {
    /// Footprint side in pixels (`1..=MAX_BRUSH_SIZE`).
    pub size: u32,
    /// Footprint shape.
    pub shape: BrushShape,
}

impl Default for Brush {
    fn default() -> Self {
        Self::pixel()
    }
}

impl Brush {
    /// Single-pixel brush.
    pub const fn pixel() -> Self {
        Self {
            size: 1,
            shape: BrushShape::Pixel,
        }
    }

    /// Square brush of the given size (`1..=MAX_BRUSH_SIZE`).
    pub fn square(size: u32) -> Self {
        Self {
            size,
            shape: BrushShape::Square,
        }
    }

    /// Circle brush of the given size (`1..=MAX_BRUSH_SIZE`).
    pub fn circle(size: u32) -> Self {
        Self {
            size,
            shape: BrushShape::Circle,
        }
    }

    /// Validates the brush size against the v1.0 limit.
    pub fn validate(&self) -> CoreResult<()> {
        if self.size == 0 || self.size > MAX_BRUSH_SIZE {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("Brush size must be in 1..={MAX_BRUSH_SIZE}, got {}", self.size),
            )
            .with_details(JsonValue::object([
                ("field", "width".into()),
                ("value", u64::from(self.size).into()),
                ("min", 1i64.into()),
                ("max", u64::from(MAX_BRUSH_SIZE).into()),
            ])));
        }
        Ok(())
    }

    /// Footprint offsets relative to the brush center.
    ///
    /// For `size = 1` the result is `[(0, 0)]`. Square brushes cover
    /// `[-left, right]` on both axes where `left = (size - 1) / 2`. Circle
    /// brushes keep offsets whose doubled distance from the center is at most
    /// `(size - 1)^2 + 1`, which yields 2×2 for size 2, a plus for size 3, etc.
    pub fn stamp_offsets(&self) -> Vec<(i32, i32)> {
        if self.shape == BrushShape::Pixel || self.size <= 1 {
            return vec![(0, 0)];
        }
        let size = self.size.min(MAX_BRUSH_SIZE) as i32;
        let left = (size - 1) / 2;
        let mut offsets = Vec::new();
        let threshold = (size - 1) * (size - 1) + 1;
        for dy in -left..=(size - 1 - left) {
            for dx in -left..=(size - 1 - left) {
                let keep = match self.shape {
                    BrushShape::Square | BrushShape::Pixel => true,
                    BrushShape::Circle => {
                        let dx2 = 2 * (dx + left) - (size - 1);
                        let dy2 = 2 * (dy + left) - (size - 1);
                        dx2 * dx2 + dy2 * dy2 <= threshold
                    }
                };
                if keep {
                    offsets.push((dx, dy));
                }
            }
        }
        offsets
    }
}

/// Applies paint (ink + opacity) to one destination pixel.
///
/// Returns the resulting pixel value and whether the operation used an
/// approximation (`INDEXED_OPACITY_APPROXIMATED` for indexed documents with
/// `opacity < 255`). Source values are expected to already be in the document
/// pixel format and (for background layers) already opaque.
pub fn paint_value(
    format: PixelFormat,
    dst: PixelValue,
    src: PixelValue,
    ink: Ink,
    opacity: u8,
) -> (PixelValue, bool) {
    match format {
        PixelFormat::Rgba8 => {
            let (dst_rgba, src_rgba) = match (dst, src) {
                (PixelValue::Rgba(d), PixelValue::Rgba(s)) => (d, s),
                _ => return (dst, false),
            };
            let out = match ink {
                Ink::Normal => composite_pixel(BlendMode::Normal, dst_rgba, src_rgba, opacity),
                Ink::Copy => src_rgba.with_alpha(mul8(src_rgba.a, opacity)),
            };
            (PixelValue::Rgba(out), false)
        }
        PixelFormat::Gray8a => {
            let (dv, da, sv, sa) = match (dst, src) {
                (PixelValue::GrayA(dv, da), PixelValue::GrayA(sv, sa)) => (dv, da, sv, sa),
                _ => return (dst, false),
            };
            let effective = mul8(sa, opacity);
            match ink {
                Ink::Copy => (PixelValue::GrayA(sv, effective), false),
                Ink::Normal => {
                    if effective == 0 {
                        return (dst, false);
                    }
                    let inv = 255 - effective;
                    let out_a = effective.saturating_add(mul8(da, inv));
                    if out_a == 0 {
                        return (PixelValue::GrayA(0, 0), false);
                    }
                    let numerator = u32::from(sv) * u32::from(effective) * 255
                        + u32::from(dv) * u32::from(da) * u32::from(inv);
                    let denominator = u32::from(out_a) * 255;
                    let out_v = ((numerator + denominator / 2) / denominator).min(255) as u8;
                    (PixelValue::GrayA(out_v, out_a), false)
                }
            }
        }
        PixelFormat::Indexed8 => {
            let src_index = match src {
                PixelValue::Indexed(index) => index,
                _ => return (dst, false),
            };
            (PixelValue::Indexed(src_index), opacity < 255)
        }
    }
}

/// Applies an erase operation (opacity `1..=255`) to one destination pixel.
///
/// `transparent_index` is used for indexed documents. Indexed erase with
/// `opacity < 255` is rejected with `UNSUPPORTED_PARAMETER`. Background layers
/// must not use this helper (they are filled with the context background
/// colour instead).
pub fn erase_value(
    format: PixelFormat,
    dst: PixelValue,
    opacity: u8,
    transparent_index: u8,
) -> CoreResult<PixelValue> {
    if opacity == 0 {
        return Ok(dst);
    }
    match format {
        PixelFormat::Rgba8 => {
            let PixelValue::Rgba(color) = dst else {
                return Ok(dst);
            };
            if opacity == 255 {
                return Ok(PixelValue::Rgba(Rgba8::TRANSPARENT));
            }
            let keep = 255 - opacity;
            let new_alpha = mul8(color.a, keep);
            Ok(PixelValue::Rgba(Rgba8::new(color.r, color.g, color.b, new_alpha)))
        }
        PixelFormat::Gray8a => {
            let PixelValue::GrayA(v, a) = dst else {
                return Ok(dst);
            };
            if opacity == 255 {
                return Ok(PixelValue::GrayA(0, 0));
            }
            Ok(PixelValue::GrayA(v, mul8(a, 255 - opacity)))
        }
        PixelFormat::Indexed8 => {
            if opacity != 255 {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedParameter,
                    "Erase opacity < 255 is not supported for indexed documents",
                )
                .with_details(JsonValue::object([("field", "opacity".into())])));
            }
            Ok(PixelValue::Indexed(transparent_index))
        }
    }
}

/// Tolerance comparison for flood fill / colour-range tools.
///
/// * RGBA8: per-channel `|ΔR|,|ΔG|,|ΔB|,|ΔA| <= tolerance`.
/// * Gray8A: `|ΔV|,|ΔA| <= tolerance`.
/// * Indexed8: `|Δindex| <= tolerance`.
pub fn values_within_tolerance(format: PixelFormat, a: PixelValue, b: PixelValue, tolerance: u8) -> bool {
    let t = u16::from(tolerance);
    let close = |x: u8, y: u8| u16::from(x.abs_diff(y)) <= t;
    match (format, a, b) {
        (PixelFormat::Rgba8, PixelValue::Rgba(x), PixelValue::Rgba(y)) => {
            close(x.r, y.r) && close(x.g, y.g) && close(x.b, y.b) && close(x.a, y.a)
        }
        (PixelFormat::Gray8a, PixelValue::GrayA(xv, xa), PixelValue::GrayA(yv, ya)) => {
            close(xv, yv) && close(xa, ya)
        }
        (PixelFormat::Indexed8, PixelValue::Indexed(x), PixelValue::Indexed(y)) => close(x, y),
        _ => false,
    }
}

/// RGBA tolerance comparison used when the fill source is the visible composite.
pub fn rgba_within_tolerance(a: Rgba8, b: Rgba8, tolerance: u8) -> bool {
    values_within_tolerance(
        PixelFormat::Rgba8,
        PixelValue::Rgba(a),
        PixelValue::Rgba(b),
        tolerance,
    )
}
