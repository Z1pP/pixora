//! Palette codecs: GPL (GIMP), ACT (Adobe Color Table), JASC-PAL,
//! RIFF PAL, raw COL (768 bytes) and Lospec HEX.

use crate::color::{Palette, PaletteEntry, Rgba8};
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// Supported palette codec formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteFormat {
    /// GIMP Palette (`.gpl`).
    Gpl,
    /// Adobe Color Table (`.act`).
    Act,
    /// JASC-PAL (`.pal`).
    JascPal,
    /// Microsoft RIFF PAL (`.pal`).
    RiffPal,
    /// Raw 768-byte RGB palette (`.col`).
    Col,
    /// Lospec hex list (`.hex`).
    Hex,
}

impl PaletteFormat {
    /// Canonical lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            PaletteFormat::Gpl => "gpl",
            PaletteFormat::Act => "act",
            PaletteFormat::JascPal => "jasc_pal",
            PaletteFormat::RiffPal => "riff_pal",
            PaletteFormat::Col => "col",
            PaletteFormat::Hex => "hex",
        }
    }

    /// File extension used for exports and probes.
    pub const fn extension(self) -> &'static str {
        match self {
            PaletteFormat::Gpl => "gpl",
            PaletteFormat::Act => "act",
            PaletteFormat::JascPal | PaletteFormat::RiffPal => "pal",
            PaletteFormat::Col => "col",
            PaletteFormat::Hex => "hex",
        }
    }

    /// Parses a format name (`gpl`, `act`, `pal`/`jasc_pal`, `riff_pal`, `col`, `hex`).
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input.to_ascii_lowercase().as_str() {
            "gpl" | "gimp" => Ok(PaletteFormat::Gpl),
            "act" => Ok(PaletteFormat::Act),
            "pal" | "jasc_pal" | "jasc-pal" | "jasc" => Ok(PaletteFormat::JascPal),
            "riff_pal" | "riff-pal" | "riff" => Ok(PaletteFormat::RiffPal),
            "col" => Ok(PaletteFormat::Col),
            "hex" | "lospec" => Ok(PaletteFormat::Hex),
            other => Err(CoreError::new(
                ErrorCode::FormatUnsupported,
                format!("Unsupported palette format: {other:?}"),
            )
            .with_details(JsonValue::object([("format", other.to_string().into())]))),
        }
    }
}

/// Decoded palette and non-fatal warnings.
#[derive(Clone, Debug)]
pub struct PaletteDecodeResult {
    /// Palette entries.
    pub entries: Vec<PaletteEntry>,
    /// Non-fatal warnings (`ALPHA_DROPPED`, `PALETTE_NAMES_DROPPED`, ...).
    pub warnings: Vec<JsonValue>,
}

fn corrupt(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatCorrupt, message.into())
}

fn warning(code: &str, message: impl Into<String>) -> JsonValue {
    JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.into().into()),
        ("severity", "warning".into()),
    ])
}

/// Probes a palette format from extension and magic bytes.
pub fn probe_palette_format(extension: Option<&str>, bytes: &[u8]) -> Option<PaletteFormat> {
    if bytes.starts_with(b"GIMP Palette") {
        return Some(PaletteFormat::Gpl);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"PAL ") {
        return Some(PaletteFormat::RiffPal);
    }
    if bytes.starts_with(b"JASC-PAL") {
        return Some(PaletteFormat::JascPal);
    }
    let ext = extension.unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "gpl" => Some(PaletteFormat::Gpl),
        "act" => Some(PaletteFormat::Act),
        "pal" => {
            if bytes.starts_with(b"RIFF") {
                Some(PaletteFormat::RiffPal)
            } else {
                Some(PaletteFormat::JascPal)
            }
        }
        "col" => Some(PaletteFormat::Col),
        "hex" => Some(PaletteFormat::Hex),
        _ => None,
    }
}

fn decode_text(bytes: &[u8]) -> CoreResult<String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8(bytes.to_vec()).map_err(|_| corrupt("Palette text is not valid UTF-8"))
}

fn parse_u8_component(text: &str, what: &str) -> CoreResult<u8> {
    text.parse::<u16>()
        .ok()
        .filter(|v| *v <= 255)
        .map(|v| v as u8)
        .ok_or_else(|| corrupt(format!("Invalid {what} component {text:?}")))
}

fn decode_gpl(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    let text = decode_text(bytes)?;
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("").trim();
    if first != "GIMP Palette" {
        return Err(corrupt("Not a GIMP palette (missing 'GIMP Palette' header)"));
    }
    let mut entries = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("Name:") || trimmed.starts_with("Columns:") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let r_text = parts.next().ok_or_else(|| corrupt("GPL entry missing red"))?;
        let g_text = parts.next().ok_or_else(|| corrupt("GPL entry missing green"))?;
        let b_text = parts.next().ok_or_else(|| corrupt("GPL entry missing blue"))?;
        let r = parse_u8_component(r_text, "red")?;
        let g = parse_u8_component(g_text, "green")?;
        let b = parse_u8_component(b_text, "blue")?;
        let mut a = 255u8;
        let mut name_parts: Vec<&str> = parts.collect();
        if let Some(first_name) = name_parts.first() {
            if let Ok(alpha) = first_name.parse::<u16>() {
                if alpha <= 255 && (name_parts.len() > 1 || name_parts.len() == 1) {
                    // Ambiguous: accept a 4th numeric column as alpha only when it
                    // parses as 0..=255 and is followed by a name or alone.
                    if first_name.len() <= 3 && first_name.chars().all(|c| c.is_ascii_digit()) {
                        // If it looks like a name word (e.g. "255"), still treat as alpha.
                        a = alpha as u8;
                        name_parts.remove(0);
                    }
                }
            }
        }
        let name = if name_parts.is_empty() {
            None
        } else {
            Some(name_parts.join(" "))
        };
        if entries.len() >= 256 {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                "Palette cannot contain more than 256 entries",
            ));
        }
        entries.push(PaletteEntry {
            color: Rgba8::new(r, g, b, a),
            name,
        });
    }
    if entries.is_empty() {
        return Err(corrupt("GPL palette contains no colors"));
    }
    Ok(PaletteDecodeResult {
        entries,
        warnings: Vec::new(),
    })
}

fn decode_act(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    if bytes.len() != 768 && bytes.len() != 772 {
        return Err(corrupt("ACT palette must be 768 or 772 bytes"));
    }
    let count = if bytes.len() == 768 {
        256usize
    } else {
        let count = u16::from_be_bytes([bytes[768], bytes[769]]) as usize;
        if count == 0 || count > 256 {
            return Err(corrupt(format!("Invalid ACT color count {count}")));
        }
        count
    };
    let transparent = if bytes.len() == 772 {
        let value = u16::from_be_bytes([bytes[770], bytes[771]]);
        if value < count as u16 {
            Some(value as usize)
        } else {
            None
        }
    } else {
        None
    };
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let r = bytes[index * 3];
        let g = bytes[index * 3 + 1];
        let b = bytes[index * 3 + 2];
        let a = if Some(index) == transparent { 0 } else { 255 };
        entries.push(PaletteEntry::new(Rgba8::new(r, g, b, a)));
    }
    Ok(PaletteDecodeResult {
        entries,
        warnings: Vec::new(),
    })
}

fn decode_jasc_pal(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    let text = decode_text(bytes)?;
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("JASC-PAL") {
        return Err(corrupt("Not a JASC-PAL palette"));
    }
    let version = lines.next().unwrap_or("").trim();
    if version != "0100" {
        return Err(corrupt(format!("Unsupported JASC-PAL version {version:?}")));
    }
    let count_text = lines.next().unwrap_or("").trim();
    let count = count_text
        .parse::<usize>()
        .map_err(|_| corrupt("Invalid JASC-PAL entry count"))?;
    if count > 256 {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "Palette cannot contain more than 256 entries",
        ));
    }
    let mut entries = Vec::with_capacity(count);
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if entries.len() >= count {
            break;
        }
        let mut parts = trimmed.split_whitespace();
        let r = parse_u8_component(parts.next().unwrap_or(""), "red")?;
        let g = parse_u8_component(parts.next().unwrap_or(""), "green")?;
        let b = parse_u8_component(parts.next().unwrap_or(""), "blue")?;
        entries.push(PaletteEntry::new(Rgba8::new(r, g, b, 255)));
    }
    if entries.len() != count || count == 0 {
        return Err(corrupt("JASC-PAL entry count mismatch"));
    }
    Ok(PaletteDecodeResult {
        entries,
        warnings: Vec::new(),
    })
}

fn decode_riff_pal(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    if bytes.len() < 24 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"PAL " {
        return Err(corrupt("Not a RIFF PAL palette"));
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size + 8 > bytes.len() || riff_size < 4 {
        return Err(corrupt("Invalid RIFF PAL size"));
    }
    let mut pos = 12usize;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() && pos + 8 <= riff_size + 8 {
        let id = &bytes[pos..pos + 4];
        let size =
            u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        let start = pos + 8;
        let end = start
            .checked_add(size)
            .ok_or_else(|| corrupt("RIFF chunk overflow"))?;
        if end > bytes.len() {
            return Err(corrupt("Truncated RIFF chunk"));
        }
        if id == b"data" {
            data = Some(&bytes[start..end]);
            break;
        }
        pos = end + (size & 1);
    }
    let data = data.ok_or_else(|| corrupt("RIFF PAL has no data chunk"))?;
    if data.len() < 4 {
        return Err(corrupt("RIFF PAL data chunk too short"));
    }
    let version = u16::from_le_bytes([data[0], data[1]]);
    if version != 0x0300 {
        return Err(corrupt(format!("Unsupported RIFF PAL version {version:#x}")));
    }
    let count = u16::from_le_bytes([data[2], data[3]]) as usize;
    if count > 256 || data.len() < 4 + count * 4 {
        return Err(corrupt("RIFF PAL entry count mismatch"));
    }
    let mut entries = Vec::with_capacity(count);
    for chunk in data[4..4 + count * 4].as_chunks::<4>().0 {
        entries.push(PaletteEntry::new(Rgba8::new(chunk[0], chunk[1], chunk[2], 255)));
    }
    Ok(PaletteDecodeResult {
        entries,
        warnings: Vec::new(),
    })
}

fn decode_col(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    let (count, rgb) = if bytes.len() == 768 {
        (256usize, bytes)
    } else if bytes.len() == 772 {
        let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        if count == 0 || count > 256 {
            return Err(corrupt("Invalid COL color count"));
        }
        (count, &bytes[4..])
    } else {
        return Err(corrupt("COL palette must be 768 or 772 bytes"));
    };
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        entries.push(PaletteEntry::new(Rgba8::new(
            rgb[index * 3],
            rgb[index * 3 + 1],
            rgb[index * 3 + 2],
            255,
        )));
    }
    Ok(PaletteDecodeResult {
        entries,
        warnings: Vec::new(),
    })
}

fn decode_hex(bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    let text = decode_text(bytes)?;
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut skipped_alpha = false;
    for raw_line in text.lines() {
        let mut line = raw_line.trim();
        if let Some(pos) = line.find("//") {
            line = line[..pos].trim();
        }
        if let Some(pos) = line.find(';') {
            line = line[..pos].trim();
        }
        if let Some(pos) = line.find('#') {
            // Leading '#' is a common hex prefix; inline '#' starts a comment.
            if pos == 0 {
                line = line[1..].trim();
            } else {
                line = line[..pos].trim();
            }
        }
        if line.is_empty() {
            continue;
        }
        let token = line.split_whitespace().next().unwrap_or(line);
        let hex = token.strip_prefix('#').unwrap_or(token);
        if !(hex.len() == 6 || hex.len() == 8) {
            return Err(corrupt(format!("Invalid HEX color {token:?}")));
        }
        let parse = |range: std::ops::Range<usize>| -> CoreResult<u8> {
            u8::from_str_radix(&hex[range], 16).map_err(|_| corrupt(format!("Invalid HEX color {token:?}")))
        };
        let r = parse(0..2)?;
        let g = parse(2..4)?;
        let b = parse(4..6)?;
        if hex.len() == 8 {
            // Validate the alpha suffix but ignore it (HEX stores RGB only).
            let _ = parse(6..8)?;
            skipped_alpha = true;
        }
        let a = 255u8;
        if entries.len() >= 256 {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                "Palette cannot contain more than 256 entries",
            ));
        }
        entries.push(PaletteEntry::new(Rgba8::new(r, g, b, a)));
    }
    if entries.is_empty() {
        return Err(corrupt("HEX palette contains no colors"));
    }
    if skipped_alpha {
        warnings.push(warning(
            "ALPHA_DROPPED",
            "HEX palette alpha suffixes were ignored",
        ));
    }
    Ok(PaletteDecodeResult { entries, warnings })
}

/// Decodes palette bytes in `format`.
pub fn decode_palette(format: PaletteFormat, bytes: &[u8]) -> CoreResult<PaletteDecodeResult> {
    match format {
        PaletteFormat::Gpl => decode_gpl(bytes),
        PaletteFormat::Act => decode_act(bytes),
        PaletteFormat::JascPal => decode_jasc_pal(bytes),
        PaletteFormat::RiffPal => decode_riff_pal(bytes),
        PaletteFormat::Col => decode_col(bytes),
        PaletteFormat::Hex => decode_hex(bytes),
    }
}

fn loss_warnings(format: PaletteFormat, palette: &Palette) -> Vec<JsonValue> {
    let mut warnings = Vec::new();
    if palette.transparent_index.is_some() || palette.entries.iter().any(|e| e.color.a != 255) {
        warnings.push(warning(
            "ALPHA_DROPPED",
            format!(
                "{} palette codec does not store full alpha; alpha values were dropped",
                format.as_str().to_uppercase()
            ),
        ));
    }
    if format != PaletteFormat::Gpl && palette.entries.iter().any(|e| e.name.is_some()) {
        warnings.push(warning(
            "PALETTE_NAMES_DROPPED",
            format!(
                "{} palette codec does not store color names",
                format.as_str().to_uppercase()
            ),
        ));
    }
    warnings
}

/// Encodes `palette` in `format`; returns bytes and loss warnings.
pub fn encode_palette(format: PaletteFormat, palette: &Palette) -> CoreResult<(Vec<u8>, Vec<JsonValue>)> {
    if palette.entries.is_empty() || palette.entries.len() > 256 {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Palette must contain 1..=256 entries",
        ));
    }
    let warnings = loss_warnings(format, palette);
    let bytes = match format {
        PaletteFormat::Gpl => {
            let mut out = String::from("GIMP Palette\n");
            if let Some(name) = &palette.name {
                out.push_str(&format!("Name: {name}\n"));
            }
            out.push_str(&format!("Columns: {}\n#\n", palette.entries.len().min(16)));
            for entry in &palette.entries {
                let name = entry.name.as_deref().unwrap_or("");
                if name.is_empty() {
                    out.push_str(&format!(
                        "{:3} {:3} {:3}\n",
                        entry.color.r, entry.color.g, entry.color.b
                    ));
                } else {
                    out.push_str(&format!(
                        "{:3} {:3} {:3}\t{}\n",
                        entry.color.r, entry.color.g, entry.color.b, name
                    ));
                }
            }
            out.into_bytes()
        }
        PaletteFormat::Act => {
            let mut out = vec![0u8; 772];
            for (index, entry) in palette.entries.iter().enumerate() {
                out[index * 3] = entry.color.r;
                out[index * 3 + 1] = entry.color.g;
                out[index * 3 + 2] = entry.color.b;
            }
            let count = palette.entries.len() as u16;
            out[768..770].copy_from_slice(&count.to_be_bytes());
            let transparent = palette
                .transparent_index
                .or_else(|| {
                    palette
                        .entries
                        .iter()
                        .position(|e| e.color.a == 0)
                        .map(|i| i as u8)
                })
                .map_or(0xFFFFu16, u16::from);
            out[770..772].copy_from_slice(&transparent.to_be_bytes());
            out
        }
        PaletteFormat::JascPal => {
            let mut out = format!("JASC-PAL\n0100\n{}\n", palette.entries.len());
            for entry in &palette.entries {
                out.push_str(&format!(
                    "{} {} {}\n",
                    entry.color.r, entry.color.g, entry.color.b
                ));
            }
            out.into_bytes()
        }
        PaletteFormat::RiffPal => {
            let data_len = 4 + palette.entries.len() * 4;
            let mut data = Vec::with_capacity(data_len);
            data.extend_from_slice(&0x0300u16.to_le_bytes());
            data.extend_from_slice(&(palette.entries.len() as u16).to_le_bytes());
            for entry in &palette.entries {
                data.extend_from_slice(&[entry.color.r, entry.color.g, entry.color.b, 0]);
            }
            let riff_size = 4 + 8 + data_len;
            let mut out = Vec::with_capacity(riff_size + 8);
            out.extend_from_slice(b"RIFF");
            out.extend_from_slice(&(riff_size as u32).to_le_bytes());
            out.extend_from_slice(b"PAL ");
            out.extend_from_slice(b"data");
            out.extend_from_slice(&(data_len as u32).to_le_bytes());
            out.extend_from_slice(&data);
            out
        }
        PaletteFormat::Col => {
            let mut out = vec![0u8; 768];
            for (index, entry) in palette.entries.iter().enumerate() {
                out[index * 3] = entry.color.r;
                out[index * 3 + 1] = entry.color.g;
                out[index * 3 + 2] = entry.color.b;
            }
            out
        }
        PaletteFormat::Hex => {
            let mut out = String::new();
            for entry in &palette.entries {
                out.push_str(&format!(
                    "{:02x}{:02x}{:02x}\n",
                    entry.color.r, entry.color.g, entry.color.b
                ));
            }
            out.into_bytes()
        }
    };
    Ok((bytes, warnings))
}
