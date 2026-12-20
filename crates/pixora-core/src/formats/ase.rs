//! ASE/ASEPRITE adapter (read + write) for RGBA/Grayscale/Indexed sprites,
//! layers/groups, raw/compressed/linked cels, palettes (0x2019 + old
//! 0x0004/0x0011), tags, user data, slices/tilesets/external files and color
//! profile preservation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::color::{BlendMode, ColorMode, Palette, PaletteEntry, PixelFormat, Rgba8};
use crate::model::{
    Assets, CanvasSpec, Cel, ColorSpace, Document, DocumentMetadata, DocumentSettings, Frame, FrameTag,
    GridSpec, Layer, LayerFlags, LayerKind, ModelIr, PixelRatio, RgbColor, Sprite, TagDirection,
};
use crate::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use crate::policy::Policy;
use crate::util::{
    CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId, PaletteId, TagId,
};

use super::compression::zlib_decompress;
use super::png::encode_png_rgba;

/// ASE reader options.
#[derive(Clone, Debug)]
pub struct AseReadOptions {
    /// Keep group layers (default true); false flattens children to root.
    pub keep_groups: bool,
    /// Import tilemap layers (stored as model tilemap layers with cels skipped).
    pub import_tilemaps: bool,
    /// Preserve indexed mode (default true); false converts to RGBA8.
    pub preserve_indexed: bool,
    /// Allow partial import with warnings instead of failing hard.
    pub allow_partial: bool,
}

impl Default for AseReadOptions {
    fn default() -> Self {
        Self {
            keep_groups: true,
            import_tilemaps: true,
            preserve_indexed: true,
            allow_partial: false,
        }
    }
}

/// Result of importing an ASE file.
pub struct AseImport {
    /// Model with canonical ordering.
    pub model: ModelIr,
    /// Decoded pixel contents keyed by `ContentId`.
    pub contents: ContentStore,
    /// Non-fatal warnings.
    pub warnings: Vec<JsonValue>,
}

/// ASE writer options.
#[derive(Clone, Debug, Default)]
pub struct AseWriteOptions {
    /// Skip tilemap layers with a warning instead of UNSUPPORTED_LAYER.
    pub skip_unsupported_layers: bool,
}

/// Result of exporting an ASE file.
#[derive(Clone, Debug)]
pub struct AseExport {
    /// `.aseprite` bytes.
    pub bytes: Vec<u8>,
    /// Non-fatal warnings.
    pub warnings: Vec<JsonValue>,
    /// Number of frames written.
    pub frame_count: usize,
    /// Number of layers written.
    pub layer_count: usize,
    /// Number of cels written.
    pub cel_count: usize,
    /// Number of layer chunks written.
    pub layers_written: usize,
    /// Number of cel chunks written.
    pub cels_written: usize,
    /// Number of tag chunks written.
    pub tags_written: usize,
    /// Number of palette chunks written.
    pub palettes_written: usize,
}

fn parse_generated<T>(result: Result<T, crate::util::IdParseError>) -> CoreResult<T> {
    result.map_err(|e| corrupt(format!("Invalid generated id: {e:?}")))
}

fn corrupt(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatCorrupt, message.into())
}

fn unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatUnsupported, message.into())
}

fn warning(code: &str, message: impl Into<String>) -> JsonValue {
    JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.into().into()),
        ("severity", "warning".into()),
    ])
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> CoreResult<u8> {
        let value = *self
            .data
            .get(self.pos)
            .ok_or_else(|| corrupt("Unexpected end of ASE data"))?;
        self.pos += 1;
        Ok(value)
    }

    fn read_i8(&mut self) -> CoreResult<i8> {
        Ok(self.read_u8()? as i8)
    }

    fn read_u16(&mut self) -> CoreResult<u16> {
        let s = self
            .data
            .get(self.pos..self.pos + 2)
            .ok_or_else(|| corrupt("Unexpected end of ASE data"))?;
        self.pos += 2;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn read_i16(&mut self) -> CoreResult<i16> {
        Ok(self.read_u16()? as i16)
    }

    fn read_u32(&mut self) -> CoreResult<u32> {
        let s = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| corrupt("Unexpected end of ASE data"))?;
        self.pos += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i32(&mut self) -> CoreResult<i32> {
        Ok(self.read_u32()? as i32)
    }

    fn read_u64(&mut self) -> CoreResult<u64> {
        let s = self
            .data
            .get(self.pos..self.pos + 8)
            .ok_or_else(|| corrupt("Unexpected end of ASE data"))?;
        self.pos += 8;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_i64(&mut self) -> CoreResult<i64> {
        Ok(self.read_u64()? as i64)
    }

    fn read_f32(&mut self) -> CoreResult<f32> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    fn read_f64(&mut self) -> CoreResult<f64> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    fn read_bytes(&mut self, count: usize) -> CoreResult<&'a [u8]> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| corrupt("ASE offset overflow"))?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| corrupt("Unexpected end of ASE data"))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_string(&mut self) -> CoreResult<String> {
        let len = self.read_u16()? as usize;
        let bytes = self.read_bytes(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| corrupt("ASE string is not valid UTF-8"))
    }
}

fn blend_from_ase(value: u16) -> (BlendMode, bool) {
    let mapped = match value {
        0 => Some(BlendMode::Normal),
        1 => Some(BlendMode::Multiply),
        2 => Some(BlendMode::Screen),
        3 => Some(BlendMode::Overlay),
        4 => Some(BlendMode::Darken),
        5 => Some(BlendMode::Lighten),
        6 => Some(BlendMode::ColorDodge),
        7 => Some(BlendMode::ColorBurn),
        8 => Some(BlendMode::HardLight),
        9 => Some(BlendMode::SoftLight),
        10 => Some(BlendMode::Difference),
        11 => Some(BlendMode::Exclusion),
        12 => Some(BlendMode::Hue),
        13 => Some(BlendMode::Saturation),
        14 => Some(BlendMode::Color),
        15 => Some(BlendMode::Luminosity),
        16 => Some(BlendMode::Addition),
        17 => Some(BlendMode::Subtract),
        18 => Some(BlendMode::Divide),
        _ => None,
    };
    match mapped {
        Some(mode) => (mode, false),
        None => (BlendMode::Normal, true),
    }
}

fn blend_to_ase(mode: BlendMode) -> u16 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::Darken => 4,
        BlendMode::Lighten => 5,
        BlendMode::ColorDodge => 6,
        BlendMode::ColorBurn => 7,
        BlendMode::HardLight => 8,
        BlendMode::SoftLight => 9,
        BlendMode::Difference => 10,
        BlendMode::Exclusion => 11,
        BlendMode::Hue => 12,
        BlendMode::Saturation => 13,
        BlendMode::Color => 14,
        BlendMode::Luminosity => 15,
        BlendMode::Addition => 16,
        BlendMode::Subtract => 17,
        BlendMode::Divide => 18,
    }
}

fn direction_from_ase(value: u8) -> CoreResult<TagDirection> {
    match value {
        0 => Ok(TagDirection::Forward),
        1 => Ok(TagDirection::Reverse),
        2 => Ok(TagDirection::PingPong),
        3 => Ok(TagDirection::PingPongReverse),
        other => Err(corrupt(format!("Invalid ASE tag direction {other}"))),
    }
}

fn direction_to_ase(direction: TagDirection) -> u8 {
    match direction {
        TagDirection::Forward => 0,
        TagDirection::Reverse => 1,
        TagDirection::PingPong => 2,
        TagDirection::PingPongReverse => 3,
    }
}

#[derive(Clone, Debug)]
struct AseLayer {
    flags: u16,
    kind: u16,
    child_level: u16,
    blend: u16,
    opacity: u8,
    name: String,
    uuid: Option<[u8; 16]>,
    _tileset_index: Option<u32>,
}

#[derive(Clone, Debug)]
struct AseRawCel {
    frame_index: usize,
    layer_index: usize,
    x: i16,
    y: i16,
    opacity: u8,
    cel_type: u16,
    z_index: i16,
    /// Concrete content for non-linked cels.
    decoded: Option<(u32, u32, Vec<u8>)>,
    /// Target frame index for linked cels.
    linked_frame: Option<usize>,
}

#[derive(Clone, Debug)]
struct AseTagRaw {
    from: u16,
    to: u16,
    direction: u8,
    repeat: u16,
    color: [u8; 3],
    name: String,
    rgba: Option<Rgba8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserDataSubject {
    Sprite,
    Layer(usize),
    Cel,
    Tag(usize),
    Slice,
    Tileset,
    Other,
}

struct PendingTagUserData {
    _tag_index: usize,
    rgba: Option<Rgba8>,
}

fn parse_property_value(reader: &mut Reader<'_>, prop_type: u16) -> CoreResult<JsonValue> {
    Ok(match prop_type {
        0x0001 => JsonValue::Bool(reader.read_u8()? != 0),
        0x0002 => JsonValue::Int(i64::from(reader.read_i8()?)),
        0x0003 => JsonValue::Int(i64::from(reader.read_u8()?)),
        0x0004 => JsonValue::Int(i64::from(reader.read_i16()?)),
        0x0005 => JsonValue::Int(i64::from(reader.read_u16()?)),
        0x0006 => JsonValue::Int(i64::from(reader.read_i32()?)),
        0x0007 => JsonValue::Int(i64::from(reader.read_u32()?)),
        0x0008 => JsonValue::Int(reader.read_i64()?),
        0x0009 => JsonValue::Int(reader.read_u64()? as i64),
        0x000A => JsonValue::Float(f64::from(reader.read_i32()?) / 65536.0),
        0x000B => JsonValue::Float(f64::from(reader.read_f32()?)),
        0x000C => JsonValue::Float(reader.read_f64()?),
        0x000D => JsonValue::String(reader.read_string()?),
        0x000E => {
            let x = reader.read_i32()?;
            let y = reader.read_i32()?;
            JsonValue::object([("x", x.into()), ("y", y.into())])
        }
        0x000F => {
            let w = reader.read_i32()?;
            let h = reader.read_i32()?;
            JsonValue::object([("w", w.into()), ("h", h.into())])
        }
        0x0010 => {
            let x = reader.read_i32()?;
            let y = reader.read_i32()?;
            let w = reader.read_i32()?;
            let h = reader.read_i32()?;
            JsonValue::object([("x", x.into()), ("y", y.into()), ("w", w.into()), ("h", h.into())])
        }
        0x0011 => {
            let count = reader.read_u32()? as usize;
            let elem_type = reader.read_u16()?;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                let ty = if elem_type == 0 {
                    reader.read_u16()?
                } else {
                    elem_type
                };
                items.push(parse_property_value(reader, ty)?);
            }
            JsonValue::Array(items)
        }
        0x0012 => {
            let count = reader.read_u32()? as usize;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                let key = reader.read_string()?;
                let ty = reader.read_u16()?;
                let value = parse_property_value(reader, ty)?;
                items.push(JsonValue::object([("key", key.into()), ("value", value)]));
            }
            JsonValue::Array(items)
        }
        0x0013 => {
            let bytes = reader.read_bytes(16)?;
            JsonValue::String(hex_encode(bytes))
        }
        other => {
            return Err(corrupt(format!(
                "Unsupported ASE user-data property type {other:#x}"
            )))
        }
    })
}

fn parse_user_data(data: &[u8]) -> CoreResult<JsonValue> {
    let mut reader = Reader::new(data);
    let flags = reader.read_u32()?;
    let mut obj = JsonValue::empty_object();
    let mut text = None;
    let mut color = None;
    let mut maps = Vec::new();
    if flags & 1 != 0 {
        text = Some(reader.read_string()?);
    }
    if flags & 2 != 0 {
        let r = reader.read_u8()?;
        let g = reader.read_u8()?;
        let b = reader.read_u8()?;
        let a = reader.read_u8()?;
        color = Some(Rgba8::new(r, g, b, a));
    }
    if flags & 4 != 0 {
        let _size = reader.read_u32()?;
        let map_count = reader.read_u32()? as usize;
        for _ in 0..map_count {
            let map_key = reader.read_u32()?;
            let prop_count = reader.read_u32()? as usize;
            let mut props = Vec::with_capacity(prop_count.min(256));
            for _ in 0..prop_count {
                let name = reader.read_string()?;
                let ty = reader.read_u16()?;
                let value = parse_property_value(&mut reader, ty)?;
                props.push(JsonValue::object([("name", name.into()), ("value", value)]));
            }
            maps.push(JsonValue::object([
                ("map_key", map_key.into()),
                ("properties", JsonValue::Array(props)),
            ]));
        }
    }
    if let Some(text) = text {
        obj.insert("text", JsonValue::String(text));
    }
    if let Some(color) = color {
        obj.insert("color", JsonValue::String(color.to_hex()));
    }
    if !maps.is_empty() {
        obj.insert("maps", JsonValue::Array(maps));
    }
    obj.insert("flags", JsonValue::Int(i64::from(flags)));
    Ok(obj)
}

fn read_palette_2019(data: &[u8], palette: &mut Vec<Option<PaletteEntry>>) -> CoreResult<()> {
    let mut reader = Reader::new(data);
    let _size = reader.read_u32()?;
    let first = reader.read_u32()? as usize;
    let last = reader.read_u32()? as usize;
    let _reserved = reader.read_bytes(8)?;
    if last < first || last - first >= 256 {
        return Err(corrupt("Invalid ASE palette range"));
    }
    let needed = last + 1;
    if palette.len() < needed {
        palette.resize(needed, None);
    }
    for slot in palette.iter_mut().take(last + 1).skip(first) {
        let flags = reader.read_u16()?;
        let r = reader.read_u8()?;
        let g = reader.read_u8()?;
        let b = reader.read_u8()?;
        let a = reader.read_u8()?;
        let name = if flags & 1 != 0 {
            Some(reader.read_string()?)
        } else {
            None
        };
        *slot = Some(PaletteEntry {
            color: Rgba8::new(r, g, b, a),
            name,
        });
    }
    Ok(())
}

fn read_old_palette(data: &[u8], palette: &mut Vec<Option<PaletteEntry>>, max_value: u16) -> CoreResult<()> {
    let mut reader = Reader::new(data);
    let packets = reader.read_u16()? as usize;
    let scale = |v: u8| -> u8 {
        if max_value <= 255 && max_value > 0 {
            ((u32::from(v) * 255 + u32::from(max_value) / 2) / u32::from(max_value)) as u8
        } else {
            v
        }
    };
    let mut index = 0usize;
    for _ in 0..packets {
        let skip = reader.read_u8()? as usize;
        let count = reader.read_u8()? as usize;
        let count = if count == 0 { 256 } else { count };
        index += skip;
        for _ in 0..count {
            let r = scale(reader.read_u8()?);
            let g = scale(reader.read_u8()?);
            let b = scale(reader.read_u8()?);
            if index >= 256 {
                return Err(corrupt("ASE old palette exceeds 256 entries"));
            }
            if palette.len() <= index {
                palette.resize(index + 1, None);
            }
            palette[index] = Some(PaletteEntry::new(Rgba8::new(r, g, b, 255)));
            index += 1;
        }
    }
    Ok(())
}

fn push_palette_change(
    palette_changes: &mut Vec<(usize, Vec<PaletteEntry>)>,
    frame_index: usize,
    entries: Vec<PaletteEntry>,
) {
    if let Some(last) = palette_changes.last_mut() {
        if last.0 == frame_index {
            last.1 = entries;
            return;
        }
    }
    palette_changes.push((frame_index, entries));
}

fn decode_cel_pixels(
    depth: u16,
    width: u16,
    height: u16,
    bytes: &[u8],
    transparent_index: u8,
) -> CoreResult<PixelBuffer> {
    let bpp = match depth {
        32 => 4usize,
        16 => 2,
        8 => 1,
        _ => return Err(unsupported("Unsupported ASE color depth")),
    };
    let expected = width as usize * height as usize * bpp;
    if bytes.len() != expected {
        return Err(corrupt(format!(
            "ASE cel pixel length {} does not match {}x{}x{}",
            bytes.len(),
            width,
            height,
            bpp
        )));
    }
    let format = match depth {
        32 => PixelFormat::Rgba8,
        16 => PixelFormat::Gray8a,
        _ => PixelFormat::Indexed8,
    };
    let arena = Arc::new(TileArena::new());
    let empty = if format == PixelFormat::Indexed8 {
        transparent_index
    } else {
        0
    };
    PixelBuffer::from_raw(format, u32::from(width), u32::from(height), empty, bytes, arena)
}

type ResolvedCel = (String, i16, i16, u8, i16);
type LinkedHistoryKey = (usize, String, i16, i16, u8, i16);

/// Parses an ASE file into a canonical model + content store.
pub fn read_ase(bytes: &[u8], policy: &Policy, options: &AseReadOptions) -> CoreResult<AseImport> {
    let mut warnings = Vec::new();
    if bytes.len() < 128 {
        return Err(corrupt("ASE file is shorter than the header"));
    }
    if bytes.len() as u64 > policy.limits.max_file_bytes {
        return Err(CoreError::limit_exceeded(format!(
            "ASE file size {} exceeds limit {}",
            bytes.len(),
            policy.limits.max_file_bytes
        )));
    }
    let mut header = Reader::new(bytes);
    let file_size = header.read_u32()? as usize;
    if file_size > bytes.len() {
        return Err(corrupt("ASE header file_size exceeds actual file length"));
    }
    let magic = header.read_u16()?;
    if magic != 0xA5E0 {
        return Err(corrupt("Bad ASE magic (expected 0xA5E0)"));
    }
    let frame_count = header.read_u16()? as usize;
    if frame_count == 0 {
        return Err(corrupt("ASE sprite contains zero frames"));
    }
    let width = header.read_u16()?;
    let height = header.read_u16()?;
    let depth = header.read_u16()?;
    if !matches!(depth, 8 | 16 | 32) {
        return Err(unsupported(format!("Unsupported ASE color depth {depth}")));
    }
    let header_flags = header.read_u32()?;
    let speed = header.read_u16()?;
    let _zero1 = header.read_u32()?;
    let _zero2 = header.read_u32()?;
    let transparent_index = header.read_u8()?;
    let _ignore = header.read_bytes(3)?;
    let _ncolors = header.read_u16()?;
    let pixel_w = header.read_u8()?;
    let pixel_h = header.read_u8()?;
    let grid_x = header.read_i16()?;
    let grid_y = header.read_i16()?;
    let grid_w = header.read_u16()?;
    let grid_h = header.read_u16()?;
    let _future = header.read_bytes(84)?;
    if width == 0 || height == 0 {
        return Err(corrupt("ASE canvas has zero dimension"));
    }
    if width as u64 * height as u64 > policy.limits.max_canvas_pixels {
        return Err(CoreError::limit_exceeded("ASE canvas exceeds policy limits"));
    }
    let bpp = match depth {
        32 => 4,
        16 => 2,
        _ => 1,
    };

    let mut layers: Vec<AseLayer> = Vec::new();
    let mut raw_cels: Vec<AseRawCel> = Vec::new();
    let mut frame_durations: Vec<u16> = Vec::with_capacity(frame_count);
    let mut current_palette: Vec<Option<PaletteEntry>> = Vec::new();
    let mut palette_changes: Vec<(usize, Vec<PaletteEntry>)> = Vec::new();
    let mut raw_tags: Vec<AseTagRaw> = Vec::new();
    let mut tag_user_data: Vec<PendingTagUserData> = Vec::new();
    let mut extra_chunks: Vec<JsonValue> = Vec::new();
    let mut user_data_records: Vec<JsonValue> = Vec::new();
    let mut color_space = ColorSpace::Srgb;
    let mut last_subject = UserDataSubject::Sprite;
    let mut pos = 128usize;
    for frame_index in 0..frame_count {
        if pos + 16 > bytes.len() {
            return Err(corrupt(format!("Truncated ASE frame {frame_index} header")));
        }
        let frame_start = pos;
        let frame_bytes =
            u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let frame_magic = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]);
        if frame_magic != 0xF1FA {
            return Err(corrupt(format!("Bad ASE frame magic in frame {frame_index}")));
        }
        let old_chunks = u16::from_le_bytes([bytes[pos + 6], bytes[pos + 7]]);
        let duration = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        let new_chunks =
            u32::from_le_bytes([bytes[pos + 12], bytes[pos + 13], bytes[pos + 14], bytes[pos + 15]]);
        let frame_end = frame_start
            .checked_add(frame_bytes)
            .ok_or_else(|| corrupt("ASE frame size overflow"))?;
        if frame_bytes < 16 || frame_end > bytes.len() {
            return Err(corrupt(format!("ASE frame {frame_index} out of bounds")));
        }
        let chunk_count = if new_chunks != 0 {
            new_chunks as usize
        } else if old_chunks != 0xFFFF {
            usize::from(old_chunks)
        } else {
            return Err(corrupt("ASE frame has no chunk count"));
        };
        let duration = if duration > 0 {
            duration
        } else if speed > 0 {
            speed
        } else {
            return Err(corrupt("ASE frame duration is 0 and speed is 0"));
        };
        frame_durations.push(duration);
        pos = frame_start + 16;
        for _chunk_i in 0..chunk_count {
            if pos + 6 > frame_end {
                return Err(corrupt(format!(
                    "Truncated ASE chunk header in frame {frame_index}"
                )));
            }
            let chunk_size =
                u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
            let chunk_type = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]);
            if chunk_size < 6 {
                return Err(corrupt("ASE chunk size smaller than header"));
            }
            let chunk_end = pos
                .checked_add(chunk_size)
                .ok_or_else(|| corrupt("ASE chunk size overflow"))?;
            if chunk_end > frame_end {
                return Err(corrupt("ASE chunk exceeds frame boundary"));
            }
            let data = &bytes[pos + 6..chunk_end];
            let mut reader = Reader::new(data);
            match chunk_type {
                0x2019 => {
                    read_palette_2019(data, &mut current_palette)?;
                    let entries: Vec<PaletteEntry> = current_palette
                        .iter()
                        .map(|e| e.clone().unwrap_or_else(|| PaletteEntry::new(Rgba8::TRANSPARENT)))
                        .collect();
                    push_palette_change(&mut palette_changes, frame_index, entries);
                }
                0x0004 => {
                    read_old_palette(data, &mut current_palette, 255)?;
                    let entries: Vec<PaletteEntry> = current_palette
                        .iter()
                        .map(|e| e.clone().unwrap_or_else(|| PaletteEntry::new(Rgba8::TRANSPARENT)))
                        .collect();
                    push_palette_change(&mut palette_changes, frame_index, entries);
                }
                0x0011 => {
                    read_old_palette(data, &mut current_palette, 63)?;
                    let entries: Vec<PaletteEntry> = current_palette
                        .iter()
                        .map(|e| e.clone().unwrap_or_else(|| PaletteEntry::new(Rgba8::TRANSPARENT)))
                        .collect();
                    push_palette_change(&mut palette_changes, frame_index, entries);
                }
                0x2004 => {
                    let flags = reader.read_u16()?;
                    let kind = reader.read_u16()?;
                    let child_level = reader.read_u16()?;
                    let _default_w = reader.read_u16()?;
                    let _default_h = reader.read_u16()?;
                    let blend = reader.read_u16()?;
                    let opacity = reader.read_u8()?;
                    let _future = reader.read_bytes(3)?;
                    let name = reader.read_string()?;
                    let tileset_index = if kind == 2 { Some(reader.read_u32()?) } else { None };
                    let uuid = if header_flags & 4 != 0 {
                        let bytes16 = reader.read_bytes(16)?;
                        let mut arr = [0u8; 16];
                        arr.copy_from_slice(bytes16);
                        Some(arr)
                    } else {
                        None
                    };
                    let layer_index = layers.len();
                    layers.push(AseLayer {
                        flags,
                        kind,
                        child_level,
                        blend,
                        opacity,
                        name,
                        uuid,
                        _tileset_index: tileset_index,
                    });
                    last_subject = UserDataSubject::Layer(layer_index);
                }
                0x2005 => {
                    let layer_index = reader.read_u16()? as usize;
                    let x = reader.read_i16()?;
                    let y = reader.read_i16()?;
                    let opacity = reader.read_u8()?;
                    let cel_type = reader.read_u16()?;
                    let z_index = reader.read_i16()?;
                    let _future = reader.read_bytes(5)?;
                    match cel_type {
                        0 | 2 => {
                            let cw = reader.read_u16()?;
                            let ch = reader.read_u16()?;
                            if cw == 0 || ch == 0 {
                                return Err(corrupt("ASE cel has zero size"));
                            }
                            let expected = cw as u64 * ch as u64 * bpp as u64;
                            if expected > policy.limits.max_uncompressed_bytes {
                                return Err(CoreError::limit_exceeded("ASE cel exceeds decompression limit"));
                            }
                            let raw: Vec<u8> = if cel_type == 0 {
                                reader.read_bytes(expected as usize)?.to_vec()
                            } else {
                                let compressed = &data[reader.pos..];
                                zlib_decompress(compressed, expected as usize)?
                            };
                            if raw.len() != expected as usize {
                                return Err(corrupt("ASE cel pixel data length mismatch"));
                            }
                            raw_cels.push(AseRawCel {
                                frame_index,
                                layer_index,
                                x,
                                y,
                                opacity,
                                cel_type,
                                z_index,
                                decoded: Some((u32::from(cw), u32::from(ch), raw)),
                                linked_frame: None,
                            });
                        }
                        1 => {
                            let target_frame = reader.read_u16()? as usize;
                            if target_frame >= frame_count {
                                return Err(corrupt("ASE linked cel points outside the sprite"));
                            }
                            raw_cels.push(AseRawCel {
                                frame_index,
                                layer_index,
                                x,
                                y,
                                opacity,
                                cel_type,
                                z_index,
                                decoded: None,
                                linked_frame: Some(target_frame),
                            });
                        }
                        3 => {
                            let cw = reader.read_u16()?;
                            let ch = reader.read_u16()?;
                            let _bits = reader.read_u16()?;
                            let _tile_id_mask = reader.read_u32()?;
                            let _x_flip = reader.read_u32()?;
                            let _y_flip = reader.read_u32()?;
                            let _diag_flip = reader.read_u32()?;
                            let _reserved = reader.read_bytes(10)?;
                            warnings.push(warning(
                                "TILEMAP_UNRESOLVED",
                                format!(
                                    "Tilemap cel {}x{} in frame {} was skipped (tilemap rendering is not supported)",
                                    cw, ch, frame_index
                                ),
                            ));
                            raw_cels.push(AseRawCel {
                                frame_index,
                                layer_index,
                                x,
                                y,
                                opacity,
                                cel_type,
                                z_index,
                                decoded: None,
                                linked_frame: None,
                            });
                        }
                        other => return Err(unsupported(format!("Unsupported ASE cel type {other}"))),
                    }
                    last_subject = UserDataSubject::Cel;
                }
                0x2006 => {
                    // Cel Extra chunk: precise bounds (reserved for reference layers).
                    let _ = reader.read_bytes(data.len().min(32));
                }
                0x2018 => {
                    let count = reader.read_u16()? as usize;
                    let _future = reader.read_bytes(8)?;
                    for _ in 0..count {
                        let from = reader.read_u16()?;
                        let to = reader.read_u16()?;
                        if from >= frame_count as u16 || to >= frame_count as u16 || from > to {
                            return Err(corrupt(format!(
                                "ASE tag frame range {from}..={to} is invalid for {frame_count} frames"
                            )));
                        }
                        let direction = reader.read_u8()?;
                        let repeat = reader.read_u16()?;
                        let _tag_future = reader.read_bytes(6)?;
                        let r = reader.read_u8()?;
                        let g = reader.read_u8()?;
                        let b = reader.read_u8()?;
                        let extra = reader.read_u8()?;
                        let _ = extra;
                        let name = reader.read_string()?;
                        let tag_index = raw_tags.len();
                        raw_tags.push(AseTagRaw {
                            from,
                            to,
                            direction,
                            repeat,
                            color: [r, g, b],
                            name,
                            rgba: None,
                        });
                        tag_user_data.push(PendingTagUserData {
                            _tag_index: tag_index,
                            rgba: None,
                        });
                        last_subject = UserDataSubject::Tag(tag_index);
                    }
                }
                0x2020 => {
                    let parsed = parse_user_data(data)?;
                    let mut record = JsonValue::object([
                        (
                            "subject",
                            match last_subject {
                                UserDataSubject::Sprite => "sprite",
                                UserDataSubject::Layer(_) => "layer",
                                UserDataSubject::Cel => "cel",
                                UserDataSubject::Tag(_) => "tag",
                                UserDataSubject::Slice => "slice",
                                UserDataSubject::Tileset => "tileset",
                                UserDataSubject::Other => "other",
                            }
                            .into(),
                        ),
                        ("value", parsed.clone()),
                    ]);
                    match last_subject {
                        UserDataSubject::Layer(index) => {
                            record.insert("layer_index", JsonValue::Int(index as i64));
                        }
                        UserDataSubject::Tag(index) => {
                            record.insert("tag_index", JsonValue::Int(index as i64));
                            if let Some(color_hex) = parsed.get("color").and_then(JsonValue::as_str) {
                                if let Ok(rgba) = Rgba8::parse_hex(color_hex) {
                                    if let Some(tag) = raw_tags.get_mut(index) {
                                        tag.rgba = Some(rgba);
                                    }
                                    if let Some(slot) = tag_user_data.get_mut(index) {
                                        slot.rgba = Some(rgba);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    user_data_records.push(record);
                }
                0x2007 => {
                    let profile_type = reader.read_u16()?;
                    let _flags = reader.read_u16()?;
                    let _gamma = reader.read_i32()?;
                    let _reserved = reader.read_bytes(8)?;
                    match profile_type {
                        0 => color_space = ColorSpace::Unspecified,
                        1 => color_space = ColorSpace::Srgb,
                        2 => {
                            let len = reader.read_u32()? as usize;
                            let icc = reader.read_bytes(len)?;
                            extra_chunks.push(JsonValue::object([
                                ("type", 0x2007u64.into()),
                                ("hex", hex_encode(data).into()),
                                ("icc_bytes", (icc.len() as u64).into()),
                            ]));
                        }
                        other => {
                            warnings.push(warning(
                                "UNKNOWN_CHUNK_SKIPPED",
                                format!("Unknown ASE color profile type {other}"),
                            ));
                        }
                    }
                }
                0x2008 | 0x2022 | 0x2023 => {
                    extra_chunks.push(JsonValue::object([
                        ("type", u64::from(chunk_type).into()),
                        ("hex", hex_encode(data).into()),
                    ]));
                    last_subject = match chunk_type {
                        0x2022 => UserDataSubject::Slice,
                        0x2023 => UserDataSubject::Tileset,
                        _ => UserDataSubject::Other,
                    };
                }
                0x2016 => {
                    warnings.push(warning(
                        "MASK_CHUNK_IGNORED",
                        "ASE mask chunk (0x2016) is deprecated and was ignored",
                    ));
                    last_subject = UserDataSubject::Other;
                }
                0x2021 => {
                    warnings.push(warning(
                        "DEPRECATED_CHUNK_IGNORED",
                        "ASE deprecated chunk 0x2021 was ignored",
                    ));
                    last_subject = UserDataSubject::Other;
                }
                other => {
                    warnings.push(warning(
                        "UNKNOWN_CHUNK_SKIPPED",
                        format!("Skipped unknown ASE chunk {other:#x} ({} bytes)", data.len()),
                    ));
                    last_subject = UserDataSubject::Other;
                }
            }
            pos = chunk_end;
        }
        if pos != frame_end {
            // Some encoders pad frames; allow trailing zero bytes only.
            if bytes[pos..frame_end].iter().any(|&b| b != 0) {
                return Err(corrupt("ASE frame has trailing non-zero bytes"));
            }
        }
        pos = frame_end;
    }
    if layers.is_empty() {
        return Err(corrupt("ASE sprite has no layers"));
    }
    for cel in &raw_cels {
        if cel.layer_index >= layers.len() {
            return Err(corrupt("ASE cel references an unknown layer index"));
        }
    }

    // Resolve cels (linked cels may point forward/backward).
    let key = |frame: usize, layer: usize| (frame, layer);
    let mut resolved: BTreeMap<(usize, usize), ResolvedCel> = BTreeMap::new();
    let mut contents_store = ContentStore::new();
    let mut content_order: Vec<String> = Vec::new();
    let mut next_content = 1usize;
    let mut pending_links: Vec<&AseRawCel> = Vec::new();
    // Concrete cels first.
    for cel in &raw_cels {
        if cel.cel_type == 3 {
            continue;
        }
        if cel.cel_type == 1 {
            pending_links.push(cel);
            continue;
        }
        let Some((cw, ch, raw)) = &cel.decoded else {
            continue;
        };
        let buffer = decode_cel_pixels(depth, *cw as u16, *ch as u16, raw, transparent_index)?;
        let content_id = format!("cnt_{next_content:06}");
        next_content += 1;
        let cid = parse_generated(crate::util::ContentId::parse(&content_id))?;
        contents_store.insert(CelContent::new(cid, buffer));
        content_order.push(content_id.clone());
        resolved.insert(
            key(cel.frame_index, cel.layer_index),
            (content_id, cel.x, cel.y, cel.opacity, cel.z_index),
        );
    }
    // Resolve links iteratively (handles forward refs and chains).
    let mut unresolved: Vec<&AseRawCel> = pending_links;
    for _ in 0..=raw_cels.len() {
        if unresolved.is_empty() {
            break;
        }
        let mut still = Vec::new();
        let mut progress = false;
        for cel in unresolved {
            let target_frame = cel.linked_frame.unwrap_or(0);
            if let Some((content_id, x, y, opacity, z_index)) =
                resolved.get(&key(target_frame, cel.layer_index)).cloned()
            {
                // ASE linked cels share the CelData of the target frame,
                // including its placement, opacity and zIndex.
                resolved.insert(
                    key(cel.frame_index, cel.layer_index),
                    (content_id, x, y, opacity, z_index),
                );
                progress = true;
            } else {
                still.push(cel);
            }
        }
        unresolved = still;
        if !progress {
            break;
        }
    }
    if !unresolved.is_empty() {
        if options.allow_partial {
            warnings.push(warning(
                "LINKED_CEL_UNRESOLVED",
                format!(
                    "{} linked cels could not be resolved and were skipped",
                    unresolved.len()
                ),
            ));
        } else {
            return Err(corrupt("ASE linked cel target could not be resolved"));
        }
    }

    // Build model layers.
    let keep_groups = options.keep_groups;
    let mut model_layers: Vec<Layer> = Vec::new();
    let mut ase_to_model_layer: Vec<Option<LayerId>> = vec![None; layers.len()];
    let mut stack: Vec<Option<usize>> = Vec::new(); // indices into model_layers
    let mut child_orders: BTreeMap<Option<usize>, u32> = BTreeMap::new();
    if !keep_groups {
        warnings.push(warning(
            "GROUP_PROPERTIES_DROPPED",
            "Groups were flattened to root layers (keep_groups=false)",
        ));
    }
    for (index, layer) in layers.iter().enumerate() {
        if layer.kind == 2 && !options.import_tilemaps {
            warnings.push(warning(
                "TILEMAP_UNRESOLVED",
                format!("Tilemap layer {:?} skipped (import_tilemaps=false)", layer.name),
            ));
            continue;
        }
        if layer.kind == 1 && !keep_groups {
            continue;
        }
        let level = layer.child_level as usize;
        let parent_index = if keep_groups && level > 0 {
            if stack.len() > level - 1 {
                stack[level - 1]
            } else {
                None
            }
        } else {
            None
        };
        while stack.len() > level {
            stack.pop();
        }
        let order = child_orders.entry(parent_index).or_insert(0);
        let this_order = *order;
        *order += 1;
        let layer_id = parse_generated(LayerId::parse(&format!("lyr_{:06}", index + 1)))?;
        let kind = match layer.kind {
            0 if layer.flags & 64 != 0 => LayerKind::Reference,
            0 => LayerKind::Image,
            1 => LayerKind::Group,
            2 => LayerKind::Tilemap,
            other => {
                return Err(unsupported(format!("Unsupported ASE layer type {other}")));
            }
        };
        let (blend_mode, approximated) = blend_from_ase(layer.blend);
        if approximated {
            warnings.push(warning(
                "BLEND_MODE_APPROXIMATED",
                format!(
                    "ASE blend mode {} for layer {:?} mapped to normal",
                    layer.blend, layer.name
                ),
            ));
        }
        let mut model_layer = Layer::new(layer_id.clone(), kind, layer.name.clone(), this_order);
        model_layer.parent_id = parent_index.and_then(|p| model_layers.get(p).map(|l| l.id.clone()));
        model_layer.opacity = layer.opacity;
        model_layer.blend_mode = blend_mode;
        model_layer.flags = LayerFlags {
            visible: layer.flags & 1 != 0,
            locked: layer.flags & 2 == 0,
            background: layer.flags & 8 != 0,
            continuous: layer.flags & 16 != 0,
            collapsed: layer.flags & 32 != 0,
        };
        if let Some(uuid) = layer.uuid {
            model_layer.user_data = Some(JsonValue::object([(
                "ase",
                JsonValue::object([("uuid", JsonValue::String(hex_encode(&uuid)))]),
            )]));
        }
        let model_index = model_layers.len();
        model_layers.push(model_layer);
        while stack.len() <= level {
            stack.push(None);
        }
        stack[level] = Some(model_index);
        ase_to_model_layer[index] = Some(layer_id);
    }
    if model_layers.is_empty() && !options.allow_partial {
        return Err(corrupt("ASE sprite has no importable layers"));
    }
    if model_layers.is_empty() {
        // Guarantee a valid model in partial mode.
        let layer_id = parse_generated(LayerId::parse("lyr_000001"))?;
        model_layers.push(Layer::new(layer_id.clone(), LayerKind::Image, "Layer 1", 0));
        ase_to_model_layer[0] = Some(layer_id);
    }

    // Convert indexed -> RGBA when requested.
    let mut color_mode = match depth {
        32 => ColorMode::Rgba,
        16 => ColorMode::Grayscale,
        _ => ColorMode::Indexed,
    };
    let mut palettes: Vec<Palette> = Vec::new();
    if depth == 8 && !options.preserve_indexed {
        color_mode = ColorMode::Rgba;
        warnings.push(warning(
            "INDEXED_TO_RGBA",
            "Indexed ASE document was converted to RGBA (preserve_indexed=false)",
        ));
        let fallback: Vec<Rgba8> = palette_changes
            .first()
            .map(|(_, entries)| entries.iter().map(|e| e.color).collect())
            .unwrap_or_else(|| vec![Rgba8::TRANSPARENT, Rgba8::opaque(0, 0, 0)]);
        let mut converted = ContentStore::new();
        for (index, (id, content)) in contents_store.iter().enumerate() {
            let raw = content.buffer().to_raw();
            let mut rgba_raw = Vec::with_capacity(raw.len() * 4);
            for &idx in &raw {
                let color = fallback
                    .get(usize::from(idx))
                    .copied()
                    .unwrap_or(Rgba8::opaque(0, 0, 0));
                rgba_raw.extend_from_slice(&color.to_array());
            }
            let arena = Arc::new(TileArena::new());
            let buffer = PixelBuffer::from_raw(
                PixelFormat::Rgba8,
                content.width(),
                content.height(),
                0,
                &rgba_raw,
                arena,
            )?;
            let _ = index;
            converted.insert(CelContent::new(id.clone(), buffer));
        }
        contents_store = converted;
    } else {
        // Build palettes from changes.
        for (palette_index, (frame_index, entries)) in palette_changes.iter().enumerate() {
            if entries.is_empty() || entries.len() > 256 {
                return Err(corrupt("ASE palette has invalid entry count"));
            }
            let palette_id = parse_generated(PaletteId::parse(&format!("pal_{:06}", palette_index + 1)))?;
            let frame_id = parse_generated(FrameId::parse(&format!("frm_{:06}", frame_index + 1)))?;
            let mut palette = Palette::new(
                palette_id,
                frame_id,
                entries.clone(),
                if color_mode == ColorMode::Indexed {
                    Some(transparent_index.min(entries.len().saturating_sub(1) as u8))
                } else {
                    None
                },
            );
            palette.source = Some("ase".to_string());
            palettes.push(palette);
        }
        if color_mode == ColorMode::Indexed && palettes.is_empty() {
            let mut entries: Vec<PaletteEntry> = (0..256)
                .map(|i| PaletteEntry::new(Rgba8::new(i as u8, i as u8, i as u8, 255)))
                .collect();
            if let Some(entry) = entries.get_mut(usize::from(transparent_index)) {
                entry.color = Rgba8::TRANSPARENT;
            }
            let mut palette = Palette::new(
                parse_generated(PaletteId::parse("pal_000001"))?,
                parse_generated(FrameId::parse("frm_000001"))?,
                entries,
                Some(transparent_index),
            );
            palette.source = Some("ase".to_string());
            palettes.push(palette);
        }
    }

    // Frames and cels.
    let mut frames = Vec::with_capacity(frame_count);
    for (index, duration) in frame_durations.iter().enumerate() {
        frames.push(Frame::new(
            parse_generated(FrameId::parse(&format!("frm_{:06}", index + 1)))?,
            *duration,
        ));
    }
    let mut cels = Vec::new();
    let mut seen_cels: BTreeSet<(LayerId, FrameId)> = BTreeSet::new();
    for ((frame_index, layer_index), (content_id, x, y, opacity, z_index)) in &resolved {
        let Some(Some(layer_id)) = ase_to_model_layer.get(*layer_index) else {
            warnings.push(warning(
                "TILEMAP_UNRESOLVED",
                format!("Skipped cel on unsupported/skipped layer index {layer_index}"),
            ));
            continue;
        };
        let frame_id = frames[*frame_index].id.clone();
        if !seen_cels.insert((layer_id.clone(), frame_id.clone())) {
            return Err(corrupt("Duplicate cel for the same layer/frame in ASE"));
        }
        let mut cel = Cel::new(
            layer_id.clone(),
            frame_id,
            parse_generated(crate::util::ContentId::parse(content_id))?,
            i32::from(*x),
            i32::from(*y),
        );
        cel.opacity = *opacity;
        cel.z_index = i32::from(*z_index);
        cels.push(cel);
    }

    // Tags.
    let mut tags = Vec::new();
    for (index, raw) in raw_tags.iter().enumerate() {
        let direction = direction_from_ase(raw.direction)?;
        let mut tag = FrameTag::new(
            parse_generated(TagId::parse(&format!("tag_{:06}", index + 1)))?,
            raw.name.clone(),
            frames[usize::from(raw.from)].id.clone(),
            frames[usize::from(raw.to)].id.clone(),
        );
        tag.direction = direction;
        tag.repeat = raw.repeat;
        tag.color = if raw.color == [0, 0, 0] {
            RgbColor::new(0xCC, 0xCC, 0xCC)
        } else {
            RgbColor::new(raw.color[0], raw.color[1], raw.color[2])
        };
        if let Some(rgba) = raw.rgba {
            tag.color = RgbColor::new(rgba.r, rgba.g, rgba.b);
        }
        let _ = &tag_user_data;
        tags.push(tag);
    }

    // Extensions preserve unhandled chunks.
    let mut extensions_obj = JsonValue::empty_object();
    if !extra_chunks.is_empty() {
        extensions_obj.insert("rawChunks", JsonValue::Array(extra_chunks));
    }
    if !user_data_records.is_empty() {
        extensions_obj.insert("userData", JsonValue::Array(user_data_records));
    }
    extensions_obj.insert("source", JsonValue::String("aseprite".into()));
    let metadata = DocumentMetadata {
        title: None,
        created_at: None,
        modified_at: None,
        app_version: None,
        custom: None,
        extensions: Some(JsonValue::object([("ase", extensions_obj)])),
    };
    let settings = DocumentSettings {
        snap_to_grid: false,
        background_preference: crate::model::BackgroundPreference::Checker,
        user_data: None,
    };
    let mut sprite = Sprite::new(
        CanvasSpec::new(u32::from(width), u32::from(height)).with_pixel_ratio(PixelRatio::new(
            if pixel_w == 0 { 1 } else { u16::from(pixel_w) },
            if pixel_h == 0 { 1 } else { u16::from(pixel_h) },
        )),
        color_mode,
    );
    sprite.color_space = color_space;
    sprite.layers = model_layers;
    sprite.frames = frames;
    sprite.cels = cels;
    sprite.tags = tags;
    sprite.palette_set.palettes = palettes;
    sprite.assets = Assets::default();
    const DEFAULT_GRID: u16 = 16;
    sprite.grid = GridSpec {
        width: if grid_w == 0 { DEFAULT_GRID } else { grid_w },
        height: if grid_h == 0 { DEFAULT_GRID } else { grid_h },
        origin_x: i32::from(grid_x),
        origin_y: i32::from(grid_y),
    };
    let doc_id = parse_generated(DocumentId::parse("doc_000001"))?;
    let mut document = Document::new(doc_id, sprite, contents_store, Arc::new(TileArena::new()));
    document.metadata = metadata;
    document.settings = settings;
    document.validate(policy).map_err(|error| {
        CoreError::new(
            ErrorCode::InvalidImportResult,
            format!("ASE import produced an invalid document: {}", error.message),
        )
        .with_details(error.details.clone().unwrap_or(JsonValue::Null))
    })?;
    let model = ModelIr::from_document(&document);
    Ok(AseImport {
        model,
        contents: document.contents,
        warnings,
    })
}

struct OutLayer<'a> {
    layer: &'a Layer,
    depth: u16,
    index: usize,
}

fn collect_layers(
    layers: &[Layer],
    parent: Option<&LayerId>,
    depth: u16,
    out: &mut Vec<(usize, u16)>,
    skip_tilemap: bool,
) {
    let mut children: Vec<(usize, &Layer)> = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.parent_id.as_ref() == parent)
        .collect();
    children.sort_by(|a, b| (a.1.order, a.1.id.as_str()).cmp(&(b.1.order, b.1.id.as_str())));
    for (model_index, layer) in children {
        if skip_tilemap && layer.kind == LayerKind::Tilemap {
            continue;
        }
        out.push((model_index, depth));
        if layer.kind == LayerKind::Group {
            let id = layer.id.clone();
            collect_layers(layers, Some(&id), depth + 1, out, skip_tilemap);
        }
    }
}

fn write_ase_chunk(out: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    let size = 6 + payload.len();
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(payload);
}

fn put_string(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    let len = bytes.len().min(u16::MAX as usize);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
}

fn palette_chunk_payload(palette: &Palette) -> Vec<u8> {
    let mut out = Vec::new();
    let count = palette.entries.len().min(256);
    out.extend_from_slice(&(count as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(count.saturating_sub(1) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    for entry in palette.entries.iter().take(count) {
        let has_name = entry.name.is_some();
        out.extend_from_slice(&(u16::from(has_name)).to_le_bytes());
        let arr = entry.color.to_array();
        out.extend_from_slice(&arr);
        if let Some(name) = &entry.name {
            put_string(&mut out, name);
        }
    }
    out
}

/// Exports a document to `.aseprite` bytes.
pub fn write_ase(document: &Document, options: &AseWriteOptions) -> CoreResult<AseExport> {
    let mut warnings = Vec::new();
    let mut out_layers: Vec<(usize, u16)> = Vec::new();
    collect_layers(
        &document.sprite.layers,
        None,
        0,
        &mut out_layers,
        options.skip_unsupported_layers,
    );
    if options.skip_unsupported_layers {
        let skipped = document
            .sprite
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Tilemap)
            .count();
        if skipped > 0 {
            warnings.push(warning(
                "UNSUPPORTED_LAYER_SKIPPED",
                format!("{skipped} tilemap layer(s) skipped during ASE export"),
            ));
        }
    } else if document
        .sprite
        .layers
        .iter()
        .any(|l| l.kind == LayerKind::Tilemap)
    {
        return Err(CoreError::new(
            ErrorCode::UnsupportedLayer,
            "Tilemap layers cannot be exported to ASE without a tileset",
        )
        .with_details(JsonValue::object([("reason", "tilemap_layer".into())])));
    }
    if document.sprite.layers.len() > u16::MAX as usize {
        return Err(CoreError::limit_exceeded("Too many layers for ASE"));
    }
    if document.sprite.frames.len() > u16::MAX as usize {
        return Err(CoreError::limit_exceeded("Too many frames for ASE"));
    }
    if document.sprite.canvas.width > u16::MAX as u32 || document.sprite.canvas.height > u16::MAX as u32 {
        return Err(CoreError::limit_exceeded("Canvas exceeds ASE u16 dimensions"));
    }
    let depth: u16 = match document.sprite.color_mode {
        ColorMode::Rgba => 32,
        ColorMode::Grayscale => 16,
        ColorMode::Indexed => 8,
    };
    let mut layer_index_by_model: BTreeMap<usize, usize> = BTreeMap::new();
    let mut ase_layers: Vec<OutLayer<'_>> = Vec::new();
    for (idx, (model_index, depth)) in out_layers.iter().enumerate() {
        layer_index_by_model.insert(*model_index, idx);
        ase_layers.push(OutLayer {
            layer: &document.sprite.layers[*model_index],
            depth: *depth,
            index: idx,
        });
    }
    let _ = &ase_layers;
    let palette_for_frame = |frame_id: &FrameId| -> Option<&Palette> {
        document
            .sprite
            .palette_set
            .palettes
            .iter()
            .filter(|p| {
                document
                    .sprite
                    .frame_index(&p.frame_id)
                    .is_some_and(|pi| pi <= document.sprite.frame_index(frame_id).unwrap_or(usize::MAX))
            })
            .max_by_key(|p| document.sprite.frame_index(&p.frame_id).unwrap_or(0))
            .or_else(|| {
                document
                    .sprite
                    .palette_set
                    .palettes
                    .iter()
                    .find(|p| &p.frame_id == frame_id)
            })
    };
    let active_palette = document
        .sprite
        .palette_set
        .active_palette_id
        .as_ref()
        .and_then(|id| document.sprite.palette_set.by_id(id))
        .or_else(|| {
            document
                .sprite
                .frames
                .first()
                .and_then(|f| palette_for_frame(&f.id))
        })
        .or_else(|| document.sprite.palette_set.palettes.first());
    let transparent_index = if document.sprite.color_mode == ColorMode::Indexed {
        active_palette.and_then(|p| p.transparent_index).unwrap_or(0)
    } else {
        0
    };
    let speed = document
        .sprite
        .frames
        .first()
        .map(|f| f.duration_ms)
        .unwrap_or(100);
    let mut cursor_out = Vec::new();
    // Header fields are patched after frames are written.
    let mut palette_chunks_written = 0usize;
    let mut layers_written = 0usize;
    let mut cels_written = 0usize;
    let mut tags_written = 0usize;
    // Preserved opaque chunks from a previous import.
    let mut preserved_chunks: Vec<(u16, Vec<u8>)> = Vec::new();
    if let Some(raw) = document
        .metadata
        .extensions
        .as_ref()
        .and_then(|e| e.get("ase"))
        .and_then(|a| a.get("rawChunks"))
        .and_then(JsonValue::as_array)
    {
        for item in raw {
            let Some(ty) = item
                .get("type")
                .and_then(JsonValue::as_i64)
                .and_then(|v| u16::try_from(v).ok())
            else {
                continue;
            };
            let Some(hex) = item.get("hex").and_then(JsonValue::as_str) else {
                continue;
            };
            if let Some(bytes) = hex_decode(hex) {
                preserved_chunks.push((ty, bytes));
            }
        }
    }
    let mut linked_history: BTreeMap<LinkedHistoryKey, usize> = BTreeMap::new();
    let mut total_cels = 0usize;
    for (frame_index, frame) in document.sprite.frames.iter().enumerate() {
        let frame_offset = cursor_out.len();
        // Frame header placeholder.
        cursor_out.extend_from_slice(&[0u8; 16]);
        let mut chunk_count = 0usize;
        let push_chunk = |bytes: &mut Vec<u8>, kind: u16, payload: &[u8]| {
            write_ase_chunk(bytes, kind, payload);
        };
        // Palette changes for this frame.
        if let Some(palette) = palette_for_frame(&frame.id) {
            let previous_opt = if frame_index == 0 {
                None
            } else {
                document
                    .sprite
                    .frames
                    .get(frame_index - 1)
                    .and_then(|prev| palette_for_frame(&prev.id))
            };
            if previous_opt != Some(palette) {
                let payload = palette_chunk_payload(palette);
                push_chunk(&mut cursor_out, 0x2019, &payload);
                chunk_count += 1;
                palette_chunks_written += 1;
            }
        }
        if frame_index == 0 {
            // Tags.
            if !document.sprite.tags.is_empty() {
                let mut payload = Vec::new();
                let tags: Vec<&FrameTag> = document
                    .sprite
                    .tags
                    .iter()
                    .filter(|tag| {
                        document.sprite.frame_index(&tag.start_frame_id).is_some()
                            && document.sprite.frame_index(&tag.end_frame_id).is_some()
                    })
                    .collect();
                payload.extend_from_slice(&(tags.len() as u16).to_le_bytes());
                payload.extend_from_slice(&[0u8; 8]);
                let mut written_tags = 0usize;
                for tag in tags {
                    let from = document.sprite.frame_index(&tag.start_frame_id).unwrap_or(0);
                    let to = document.sprite.frame_index(&tag.end_frame_id).unwrap_or(0);
                    if from > to {
                        warnings.push(warning(
                            "TAG_REMOVED",
                            format!("Tag {} has an invalid range and was skipped", tag.name),
                        ));
                        continue;
                    }
                    payload.extend_from_slice(&(from as u16).to_le_bytes());
                    payload.extend_from_slice(&(to as u16).to_le_bytes());
                    payload.push(direction_to_ase(tag.direction));
                    payload.extend_from_slice(&tag.repeat.to_le_bytes());
                    payload.extend_from_slice(&[0u8; 6]);
                    payload.extend_from_slice(&[tag.color.r, tag.color.g, tag.color.b]);
                    payload.push(0);
                    put_string(&mut payload, &tag.name);
                    written_tags += 1;
                }
                // Patch count in case invalid tags were removed.
                let count = (written_tags as u16).to_le_bytes();
                payload[0] = count[0];
                payload[1] = count[1];
                if written_tags > 0 {
                    push_chunk(&mut cursor_out, 0x2018, &payload);
                    chunk_count += 1;
                    tags_written += 1;
                }
            }
            // Layers.
            for out_layer in &ase_layers {
                let layer = out_layer.layer;
                let mut payload = Vec::new();
                let mut flags = 0u16;
                if layer.flags.visible {
                    flags |= 1;
                }
                if !layer.flags.locked {
                    flags |= 2;
                }
                if layer.flags.background {
                    flags |= 8;
                }
                if layer.flags.continuous {
                    flags |= 16;
                }
                if layer.flags.collapsed {
                    flags |= 32;
                }
                if layer.kind == LayerKind::Reference {
                    flags |= 64;
                }
                payload.extend_from_slice(&flags.to_le_bytes());
                let layer_type = if layer.kind == LayerKind::Group { 1u16 } else { 0 };
                payload.extend_from_slice(&layer_type.to_le_bytes());
                payload.extend_from_slice(&out_layer.depth.to_le_bytes());
                payload.extend_from_slice(&0u16.to_le_bytes());
                payload.extend_from_slice(&0u16.to_le_bytes());
                payload.extend_from_slice(&blend_to_ase(layer.blend_mode).to_le_bytes());
                payload.push(layer.opacity);
                payload.extend_from_slice(&[0u8; 3]);
                put_string(&mut payload, &layer.name);
                push_chunk(&mut cursor_out, 0x2004, &payload);
                chunk_count += 1;
                layers_written += 1;
                let _ = out_layer.index;
            }
            // Preserved opaqued chunks (slices/tilesets/user data/external files/ICC).
            for (ty, payload) in &preserved_chunks {
                // Skip an ICC-heavy color profile if it is 0x2007 with unsupported profile
                // (we still write raw color-profile chunks as-is when present).
                push_chunk(&mut cursor_out, *ty, payload);
                chunk_count += 1;
            }
        }
        // Cels for this frame.
        let mut cels_here: Vec<&Cel> = document
            .sprite
            .cels
            .iter()
            .filter(|cel| cel.frame_id == frame.id)
            .collect();
        cels_here.sort_by(|a, b| a.layer_id.as_str().cmp(b.layer_id.as_str()));
        for cel in cels_here {
            let Some(&ase_layer_index) = document
                .sprite
                .layers
                .iter()
                .position(|l| l.id == cel.layer_id)
                .and_then(|model_index| layer_index_by_model.get(&model_index))
            else {
                warnings.push(warning(
                    "UNSUPPORTED_LAYER_SKIPPED",
                    format!("Cel on skipped/non-exported layer {} skipped", cel.layer_id),
                ));
                continue;
            };
            let Some(content) = document.contents.get(&cel.content_id) else {
                return Err(corrupt(format!(
                    "Cel {} references missing content {}",
                    cel.layer_id, cel.content_id
                )));
            };
            if content.width() > u16::MAX as u32 || content.height() > u16::MAX as u32 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "Cel content dimensions exceed ASE u16 limits",
                ));
            }
            if cel.x < i16::MIN as i32
                || cel.x > i16::MAX as i32
                || cel.y < i16::MIN as i32
                || cel.y > i16::MAX as i32
            {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    format!("Cel position ({}, {}) is outside ASE int16 range", cel.x, cel.y),
                ));
            }
            if cel.z_index < i16::MIN as i32 || cel.z_index > i16::MAX as i32 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "Cel zIndex is outside ASE int16 range",
                ));
            }
            let record_key = (
                ase_layer_index,
                cel.content_id.as_str().to_string(),
                cel.x as i16,
                cel.y as i16,
                cel.opacity,
                cel.z_index as i16,
            );
            let mut payload = Vec::new();
            payload.extend_from_slice(&(ase_layer_index as u16).to_le_bytes());
            payload.extend_from_slice(&(cel.x as i16).to_le_bytes());
            payload.extend_from_slice(&(cel.y as i16).to_le_bytes());
            payload.push(cel.opacity);
            if let Some(&previous_frame) = linked_history.get(&record_key) {
                payload.extend_from_slice(&1u16.to_le_bytes()); // linked
                payload.extend_from_slice(&(cel.z_index as i16).to_le_bytes());
                payload.extend_from_slice(&[0u8; 5]);
                payload.extend_from_slice(&(previous_frame as u16).to_le_bytes());
            } else {
                linked_history.insert(record_key, frame_index);
                payload.extend_from_slice(&2u16.to_le_bytes()); // compressed image
                payload.extend_from_slice(&(cel.z_index as i16).to_le_bytes());
                payload.extend_from_slice(&[0u8; 5]);
                let raw = content.buffer().to_raw();
                payload.extend_from_slice(&(content.width() as u16).to_le_bytes());
                payload.extend_from_slice(&(content.height() as u16).to_le_bytes());
                let compressed = super::compression::zlib_compress(&raw);
                if compressed.len() > u32::MAX as usize {
                    return Err(CoreError::limit_exceeded("Compressed ASE cel too large"));
                }
                payload.extend_from_slice(&compressed);
            }
            push_chunk(&mut cursor_out, 0x2005, &payload);
            chunk_count += 1;
            cels_written += 1;
            total_cels += 1;
        }
        let frame_len = cursor_out.len() - frame_offset;
        let frame_len_u32 =
            u32::try_from(frame_len).map_err(|_| CoreError::limit_exceeded("ASE frame exceeds u32 size"))?;
        cursor_out[frame_offset..frame_offset + 4].copy_from_slice(&frame_len_u32.to_le_bytes());
        cursor_out[frame_offset + 4..frame_offset + 6].copy_from_slice(&0xF1FAu16.to_le_bytes());
        let old_count = if chunk_count <= u16::MAX as usize {
            chunk_count as u16
        } else {
            0xFFFF
        };
        cursor_out[frame_offset + 6..frame_offset + 8].copy_from_slice(&old_count.to_le_bytes());
        cursor_out[frame_offset + 8..frame_offset + 10].copy_from_slice(&frame.duration_ms.to_le_bytes());
        cursor_out[frame_offset + 12..frame_offset + 16].copy_from_slice(&(chunk_count as u32).to_le_bytes());
        if frame_index == 0 && chunk_count > 0xFFFF {
            // old_count == 0xFFFF means new_chunks is used.
        }
    }
    let file_size = u32::try_from(cursor_out.len())
        .map_err(|_| CoreError::limit_exceeded("ASE file exceeds u32 size"))?;
    let mut header = Vec::with_capacity(128);
    header.extend_from_slice(&file_size.to_le_bytes());
    header.extend_from_slice(&0xA5E0u16.to_le_bytes());
    header.extend_from_slice(&(document.sprite.frames.len() as u16).to_le_bytes());
    header.extend_from_slice(&(document.sprite.canvas.width as u16).to_le_bytes());
    header.extend_from_slice(&(document.sprite.canvas.height as u16).to_le_bytes());
    header.extend_from_slice(&depth.to_le_bytes());
    header.extend_from_slice(&1u32.to_le_bytes()); // layer opacity valid
    header.extend_from_slice(&speed.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.push(transparent_index);
    header.extend_from_slice(&[0u8; 3]);
    let ncolors = active_palette
        .map(|p| p.entries.len().min(256) as u16)
        .unwrap_or(0);
    header.extend_from_slice(&ncolors.to_le_bytes());
    let pixel_w = if document.sprite.canvas.pixel_ratio.w == 1 {
        1u8
    } else {
        document.sprite.canvas.pixel_ratio.w.min(255) as u8
    };
    let pixel_h = if document.sprite.canvas.pixel_ratio.h == 1 {
        1u8
    } else {
        document.sprite.canvas.pixel_ratio.h.min(255) as u8
    };
    header.push(pixel_w);
    header.push(pixel_h);
    header.extend_from_slice(&(document.sprite.grid.origin_x as i16).to_le_bytes());
    header.extend_from_slice(&(document.sprite.grid.origin_y as i16).to_le_bytes());
    header.extend_from_slice(&document.sprite.grid.width.to_le_bytes());
    header.extend_from_slice(&document.sprite.grid.height.to_le_bytes());
    header.resize(128, 0);
    let mut bytes = header;
    bytes.extend_from_slice(&cursor_out);
    // If there is non-ASE metadata/custom data, report loss.
    if document.metadata.custom.is_some() {
        warnings.push(warning(
            "METADATA_NOT_EXPORTED",
            "Document metadata.custom was not exported to ASE",
        ));
    }
    if let Some(ext) = &document.metadata.extensions {
        if let Some(layers_meta) = ext.get("ase").and_then(|a| a.get("rawChunks")) {
            let _ = layers_meta;
        }
    }
    Ok(AseExport {
        bytes,
        warnings,
        frame_count: document.sprite.frames.len(),
        layer_count: ase_layers.len(),
        cel_count: total_cels,
        layers_written,
        cels_written,
        tags_written,
        palettes_written: palette_chunks_written,
    })
}

/// Exports a PNG preview of the first frame using the core PNG encoder (used
/// by tests and the `.pixora` preview chunk writer).
pub fn encode_ase_preview_rgba(width: u32, height: u32, rgba: &[u8]) -> CoreResult<Vec<u8>> {
    encode_png_rgba(width, height, rgba, 0)
}
