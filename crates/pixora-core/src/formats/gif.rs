//! GIF89a animated export (global/per-frame palettes, median-cut
//! quantization, LZW) and a minimal parser/decoder used for verification.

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

/// GIF encoding options.
#[derive(Clone, Debug)]
pub struct GifOptions {
    /// NETSCAPE2.0 loop count (`0` = forever).
    pub loop_count: u16,
    /// Maximum palette colors including the transparent entry (2..=256).
    pub max_colors: u16,
    /// Palette selection mode.
    pub palette_mode: GifPaletteMode,
}

impl Default for GifOptions {
    fn default() -> Self {
        Self {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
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
}

fn map_to_palette(rgba: &[u8], palette: &[[u8; 3]], transparent_index: Option<u8>) -> CoreResult<Vec<u8>> {
    let colors: Vec<Rgba8> = palette
        .iter()
        .map(|rgb| Rgba8::new(rgb[0], rgb[1], rgb[2], 255))
        .collect();
    let mut cache: BTreeMap<[u8; 3], u8> = BTreeMap::new();
    for (index, rgb) in palette.iter().enumerate() {
        cache.insert(*rgb, index as u8);
    }
    let mut indices = Vec::with_capacity(rgba.len() / 4);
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
            let index =
                nearest_index_in_slice(target, &colors).ok_or_else(|| invalid("Palette is empty"))? as u8;
            cache.insert(key, index);
            indices.push(index);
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

fn build_global_palette(frames: &[GifFrameInput], limit: usize) -> (Vec<[u8; 3]>, Option<u8>, bool) {
    let any_transparent = frames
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
    let mut indexed_frames: Vec<IndexedFrame> = Vec::with_capacity(frames.len());
    let mut global_palette: Option<(Vec<[u8; 3]>, Option<u8>)> = None;
    let mut colors_reduced = false;
    let unique_colors = sorted_unique_colors(frames);
    let any_transparent = frames
        .iter()
        .any(|f| f.rgba.as_chunks::<4>().0.iter().any(|c| c[3] < 128));
    let opaque_limit = if any_transparent {
        limit.saturating_sub(1).max(1)
    } else {
        limit
    };
    match options.palette_mode {
        GifPaletteMode::Auto if unique_colors.len() <= opaque_limit => {
            let (palette, transparent, reduced) = build_global_palette(frames, limit);
            colors_reduced |= reduced;
            global_palette = Some((palette.clone(), transparent));
            for frame in frames {
                let indices = map_to_palette(&frame.rgba, &palette, transparent)?;
                indexed_frames.push(IndexedFrame {
                    indices,
                    palette: Vec::new(),
                    transparent_index: transparent,
                    local: false,
                });
            }
        }
        GifPaletteMode::Global => {
            let (palette, transparent, reduced) = build_global_palette(frames, limit);
            colors_reduced |= reduced;
            global_palette = Some((palette.clone(), transparent));
            for frame in frames {
                let indices = map_to_palette(&frame.rgba, &palette, transparent)?;
                indexed_frames.push(IndexedFrame {
                    indices,
                    palette: Vec::new(),
                    transparent_index: transparent,
                    local: false,
                });
            }
        }
        GifPaletteMode::Auto | GifPaletteMode::PerFrame => {
            for frame in frames {
                let frame_transparent = frame.rgba.as_chunks::<4>().0.iter().any(|c| c[3] < 128);
                let (palette, transparent, reduced) =
                    quantize_frame_palette(&frame.rgba, limit, frame_transparent);
                colors_reduced |= reduced;
                let indices = map_to_palette(&frame.rgba, &palette, transparent)?;
                indexed_frames.push(IndexedFrame {
                    indices,
                    palette,
                    transparent_index: transparent,
                    local: true,
                });
            }
        }
    }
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
        let disposal = if transparent { 2u8 } else { 1u8 };
        out.extend_from_slice(&[0x21, 0xF9, 0x04]);
        let packed = (disposal << 2) | u8::from(transparent);
        out.push(packed);
        let delay = delays[frame_index];
        out.extend_from_slice(&delay.to_le_bytes());
        out.push(indexed.transparent_index.unwrap_or(0));
        out.push(0);
        // Image descriptor.
        out.push(0x2C);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(width as u16).to_le_bytes());
        out.extend_from_slice(&(height as u16).to_le_bytes());
        let palette_for_frame: &[[u8; 3]] = if indexed.local {
            &indexed.palette
        } else {
            global_palette.as_ref().map(|(p, _)| p.as_slice()).unwrap_or(&[])
        };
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
        warnings,
    })
}

/// Minimal decoded GIF frame for verification.
#[derive(Clone, Debug)]
pub struct DecodedGifFrame {
    /// Palette indices (row-major, full logical screen).
    pub indices: Vec<u8>,
    /// Palette as RGB triples.
    pub palette: Vec<[u8; 3]>,
    /// Transparent palette index, if any.
    pub transparent_index: Option<u8>,
    /// Frame delay in centiseconds.
    pub delay_cs: u16,
    /// Disposal method.
    pub disposal: u8,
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
    /// Converts frame `index` indices to RGBA8 (transparent pixels alpha 0).
    pub fn frame_rgba(&self, index: usize) -> Vec<u8> {
        let frame = &self.frames[index];
        let mut out = vec![0u8; (self.width * self.height * 4) as usize];
        for (pixel_index, &palette_index) in frame.indices.iter().enumerate() {
            if frame.transparent_index == Some(palette_index) {
                continue;
            }
            let rgb = frame
                .palette
                .get(palette_index as usize)
                .copied()
                .unwrap_or([0, 0, 0]);
            let offset = pixel_index * 4;
            out[offset] = rgb[0];
            out[offset + 1] = rgb[1];
            out[offset + 2] = rgb[2];
            out[offset + 3] = 255;
        }
        out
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
                let Some(&min_code_size) = bytes.get(pos) else {
                    return Err(corrupt("Missing GIF LZW min code size"));
                };
                pos += 1;
                let lzw = read_sub_blocks(bytes, &mut pos)?;
                let frame_indices = lzw_decode(&lzw, min_code_size, fw * fh)?;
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
