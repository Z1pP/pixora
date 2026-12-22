//! Dependency-free PNG encoder/decoder (CRC32 IEEE, zlib/DEFLATE via
//! `formats::compression`).
//!
//! Reader: color types 0/2/3/4/6, bit depth 8 (plus 1/2/4-bit grayscale and
//! indexed), tRNS, CRC/bounds/limit checks; 16-bit and Adam7 interlace are
//! rejected with `FORMAT_UNSUPPORTED`.
//!
//! Writer: RGBA8 (type 6), RGB8 (type 2), Indexed8 (type 3 + PLTE/tRNS) and
//! Grayscale/GrayAlpha (types 0/4), filter type 0, deterministic DEFLATE
//! (LZ77 + fixed/dynamic Huffman).

use std::collections::BTreeMap;

use crate::color::Rgba8;
use crate::util::{CoreError, CoreResult, ErrorCode};

use super::compression::{crc32_ieee, zlib_compress, zlib_decompress};

/// PNG signature bytes.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Decoded indexed PNG payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngIndexedData {
    /// One palette index per pixel (row-major).
    pub indices: Vec<u8>,
    /// Palette entries with tRNS alpha applied.
    pub palette: Vec<Rgba8>,
    /// Transparent index when exactly one entry is fully transparent.
    pub transparent_index: Option<u8>,
}

/// Decoded PNG image (always expanded to RGBA8; grayscale/indexed raw data is
/// preserved when present).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngDecoded {
    /// Image width.
    pub width: u32,
    /// Image height.
    pub height: u32,
    /// PNG color type (0/2/3/4/6).
    pub color_type: u8,
    /// PNG bit depth (1/2/4/8).
    pub bit_depth: u8,
    /// Straight RGBA8 pixels (row-major).
    pub rgba: Vec<u8>,
    /// Grayscale samples and alpha samples (for color types 0/4).
    pub gray: Option<(Vec<u8>, Vec<u8>)>,
    /// Indexed payload (for color type 3).
    pub indexed: Option<PngIndexedData>,
    /// Text metadata chunks (`tEXt` keyword -> text).
    pub text: BTreeMap<String, String>,
}

fn corrupt(message: impl Into<String>) -> CoreError {
    CoreError::new(
        ErrorCode::FormatCorrupt,
        format!("Invalid PNG: {}", message.into()),
    )
}

fn unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new(
        ErrorCode::FormatUnsupported,
        format!("Unsupported PNG: {}", message.into()),
    )
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Result<u32, CoreError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| corrupt("truncated chunk header"))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Decodes a PNG file with an explicit decompressed-data limit (bytes).
pub fn decode_png(bytes: &[u8], max_uncompressed: u64) -> CoreResult<PngDecoded> {
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err(corrupt("bad PNG signature"));
    }
    let mut pos = 8usize;
    let mut ihdr: Option<(u32, u32, u8, u8, u8, u8, u8)> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut idat: Vec<u8> = Vec::new();
    let mut text = BTreeMap::new();
    let mut saw_iend = false;
    while pos + 8 <= bytes.len() {
        let len = read_be_u32(bytes, pos)? as usize;
        let kind_start = pos + 4;
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| corrupt("chunk length overflow"))?;
        let crc_end = data_end
            .checked_add(4)
            .ok_or_else(|| corrupt("chunk length overflow"))?;
        if crc_end > bytes.len() {
            return Err(corrupt("truncated chunk"));
        }
        let kind = &bytes[kind_start..kind_start + 4];
        let data = &bytes[data_start..data_end];
        let stored_crc = read_be_u32(bytes, data_end)?;
        let computed_crc = crc32_ieee(&bytes[kind_start..data_end]);
        if stored_crc != computed_crc {
            return Err(corrupt(format!(
                "CRC mismatch in chunk {}",
                String::from_utf8_lossy(kind)
            )));
        }
        match kind {
            b"IHDR" => {
                if data.len() != 13 || ihdr.is_some() {
                    return Err(corrupt("invalid IHDR chunk"));
                }
                let width = read_be_u32(data, 0)?;
                let height = read_be_u32(data, 4)?;
                if width == 0 || height == 0 {
                    return Err(corrupt("zero PNG dimensions"));
                }
                ihdr = Some((width, height, data[8], data[9], data[10], data[11], data[12]));
            }
            b"PLTE" => {
                if !data.len().is_multiple_of(3) || data.is_empty() || data.len() > 768 {
                    return Err(corrupt("invalid PLTE length"));
                }
                let entries = data.as_chunks::<3>().0.to_vec();
                palette = Some(entries);
            }
            b"tRNS" => {
                trns = Some(data.to_vec());
            }
            b"IDAT" => {
                if ihdr.is_none() {
                    return Err(corrupt("IDAT before IHDR"));
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => {
                if !data.is_empty() {
                    return Err(corrupt("non-empty IEND"));
                }
                saw_iend = true;
                break;
            }
            b"tEXt" => {
                if let Some(nul) = data.iter().position(|&b| b == 0) {
                    let key = String::from_utf8_lossy(&data[..nul]).to_string();
                    let value = String::from_utf8_lossy(&data[nul + 1..]).to_string();
                    text.insert(key, value);
                }
            }
            _ => {
                let critical = kind[0].is_ascii_uppercase();
                if critical && kind != b"PLTE" {
                    return Err(unsupported(format!(
                        "unknown critical chunk {}",
                        String::from_utf8_lossy(kind)
                    )));
                }
            }
        }
        pos = crc_end;
    }
    if !saw_iend {
        return Err(corrupt("missing IEND chunk"));
    }
    let (width, height, bit_depth, color_type, compression, filter, interlace) =
        ihdr.ok_or_else(|| corrupt("missing IHDR chunk"))?;
    if compression != 0 || filter != 0 {
        return Err(corrupt("unsupported PNG compression/filter method"));
    }
    if interlace != 0 {
        return Err(unsupported("Adam7 interlace is not supported in v1.0"));
    }
    if bit_depth == 16 {
        return Err(unsupported("16-bit PNG is not supported in v1.0"));
    }
    let channels = match color_type {
        0 => 1u64,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        other => return Err(corrupt(format!("invalid PNG color type {other}"))),
    };
    let depth_ok = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => bit_depth == 8,
        _ => false,
    };
    if !depth_ok {
        return Err(unsupported(format!(
            "PNG color type {color_type} with bit depth {bit_depth}"
        )));
    }
    if color_type == 3 && palette.is_none() {
        return Err(corrupt("indexed PNG without PLTE"));
    }
    let row_bits = u64::from(width) * u64::from(bit_depth) * channels;
    let row_bytes = row_bits.div_ceil(8) as usize;
    let expected_raw = (row_bytes + 1)
        .checked_mul(height as usize)
        .ok_or_else(|| corrupt("PNG dimensions overflow"))?;
    if expected_raw as u64 > max_uncompressed {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!("PNG decompressed size {expected_raw} exceeds limit {max_uncompressed}"),
        )
        .with_details(crate::util::JsonValue::object([
            ("limit", max_uncompressed.into()),
            ("actual", (expected_raw as u64).into()),
        ])));
    }
    let raw = zlib_decompress(&idat, max_uncompressed as usize)?;
    if raw.len() != expected_raw {
        return Err(corrupt(format!(
            "decompressed IDAT size {} does not match expected {expected_raw}",
            raw.len()
        )));
    }
    let bpp = ((channels * u64::from(bit_depth)).div_ceil(8)).max(1) as usize;
    let mut pixels = vec![0u8; row_bytes * height as usize];
    for y in 0..height as usize {
        let row_start = y * (row_bytes + 1);
        let filter_type = raw[row_start];
        let src = &raw[row_start + 1..row_start + 1 + row_bytes];
        let dst_start = y * row_bytes;
        for x in 0..row_bytes {
            let prev_row_byte = if y > 0 {
                pixels[dst_start - row_bytes + x]
            } else {
                0
            };
            let left = if x >= bpp { pixels[dst_start + x - bpp] } else { 0 };
            let up_left = if y > 0 && x >= bpp {
                pixels[dst_start - row_bytes + x - bpp]
            } else {
                0
            };
            let value = src[x];
            let recon = match filter_type {
                0 => value,
                1 => value.wrapping_add(left),
                2 => value.wrapping_add(prev_row_byte),
                3 => value.wrapping_add(((u16::from(left) + u16::from(prev_row_byte)) / 2) as u8),
                4 => value.wrapping_add(paeth(left, prev_row_byte, up_left)),
                other => return Err(corrupt(format!("invalid PNG filter type {other}"))),
            };
            pixels[dst_start + x] = recon;
        }
    }
    let pixel_count = width as usize * height as usize;
    let max_sample = ((1u16 << bit_depth) - 1) as u8;
    let scale = |sample: u8| -> u8 {
        if bit_depth == 8 {
            sample
        } else {
            ((u16::from(sample) * 255) / u16::from(max_sample)) as u8
        }
    };
    let sample_at = |row: &[u8], index: usize| -> u8 {
        match bit_depth {
            8 => row[index],
            depth => {
                let bits_per = usize::from(depth);
                let bit_pos = index * bits_per;
                let byte = row[bit_pos / 8];
                let shift = 8 - bits_per - (bit_pos % 8);
                (byte >> shift) & max_sample
            }
        }
    };
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    let mut gray_data: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut indexed_data: Option<PngIndexedData> = None;
    match color_type {
        0 => {
            let trns_gray = trns
                .as_ref()
                .filter(|t| t.len() == 2)
                .map(|t| u16::from_be_bytes([t[0], t[1]]) as u8);
            let mut values = Vec::with_capacity(pixel_count);
            let mut alphas = Vec::with_capacity(pixel_count);
            for y in 0..height as usize {
                let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..width as usize {
                    let raw_sample = sample_at(row, x);
                    let v = scale(raw_sample);
                    let a = if trns_gray == Some(raw_sample) { 0 } else { 255 };
                    values.push(v);
                    alphas.push(a);
                    rgba.extend_from_slice(&[v, v, v, a]);
                }
            }
            gray_data = Some((values, alphas));
        }
        2 => {
            let trns_rgb = trns.as_ref().filter(|t| t.len() == 6).map(|t| {
                [
                    u16::from_be_bytes([t[0], t[1]]) as u8,
                    u16::from_be_bytes([t[2], t[3]]) as u8,
                    u16::from_be_bytes([t[4], t[5]]) as u8,
                ]
            });
            for y in 0..height as usize {
                let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..width as usize {
                    let r = row[x * 3];
                    let g = row[x * 3 + 1];
                    let b = row[x * 3 + 2];
                    let a = if trns_rgb == Some([r, g, b]) { 0 } else { 255 };
                    rgba.extend_from_slice(&[r, g, b, a]);
                }
            }
        }
        3 => {
            let plte = palette.as_ref().expect("PLTE checked");
            let mut entries = Vec::with_capacity(plte.len());
            for (index, rgb) in plte.iter().enumerate() {
                let alpha = trns.as_ref().and_then(|t| t.get(index).copied()).unwrap_or(255);
                entries.push(Rgba8::new(rgb[0], rgb[1], rgb[2], alpha));
            }
            let alpha_zero: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, c)| c.a == 0)
                .map(|(i, _)| i)
                .collect();
            let transparent_index = if alpha_zero.len() == 1 {
                Some(alpha_zero[0] as u8)
            } else {
                None
            };
            let mut indices = Vec::with_capacity(pixel_count);
            for y in 0..height as usize {
                let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..width as usize {
                    let idx = sample_at(row, x);
                    indices.push(idx);
                    let color = entries
                        .get(usize::from(idx))
                        .copied()
                        .ok_or_else(|| corrupt("palette index out of range"))?;
                    rgba.extend_from_slice(&[color.r, color.g, color.b, color.a]);
                }
            }
            indexed_data = Some(PngIndexedData {
                indices,
                palette: entries,
                transparent_index,
            });
        }
        4 => {
            let mut values = Vec::with_capacity(pixel_count);
            let mut alphas = Vec::with_capacity(pixel_count);
            for y in 0..height as usize {
                let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..width as usize {
                    let v = row[x * 2];
                    let a = row[x * 2 + 1];
                    values.push(v);
                    alphas.push(a);
                    rgba.extend_from_slice(&[v, v, v, a]);
                }
            }
            gray_data = Some((values, alphas));
        }
        6 => {
            rgba = pixels;
        }
        _ => unreachable!(),
    }
    Ok(PngDecoded {
        width,
        height,
        color_type,
        bit_depth,
        rgba,
        gray: gray_data,
        indexed: indexed_data,
        text,
    })
}

fn encode_png_raw(
    width: u32,
    height: u32,
    color_type: u8,
    bit_depth: u8,
    raw_scanlines: &[u8],
    plte: Option<&[[u8; 3]]>,
    trns: Option<&[u8]>,
) -> Vec<u8> {
    let row_bytes = raw_scanlines.len().checked_div(height as usize).unwrap_or(0);
    let mut filtered = Vec::with_capacity(raw_scanlines.len() + height as usize);
    for y in 0..height as usize {
        filtered.push(0);
        let start = y * row_bytes;
        filtered.extend_from_slice(&raw_scanlines[start..start + row_bytes]);
    }
    let idat = zlib_compress(&filtered);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(bit_depth);
    ihdr.push(color_type);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    let mut out = Vec::with_capacity(64 + idat.len());
    out.extend_from_slice(&PNG_SIGNATURE);
    write_chunk(&mut out, b"IHDR", &ihdr);
    if let Some(palette) = plte {
        let mut bytes = Vec::with_capacity(palette.len() * 3);
        for entry in palette {
            bytes.extend_from_slice(entry);
        }
        write_chunk(&mut out, b"PLTE", &bytes);
    }
    if let Some(trns) = trns {
        write_chunk(&mut out, b"tRNS", trns);
    }
    write_chunk(&mut out, b"IDAT", &idat);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

/// Encodes straight RGBA8 pixels as a valid PNG (color type 6, filter 0).
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8], _level: u8) -> CoreResult<Vec<u8>> {
    if rgba.len() != width as usize * height as usize * 4 {
        return Err(core_invalid("RGBA buffer length does not match dimensions"));
    }
    Ok(encode_png_raw(width, height, 6, 8, rgba, None, None))
}

/// Encodes RGB8 pixels as a valid PNG (color type 2, filter 0).
pub fn encode_png_rgb(width: u32, height: u32, rgb: &[u8], _level: u8) -> CoreResult<Vec<u8>> {
    if rgb.len() != width as usize * height as usize * 3 {
        return Err(core_invalid("RGB buffer length does not match dimensions"));
    }
    Ok(encode_png_raw(width, height, 2, 8, rgb, None, None))
}

/// Encodes an indexed PNG (color type 3, bit depth 8) with PLTE/tRNS.
pub fn encode_png_indexed(
    width: u32,
    height: u32,
    indices: &[u8],
    palette: &[Rgba8],
    transparent_index: Option<u8>,
    _level: u8,
) -> CoreResult<Vec<u8>> {
    if indices.len() != width as usize * height as usize {
        return Err(core_invalid("index buffer length does not match dimensions"));
    }
    if palette.is_empty() || palette.len() > 256 {
        return Err(core_invalid("indexed palette must contain 1..=256 entries"));
    }
    for &index in indices {
        if usize::from(index) >= palette.len() {
            return Err(core_invalid("index exceeds palette length"));
        }
    }
    let plte: Vec<[u8; 3]> = palette.iter().map(|c| [c.r, c.g, c.b]).collect();
    let mut trns: Vec<u8> = palette.iter().map(|c| c.a).collect();
    if let Some(transparent) = transparent_index {
        if let Some(entry) = trns.get_mut(usize::from(transparent)) {
            *entry = 0;
        }
    }
    while trns.last() == Some(&255) {
        trns.pop();
    }
    let trns_opt = if trns.is_empty() { None } else { Some(trns) };
    Ok(encode_png_raw(
        width,
        height,
        3,
        8,
        indices,
        Some(&plte),
        trns_opt.as_deref(),
    ))
}

/// Encodes grayscale pixels (optional alpha channel) as PNG color type 0/4.
pub fn encode_png_gray(
    width: u32,
    height: u32,
    values: &[u8],
    alpha: Option<&[u8]>,
    _level: u8,
) -> CoreResult<Vec<u8>> {
    let count = width as usize * height as usize;
    if values.len() != count {
        return Err(core_invalid("grayscale buffer length does not match dimensions"));
    }
    match alpha {
        None => Ok(encode_png_raw(width, height, 0, 8, values, None, None)),
        Some(alpha_values) => {
            if alpha_values.len() != count {
                return Err(core_invalid("alpha buffer length does not match dimensions"));
            }
            let mut raw = Vec::with_capacity(count * 2);
            for (v, a) in values.iter().zip(alpha_values.iter()) {
                raw.push(*v);
                raw.push(*a);
            }
            Ok(encode_png_raw(width, height, 4, 8, &raw, None, None))
        }
    }
}

fn core_invalid(message: &str) -> CoreError {
    CoreError::new(ErrorCode::InvalidArgument, message.to_string())
}
