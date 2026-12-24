//! GIF89a animated export (global/per-frame palettes, median-cut
//! quantization, optional Floyd–Steinberg/Bayer dithering, changed-rectangle
//! diff frames, LZW) and a minimal parser/decoder used for verification.

use std::collections::{BTreeMap, BTreeSet};

use crate::color::{median_cut, nearest_index_in_slice, Rgba8};
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// GIF palette selection policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifPaletteMode {
    /// Global palette when all frames fit `max_colors`, otherwise per-frame.
    Auto,
    /// Quantize all frames into one global palette.
    Global,
    /// Quantize each frame separately with a local palette.
    PerFrame,
}

impl GifPaletteMode {
    /// Parses `auto`, `global` or `per_frame`.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "auto" => Ok(GifPaletteMode::Auto),
            "global" => Ok(GifPaletteMode::Global),
            "per_frame" => Ok(GifPaletteMode::PerFrame),
            other => Err(
                CoreError::invalid_argument(format!("Unsupported GIF palette mode {other:?}"))
                    .with_details(JsonValue::object([("field", "palette".into())])),
            ),
        }
    }
}

/// GIF palette dithering mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifDitherMode {
    /// Nearest palette color without dithering.
    None,
    /// Floyd–Steinberg error diffusion.
    FloydSteinberg,
    /// Ordered Bayer 4×4 dithering.
    Bayer,
}

impl GifDitherMode {
    /// Parses `none`, `floyd_steinberg` or `bayer`.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "none" => Ok(GifDitherMode::None),
            "floyd_steinberg" => Ok(GifDitherMode::FloydSteinberg),
            "bayer" => Ok(GifDitherMode::Bayer),
            other => Err(CoreError::invalid_argument(format!(
                "Unsupported GIF dither mode {other:?} (expected none, floyd_steinberg or bayer)"
            ))
            .with_details(JsonValue::object([("field", "dither".into())]))),
        }
    }

    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            GifDitherMode::None => "none",
            GifDitherMode::FloydSteinberg => "floyd_steinberg",
            GifDitherMode::Bayer => "bayer",
        }
    }
}

/// GIF encoding options.
#[derive(Clone, Debug)]
pub struct GifOptions {
    /// NETSCAPE2.0 loop count (`0` = forever).
    pub loop_count: u16,
    /// Maximum palette colors including the transparent entry (2..=256).
    pub max_colors: u16,
    /// Palette selection mode.
    pub palette_mode: GifPaletteMode,
    /// Palette mapping dithering mode.
    pub dither: GifDitherMode,
    /// Emit changed-rectangle diff frames (disposal 1) when the sequence has
    /// no opaque-to-transparent erasures; falls back to full frames otherwise.
    pub optimize_frames: bool,
}

impl Default for GifOptions {
    fn default() -> Self {
        Self {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        }
    }
}

/// One input frame for GIF export (already scaled/composited to RGBA8).
#[derive(Clone, Debug)]
pub struct GifFrameInput {
    /// Frame duration in milliseconds.
    pub duration_ms: u16,
    /// Straight RGBA8 pixels.
    pub rgba: Vec<u8>,
}

/// Encoded GIF result.
#[derive(Clone, Debug)]
pub struct GifEncodeResult {
    /// GIF89a file bytes.
    pub bytes: Vec<u8>,
    /// Logical screen width.
    pub width: u32,
    /// Logical screen height.
    pub height: u32,
    /// Number of frames.
    pub frame_count: usize,
    /// Per-frame delay in centiseconds.
    pub frame_delays_cs: Vec<u16>,
    /// Total animation duration in milliseconds.
    pub total_duration_ms: u64,
    /// True when a global palette is used.
    pub global_palette: bool,
    /// Number of local palettes written.
    pub per_frame_palettes: u32,
    /// True when quantization reduced colors.
    pub colors_reduced: bool,
    /// Dithering mode used for palette mapping.
    pub dither: GifDitherMode,
    /// True when changed-rectangle diff frames were emitted.
    pub optimized_frames: bool,
    /// Non-fatal warnings (`GIF_DELAY_ROUNDED`, `COLORS_REDUCED`).
    pub warnings: Vec<JsonValue>,
}

fn warning(code: &str, message: impl Into<String>, details: Option<JsonValue>) -> JsonValue {
    let mut obj = JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.into().into()),
        ("severity", "warning".into()),
    ]);
    if let Some(details) = details {
        obj.insert("details", details);
    }
    obj
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::invalid_argument(message.into())
}

fn ceil_log2(mut value: usize) -> u8 {
    if value <= 1 {
        return 0;
    }
    let mut bits = 0u8;
    value -= 1;
    while value > 0 {
        bits += 1;
        value >>= 1;
    }
    bits
}

fn table_size(palette_len: usize) -> usize {
    ((palette_len.max(2)).next_power_of_two()).min(256)
}

struct IndexedFrame {
    indices: Vec<u8>,
    palette: Vec<[u8; 3]>,
    transparent_index: Option<u8>,
    local: bool,
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    disposal: u8,
}

const BAYER_4X4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn clamp_channel(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

fn map_to_palette(
    rgba: &[u8],
    width: usize,
    palette: &[[u8; 3]],
    transparent_index: Option<u8>,
    dither: GifDitherMode,
) -> CoreResult<Vec<u8>> {
    let opaque: Vec<(u8, Rgba8)> = palette
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index as u8) != transparent_index)
        .map(|(index, rgb)| (index as u8, Rgba8::new(rgb[0], rgb[1], rgb[2], 255)))
        .collect();
    if opaque.is_empty() {
        return Err(invalid("Palette has no opaque colors"));
    }
    let colors: Vec<Rgba8> = opaque.iter().map(|(_, color)| *color).collect();
    let pixel_count = rgba.len() / 4;
    if width == 0 || !pixel_count.is_multiple_of(width) {
        return Err(invalid("GIF frame buffer does not match dimensions"));
    }
    let mut indices = Vec::with_capacity(pixel_count);
    match dither {
        GifDitherMode::None => {
            let mut cache: BTreeMap<[u8; 3], u8> = BTreeMap::new();
            for &(index, color) in &opaque {
                cache.entry([color.r, color.g, color.b]).or_insert(index);
            }
            for chunk in rgba.as_chunks::<4>().0 {
                if chunk[3] < 128 {
                    let Some(t) = transparent_index else {
                        return Err(invalid("Transparent pixel has no transparent palette index"));
                    };
                    indices.push(t);
                    continue;
                }
                let key = [chunk[0], chunk[1], chunk[2]];
                if let Some(&index) = cache.get(&key) {
                    indices.push(index);
                } else {
                    let target = Rgba8::new(key[0], key[1], key[2], 255);
                    let nearest =
                        nearest_index_in_slice(target, &colors).ok_or_else(|| invalid("Palette is empty"))?;
                    let index = opaque[nearest].0;
                    cache.insert(key, index);
                    indices.push(index);
                }
            }
        }
        GifDitherMode::FloydSteinberg => {
            let height = pixel_count / width;
            let mut errors = vec![[0.0f32; 3]; width * height];
            for y in 0..height {
                for x in 0..width {
                    let pixel = y * width + x;
                    let chunk = &rgba[pixel * 4..pixel * 4 + 4];
                    if chunk[3] < 128 {
                        let Some(t) = transparent_index else {
                            return Err(invalid("Transparent pixel has no transparent palette index"));
                        };
                        indices.push(t);
                        continue;
                    }
                    let error = errors[pixel];
                    let adjusted = [
                        (f32::from(chunk[0]) + error[0]).clamp(0.0, 255.0),
                        (f32::from(chunk[1]) + error[1]).clamp(0.0, 255.0),
                        (f32::from(chunk[2]) + error[2]).clamp(0.0, 255.0),
                    ];
                    let target = Rgba8::new(
                        clamp_channel(adjusted[0]),
                        clamp_channel(adjusted[1]),
                        clamp_channel(adjusted[2]),
                        255,
                    );
                    let nearest =
                        nearest_index_in_slice(target, &colors).ok_or_else(|| invalid("Palette is empty"))?;
                    indices.push(opaque[nearest].0);
                    let chosen = colors[nearest];
                    let diffuse = [
                        adjusted[0] - f32::from(chosen.r),
                        adjusted[1] - f32::from(chosen.g),
                        adjusted[2] - f32::from(chosen.b),
                    ];
                    if x + 1 < width {
                        let next = &mut errors[pixel + 1];
                        for channel in 0..3 {
                            next[channel] += diffuse[channel] * (7.0 / 16.0);
                        }
                    }
                    if y + 1 < height {
                        if x > 0 {
                            let next = &mut errors[pixel + width - 1];
                            for channel in 0..3 {
                                next[channel] += diffuse[channel] * (3.0 / 16.0);
                            }
                        }
                        {
                            let next = &mut errors[pixel + width];
                            for channel in 0..3 {
                                next[channel] += diffuse[channel] * (5.0 / 16.0);
                            }
                        }
                        if x + 1 < width {
                            let next = &mut errors[pixel + width + 1];
                            for channel in 0..3 {
                                next[channel] += diffuse[channel] * (1.0 / 16.0);
                            }
                        }
                    }
                }
            }
        }
        GifDitherMode::Bayer => {
            const SPREAD: f32 = 32.0;
            let height = pixel_count / width;
            for y in 0..height {
                for x in 0..width {
                    let pixel = y * width + x;
                    let chunk = &rgba[pixel * 4..pixel * 4 + 4];
                    if chunk[3] < 128 {
                        let Some(t) = transparent_index else {
                            return Err(invalid("Transparent pixel has no transparent palette index"));
                        };
                        indices.push(t);
                        continue;
                    }
                    let offset = ((f32::from(BAYER_4X4[y % 4][x % 4]) + 0.5) / 16.0 - 0.5) * SPREAD;
                    let target = Rgba8::new(
                        clamp_channel(f32::from(chunk[0]) + offset),
                        clamp_channel(f32::from(chunk[1]) + offset),
                        clamp_channel(f32::from(chunk[2]) + offset),
                        255,
                    );
                    let nearest =
                        nearest_index_in_slice(target, &colors).ok_or_else(|| invalid("Palette is empty"))?;
                    indices.push(opaque[nearest].0);
                }
            }
        }
    }
    Ok(indices)
}

fn sorted_unique_colors(frames: &[GifFrameInput]) -> Vec<[u8; 3]> {
    let mut set: BTreeSet<[u8; 3]> = BTreeSet::new();
    for frame in frames {
        for chunk in frame.rgba.as_chunks::<4>().0 {
            if chunk[3] >= 128 {
                set.insert([chunk[0], chunk[1], chunk[2]]);
            }
        }
    }
    set.into_iter().collect()
}

fn quantize_frame_palette(
    rgba: &[u8],
    limit: usize,
    any_transparent: bool,
) -> (Vec<[u8; 3]>, Option<u8>, bool) {
    let opaque_limit = if any_transparent {
        limit.saturating_sub(1).max(1)
    } else {
        limit
    };
    let mut histogram: BTreeMap<[u8; 3], u32> = BTreeMap::new();
    for chunk in rgba.as_chunks::<4>().0 {
        if chunk[3] >= 128 {
            *histogram.entry([chunk[0], chunk[1], chunk[2]]).or_insert(0) += 1;
        }
    }
    let unique = histogram.len();
    let reduced = unique > opaque_limit;
    let colors: Vec<[u8; 3]> = if !reduced {
        histogram.keys().copied().collect()
    } else {
        let colors_counts: Vec<(Rgba8, u32)> = histogram
            .iter()
            .map(|(rgb, count)| (Rgba8::new(rgb[0], rgb[1], rgb[2], 255), *count))
            .collect();
        let palette = median_cut(&colors_counts, opaque_limit as u16);
        palette.into_iter().map(|c| [c.r, c.g, c.b]).collect()
    };
    let mut palette = colors;
    let transparent_index = if any_transparent {
        let idx = palette.len() as u8;
        palette.push([0, 0, 0]);
        Some(idx)
    } else {
        None
    };
    (palette, transparent_index, reduced)
}

fn build_global_palette(
    frames: &[GifFrameInput],
    limit: usize,
    reserve_transparent: bool,
) -> (Vec<[u8; 3]>, Option<u8>, bool) {
    let any_transparent = reserve_transparent
        || frames
            .iter()
            .any(|f| f.rgba.as_chunks::<4>().0.iter().any(|c| c[3] < 128));
    let opaque_limit = if any_transparent {
        limit.saturating_sub(1).max(1)
    } else {
        limit
    };
    let unique = sorted_unique_colors(frames);
    let reduced = unique.len() > opaque_limit;
    let colors: Vec<[u8; 3]> = if !reduced {
        unique
    } else {
        let mut histogram: BTreeMap<[u8; 3], u32> = BTreeMap::new();
        for frame in frames {
            for chunk in frame.rgba.as_chunks::<4>().0 {
                if chunk[3] >= 128 {
                    *histogram.entry([chunk[0], chunk[1], chunk[2]]).or_insert(0) += 1;
                }
            }
        }
        let counts: Vec<(Rgba8, u32)> = histogram
            .iter()
            .map(|(rgb, count)| (Rgba8::new(rgb[0], rgb[1], rgb[2], 255), *count))
            .collect();
        median_cut(&counts, opaque_limit as u16)
            .into_iter()
            .map(|c| [c.r, c.g, c.b])
            .collect()
    };
    let mut palette = colors;
    let transparent_index = if any_transparent {
        let idx = palette.len() as u8;
        palette.push([0, 0, 0]);
        Some(idx)
    } else {
        None
    };
    (palette, transparent_index, reduced)
}

struct BitWriter {
    bytes: Vec<u8>,
    current: u32,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            current: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, code: u32, size: u8) {
        self.current |= code << self.bits;
        self.bits += size;
        while self.bits >= 8 {
            self.bytes.push((self.current & 0xFF) as u8);
            self.current >>= 8;
            self.bits -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.bytes.push((self.current & 0xFF) as u8);
        }
        self.bytes
    }
}

fn lzw_encode(indices: &[u8], min_code_size: u8) -> Vec<u8> {
    let clear = 1u32 << min_code_size;
    let end = clear + 1;
    let mut writer = BitWriter::new();
    let mut dictionary: BTreeMap<(u32, u8), u32> = BTreeMap::new();
    let mut next_code = end + 1;
    let mut code_size = min_code_size + 1;
    writer.write_bits(clear, code_size);
    if indices.is_empty() {
        writer.write_bits(end, code_size);
    } else {
        let mut prefix = u32::from(indices[0]);
        for &byte in &indices[1..] {
            let key = (prefix, byte);
            if let Some(&code) = dictionary.get(&key) {
                prefix = code;
                continue;
            }
            writer.write_bits(prefix, code_size);
            if next_code < 4096 {
                dictionary.insert(key, next_code);
                next_code += 1;
                // The decoder is one dictionary entry behind the encoder, so
                // the code width grows only after crossing the 2^code_size
                // threshold (not when reaching it).
                if next_code > (1u32 << code_size) && code_size < 12 {
                    code_size += 1;
                }
            } else {
                writer.write_bits(clear, code_size);
                dictionary.clear();
                next_code = end + 1;
                code_size = min_code_size + 1;
            }
            prefix = u32::from(byte);
        }
        writer.write_bits(prefix, code_size);
        writer.write_bits(end, code_size);
    }
    writer.finish()
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn read(&mut self, size: u8) -> Option<u32> {
        let mut value = 0u32;
        for bit in 0..size {
            let byte_index = self.bit_pos / 8;
            let bit_index = self.bit_pos % 8;
            let byte = *self.bytes.get(byte_index)?;
            value |= u32::from((byte >> bit_index) & 1) << bit;
            self.bit_pos += 1;
        }
        Some(value)
    }
}

fn lzw_decode(data: &[u8], min_code_size: u8, expected_len: usize) -> CoreResult<Vec<u8>> {
    if !(2..=8).contains(&min_code_size) {
        return Err(CoreError::new(
            ErrorCode::FormatCorrupt,
            format!("Invalid GIF LZW minimum code size {min_code_size}"),
        ));
    }
    let clear = 1u32 << min_code_size;
    let end = clear + 1;
    let mut reader = BitReader {
        bytes: data,
        bit_pos: 0,
    };
    let mut dictionary: Vec<Vec<u8>> = Vec::new();
    let reset = |dict: &mut Vec<Vec<u8>>| {
        dict.clear();
        for value in 0..clear {
            dict.push(vec![value as u8]);
        }
        dict.push(Vec::new()); // clear placeholder
        dict.push(Vec::new()); // end placeholder
    };
    reset(&mut dictionary);
    let mut code_size = min_code_size + 1;
    let mut next_code = end + 1;
    let mut output = Vec::with_capacity(expected_len);
    let mut previous: Option<Vec<u8>> = None;
    while let Some(code) = reader.read(code_size) {
        if code == clear {
            reset(&mut dictionary);
            code_size = min_code_size + 1;
            next_code = end + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let entry: Vec<u8> = if let Some(existing) = dictionary.get(code as usize) {
            if code >= clear && code >= next_code {
                return Err(CoreError::new(
                    ErrorCode::FormatCorrupt,
                    "Invalid GIF LZW dictionary code",
                ));
            }
            existing.clone()
        } else if code == next_code {
            let prev = previous
                .clone()
                .ok_or_else(|| CoreError::new(ErrorCode::FormatCorrupt, "Invalid GIF LZW stream"))?;
            let mut entry = prev.clone();
            entry.push(prev[0]);
            entry
        } else {
            return Err(CoreError::new(ErrorCode::FormatCorrupt, "Invalid GIF LZW code"));
        };
        output.extend_from_slice(&entry);
        if output.len() > expected_len.saturating_add(4096) {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                "GIF frame decompressed size exceeds expected pixels",
            ));
        }
        if let Some(prev) = previous.take() {
            if next_code < 4096 {
                let mut combined = prev.clone();
                combined.push(entry[0]);
                if dictionary.len() == next_code as usize {
                    dictionary.push(combined);
                } else if (next_code as usize) < dictionary.len() {
                    dictionary[next_code as usize] = combined;
                } else {
                    dictionary.push(combined);
                }
                next_code += 1;
                if next_code == (1u32 << code_size) && code_size < 12 {
                    code_size += 1;
                }
            }
        }
        previous = Some(entry);
    }
    if output.len() != expected_len {
        return Err(CoreError::new(
            ErrorCode::FormatCorrupt,
            format!(
                "GIF frame pixel count mismatch: expected {expected_len}, got {}",
                output.len()
            ),
        ));
    }
    Ok(output)
}

fn write_sub_blocks(out: &mut Vec<u8>, data: &[u8]) {
    for chunk in data.chunks(255) {
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out.push(0);
}

fn append_palette(out: &mut Vec<u8>, palette: &[[u8; 3]]) {
    let size = table_size(palette.len());
    for index in 0..size {
        let rgb = palette.get(index).copied().unwrap_or([0, 0, 0]);
        out.extend_from_slice(&rgb);
    }
}

fn frame_palette<'a>(
    indexed: &'a IndexedFrame,
    global: Option<&'a (Vec<[u8; 3]>, Option<u8>)>,
) -> &'a [[u8; 3]] {
    if indexed.local {
        &indexed.palette
    } else {
        global.map(|(palette, _)| palette.as_slice()).unwrap_or(&[])
    }
}

fn frame_display_rgba(indexed: &IndexedFrame, global: Option<&(Vec<[u8; 3]>, Option<u8>)>) -> Vec<u8> {
    let palette = frame_palette(indexed, global);
    let mut out = vec![0u8; indexed.indices.len() * 4];
    for (pixel, &index) in indexed.indices.iter().enumerate() {
        if indexed.transparent_index == Some(index) {
            continue;
        }
        let rgb = palette.get(usize::from(index)).copied().unwrap_or([0, 0, 0]);
        let offset = pixel * 4;
        out[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    out
}

fn frames_have_erasure(frames: &[GifFrameInput]) -> bool {
    for pair in frames.windows(2) {
        let prev = &pair[0].rgba;
        let cur = &pair[1].rgba;
        for (before, after) in prev.as_chunks::<4>().0.iter().zip(cur.as_chunks::<4>().0.iter()) {
            if before[3] >= 128 && after[3] < 128 {
                return true;
            }
        }
    }
    false
}

fn build_diff_frames(
    full_frames: &[IndexedFrame],
    global: Option<&(Vec<[u8; 3]>, Option<u8>)>,
    width: u32,
    height: u32,
) -> Option<Vec<IndexedFrame>> {
    if full_frames.is_empty() {
        return Some(Vec::new());
    }
    let w = width as usize;
    let h = height as usize;
    let displays: Vec<Vec<u8>> = full_frames
        .iter()
        .map(|frame| frame_display_rgba(frame, global))
        .collect();
    let mut out = Vec::with_capacity(full_frames.len());
    let first = &full_frames[0];
    out.push(IndexedFrame {
        indices: first.indices.clone(),
        palette: first.palette.clone(),
        transparent_index: first.transparent_index,
        local: first.local,
        left: 0,
        top: 0,
        width: width as u16,
        height: height as u16,
        disposal: 1,
    });
    for index in 1..full_frames.len() {
        let prev = &displays[index - 1];
        let cur = &displays[index];
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut any = false;
        for y in 0..h {
            for x in 0..w {
                let pixel = y * w + x;
                let offset = pixel * 4;
                if prev[offset..offset + 4] != cur[offset..offset + 4] {
                    any = true;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    if Some(full_frames[index].indices[pixel]) == full_frames[index].transparent_index {
                        return None;
                    }
                }
            }
        }
        let frame = &full_frames[index];
        let transparent = frame.transparent_index?;
        if !any {
            out.push(IndexedFrame {
                indices: vec![transparent],
                palette: frame.palette.clone(),
                transparent_index: Some(transparent),
                local: frame.local,
                left: 0,
                top: 0,
                width: 1,
                height: 1,
                disposal: 1,
            });
            continue;
        }
        let rect_w = max_x - min_x + 1;
        let rect_h = max_y - min_y + 1;
        let mut indices = Vec::with_capacity(rect_w * rect_h);
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let pixel = y * w + x;
                let offset = pixel * 4;
                if prev[offset..offset + 4] == cur[offset..offset + 4] {
                    indices.push(transparent);
                } else {
                    let frame_index = frame.indices[pixel];
                    if Some(frame_index) == frame.transparent_index {
                        return None;
                    }
                    indices.push(frame_index);
                }
            }
        }
        out.push(IndexedFrame {
            indices,
            palette: frame.palette.clone(),
            transparent_index: Some(transparent),
            local: frame.local,
            left: min_x as u16,
            top: min_y as u16,
            width: rect_w as u16,
            height: rect_h as u16,
            disposal: 1,
        });
    }
    Some(out)
}

/// Encodes an animated GIF89a.
pub fn encode_gif(
    frames: &[GifFrameInput],
    width: u32,
    height: u32,
    options: &GifOptions,
) -> CoreResult<GifEncodeResult> {
    if frames.is_empty() {
        return Err(invalid("GIF export requires at least one frame"));
    }
    if width == 0 || height == 0 || width > 65535 || height > 65535 {
        return Err(invalid("GIF dimensions must be in 1..=65535"));
    }
    if !(2..=256).contains(&options.max_colors) {
        return Err(invalid("max_colors must be in 2..=256"));
    }
    let pixel_count = width as usize * height as usize;
    for frame in frames {
        if frame.rgba.len() != pixel_count * 4 {
            return Err(invalid("GIF frame buffer does not match dimensions"));
        }
    }
    let limit = usize::from(options.max_colors);
    let mut warnings = Vec::new();
    let optimize_requested = options.optimize_frames && frames.len() > 1;
    let use_diff = optimize_requested && !frames_have_erasure(frames);
    let mut indexed_frames: Vec<IndexedFrame> = Vec::with_capacity(frames.len());
    let mut global_palette: Option<(Vec<[u8; 3]>, Option<u8>)> = None;
    let mut colors_reduced = false;
    let unique_colors = sorted_unique_colors(frames);
    let any_transparent = use_diff
        || frames
            .iter()
            .any(|f| f.rgba.as_chunks::<4>().0.iter().any(|c| c[3] < 128));
    let opaque_limit = if any_transparent {
        limit.saturating_sub(1).max(1)
    } else {
        limit
    };
    let full_frame = |indices: Vec<u8>,
                      palette: Vec<[u8; 3]>,
                      transparent_index: Option<u8>,
                      local: bool|
     -> IndexedFrame {
        IndexedFrame {
            indices,
            palette,
            transparent_index,
            local,
            left: 0,
            top: 0,
            width: width as u16,
            height: height as u16,
            disposal: if transparent_index.is_some() { 2 } else { 1 },
        }
    };
    match options.palette_mode {
        GifPaletteMode::Auto if unique_colors.len() <= opaque_limit => {
            let (palette, transparent, reduced) = build_global_palette(frames, limit, use_diff);
            colors_reduced |= reduced;
            global_palette = Some((palette.clone(), transparent));
            for frame in frames {
                let indices =
                    map_to_palette(&frame.rgba, width as usize, &palette, transparent, options.dither)?;
                indexed_frames.push(full_frame(indices, Vec::new(), transparent, false));
            }
        }
        GifPaletteMode::Global => {
            let (palette, transparent, reduced) = build_global_palette(frames, limit, use_diff);
            colors_reduced |= reduced;
            global_palette = Some((palette.clone(), transparent));
            for frame in frames {
                let indices =
                    map_to_palette(&frame.rgba, width as usize, &palette, transparent, options.dither)?;
                indexed_frames.push(full_frame(indices, Vec::new(), transparent, false));
            }
        }
        GifPaletteMode::Auto | GifPaletteMode::PerFrame => {
            for frame in frames {
                let frame_transparent = use_diff || frame.rgba.as_chunks::<4>().0.iter().any(|c| c[3] < 128);
                let (palette, transparent, reduced) =
                    quantize_frame_palette(&frame.rgba, limit, frame_transparent);
                colors_reduced |= reduced;
                let indices =
                    map_to_palette(&frame.rgba, width as usize, &palette, transparent, options.dither)?;
                indexed_frames.push(full_frame(indices, palette, transparent, true));
            }
        }
    }
    let (indexed_frames, optimized_frames) = if use_diff {
        match build_diff_frames(&indexed_frames, global_palette.as_ref(), width, height) {
            Some(diff) => (diff, true),
            None => (indexed_frames, false),
        }
    } else {
        (indexed_frames, false)
    };
    let per_frame_palettes = indexed_frames.iter().filter(|f| f.local).count() as u32;
    if colors_reduced {
        warnings.push(warning(
            "COLORS_REDUCED",
            "GIF palette was quantized with median cut",
            Some(JsonValue::object([
                ("unique_colors", (unique_colors.len() as u64).into()),
                ("max_colors", u64::from(options.max_colors).into()),
            ])),
        ));
    }
    let mut delays = Vec::with_capacity(frames.len());
    let mut total_duration_ms = 0u64;
    let mut delay_rounded = false;
    for frame in frames {
        let ms = u32::from(frame.duration_ms);
        let rounded = (ms + 5) / 10;
        let delay = rounded.clamp(1, 65_535) as u16;
        if rounded * 10 != ms || delay as u32 * 10 != ms {
            delay_rounded = true;
        }
        delays.push(delay);
        total_duration_ms += u64::from(frame.duration_ms);
    }
    if delay_rounded {
        warnings.push(warning(
            "GIF_DELAY_ROUNDED",
            "Frame delays were rounded to 1/100 s",
            None,
        ));
    }
    let global_for_header = match &global_palette {
        Some((palette, _)) => palette.clone(),
        None => vec![[0, 0, 0], [0, 0, 0]],
    };
    let gct_size = table_size(global_for_header.len());
    let mut out = Vec::new();
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&(width as u16).to_le_bytes());
    out.extend_from_slice(&(height as u16).to_le_bytes());
    let gct_bits = ceil_log2(gct_size).saturating_sub(1);
    out.push(0x80 | (0x70) | (gct_bits & 0x07)); // GCT flag + 8-bit color resolution + size
    out.push(0); // background color index
    out.push(0); // pixel aspect ratio
    append_palette(&mut out, &global_for_header);
    // Always emit the NETSCAPE2.0 loop extension so the requested loop count
    // (including 0 = endless) is preserved for decoders.
    out.extend_from_slice(&[0x21, 0xFF, 0x0B]);
    out.extend_from_slice(b"NETSCAPE2.0");
    out.extend_from_slice(&[0x03, 0x01]);
    out.extend_from_slice(&options.loop_count.to_le_bytes());
    out.push(0x00);
    for (frame_index, indexed) in indexed_frames.iter().enumerate() {
        let transparent = indexed.transparent_index.is_some();
        let disposal = indexed.disposal;
        out.extend_from_slice(&[0x21, 0xF9, 0x04]);
        let packed = (disposal << 2) | u8::from(transparent);
        out.push(packed);
        let delay = delays[frame_index];
        out.extend_from_slice(&delay.to_le_bytes());
        out.push(indexed.transparent_index.unwrap_or(0));
        out.push(0);
        // Image descriptor.
        out.push(0x2C);
        out.extend_from_slice(&indexed.left.to_le_bytes());
        out.extend_from_slice(&indexed.top.to_le_bytes());
        out.extend_from_slice(&indexed.width.to_le_bytes());
        out.extend_from_slice(&indexed.height.to_le_bytes());
        let palette_for_frame: &[[u8; 3]] = frame_palette(indexed, global_palette.as_ref());
        let frame_table_size = table_size(palette_for_frame.len());
        if indexed.local {
            let bits = ceil_log2(frame_table_size).saturating_sub(1);
            out.push(0x80 | (bits & 0x07));
            append_palette(&mut out, &indexed.palette);
        } else {
            out.push(0);
        }
        let min_code_size = ceil_log2(frame_table_size).max(2);
        out.push(min_code_size);
        let lzw = lzw_encode(&indexed.indices, min_code_size);
        write_sub_blocks(&mut out, &lzw);
    }
    out.push(0x3B);
    Ok(GifEncodeResult {
        bytes: out,
        width,
        height,
        frame_count: frames.len(),
        frame_delays_cs: delays,
        total_duration_ms,
        global_palette: global_palette.is_some(),
        per_frame_palettes,
        colors_reduced,
        dither: options.dither,
        optimized_frames,
        warnings,
    })
}

/// Minimal decoded GIF frame for verification.
#[derive(Clone, Debug)]
pub struct DecodedGifFrame {
    /// Palette indices (row-major, full logical screen; pixels outside the
    /// frame rectangle are placeholder zeros).
    pub indices: Vec<u8>,
    /// Palette as RGB triples.
    pub palette: Vec<[u8; 3]>,
    /// Transparent palette index, if any.
    pub transparent_index: Option<u8>,
    /// Frame delay in centiseconds.
    pub delay_cs: u16,
    /// Disposal method.
    pub disposal: u8,
    /// Left offset of the frame rectangle.
    pub left: u16,
    /// Top offset of the frame rectangle.
    pub top: u16,
    /// Width of the frame rectangle.
    pub width: u16,
    /// Height of the frame rectangle.
    pub height: u16,
}

/// Minimal decoded GIF structure for verification.
#[derive(Clone, Debug)]
pub struct DecodedGif {
    /// Screen width.
    pub width: u32,
    /// Screen height.
    pub height: u32,
    /// NETSCAPE loop count, if present.
    pub loop_count: Option<u16>,
    /// Frames.
    pub frames: Vec<DecodedGifFrame>,
}

impl DecodedGif {
    /// Returns the displayed RGBA8 frame after compositing frames `0..=index`
    /// according to frame rectangles, transparency and disposal methods
    /// (background restore for disposal 2 is transparent).
    pub fn frame_rgba(&self, index: usize) -> Vec<u8> {
        let target = &self.frames[index];
        let width = self.width as usize;
        let height = self.height as usize;
        let mut canvas = vec![0u8; width * height * 4];
        for (frame_index, frame) in self.frames.iter().enumerate().take(index + 1) {
            let saved = (frame.disposal == 3).then(|| canvas.clone());
            let left = frame.left as usize;
            let top = frame.top as usize;
            let frame_w = frame.width as usize;
            let frame_h = frame.height as usize;
            for row in 0..frame_h {
                let y = top + row;
                if y >= height {
                    continue;
                }
                for col in 0..frame_w {
                    let x = left + col;
                    if x >= width {
                        continue;
                    }
                    let palette_index = frame.indices[y * width + x];
                    if frame.transparent_index == Some(palette_index) {
                        continue;
                    }
                    let rgb = frame
                        .palette
                        .get(palette_index as usize)
                        .copied()
                        .unwrap_or([0, 0, 0]);
                    let offset = (y * width + x) * 4;
                    canvas[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
            if frame_index == index {
                return canvas;
            }
            match frame.disposal {
                2 => {
                    for row in 0..frame_h {
                        let y = top + row;
                        if y >= height {
                            continue;
                        }
                        for col in 0..frame_w {
                            let x = left + col;
                            if x >= width {
                                continue;
                            }
                            let offset = (y * width + x) * 4;
                            canvas[offset..offset + 4].copy_from_slice(&[0, 0, 0, 0]);
                        }
                    }
                }
                3 => {
                    if let Some(saved) = saved {
                        canvas = saved;
                    }
                }
                _ => {}
            }
        }
        let _ = target;
        canvas
    }
}

fn read_sub_blocks(bytes: &[u8], pos: &mut usize) -> CoreResult<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(&len) = bytes.get(*pos) else {
            return Err(CoreError::new(
                ErrorCode::FormatCorrupt,
                "Truncated GIF sub-block",
            ));
        };
        *pos += 1;
        if len == 0 {
            break;
        }
        let end = *pos + len as usize;
        let Some(chunk) = bytes.get(*pos..end) else {
            return Err(CoreError::new(
                ErrorCode::FormatCorrupt,
                "Truncated GIF sub-block data",
            ));
        };
        out.extend_from_slice(chunk);
        *pos = end;
    }
    Ok(out)
}

/// Minimal GIF parser/decoder used by tests and export verification.
pub fn parse_gif(bytes: &[u8], max_pixels: usize) -> CoreResult<DecodedGif> {
    parse_gif_with_limits(bytes, max_pixels, usize::MAX)
}

/// GIF parser/decoder with explicit canvas pixel and frame-count bounds.
///
/// Supports GIF87a/GIF89a, global and local color tables, transparency,
/// interlaced frames, frame rectangles, and disposal methods 0–3 through
/// [`DecodedGif::frame_rgba`].
pub fn parse_gif_with_limits(bytes: &[u8], max_pixels: usize, max_frames: usize) -> CoreResult<DecodedGif> {
    let corrupt = |message: &str| CoreError::new(ErrorCode::FormatCorrupt, message.to_string());
    if bytes.len() < 13 || (&bytes[0..6] != b"GIF89a" && &bytes[0..6] != b"GIF87a") {
        return Err(corrupt("Invalid GIF signature"));
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if width == 0 || height == 0 || (width as usize * height as usize) > max_pixels {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "GIF dimensions exceed limit",
        ));
    }
    let packed = bytes[10];
    let mut pos = 13usize;
    let mut global_palette: Vec<[u8; 3]> = Vec::new();
    if packed & 0x80 != 0 {
        let size = 1usize << (usize::from(packed & 0x07) + 1);
        let end = pos + size * 3;
        let Some(data) = bytes.get(pos..end) else {
            return Err(corrupt("Truncated GIF global palette"));
        };
        for rgb in data.as_chunks::<3>().0 {
            global_palette.push([rgb[0], rgb[1], rgb[2]]);
        }
        pos = end;
    }
    let mut loop_count = None;
    let mut frames = Vec::new();
    let mut pending_delay = 0u16;
    let mut pending_transparent: Option<u8> = None;
    let mut pending_disposal = 0u8;
    let mut saw_trailer = false;
    let pixel_count = width as usize * height as usize;
    while pos < bytes.len() {
        match bytes[pos] {
            0x3B => {
                saw_trailer = true;
                break;
            }
            0x21 => {
                let Some(&label) = bytes.get(pos + 1) else {
                    return Err(corrupt("Truncated GIF extension"));
                };
                pos += 2;
                match label {
                    0xF9 => {
                        let Some(&size) = bytes.get(pos) else {
                            return Err(corrupt("Truncated GCE"));
                        };
                        if size != 4 || pos + 6 > bytes.len() {
                            return Err(corrupt("Invalid GCE size"));
                        }
                        let data = &bytes[pos + 1..pos + 5];
                        let gce_packed = data[0];
                        pending_disposal = (gce_packed >> 2) & 0x07;
                        pending_delay = u16::from_le_bytes([data[1], data[2]]);
                        pending_transparent = if gce_packed & 1 != 0 { Some(data[3]) } else { None };
                        pos += 6;
                    }
                    0xFF => {
                        let Some(&size) = bytes.get(pos) else {
                            return Err(corrupt("Truncated application extension"));
                        };
                        pos += 1;
                        let Some(app_id) = bytes.get(pos..pos + size as usize) else {
                            return Err(corrupt("Truncated application id"));
                        };
                        let is_netscape = app_id == b"NETSCAPE2.0";
                        pos += size as usize;
                        let sub = read_sub_blocks(bytes, &mut pos)?;
                        if is_netscape && sub.len() >= 3 && sub[0] == 1 {
                            loop_count = Some(u16::from_le_bytes([sub[1], sub[2]]));
                        }
                    }
                    _ => {
                        let _ = read_sub_blocks(bytes, &mut pos)?;
                    }
                }
            }
            0x2C => {
                if pos + 10 > bytes.len() {
                    return Err(corrupt("Truncated image descriptor"));
                }
                let left = u16::from_le_bytes([bytes[pos + 1], bytes[pos + 2]]) as usize;
                let top = u16::from_le_bytes([bytes[pos + 3], bytes[pos + 4]]) as usize;
                let fw = u16::from_le_bytes([bytes[pos + 5], bytes[pos + 6]]) as usize;
                let fh = u16::from_le_bytes([bytes[pos + 7], bytes[pos + 8]]) as usize;
                let img_packed = bytes[pos + 9];
                pos += 10;
                let mut palette = global_palette.clone();
                if img_packed & 0x80 != 0 {
                    let size = 1usize << (usize::from(img_packed & 0x07) + 1);
                    let end = pos + size * 3;
                    let Some(data) = bytes.get(pos..end) else {
                        return Err(corrupt("Truncated GIF local palette"));
                    };
                    palette = data.as_chunks::<3>().0.to_vec();
                    pos = end;
                }
                if fw == 0 || fh == 0 {
                    return Err(corrupt("GIF frame has zero dimensions"));
                }
                let frame_pixels = fw
                    .checked_mul(fh)
                    .ok_or_else(|| corrupt("GIF frame dimensions overflow"))?;
                if frame_pixels > max_pixels {
                    return Err(CoreError::new(
                        ErrorCode::LimitExceeded,
                        "GIF frame dimensions exceed limit",
                    ));
                }
                if frames.len() >= max_frames {
                    return Err(CoreError::new(
                        ErrorCode::LimitExceeded,
                        "GIF frame count exceeds limit",
                    ));
                }
                let Some(&min_code_size) = bytes.get(pos) else {
                    return Err(corrupt("Missing GIF LZW min code size"));
                };
                pos += 1;
                let lzw = read_sub_blocks(bytes, &mut pos)?;
                let decoded_rows = lzw_decode(&lzw, min_code_size, frame_pixels)?;
                let frame_indices = if img_packed & 0x40 != 0 {
                    // GIF interlacing stores rows in four passes: 0/8, 4/8,
                    // 2/4, 1/2.
                    let mut reordered = vec![0u8; frame_pixels];
                    let mut source_row = 0usize;
                    for (start, step) in [(0usize, 8usize), (4, 8), (2, 4), (1, 2)] {
                        let mut row = start;
                        while row < fh {
                            let src = source_row * fw;
                            let dst = row * fw;
                            reordered[dst..dst + fw].copy_from_slice(&decoded_rows[src..src + fw]);
                            source_row += 1;
                            row += step;
                        }
                    }
                    reordered
                } else {
                    decoded_rows
                };
                let mut indices = vec![0u8; pixel_count];
                for row in 0..fh {
                    for col in 0..fw {
                        let dx = left + col;
                        let dy = top + row;
                        if dx < width as usize && dy < height as usize {
                            indices[dy * width as usize + dx] = frame_indices[row * fw + col];
                        }
                    }
                }
                frames.push(DecodedGifFrame {
                    indices,
                    palette,
                    transparent_index: pending_transparent,
                    delay_cs: pending_delay,
                    disposal: pending_disposal,
                    left: left as u16,
                    top: top as u16,
                    width: fw as u16,
                    height: fh as u16,
                });
                pending_delay = 0;
                pending_transparent = None;
                pending_disposal = 0;
            }
            _ => return Err(corrupt("Unknown GIF block introducer")),
        }
    }
    if !saw_trailer {
        return Err(corrupt("GIF is missing its trailer byte"));
    }
    if frames.is_empty() {
        return Err(corrupt("GIF contains no frames"));
    }
    Ok(DecodedGif {
        width,
        height,
        loop_count,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interlaced_gif_rows_are_reordered() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GIF89a");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&5u16.to_le_bytes());
        bytes.extend_from_slice(&[0x80, 0, 0]); // global palette, 2 colors
        bytes.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
        // Interlaced row order for height 5: rows 0, 4, 2, 1, 3.
        let row_for_y = |y: usize| -> [u8; 2] {
            if y.is_multiple_of(2) {
                [0, 1]
            } else {
                [1, 0]
            }
        };
        let mut interlaced_indices = Vec::new();
        for y in [0usize, 4, 2, 1, 3] {
            interlaced_indices.extend_from_slice(&row_for_y(y));
        }
        bytes.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 5, 0, 0x40]);
        bytes.push(2);
        let lzw = lzw_encode(&interlaced_indices, 2);
        write_sub_blocks(&mut bytes, &lzw);
        bytes.push(0x3B);
        let parsed = parse_gif_with_limits(&bytes, 100, 10).expect("parse interlaced gif");
        assert_eq!(parsed.frames.len(), 1);
        let rgba = parsed.frame_rgba(0);
        for y in 0..5 {
            let left = &rgba[(y * 2) * 4..(y * 2) * 4 + 4];
            let right = &rgba[(y * 2 + 1) * 4..(y * 2 + 1) * 4 + 4];
            if y.is_multiple_of(2) {
                assert_eq!(left, &[0, 0, 0, 255]);
                assert_eq!(right, &[255, 255, 255, 255]);
            } else {
                assert_eq!(left, &[255, 255, 255, 255]);
                assert_eq!(right, &[0, 0, 0, 255]);
            }
        }
        let limited = parse_gif_with_limits(&bytes, 10, 1).expect("one frame allowed");
        assert_eq!(limited.frames.len(), 1);
        let too_many_frames = parse_gif_with_limits(&bytes, 100, 0).expect_err("frame cap");
        assert_eq!(too_many_frames.code, ErrorCode::LimitExceeded);
    }
}
