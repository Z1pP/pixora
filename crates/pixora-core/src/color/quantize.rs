//! Deterministic palette quantization (median cut).

use std::collections::BTreeMap;

use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use super::palette::{nearest_index_in_slice, MAX_INDEXED_PALETTE_ENTRIES};
use super::rgba::Rgba8;

/// Result of quantizing a pixel sequence into an indexed palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuantizeResult {
    /// Palette entries (index = position). May contain a leading transparent entry.
    pub palette: Vec<Rgba8>,
    /// One palette index per input pixel.
    pub indices: Vec<u8>,
    /// Number of distinct RGBA input colors.
    pub colors_before: u32,
    /// Number of produced palette entries.
    pub colors_after: u32,
    /// `true` when the palette has fewer entries than distinct input colors.
    pub reduced: bool,
}

/// Alias matching the architecture/report terminology (`QuantizeReport`).
pub type QuantizeReport = QuantizeResult;

#[derive(Clone, Copy, Debug)]
struct HistEntry {
    r: u8,
    g: u8,
    b: u8,
    count: u64,
    alpha_sum: u64,
}

impl HistEntry {
    fn packed(&self) -> u32 {
        (u32::from(self.r) << 16) | (u32::from(self.g) << 8) | u32::from(self.b)
    }
}

fn histogram(colors: &[(Rgba8, u32)]) -> Vec<HistEntry> {
    let mut map: BTreeMap<(u8, u8, u8), (u64, u64)> = BTreeMap::new();
    for &(color, count) in colors {
        if count == 0 {
            continue;
        }
        let entry = map.entry((color.r, color.g, color.b)).or_insert((0, 0));
        entry.0 += u64::from(count);
        entry.1 += u64::from(count) * u64::from(color.a);
    }
    map.into_iter()
        .map(|((r, g, b), (count, alpha_sum))| HistEntry {
            r,
            g,
            b,
            count,
            alpha_sum,
        })
        .collect()
}

fn box_representative(entries: &[HistEntry]) -> Rgba8 {
    let mut count = 0u64;
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut a_sum = 0u64;
    for entry in entries {
        count += entry.count;
        r_sum += entry.count * u64::from(entry.r);
        g_sum += entry.count * u64::from(entry.g);
        b_sum += entry.count * u64::from(entry.b);
        a_sum += entry.alpha_sum;
    }
    if count == 0 {
        return Rgba8::TRANSPARENT;
    }
    // Sums use 64-bit arithmetic to avoid overflow on large inputs; round half-up.
    let avg = |sum: u64| -> u8 { ((sum + count / 2) / count).min(255) as u8 };
    Rgba8::new(avg(r_sum), avg(g_sum), avg(b_sum), avg(a_sum))
}

fn channel_range(entries: &[HistEntry], channel: usize) -> u8 {
    let mut min = 255u8;
    let mut max = 0u8;
    for entry in entries {
        let v = match channel {
            0 => entry.r,
            1 => entry.g,
            _ => entry.b,
        };
        min = min.min(v);
        max = max.max(v);
    }
    max - min
}

fn box_range(entries: &[HistEntry]) -> u8 {
    channel_range(entries, 0)
        .max(channel_range(entries, 1))
        .max(channel_range(entries, 2))
}

fn split_channel(entries: &[HistEntry]) -> usize {
    let rr = channel_range(entries, 0);
    let rg = channel_range(entries, 1);
    let rb = channel_range(entries, 2);
    if rr >= rg && rr >= rb {
        0
    } else if rg >= rb {
        1
    } else {
        2
    }
}

fn split_box(entries: &[HistEntry], channel: usize) -> (Vec<HistEntry>, Vec<HistEntry>) {
    let mut sorted = entries.to_vec();
    sorted.sort_by_key(|entry| {
        let key = match channel {
            0 => entry.r,
            1 => entry.g,
            _ => entry.b,
        };
        (key, entry.packed())
    });
    let total: u64 = sorted.iter().map(|entry| entry.count).sum();
    let mut acc = 0u64;
    let mut split = sorted.len() - 1;
    for (index, entry) in sorted.iter().enumerate().take(sorted.len() - 1) {
        acc += entry.count;
        if acc.saturating_mul(2) >= total {
            split = index + 1;
            break;
        }
    }
    let right = sorted.split_off(split);
    (sorted, right)
}

/// Deterministic median-cut palette generation.
///
/// * Colors are clustered by RGB; output alpha is the count-weighted average
///   alpha of the cluster (rounded half-up).
/// * If the number of distinct RGB colors is `<= max_colors`, every distinct
///   RGB color is returned once (sorted by packed RGB).
/// * Boxes are split by the channel with the largest range (ties: R, then G,
///   then B); the box with the largest range is split first (ties: larger
///   pixel count, then lower box index); entries are sorted by channel value
///   then packed RGB, and the split point is the weighted median.
/// * The resulting palette is sorted by `(r, g, b, a)`.
pub fn median_cut(colors: &[(Rgba8, u32)], max_colors: u16) -> Vec<Rgba8> {
    let limit = usize::from(max_colors);
    if limit == 0 {
        return Vec::new();
    }
    let entries = histogram(colors);
    if entries.is_empty() {
        return Vec::new();
    }
    if entries.len() <= limit {
        let mut out: Vec<Rgba8> = entries
            .iter()
            .map(|entry| box_representative(std::slice::from_ref(entry)))
            .collect();
        out.sort_by_key(|c| (c.r, c.g, c.b, c.a));
        return out;
    }

    let mut boxes: Vec<Vec<HistEntry>> = vec![entries];
    while boxes.len() < limit {
        let mut chosen: Option<usize> = None;
        let mut chosen_range = 0u8;
        let mut chosen_count = 0u64;
        for (index, entries) in boxes.iter().enumerate() {
            if entries.len() < 2 {
                continue;
            }
            let range = box_range(entries);
            let count: u64 = entries.iter().map(|entry| entry.count).sum();
            let better = match chosen {
                None => true,
                Some(_) => range > chosen_range || (range == chosen_range && count > chosen_count),
            };
            if better {
                chosen = Some(index);
                chosen_range = range;
                chosen_count = count;
            }
        }
        let Some(index) = chosen else {
            break;
        };
        let entries = boxes.swap_remove(index);
        let channel = split_channel(&entries);
        let (left, right) = split_box(&entries, channel);
        boxes.push(left);
        boxes.push(right);
    }

    let mut out: Vec<Rgba8> = boxes.iter().map(|entries| box_representative(entries)).collect();
    out.sort_by_key(|c| (c.r, c.g, c.b, c.a));
    out
}

/// Quantizes pixels into at most `max_colors` palette entries.
///
/// When `preserve_transparency` is true and at least one pixel has `alpha == 0`,
/// index 0 is reserved for a transparent entry (`#00000000`) and the remaining
/// budget is used for non-transparent clusters. All non-transparent pixels are
/// mapped to the nearest cluster color; transparent pixels map to index 0.
pub fn quantize_pixels(
    pixels: &[Rgba8],
    max_colors: u16,
    preserve_transparency: bool,
) -> CoreResult<QuantizeResult> {
    if max_colors == 0 || usize::from(max_colors) > MAX_INDEXED_PALETTE_ENTRIES {
        return Err(CoreError::new(
            ErrorCode::InvalidArgument,
            format!("max_colors must be in 1..={MAX_INDEXED_PALETTE_ENTRIES}, got {max_colors}"),
        )
        .with_details(JsonValue::object([
            ("field", "max_colors".into()),
            ("value", max_colors.into()),
        ])));
    }
    if pixels.is_empty() {
        return Ok(QuantizeResult {
            palette: Vec::new(),
            indices: Vec::new(),
            colors_before: 0,
            colors_after: 0,
            reduced: false,
        });
    }

    let mut rgba_counts: BTreeMap<Rgba8, u32> = BTreeMap::new();
    for pixel in pixels {
        *rgba_counts.entry(*pixel).or_insert(0) += 1;
    }
    let colors_before = rgba_counts.len() as u32;
    let reserve_transparent = preserve_transparency && rgba_counts.keys().any(|color| color.a == 0);

    let mut palette: Vec<Rgba8> = Vec::new();
    let mut offset = 0usize;
    if reserve_transparent {
        palette.push(Rgba8::TRANSPARENT);
        offset = 1;
    }
    let budget = usize::from(max_colors) - offset;
    let cluster_input: Vec<(Rgba8, u32)> = rgba_counts
        .iter()
        .filter(|(color, _)| !(reserve_transparent && color.a == 0))
        .map(|(color, count)| (*color, *count))
        .collect();
    if budget > 0 && !cluster_input.is_empty() {
        let colors = median_cut(&cluster_input, budget as u16);
        palette.extend(colors);
    } else if !cluster_input.is_empty() {
        // Budget is exhausted by the transparent entry; map everything to index 0.
        palette.truncate(1);
    }

    let indices: Vec<u8> = if palette.is_empty() || (offset == 1 && palette.len() == 1) {
        vec![0; pixels.len()]
    } else if offset == 1 {
        pixels
            .iter()
            .map(|pixel| {
                if pixel.a == 0 {
                    0
                } else {
                    nearest_index_in_slice(*pixel, &palette[1..])
                        .map(|i| (i + 1) as u8)
                        .unwrap_or(0)
                }
            })
            .collect()
    } else {
        pixels
            .iter()
            .map(|pixel| {
                nearest_index_in_slice(*pixel, &palette)
                    .map(|i| i as u8)
                    .unwrap_or(0)
            })
            .collect()
    };

    let colors_after = palette.len() as u32;
    Ok(QuantizeResult {
        palette,
        indices,
        colors_before,
        colors_after,
        reduced: colors_after < colors_before,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ErrorCode;

    fn gradient(count: u32) -> Vec<(Rgba8, u32)> {
        (0..count)
            .map(|i| {
                let v = (i * 255 / (count - 1)) as u8;
                (Rgba8::opaque(v, 255 - v, (v / 2) + 10), 1)
            })
            .collect()
    }

    #[test]
    fn median_cut_respects_limit_and_is_deterministic() {
        let input = gradient(64);
        let a = median_cut(&input, 8);
        let b = median_cut(&input, 8);
        assert_eq!(a, b);
        assert_eq!(a.len(), 8);
        assert!(a
            .windows(2)
            .all(|w| (w[0].r, w[0].g, w[0].b, w[0].a) <= (w[1].r, w[1].g, w[1].b, w[1].a)));
        assert!(a.iter().all(|c| c.a == 255));
    }

    #[test]
    fn median_cut_exact_when_unique_colors_within_limit() {
        let input = vec![
            (Rgba8::new(10, 20, 30, 255), 5),
            (Rgba8::new(1, 2, 3, 255), 1),
            (Rgba8::new(10, 20, 30, 255), 2), // duplicate RGB, merged into one entry
        ];
        let palette = median_cut(&input, 8);
        assert_eq!(palette.len(), 2);
        assert_eq!(
            palette,
            vec![Rgba8::new(1, 2, 3, 255), Rgba8::new(10, 20, 30, 255)]
        );
    }

    #[test]
    fn median_cut_weighted_alpha_and_empty_cases() {
        let input = vec![(Rgba8::new(10, 10, 10, 255), 3), (Rgba8::new(10, 10, 10, 0), 1)];
        let palette = median_cut(&input, 4);
        assert_eq!(palette.len(), 1);
        // Weighted alpha average: (3*255 + 1*0)/4 = 191.25 → 191.
        assert_eq!(palette[0], Rgba8::new(10, 10, 10, 191));

        assert!(median_cut(&[], 8).is_empty());
        assert!(median_cut(&input, 0).is_empty());
        // Zero-count entries are ignored.
        assert!(median_cut(&[(Rgba8::BLACK, 0)], 4).is_empty());
    }

    #[test]
    fn median_cut_single_color_input() {
        let input = vec![(Rgba8::opaque(7, 8, 9), 10)];
        assert_eq!(median_cut(&input, 1), vec![Rgba8::opaque(7, 8, 9)]);
        assert_eq!(median_cut(&input, 256), vec![Rgba8::opaque(7, 8, 9)]);
    }

    #[test]
    fn median_cut_split_channel_and_weighted_median() {
        // Two distinct colors far apart: split is deterministic regardless of order.
        let a = vec![(Rgba8::opaque(0, 0, 0), 5), (Rgba8::opaque(255, 0, 0), 5)];
        let mut b = a.clone();
        b.reverse();
        assert_eq!(median_cut(&a, 2), median_cut(&b, 2));
        // Weights dominate: one dominant color plus one rare color → 2 boxes with representatives at the two colors.
        let weighted = vec![(Rgba8::opaque(0, 0, 0), 90), (Rgba8::opaque(255, 255, 255), 10)];
        let palette = median_cut(&weighted, 2);
        assert_eq!(
            palette,
            vec![Rgba8::opaque(0, 0, 0), Rgba8::opaque(255, 255, 255)]
        );
    }

    #[test]
    fn quantize_pixels_lossless_when_budget_allows() {
        let pixels = [
            Rgba8::opaque(1, 2, 3),
            Rgba8::opaque(50, 60, 70),
            Rgba8::opaque(1, 2, 3),
            Rgba8::opaque(200, 100, 50),
        ];
        let result = quantize_pixels(&pixels, 8, true).unwrap();
        assert_eq!(result.colors_before, 3);
        assert_eq!(result.colors_after, 3);
        assert!(!result.reduced);
        for (pixel, &index) in pixels.iter().zip(&result.indices) {
            assert_eq!(result.palette[usize::from(index)], *pixel);
        }
    }

    #[test]
    fn quantize_pixels_reserves_transparent_index() {
        let pixels = [
            Rgba8::TRANSPARENT,
            Rgba8::opaque(255, 0, 0),
            Rgba8::new(0, 0, 0, 0),
            Rgba8::opaque(0, 255, 0),
            Rgba8::opaque(0, 0, 255),
        ];
        let result = quantize_pixels(&pixels, 3, true).unwrap();
        // Index 0 is transparent + at most 2 opaque clusters.
        assert_eq!(result.palette[0], Rgba8::TRANSPARENT);
        assert!(result.palette.len() <= 3);
        assert_eq!(result.indices[0], 0);
        assert_eq!(result.indices[2], 0);
        assert!(result.reduced);
        for (pixel, &index) in pixels.iter().zip(&result.indices) {
            if pixel.a == 0 {
                assert_eq!(index, 0);
            } else {
                assert_eq!(result.palette[usize::from(index)].a, 255);
            }
        }
    }

    #[test]
    fn quantize_pixels_without_preserve_or_with_single_budget() {
        let pixels = [Rgba8::TRANSPARENT, Rgba8::opaque(10, 20, 30)];
        let result = quantize_pixels(&pixels, 1, true).unwrap();
        assert_eq!(result.palette, vec![Rgba8::TRANSPARENT]);
        assert_eq!(result.indices, vec![0, 0]);
        assert!(result.reduced);

        let result = quantize_pixels(&pixels, 2, false).unwrap();
        assert_eq!(result.palette.len(), 2);
        assert!(!result.reduced);
        for (pixel, &index) in pixels.iter().zip(&result.indices) {
            assert_eq!(result.palette[usize::from(index)], *pixel);
        }
    }

    #[test]
    fn quantize_pixels_errors_and_empty() {
        assert_eq!(
            quantize_pixels(&[], 0, true).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            quantize_pixels(&[], 257, true).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let empty = quantize_pixels(&[], 16, true).unwrap();
        assert!(empty.palette.is_empty());
        assert!(empty.indices.is_empty());
        assert_eq!(empty.colors_before, 0);
        assert_eq!(empty.colors_after, 0);
        assert!(!empty.reduced);
    }

    #[test]
    fn quantize_maps_every_pixel_to_valid_index() {
        let pixels: Vec<Rgba8> = (0..100u32)
            .map(|i| Rgba8::opaque((i * 2) as u8, (i * 3) as u8, (i * 5) as u8))
            .collect();
        let result = quantize_pixels(&pixels, 16, true).unwrap();
        assert!(result.palette.len() <= 16);
        assert_eq!(result.indices.len(), 100);
        assert!(result
            .indices
            .iter()
            .all(|&i| usize::from(i) < result.palette.len()));
        assert!(result.reduced);
        assert_eq!(result.colors_after as usize, result.palette.len());
    }

    #[test]
    fn median_cut_golden_palettes() {
        // Golden palette A: 8x8 RGB grid (64 unique colors, weighted) -> 8 colors.
        let mut grid = Vec::new();
        for r in 0..8u8 {
            for g in 0..8u8 {
                grid.push((Rgba8::opaque(r * 36, g * 36, 40), 1 + u32::from((r + g) % 3)));
            }
        }
        let palette_a = median_cut(&grid, 8);
        let expected_a = vec![
            Rgba8::new(19, 197, 40, 255),
            Rgba8::new(28, 44, 40, 255),
            Rgba8::new(91, 197, 40, 255),
            Rgba8::new(98, 60, 40, 255),
            Rgba8::new(170, 204, 40, 255),
            Rgba8::new(192, 106, 40, 255),
            Rgba8::new(198, 30, 40, 255),
            Rgba8::new(238, 204, 40, 255),
        ];
        assert_eq!(palette_a, expected_a);
        assert_eq!(median_cut(&grid, 8), expected_a);

        // Golden palette B: 64-step gradient (weighted) -> 8 colors.
        let gradient: Vec<(Rgba8, u32)> = (0..64u32)
            .map(|i| {
                let v = (i * 4) as u8;
                (Rgba8::opaque(v, 255 - v, (i / 2) as u8 + 10), 1 + i % 4)
            })
            .collect();
        let palette_b = median_cut(&gradient, 8);
        let expected_b = vec![
            Rgba8::new(16, 239, 12, 255),
            Rgba8::new(48, 207, 16, 255),
            Rgba8::new(80, 175, 20, 255),
            Rgba8::new(112, 143, 24, 255),
            Rgba8::new(144, 111, 28, 255),
            Rgba8::new(176, 79, 32, 255),
            Rgba8::new(208, 47, 36, 255),
            Rgba8::new(240, 15, 40, 255),
        ];
        assert_eq!(palette_b, expected_b);
        // Order-independent input produces the same golden palette.
        let mut reversed = gradient.clone();
        reversed.reverse();
        assert_eq!(median_cut(&reversed, 8), expected_b);
    }

    #[test]
    fn quantize_pixels_indices_match_rgba_to_index_for_opaque_inputs() {
        let pixels: Vec<Rgba8> = (0..256u32)
            .map(|i| Rgba8::opaque((i * 7) as u8, (i * 13) as u8, (i * 29) as u8))
            .collect();
        let result = quantize_pixels(&pixels, 16, false).unwrap();
        let palette = crate::color::Palette {
            id: crate::util::PaletteId::parse("pal_q").unwrap(),
            frame_id: crate::util::FrameId::parse("frm_q").unwrap(),
            entries: result
                .palette
                .iter()
                .copied()
                .map(crate::color::PaletteEntry::new)
                .collect(),
            name: None,
            source: None,
            transparent_index: None,
        };
        for (pixel, &index) in pixels.iter().zip(&result.indices) {
            assert_eq!(
                crate::color::rgba_to_index(*pixel, &palette),
                Some(index),
                "index mismatch for {pixel:?}"
            );
        }
    }
}
