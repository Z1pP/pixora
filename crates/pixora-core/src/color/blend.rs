//! Blend modes and canonical CPU reference compositing formulas.
//!
//! Formulas are deterministic, integer-first (with a documented integer
//! approximation for HSL modes) and follow `10_COLOR_MANAGEMENT.md` §4 and
//! ADR-0001. They are the reference for every later rendering/export path.

use std::fmt;
use std::str::FromStr;

use crate::util::{CoreError, JsonValue, ToJson};

use super::math::{clamp8, div_round_u32, isqrt_u32, mul8};
use super::rgba::Rgba8;

/// The 19 blend modes supported by Pixora 1.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BlendMode {
    /// Source replaces backdrop.
    Normal,
    /// `Cb * Cs`
    Multiply,
    /// `1 - (1 - Cb) * (1 - Cs)`
    Screen,
    /// `HardLight(Cs, Cb)`
    Overlay,
    /// `min(Cb, Cs)`
    Darken,
    /// `max(Cb, Cs)`
    Lighten,
    /// Dodge toward white.
    ColorDodge,
    /// Burn toward black.
    ColorBurn,
    /// `Overlay(Cs, Cb)`.
    HardLight,
    /// W3C soft light.
    SoftLight,
    /// `|Cb - Cs|`
    Difference,
    /// `Cb + Cs - 2*Cb*Cs`
    Exclusion,
    /// Hue of source, saturation/luminosity of backdrop.
    Hue,
    /// Saturation of source, hue/luminosity of backdrop.
    Saturation,
    /// Hue and saturation of source, luminosity of backdrop.
    Color,
    /// Luminosity of source, hue/saturation of backdrop.
    Luminosity,
    /// `min(1, Cb + Cs)`
    Addition,
    /// `max(0, Cb - Cs)`
    Subtract,
    /// `Cb / Cs` (white when source is zero).
    Divide,
}

impl BlendMode {
    /// All blend modes in catalog order.
    pub const ALL: [BlendMode; 19] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Addition,
        BlendMode::Subtract,
        BlendMode::Divide,
    ];

    /// Wire name (`snake_case`, as used by API/MCP/schema).
    pub const fn as_str(self) -> &'static str {
        match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::ColorDodge => "color_dodge",
            BlendMode::ColorBurn => "color_burn",
            BlendMode::HardLight => "hard_light",
            BlendMode::SoftLight => "soft_light",
            BlendMode::Difference => "difference",
            BlendMode::Exclusion => "exclusion",
            BlendMode::Hue => "hue",
            BlendMode::Saturation => "saturation",
            BlendMode::Color => "color",
            BlendMode::Luminosity => "luminosity",
            BlendMode::Addition => "addition",
            BlendMode::Subtract => "subtract",
            BlendMode::Divide => "divide",
        }
    }

    /// Returns `true` for modes that operate on each RGB channel independently.
    pub const fn is_separable(self) -> bool {
        !matches!(
            self,
            BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity
        )
    }

    /// Parses a wire name; unknown names yield `INVALID_ARGUMENT`.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        BlendMode::ALL
            .iter()
            .copied()
            .find(|mode| mode.as_str() == input)
            .ok_or_else(|| {
                CoreError::invalid_argument(format!("Unknown blend mode: {input:?}")).with_details(
                    JsonValue::object([("field", "blend_mode".into()), ("value", input.into())]),
                )
            })
    }
}

impl fmt::Display for BlendMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BlendMode {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl ToJson for BlendMode {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

fn screen_channel(cb: u8, cs: u8) -> u8 {
    255 - mul8(255 - cb, 255 - cs)
}

fn hard_light_channel(cb: u8, cs: u8) -> u8 {
    if cs < 128 {
        mul8(cb, cs * 2)
    } else {
        // 2*Cs - 1 in 8-bit space (avoid u8 overflow at Cs = 255).
        let scaled = ((u16::from(cs) * 2 - 255).min(255)) as u8;
        screen_channel(cb, scaled)
    }
}

fn overlay_channel(cb: u8, cs: u8) -> u8 {
    hard_light_channel(cs, cb)
}

fn color_dodge_channel(cb: u8, cs: u8) -> u8 {
    if cs == 0 {
        0
    } else if cb == 255 {
        255
    } else {
        div_round_u32(u32::from(cb) * 255, u32::from(cs)).min(255) as u8
    }
}

fn color_burn_channel(cb: u8, cs: u8) -> u8 {
    if cs == 255 {
        255
    } else if cb == 0 {
        0
    } else {
        let term = div_round_u32(u32::from(255 - cb) * 255, u32::from(255 - cs)).min(255) as u8;
        255 - term
    }
}

fn soft_light_channel(cb: u8, cs: u8) -> u8 {
    if cs < 128 {
        // Cb - (1 - 2*Cs) * Cb * (1 - Cb)
        let factor = u32::from(255 - 2 * cs); // 1..=255
        let cb32 = u32::from(cb);
        let term = (factor * cb32 * (255 - cb32) + 32_512) / 65_025;
        cb32.saturating_sub(term) as u8
    } else {
        // Cb + (2*Cs - 1) * (D(Cb) - Cb)
        let cb_i = i64::from(cb);
        let d = if cb <= 63 {
            // D(x) = ((16x - 12)x + 4)x
            let num = cb_i * (16 * cb_i * cb_i - 12 * cb_i * 255 + 4 * 255 * 255);
            (num + 32_512) / 65_025
        } else {
            // 255 * sqrt(cb / 255) = sqrt(cb * 255), rounded to nearest
            let n = u32::from(cb) * 255;
            let r = isqrt_u32(n);
            let next = r + 1;
            if next * next - n < n - r * r {
                i64::from(next)
            } else {
                i64::from(r)
            }
        };
        let factor = 2 * i64::from(cs) - 255; // 1..=255
        let delta = factor * (d - cb_i);
        let term = if delta >= 0 {
            (delta + 127) / 255
        } else {
            (delta - 127) / 255
        };
        clamp8((cb_i + term) as i32)
    }
}

fn exclusion_channel(cb: u8, cs: u8) -> u8 {
    // Cb + Cs - (2*Cb*Cs + 127)/255, clamped once at the end.
    let sub = div_round_u32(2 * u32::from(cb) * u32::from(cs), 255) as i32;
    clamp8(i32::from(cb) + i32::from(cs) - sub)
}

fn divide_channel(cb: u8, cs: u8) -> u8 {
    if cs == 0 {
        255
    } else {
        div_round_u32(u32::from(cb) * 255, u32::from(cs)).min(255) as u8
    }
}

fn blend_separable_channel(mode: BlendMode, cb: u8, cs: u8) -> u8 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => mul8(cb, cs),
        BlendMode::Screen => screen_channel(cb, cs),
        BlendMode::Overlay => overlay_channel(cb, cs),
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::ColorDodge => color_dodge_channel(cb, cs),
        BlendMode::ColorBurn => color_burn_channel(cb, cs),
        BlendMode::HardLight => hard_light_channel(cb, cs),
        BlendMode::SoftLight => soft_light_channel(cb, cs),
        BlendMode::Difference => cb.abs_diff(cs),
        BlendMode::Exclusion => exclusion_channel(cb, cs),
        BlendMode::Addition => cb.saturating_add(cs),
        BlendMode::Subtract => cb.saturating_sub(cs),
        BlendMode::Divide => divide_channel(cb, cs),
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => {
            unreachable!("non-separable blend mode passed to separable channel kernel")
        }
    }
}

const LUMA_W: [i64; 3] = [77, 150, 29];

fn lum_rgb(c: [i64; 3]) -> i64 {
    // Arithmetic shift floors; weights sum to 256.
    (LUMA_W[0] * c[0] + LUMA_W[1] * c[1] + LUMA_W[2] * c[2] + 128) >> 8
}

fn div_round_signed(num: i64, den: i64) -> i64 {
    debug_assert!(den != 0);
    if num >= 0 {
        (num + den / 2) / den
    } else {
        (num - den / 2) / den
    }
}

fn clip_color(c: [i64; 3]) -> [i64; 3] {
    let l = lum_rgb(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0 {
        let den = l - n;
        if den > 0 {
            for v in &mut out {
                *v = l + div_round_signed((*v - l) * l, den);
            }
        } else {
            out = [l.clamp(0, 255); 3];
        }
    }
    if x > 255 {
        let den = x - l;
        if den > 0 {
            for v in &mut out {
                *v = l + div_round_signed((*v - l) * (255 - l), den);
            }
        } else {
            out = [l.clamp(0, 255); 3];
        }
    }
    [out[0].clamp(0, 255), out[1].clamp(0, 255), out[2].clamp(0, 255)]
}

fn set_lum(c: [i64; 3], l: i64) -> [i64; 3] {
    let d = l - lum_rgb(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat_rgb(c: [i64; 3]) -> i64 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [i64; 3], s: i64) -> [i64; 3] {
    let mut order = [0usize, 1, 2];
    order.sort_by_key(|&i| (c[i], i));
    let (imin, imid, imax) = (order[0], order[1], order[2]);
    let mut out = [0i64; 3];
    if c[imax] > c[imin] {
        let den = c[imax] - c[imin];
        out[imax] = s;
        out[imin] = 0;
        out[imid] = div_round_signed((c[imid] - c[imin]) * s, den);
    }
    out
}

fn blend_hsl(mode: BlendMode, backdrop: [u8; 3], source: [u8; 3]) -> [u8; 3] {
    let b = [
        i64::from(backdrop[0]),
        i64::from(backdrop[1]),
        i64::from(backdrop[2]),
    ];
    let s = [i64::from(source[0]), i64::from(source[1]), i64::from(source[2])];
    let result = match mode {
        BlendMode::Hue => set_lum(set_sat(s, sat_rgb(b)), lum_rgb(b)),
        BlendMode::Saturation => set_lum(set_sat(b, sat_rgb(s)), lum_rgb(b)),
        BlendMode::Color => set_lum(s, lum_rgb(b)),
        BlendMode::Luminosity => set_lum(b, lum_rgb(s)),
        _ => unreachable!("separable blend mode passed to HSL kernel"),
    };
    [
        clamp8(result[0] as i32),
        clamp8(result[1] as i32),
        clamp8(result[2] as i32),
    ]
}

/// Applies the blend function `B(Cb, Cs)` to opaque RGB colors.
///
/// This does not perform alpha compositing; use [`composite_pixel`] for that.
pub fn blend_rgb(mode: BlendMode, backdrop: [u8; 3], source: [u8; 3]) -> [u8; 3] {
    if mode.is_separable() {
        [
            blend_separable_channel(mode, backdrop[0], source[0]),
            blend_separable_channel(mode, backdrop[1], source[1]),
            blend_separable_channel(mode, backdrop[2], source[2]),
        ]
    } else {
        blend_hsl(mode, backdrop, source)
    }
}

/// Canonical W3C-style source-over + blend compositing for straight-alpha RGBA8.
///
/// `opacity` multiplies the source alpha with [`mul8`] before compositing.
/// Integer arithmetic uses the Q8 formulas from `10_COLOR_MANAGEMENT.md` §4.3:
///
/// ```text
/// as = mul8(source.a, opacity); ab = backdrop.a
/// ao = (as*255 + ab*(255-as) + 127) / 255
/// wS = as*(255-ab); wB = as*ab; wD = (255-as)*ab; W = wS+wB+wD
/// Cout = (Cs*wS + B*wB + Cb*wD + W/2) / W   (0 when W == 0)
/// ```
pub fn composite_pixel(mode: BlendMode, backdrop: Rgba8, source: Rgba8, opacity: u8) -> Rgba8 {
    let as_ = mul8(source.a, opacity) as u64;
    let ab = backdrop.a as u64;
    let ao = (as_ * 255 + ab * (255 - as_) + 127) / 255;
    let w_s = as_ * (255 - ab);
    let w_b = as_ * ab;
    let w_d = (255 - as_) * ab;
    let w = w_s + w_b + w_d;
    if w == 0 {
        return Rgba8::new(0, 0, 0, ao as u8);
    }
    let blended = blend_rgb(
        mode,
        [backdrop.r, backdrop.g, backdrop.b],
        [source.r, source.g, source.b],
    );
    let channel = |cs: u8, b: u8, cb: u8| -> u8 {
        let num = u64::from(cs) * w_s + u64::from(b) * w_b + u64::from(cb) * w_d + w / 2;
        (num / w).min(255) as u8
    };
    Rgba8::new(
        channel(source.r, blended[0], backdrop.r),
        channel(source.g, blended[1], backdrop.g),
        channel(source.b, blended[2], backdrop.b),
        ao as u8,
    )
}

/// Effective opacity of a cel: `mul8(cel.opacity, layer.opacity)`.
#[inline]
pub fn effective_opacity(cel_opacity: u8, layer_opacity: u8) -> u8 {
    mul8(cel_opacity, layer_opacity)
}

/// Onion-skin tint used by `red_blue_tint`: previous frames are tinted red
/// (`G/2`, `B/2`), next frames are tinted blue (`R/2`, `G/2`).
pub fn onion_tint(rgba: Rgba8, previous: bool) -> Rgba8 {
    if previous {
        Rgba8::new(rgba.r, rgba.g / 2, rgba.b / 2, rgba.a)
    } else {
        Rgba8::new(rgba.r / 2, rgba.g / 2, rgba.b, rgba.a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ErrorCode;

    fn rgb(r: u8, g: u8, b: u8) -> [u8; 3] {
        [r, g, b]
    }

    #[test]
    fn blend_mode_catalog_and_parsing() {
        assert_eq!(BlendMode::ALL.len(), 19);
        let mut names = std::collections::BTreeSet::new();
        for mode in BlendMode::ALL {
            let s = mode.as_str();
            assert!(names.insert(s), "duplicate mode {s}");
            assert_eq!(BlendMode::parse(s).unwrap(), mode);
            assert_eq!(s.parse::<BlendMode>().unwrap(), mode);
            assert_eq!(mode.to_string(), s);
            assert_eq!(mode.to_json(), JsonValue::String(s.into()));
        }
        assert_eq!(BlendMode::ALL.iter().filter(|m| !m.is_separable()).count(), 4);
        let err = BlendMode::parse("vivid_light").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn separable_modes_reference_vectors() {
        let cb = 100u8;
        let cs = 200u8;
        assert_eq!(
            blend_rgb(BlendMode::Normal, rgb(100, 100, 100), rgb(200, 200, 200)),
            rgb(200, 200, 200)
        );
        assert_eq!(
            blend_rgb(BlendMode::Multiply, rgb(cb, 0, 255), rgb(cs, 255, 0)),
            rgb(78, 0, 0)
        );
        assert_eq!(
            blend_rgb(BlendMode::Screen, rgb(cb, 0, 255), rgb(cs, 255, 0)),
            rgb(222, 255, 255)
        );
        assert_eq!(
            blend_rgb(BlendMode::Darken, rgb(100, 200, 10), rgb(150, 50, 255)),
            rgb(100, 50, 10)
        );
        assert_eq!(
            blend_rgb(BlendMode::Lighten, rgb(100, 200, 10), rgb(150, 50, 255)),
            rgb(150, 200, 255)
        );
        assert_eq!(
            blend_rgb(BlendMode::ColorDodge, rgb(100, 255, 0), rgb(200, 0, 0)),
            rgb(128, 0, 0)
        );
        assert_eq!(
            blend_rgb(BlendMode::ColorBurn, rgb(100, 0, 255), rgb(200, 0, 255)),
            rgb(0, 0, 255)
        );
        assert_eq!(
            blend_rgb(BlendMode::Difference, rgb(100, 10, 255), rgb(200, 50, 0)),
            rgb(100, 40, 255)
        );
        assert_eq!(
            blend_rgb(BlendMode::Addition, rgb(200, 100, 0), rgb(100, 100, 0)),
            rgb(255, 200, 0)
        );
        assert_eq!(
            blend_rgb(BlendMode::Subtract, rgb(200, 100, 50), rgb(100, 150, 60)),
            rgb(100, 0, 0)
        );
        assert_eq!(
            blend_rgb(BlendMode::Divide, rgb(100, 200, 10), rgb(200, 100, 0)),
            rgb(128, 255, 255)
        );
        assert_eq!(
            blend_rgb(BlendMode::Multiply, rgb(255, 255, 255), rgb(0, 128, 255)),
            rgb(0, 128, 255)
        );
    }

    #[test]
    fn overlay_hardlight_and_exclusion_vectors() {
        // Overlay: cb < 128 doubles source contribution; cb >= 128 screens.
        assert_eq!(
            blend_rgb(BlendMode::Overlay, rgb(64, 192, 0), rgb(255, 64, 128)),
            rgb(128, 161, 0)
        );
        // Hard light: threshold on source.
        assert_eq!(
            blend_rgb(BlendMode::HardLight, rgb(64, 192, 0), rgb(255, 64, 128)),
            rgb(255, 96, 1)
        );
        // Exclusion: cb + cs - (2*cb*cs + 127)/255.
        assert_eq!(
            blend_rgb(BlendMode::Exclusion, rgb(0, 255, 128), rgb(255, 255, 128)),
            rgb(255, 0, 127)
        );
        assert_eq!(
            blend_rgb(BlendMode::Exclusion, rgb(128, 0, 255), rgb(128, 255, 0)),
            rgb(127, 255, 255)
        );
    }

    #[test]
    fn soft_light_edges_and_monotonicity() {
        for cs in 0..=255u8 {
            assert_eq!(
                blend_rgb(BlendMode::SoftLight, rgb(0, 0, 0), rgb(cs, cs, cs)),
                rgb(0, 0, 0)
            );
            assert_eq!(
                blend_rgb(BlendMode::SoftLight, rgb(255, 255, 255), rgb(cs, cs, cs)),
                rgb(255, 255, 255)
            );
            // Cs = 128 is just above 0.5, Cs = 127 just below; both stay close to Cb.
            let near = blend_rgb(BlendMode::SoftLight, rgb(100, 128, 220), rgb(127, 128, 128));
            for (out, cb) in near.iter().zip([100u8, 128, 220]) {
                assert!(out.abs_diff(cb) <= 2, "soft light cs=128 moved {cb} to {out}");
            }
        }
        // Known values from the integer formula.
        assert_eq!(
            blend_rgb(BlendMode::SoftLight, rgb(128, 100, 200), rgb(0, 0, 0)),
            rgb(64, 39, 157)
        );
        assert_eq!(
            blend_rgb(BlendMode::SoftLight, rgb(64, 128, 192), rgb(255, 255, 255)),
            rgb(128, 181, 221)
        );
    }

    #[test]
    fn hsl_modes_sanity_and_identity() {
        // Luminosity and color with identical source/backdrop are identity.
        for c in [
            rgb(10, 20, 30),
            rgb(200, 100, 50),
            rgb(128, 128, 128),
            rgb(0, 255, 0),
            rgb(255, 0, 255),
        ] {
            assert_eq!(blend_rgb(BlendMode::Luminosity, c, c), c, "luminosity {c:?}");
            assert_eq!(blend_rgb(BlendMode::Color, c, c), c, "color {c:?}");
        }
        // Gray source carries no hue/saturation: hue and saturation yield a gray of backdrop luminosity.
        let gray = rgb(128, 128, 128);
        for cb in [rgb(200, 100, 50), rgb(10, 250, 90)] {
            let hue = blend_rgb(BlendMode::Hue, cb, gray);
            let sat = blend_rgb(BlendMode::Saturation, cb, gray);
            assert_eq!(hue[0], hue[1]);
            assert_eq!(hue[1], hue[2]);
            assert_eq!(sat[0], sat[1]);
            assert_eq!(sat[1], sat[2]);
            let l = lum_rgb([i64::from(cb[0]), i64::from(cb[1]), i64::from(cb[2])]) as u8;
            assert_eq!(hue, rgb(l, l, l));
            assert_eq!(sat, rgb(l, l, l));
        }
        // Fully saturated source with mid-gray backdrop: color mode produces the backdrop luminosity.
        let colored = blend_rgb(BlendMode::Color, gray, rgb(255, 0, 0));
        assert!(colored[0] > colored[1] && colored[0] > colored[2]);
        assert_eq!(
            lum_rgb([
                i64::from(colored[0]),
                i64::from(colored[1]),
                i64::from(colored[2])
            ]),
            128
        );
        // Outputs are always valid 0..=255 numbers (no panic/wrap for extreme inputs).
        for cb in [rgb(0, 0, 0), rgb(255, 255, 255), rgb(255, 0, 0), rgb(0, 255, 0)] {
            for cs in [
                rgb(0, 0, 0),
                rgb(255, 255, 255),
                rgb(0, 0, 255),
                rgb(120, 200, 40),
            ] {
                for mode in [
                    BlendMode::Hue,
                    BlendMode::Saturation,
                    BlendMode::Color,
                    BlendMode::Luminosity,
                ] {
                    let _ = blend_rgb(mode, cb, cs);
                }
            }
        }
    }

    #[test]
    fn composite_pixel_alpha_rules() {
        let b = Rgba8::new(100, 150, 200, 255);
        let s = Rgba8::new(10, 20, 30, 255);
        // Opaque source fully covers opaque backdrop.
        assert_eq!(composite_pixel(BlendMode::Normal, b, s, 255), s);
        // Zero source alpha leaves backdrop unchanged.
        let transparent = Rgba8::new(10, 20, 30, 0);
        assert_eq!(composite_pixel(BlendMode::Normal, b, transparent, 255), b);
        assert_eq!(composite_pixel(BlendMode::Multiply, b, s, 0), b);
        // Zero opacity behaves like zero alpha.
        assert_eq!(composite_pixel(BlendMode::Normal, b, s, 0), b);
        // Both transparent → transparent black.
        assert_eq!(
            composite_pixel(BlendMode::Normal, Rgba8::TRANSPARENT, Rgba8::TRANSPARENT, 255),
            Rgba8::TRANSPARENT
        );
        // Transparent backdrop + semi-transparent source keeps source RGB and alpha.
        let half = Rgba8::new(200, 100, 50, 128);
        let out = composite_pixel(BlendMode::Multiply, Rgba8::TRANSPARENT, half, 255);
        assert_eq!(out, Rgba8::new(200, 100, 50, 128));
        // Opacity 128 on opaque source over transparent backdrop halves alpha.
        let out = composite_pixel(BlendMode::Normal, Rgba8::TRANSPARENT, s, 128);
        assert_eq!(out, Rgba8::new(10, 20, 30, 128));
        // Multiply over opaque backdrop.
        assert_eq!(
            composite_pixel(BlendMode::Multiply, b, s, 255),
            Rgba8::new(mul8(100, 10), mul8(150, 20), mul8(200, 30), 255)
        );
    }

    #[test]
    fn composite_pixel_matches_reference_formula_for_partial_alpha() {
        // Independently computed reference for Normal: source-over with straight alpha.
        let cases = [
            (Rgba8::new(200, 100, 50, 128), Rgba8::new(0, 200, 255, 128)),
            (Rgba8::new(10, 20, 30, 1), Rgba8::new(200, 210, 220, 254)),
            (Rgba8::new(255, 255, 255, 64), Rgba8::new(0, 0, 0, 200)),
        ];
        for (b, s) in cases {
            let as_ = u64::from(s.a);
            let ab = u64::from(b.a);
            let ao = ((as_ * 255 + ab * (255 - as_) + 127) / 255) as u8;
            let w_s = as_ * (255 - ab);
            let w_b = as_ * ab;
            let w_d = (255 - as_) * ab;
            let w = w_s + w_b + w_d;
            let ch = |cs: u8, cb: u8| -> u8 {
                let num = u64::from(cs) * w_s + u64::from(cs) * w_b + u64::from(cb) * w_d + w / 2;
                (num / w) as u8
            };
            let expected = Rgba8::new(ch(s.r, b.r), ch(s.g, b.g), ch(s.b, b.b), ao);
            assert_eq!(composite_pixel(BlendMode::Normal, b, s, 255), expected);
        }
    }

    #[test]
    fn opacity_and_onion_helpers() {
        assert_eq!(effective_opacity(200, 128), mul8(200, 128));
        assert_eq!(effective_opacity(255, 255), 255);
        assert_eq!(
            onion_tint(Rgba8::new(200, 100, 50, 180), true),
            Rgba8::new(200, 50, 25, 180)
        );
        assert_eq!(
            onion_tint(Rgba8::new(200, 100, 50, 180), false),
            Rgba8::new(100, 50, 50, 180)
        );
    }

    #[test]
    fn blend_golden_table_all_19_modes() {
        // Fixed golden vectors for backdrop (64,128,192) and source (192,96,32).
        let backdrop = rgb(64, 128, 192);
        let source = rgb(192, 96, 32);
        let expected = [
            (BlendMode::Normal, [192, 96, 32]),
            (BlendMode::Multiply, [48, 48, 24]),
            (BlendMode::Screen, [208, 176, 200]),
            (BlendMode::Overlay, [96, 97, 145]),
            (BlendMode::Darken, [64, 96, 32]),
            (BlendMode::Lighten, [192, 128, 192]),
            (BlendMode::ColorDodge, [85, 255, 255]),
            (BlendMode::ColorBurn, [0, 51, 183]),
            (BlendMode::HardLight, [161, 96, 48]),
            (BlendMode::SoftLight, [96, 112, 156]),
            (BlendMode::Difference, [128, 32, 160]),
            (BlendMode::Exclusion, [160, 128, 176]),
            (BlendMode::Hue, [176, 99, 48]),
            (BlendMode::Saturation, [51, 131, 211]),
            (BlendMode::Color, [190, 94, 30]),
            (BlendMode::Luminosity, [66, 130, 194]),
            (BlendMode::Addition, [255, 224, 224]),
            (BlendMode::Subtract, [0, 32, 160]),
            (BlendMode::Divide, [85, 255, 255]),
        ];
        assert_eq!(expected.len(), 19);
        for (mode, output) in expected {
            assert_eq!(
                blend_rgb(mode, backdrop, source),
                output,
                "golden vector mismatch for {}",
                mode.as_str()
            );
        }
    }

    #[test]
    fn soft_light_boundary_golden_cases() {
        // Covers Cs=0, the polynomial/sqrt branches and cb=63/64 boundary.
        let cases = [
            (0u8, 0u8, 0u8),
            (63, 127, 63),
            (64, 128, 64),
            (128, 200, 158),
            (255, 0, 255),
            (255, 255, 255),
        ];
        for (cb, cs, expected) in cases {
            let out = blend_rgb(BlendMode::SoftLight, [cb, cb, cb], [cs, cs, cs]);
            assert_eq!(out, [expected, expected, expected], "soft_light({cb}, {cs})");
        }
        // For a fixed source value, soft light is non-decreasing in the backdrop channel.
        for cs in [0u8, 32, 63, 64, 127, 128, 200, 255] {
            let mut previous = 0u8;
            for cb in 0..=255u8 {
                let out = blend_rgb(BlendMode::SoftLight, [cb, cb, cb], [cs, cs, cs])[0];
                assert!(out >= previous, "soft_light not monotonic at cb={cb} cs={cs}");
                previous = out;
            }
        }
    }

    #[test]
    fn symmetric_separable_modes_and_asymmetric_overlay() {
        let samples = [
            rgb(0, 0, 0),
            rgb(1, 127, 128),
            rgb(254, 64, 200),
            rgb(255, 255, 255),
            rgb(64, 128, 192),
        ];
        for mode in [
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Darken,
            BlendMode::Lighten,
            BlendMode::Difference,
            BlendMode::Exclusion,
            BlendMode::Addition,
        ] {
            for a in samples {
                for b in samples {
                    assert_eq!(
                        blend_rgb(mode, a, b),
                        blend_rgb(mode, b, a),
                        "{} should be symmetric for {a:?} / {b:?}",
                        mode.as_str()
                    );
                }
            }
        }
        assert_ne!(
            blend_rgb(BlendMode::Overlay, rgb(64, 128, 192), rgb(192, 96, 32)),
            blend_rgb(BlendMode::Overlay, rgb(192, 96, 32), rgb(64, 128, 192))
        );
    }

    #[test]
    fn composite_pixel_normal_grid_matches_independent_formula() {
        // alpha in {0,1,127,128,254,255} x opacity in {0,1,128,255} x backdrop alpha {0,128,255}.
        let alphas = [0u8, 1, 127, 128, 254, 255];
        let opacities = [0u8, 1, 128, 255];
        let backdrop_alphas = [0u8, 128, 255];
        for sa in alphas {
            for opacity in opacities {
                for ab in backdrop_alphas {
                    let backdrop = Rgba8::new(25, 150, 225, ab);
                    let source = Rgba8::new(200, 100, 50, sa);
                    let actual = composite_pixel(BlendMode::Normal, backdrop, source, opacity);
                    let as_ = u64::from(mul8(sa, opacity));
                    let ab64 = u64::from(ab);
                    let ao = ((as_ * 255 + ab64 * (255 - as_) + 127) / 255) as u8;
                    let w_s = as_ * (255 - ab64);
                    let w_b = as_ * ab64;
                    let w_d = (255 - as_) * ab64;
                    let w = w_s + w_b + w_d;
                    let expected = if w == 0 {
                        Rgba8::new(0, 0, 0, ao)
                    } else {
                        let ch = |cs: u8, cb: u8| -> u8 {
                            let num = u64::from(cs) * w_s + u64::from(cs) * w_b + u64::from(cb) * w_d + w / 2;
                            (num / w) as u8
                        };
                        Rgba8::new(
                            ch(source.r, backdrop.r),
                            ch(source.g, backdrop.g),
                            ch(source.b, backdrop.b),
                            ao,
                        )
                    };
                    assert_eq!(actual, expected, "sa={sa} opacity={opacity} ab={ab}");
                    // Explicit boundary invariants from 10_COLOR_MANAGEMENT.md §4.3.
                    if as_ == 0 {
                        if ab == 0 {
                            assert_eq!(actual, Rgba8::TRANSPARENT);
                        } else {
                            assert_eq!(actual, backdrop);
                        }
                    }
                    if as_ == 0 {
                        assert_eq!(actual.a, ab);
                    }
                }
            }
        }
    }
}
