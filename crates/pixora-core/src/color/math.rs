//! Canonical 8-bit integer math shared by color conversion and blending.
//!
//! These functions implement the formulas fixed in
//! `Documentation/Architecture/10_COLOR_MANAGEMENT.md` §3–4 and ADR-0001.

/// Multiplies two 8-bit values and scales back to 0..=255 with half-up rounding.
///
/// `mul8(a, b) = (a * b + 127) / 255`
#[inline]
pub const fn mul8(a: u8, b: u8) -> u8 {
    let value = (a as u32 * b as u32 + 127) / 255;
    if value > 255 {
        255
    } else {
        value as u8
    }
}

/// Linear interpolation between 8-bit values with half-up rounding for positive deltas.
///
/// `t = 0` returns `a`, `t = 255` returns `b`.
#[inline]
pub const fn lerp8(a: u8, b: u8, t: u8) -> u8 {
    let diff = b as i32 - a as i32;
    let delta = diff * t as i32;
    let rounded = if delta >= 0 {
        (delta + 127) / 255
    } else {
        (delta - 127) / 255
    };
    let value = a as i32 + rounded;
    if value < 0 {
        0
    } else if value > 255 {
        255
    } else {
        value as u8
    }
}

/// Clamps an integer to 0..=255.
#[inline]
pub const fn clamp8(value: i32) -> u8 {
    if value < 0 {
        0
    } else if value > 255 {
        255
    } else {
        value as u8
    }
}

/// Luma approximation used for RGBA → grayscale: `(77*R + 150*G + 29*B + 128) >> 8`.
#[inline]
pub const fn luma601(r: u8, g: u8, b: u8) -> u8 {
    ((77 * r as u32 + 150 * g as u32 + 29 * b as u32 + 128) >> 8) as u8
}

/// Integer floor square root for `u32`.
pub(crate) fn isqrt_u32(value: u32) -> u32 {
    if value < 2 {
        return value;
    }
    let mut x = 1u32 << ((32 - value.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + value / x) / 2;
        if next >= x {
            return x;
        }
        x = next;
    }
}

/// Rounded integer division `round(num / den)` for non-negative numerator/positive denominator.
#[inline]
pub(crate) fn div_round_u32(num: u32, den: u32) -> u32 {
    debug_assert!(den > 0);
    (num + den / 2) / den
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul8_boundaries_and_known_values() {
        assert_eq!(mul8(0, anything()), 0);
        assert_eq!(mul8(255, anything()), anything());
        assert_eq!(mul8(128, 128), 64); // (16384+127)/255 = 64
        assert_eq!(mul8(127, 128), 64); // (16256+127)/255 = 64 (164? 16383/255=64.64→64)
        assert_eq!(mul8(1, 1), 0); // (1+127)/255 = 0
        assert_eq!(mul8(1, 128), 1); // (128+127)/255 = 1
        assert_eq!(mul8(255, 128), 128); // (32640+127)/255 = 128.49→128
    }

    fn anything() -> u8 {
        200
    }

    #[test]
    fn mul8_identity_and_monotonic() {
        for a in 0..=255u8 {
            assert_eq!(mul8(a, 0), 0);
            assert_eq!(mul8(0, a), 0);
            assert_eq!(mul8(a, 255), a);
            assert_eq!(mul8(255, a), a);
        }
    }

    #[test]
    fn lerp8_endpoints_and_midpoint() {
        for a in [0u8, 1, 64, 127, 128, 254, 255] {
            for b in [0u8, 1, 64, 127, 128, 254, 255] {
                assert_eq!(lerp8(a, b, 0), a);
                assert_eq!(lerp8(a, b, 255), b);
            }
        }
        assert_eq!(lerp8(0, 255, 128), 128);
        assert_eq!(lerp8(255, 0, 128), 127);
        assert_eq!(lerp8(100, 100, 200), 100);
    }

    #[test]
    fn clamp8_edges() {
        assert_eq!(clamp8(-100), 0);
        assert_eq!(clamp8(0), 0);
        assert_eq!(clamp8(255), 255);
        assert_eq!(clamp8(999), 255);
    }

    #[test]
    fn luma_known_vectors() {
        assert_eq!(luma601(0, 0, 0), 0);
        assert_eq!(luma601(255, 255, 255), 255);
        assert_eq!(luma601(255, 0, 0), 77);
        // 150*255 + 128 = 38378; >> 8 = 149 (weights sum to 256, pure white maps to 255).
        assert_eq!(luma601(0, 255, 0), 149);
        assert_eq!(luma601(0, 0, 255), 29);
        // Rounding: (77*1 + 150*1 + 29*1 + 128) >> 8 = 384 >> 8 = 1.
        assert_eq!(luma601(1, 1, 1), 1);
        // Mid gray: (256*128 + 128) >> 8 = 128.
        assert_eq!(luma601(128, 128, 128), 128);
    }

    #[test]
    fn isqrt_exact_and_floor() {
        for n in 0..2000u32 {
            let r = isqrt_u32(n);
            assert!(r * r <= n, "{n} -> {r}");
            assert!((r + 1) * (r + 1) > n, "{n} -> {r}");
        }
        assert_eq!(isqrt_u32(0), 0);
        assert_eq!(isqrt_u32(1), 1);
        assert_eq!(isqrt_u32(65_025), 255);
        assert_eq!(isqrt_u32(u32::MAX), 65535);
    }

    #[test]
    fn div_round_u32_rounds_half_up() {
        assert_eq!(div_round_u32(0, 5), 0);
        assert_eq!(div_round_u32(2, 5), 0);
        assert_eq!(div_round_u32(3, 5), 1);
        assert_eq!(div_round_u32(5, 5), 1);
    }
}
