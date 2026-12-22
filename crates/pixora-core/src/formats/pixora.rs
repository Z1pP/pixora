//! `.pixora` container (v1.0): header/chunk records/TOC/footer with CRC32C,
//! canonical JSON `META`/`DOCM`/`EXTN`, binary `PLTE` and tiled `PIXL` chunks,
//! optional `PREV`/`THMB` PNG accelerators, strict reader and partial recovery.
//!
//! Deviations documented in IADR-0007:
//! * `DOCM` is the canonical `ModelIr` JSON with palette entries moved to
//!   `PLTE` chunks (`palettes[].chunkIndex`/`entryCount`/`entryNames`);
//! * zlib codec writes deterministic DEFLATE (LZ77 + fixed/dynamic Huffman,
//!   stored fallback; valid RFC 1950); the reader supports full DEFLATE inflate.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::color::{ColorMode, PixelFormat, Rgba8};
use crate::document::DocumentSnapshot;
use crate::model::{Document, ModelIr, DOCUMENT_FORMAT_VERSION};
use crate::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use crate::policy::Policy;
use crate::render::{Compositor, RenderBackground, RenderRequest};
use crate::util::{ContentId, CoreError, CoreResult, ErrorCode, FrameId, JsonValue};

use super::compression::{crc32c, zlib_compress, zlib_decompress};
use super::png::encode_png_rgba;

/// Container major version implemented by this writer/reader.
pub const PIXORA_CONTAINER_MAJOR: u16 = 1;
/// Container minor version implemented by this writer/reader.
pub const PIXORA_CONTAINER_MINOR: u16 = 0;
/// File header magic.
pub const PIXORA_MAGIC: [u8; 8] = *b"PIXORA\r\n";
/// Footer magic.
pub const PIXEND_MAGIC: [u8; 8] = *b"PIXEND\r\n";
/// Header size in bytes.
pub const PIXORA_HEADER_SIZE: usize = 32;
/// Footer size in bytes.
pub const PIXORA_FOOTER_SIZE: usize = 40;
const CHUNK_HEADER_SIZE: usize = 24;
const TOC_ENTRY_SIZE: usize = 48;
const OPTIONAL_CHUNK_FLAG: u32 = 1 << 8;
const CODEC_RAW: u32 = 0;
const CODEC_ZLIB: u32 = 1;

/// Writer options for `.pixora`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixoraWriteOptions {
    /// Include a 1:1 PNG preview of the first frame (`PREV`).
    pub include_preview: bool,
    /// Include a <=256px PNG thumbnail of the first frame (`THMB`).
    pub include_thumbnail: bool,
    /// Include the `EXTN` chunk when `metadata.extensions` is present.
    pub include_extn: bool,
}

impl Default for PixoraWriteOptions {
    fn default() -> Self {
        Self {
            include_preview: false,
            include_thumbnail: false,
            include_extn: true,
        }
    }
}

/// Result of reading a `.pixora` file (model + pixel content store).
pub struct PixoraImport {
    /// Canonical model (contents descriptors match `contents`).
    pub model: ModelIr,
    /// Decoded pixel contents keyed by `ContentId` from the file.
    pub contents: ContentStore,
    /// Non-fatal warnings.
    pub warnings: Vec<JsonValue>,
    /// True when the document was reconstructed by partial recovery.
    pub recovered: bool,
    /// Original `documentId` stored in `META`.
    pub source_document_id: Option<String>,
    /// Parsed `META` manifest.
    pub meta: JsonValue,
}

fn format_corrupt(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatCorrupt, message.into())
}

fn format_unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatUnsupported, message.into())
}

fn warning(code: &str, message: impl Into<String>) -> JsonValue {
    JsonValue::object([
        ("code", code.to_string().into()),
        ("message", message.into().into()),
        ("severity", "warning".into()),
    ])
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn read_u16(bytes: &[u8], offset: usize) -> CoreResult<u16> {
    let s = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| format_corrupt("truncated container"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> CoreResult<u32> {
    let s = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format_corrupt("truncated container"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> CoreResult<u64> {
    let s = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| format_corrupt("truncated container"))?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn pixel_format_code(format: PixelFormat) -> u8 {
    match format {
        PixelFormat::Rgba8 => 1,
        PixelFormat::Indexed8 => 2,
        PixelFormat::Gray8a => 3,
    }
}

fn pixel_format_from_code(code: u8) -> CoreResult<PixelFormat> {
    match code {
        1 => Ok(PixelFormat::Rgba8),
        2 => Ok(PixelFormat::Indexed8),
        3 => Ok(PixelFormat::Gray8a),
        other => Err(format_unsupported(format!("Unknown PIXL pixel_format {other}"))),
    }
}

fn format_code(format: PixelFormat) -> &'static str {
    format.as_str()
}

/// Encodes one content buffer into the unpacked `PIXL` payload layout.
fn encode_pixl(buffer: &PixelBuffer) -> (Vec<u8>, u32, u32, u32) {
    let format = buffer.format();
    let bpp = format.bytes_per_pixel() as usize;
    let tile_size = 64usize;
    let width = buffer.width();
    let height = buffer.height();
    let tiles_x = width.div_ceil(64);
    let tiles_y = height.div_ceil(64);
    let empty_value = if format == PixelFormat::Indexed8 {
        buffer.empty_value()
    } else {
        0
    };
    let empty_byte = match format {
        PixelFormat::Rgba8 | PixelFormat::Gray8a => 0,
        PixelFormat::Indexed8 => empty_value,
    };
    let raw = buffer.to_raw();
    let row_bytes = width as usize * bpp;
    let mut records: Vec<(u16, u16, Vec<u8>)> = Vec::new();
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let mut tile = vec![empty_byte; tile_size * tile_size * bpp];
            let tile_row_bytes = tile_size * bpp;
            let mut has_pixel = false;
            for ly in 0..tile_size {
                let y = ty as usize * tile_size + ly;
                if y >= height as usize {
                    break;
                }
                for lx in 0..tile_size {
                    let x = tx as usize * tile_size + lx;
                    if x >= width as usize {
                        break;
                    }
                    let src = y * row_bytes + x * bpp;
                    let dst = ly * tile_row_bytes + lx * bpp;
                    let pixel = &raw[src..src + bpp];
                    if pixel.iter().any(|&b| b != empty_byte) {
                        has_pixel = true;
                    }
                    tile[dst..dst + bpp].copy_from_slice(pixel);
                }
            }
            if has_pixel {
                records.push((tx as u16, ty as u16, tile));
            }
        }
    }
    let mut out = Vec::with_capacity(20 + records.len() * (4 + tile_size * tile_size * bpp));
    out.push(pixel_format_code(format));
    out.push(empty_value);
    put_u16(&mut out, tile_size as u16);
    put_u16(&mut out, tiles_x as u16);
    put_u16(&mut out, tiles_y as u16);
    put_u32(&mut out, width);
    put_u32(&mut out, height);
    put_u32(&mut out, records.len() as u32);
    for (tx, ty, tile) in &records {
        put_u16(&mut out, *tx);
        put_u16(&mut out, *ty);
        out.extend_from_slice(tile);
    }
    (out, tiles_x, tiles_y, records.len() as u32)
}

/// Decodes one unpacked `PIXL` payload into a pixel buffer.
fn decode_pixl(
    payload: &[u8],
    expected_format: PixelFormat,
    expected_width: u32,
    expected_height: u32,
    arena: Arc<TileArena>,
) -> CoreResult<(PixelBuffer, u8)> {
    if payload.len() < 20 {
        return Err(format_corrupt("PIXL payload is shorter than its header"));
    }
    let format = pixel_format_from_code(payload[0])?;
    let empty_value = payload[1];
    let tile_size = read_u16(payload, 2)? as usize;
    let tiles_x = read_u16(payload, 4)? as usize;
    let tiles_y = read_u16(payload, 6)? as usize;
    let width = read_u32(payload, 8)?;
    let height = read_u32(payload, 12)?;
    let present_count = read_u32(payload, 16)? as usize;
    if tile_size != 64 {
        return Err(format_unsupported(format!(
            "Unsupported PIXL tile_size {tile_size}"
        )));
    }
    if format != expected_format || width != expected_width || height != expected_height {
        return Err(format_corrupt(
            "PIXL header does not match the content descriptor",
        ));
    }
    let expected_tiles_x = width.div_ceil(64);
    let expected_tiles_y = height.div_ceil(64);
    if tiles_x != expected_tiles_x as usize || tiles_y != expected_tiles_y as usize {
        return Err(format_corrupt("PIXL tile grid does not match content size"));
    }
    let bpp = format.bytes_per_pixel() as usize;
    let tile_bytes = tile_size * tile_size * bpp;
    let expected_len = 20usize
        .checked_add(
            present_count
                .checked_mul(4 + tile_bytes)
                .ok_or_else(|| format_corrupt("PIXL payload size overflow"))?,
        )
        .ok_or_else(|| format_corrupt("PIXL payload size overflow"))?;
    if payload.len() != expected_len {
        return Err(format_corrupt("PIXL present_count/length mismatch"));
    }
    let empty_byte = match format {
        PixelFormat::Rgba8 | PixelFormat::Gray8a => 0,
        PixelFormat::Indexed8 => empty_value,
    };
    let row_bytes = width as usize * bpp;
    let mut raw = vec![empty_byte; row_bytes * height as usize];
    let mut cursor = 20usize;
    let mut previous: Option<(usize, usize)> = None;
    for _ in 0..present_count {
        let tx = read_u16(payload, cursor)? as usize;
        let ty = read_u16(payload, cursor + 2)? as usize;
        cursor += 4;
        if tx >= tiles_x || ty >= tiles_y {
            return Err(format_corrupt("PIXL tile coordinate out of range"));
        }
        if let Some((px, py)) = previous {
            if (ty, tx) <= (py, px) {
                return Err(format_corrupt(
                    "PIXL tiles are duplicated or not sorted by (ty, tx)",
                ));
            }
        }
        previous = Some((tx, ty));
        let tile = &payload[cursor..cursor + tile_bytes];
        cursor += tile_bytes;
        let tile_row_bytes = tile_size * bpp;
        for ly in 0..tile_size {
            let y = ty * tile_size + ly;
            if y >= height as usize {
                break;
            }
            for lx in 0..tile_size {
                let x = tx * tile_size + lx;
                if x >= width as usize {
                    break;
                }
                let src = ly * tile_row_bytes + lx * bpp;
                let dst = y * row_bytes + x * bpp;
                raw[dst..dst + bpp].copy_from_slice(&tile[src..src + bpp]);
            }
        }
    }
    let raw_crc = crc32c(&raw);
    let buffer = PixelBuffer::from_raw(
        format,
        width,
        height,
        if format == PixelFormat::Indexed8 {
            empty_value
        } else {
            0
        },
        &raw,
        arena,
    )?;
    Ok((buffer, (raw_crc & 0xFF) as u8))
}

fn encode_plte(entries: &[crate::color::PaletteEntry], transparent_index: Option<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + entries.len() * 4);
    put_u16(&mut out, entries.len() as u16);
    put_u16(&mut out, 0); // format 0 = RGBA8
    out.push(transparent_index.unwrap_or(0));
    out.push(u8::from(transparent_index.is_some()));
    out.push(0);
    out.push(0);
    for entry in entries {
        out.extend_from_slice(&entry.color.to_array());
    }
    out
}

fn decode_plte(payload: &[u8]) -> CoreResult<Vec<Rgba8>> {
    if payload.len() < 8 {
        return Err(format_corrupt("PLTE payload too short"));
    }
    let count = read_u16(payload, 0)? as usize;
    let format = read_u16(payload, 2)?;
    if format != 0 {
        return Err(format_unsupported(format!("Unsupported PLTE format {format}")));
    }
    if payload.len() != 8 + count * 4 {
        return Err(format_corrupt("PLTE entry count/length mismatch"));
    }
    let mut out = Vec::with_capacity(count);
    for chunk in payload[8..].as_chunks::<4>().0 {
        out.push(Rgba8::new(chunk[0], chunk[1], chunk[2], chunk[3]));
    }
    Ok(out)
}

fn render_first_frame_png(document: &Document, max_side: Option<u32>) -> CoreResult<Vec<u8>> {
    let frame_id = document
        .sprite
        .frames
        .first()
        .map(|f| &f.id)
        .ok_or_else(|| format_corrupt("Document has no frames"))?;
    let request = RenderRequest::scene(frame_id.clone()).with_background(RenderBackground::Transparent);
    let surface = Compositor::render(document, &request)?;
    let (w, h) = (surface.width(), surface.height());
    let rgba = surface.bytes().to_vec();
    if let Some(limit) = max_side {
        if w > limit || h > limit {
            let scale = (w.max(h)).div_ceil(limit);
            let nw = (w / scale).max(1);
            let nh = (h / scale).max(1);
            let mut scaled = vec![0u8; nw as usize * nh as usize * 4];
            for y in 0..nh {
                for x in 0..nw {
                    let sx = ((x * w) / nw).min(w - 1);
                    let sy = ((y * h) / nh).min(h - 1);
                    let src = ((sy * w + sx) * 4) as usize;
                    let dst = ((y * nw + x) * 4) as usize;
                    scaled[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
                }
            }
            return encode_png_rgba(nw, nh, &scaled, 0);
        }
    }
    encode_png_rgba(w, h, &rgba, 0)
}

struct ReadyChunk {
    fourcc: [u8; 4],
    index: u32,
    flags: u32,
    compressed: Vec<u8>,
    uncompressed_len: u64,
    crc_stored: u32,
    crc_uncompressed: u32,
    record_offset: u64,
}

fn prepare_chunk(fourcc: &[u8; 4], index: u32, payload: &[u8], zlib: bool) -> ReadyChunk {
    let compressed = if zlib {
        zlib_compress(payload)
    } else {
        payload.to_vec()
    };
    let flags = if zlib { CODEC_ZLIB } else { CODEC_RAW };
    ReadyChunk {
        fourcc: *fourcc,
        index,
        flags,
        crc_stored: crc32c(&compressed),
        crc_uncompressed: crc32c(payload),
        compressed,
        uncompressed_len: payload.len() as u64,
        record_offset: 0,
    }
}

/// Serializes a document to deterministic `.pixora` bytes.
pub fn write_pixora(document: &Document, options: &PixoraWriteOptions) -> CoreResult<Vec<u8>> {
    let mut ir = ModelIr::from_document(document);
    ir.canonicalize();
    let mut docm = ir.to_json();
    let docm_obj = docm
        .as_object_mut()
        .ok_or_else(|| format_corrupt("ModelIr serialization is not an object"))?;
    // Move palette entries from DOCM into PLTE chunks.
    let mut plte_payloads: Vec<Vec<u8>> = Vec::new();
    let mut palette_meta: Vec<JsonValue> = Vec::new();
    let Some(JsonValue::Array(palettes_value)) = docm_obj.get_mut("palettes") else {
        return Err(format_corrupt("ModelIr JSON has no palettes array"));
    };
    for (index, palette_value) in palettes_value.iter_mut().enumerate() {
        let Some(pobj) = palette_value.as_object_mut() else {
            return Err(format_corrupt("Invalid palette entry in ModelIr JSON"));
        };
        let entries_value = pobj
            .remove("entries")
            .ok_or_else(|| format_corrupt("ModelIr palette has no entries"))?;
        let entries_array = entries_value
            .as_array()
            .ok_or_else(|| format_corrupt("ModelIr palette entries is not an array"))?;
        let transparent_index = pobj
            .get("transparentIndex")
            .and_then(JsonValue::as_i64)
            .map(|v| v as u8);
        let mut entries = Vec::with_capacity(entries_array.len());
        let mut names = Vec::with_capacity(entries_array.len());
        let mut any_name = false;
        for item in entries_array {
            let color_hex = item
                .get("color")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| format_corrupt("Palette entry has no color"))?;
            let color = Rgba8::parse_hex(color_hex)?;
            entries.push(crate::color::PaletteEntry {
                color,
                name: item.get("name").and_then(JsonValue::as_str).map(str::to_string),
            });
            match item.get("name").and_then(JsonValue::as_str) {
                Some(name) => {
                    any_name = true;
                    names.push(JsonValue::String(name.to_string()));
                }
                None => names.push(JsonValue::Null),
            }
        }
        plte_payloads.push(encode_plte(&entries, transparent_index));
        pobj.insert("chunkIndex".to_string(), (index as u64).into());
        pobj.insert("entryCount".to_string(), (entries.len() as u64).into());
        if any_name {
            pobj.insert("entryNames".to_string(), JsonValue::Array(names));
        }
        let mut meta_palette = JsonValue::object([
            ("paletteId", pobj.get("id").cloned().unwrap_or(JsonValue::Null)),
            ("chunkIndex", (index as u64).into()),
            ("entryCount", (entries.len() as u64).into()),
        ]);
        if let Some(t) = &transparent_index {
            meta_palette.insert("transparentIndex", JsonValue::Int(i64::from(*t)));
        }
        palette_meta.push(meta_palette);
    }
    let extensions_value = document.metadata.extensions.clone();
    let write_extn = options.include_extn && extensions_value.is_some();
    if extensions_value.is_some() {
        // Extensions are stored exclusively in the optional EXTN chunk so
        // `include_extn=false` omits them predictably.
        if let Some(JsonValue::Object(metadata)) = docm_obj.get_mut("metadata") {
            metadata.remove("extensions");
        }
    }
    let docm_string = docm.to_json_string();
    let docm_bytes = docm_string.into_bytes();

    // PIXL chunks in canonical contentId order.
    let mut pixl_payloads: Vec<(ContentId, Vec<u8>)> = Vec::new();
    let mut contents_meta: Vec<JsonValue> = Vec::new();
    for (index, descriptor) in ir.contents.iter().enumerate() {
        let content = document.contents.get(&descriptor.content_id).ok_or_else(|| {
            format_corrupt(format!(
                "Referenced content {} is missing from the document store",
                descriptor.content_id
            ))
        })?;
        let raw = content.buffer().to_raw();
        let pixel_hash = format!("crc32c:{:08x}", crc32c(&raw));
        let (payload, tiles_x, tiles_y, present_tiles) = encode_pixl(content.buffer());
        pixl_payloads.push((descriptor.content_id.clone(), payload));
        contents_meta.push(JsonValue::object([
            ("contentId", descriptor.content_id.as_str().to_string().into()),
            ("chunkIndex", (index as u64).into()),
            ("format", format_code(descriptor.format).to_string().into()),
            ("width", i64::from(descriptor.width).into()),
            ("height", i64::from(descriptor.height).into()),
            ("tileSize", 64i64.into()),
            ("tilesX", i64::from(tiles_x).into()),
            ("tilesY", i64::from(tiles_y).into()),
            ("presentTiles", i64::from(present_tiles).into()),
            ("pixelHash", pixel_hash.into()),
        ]));
    }

    let mut chunk_descriptors: Vec<(String, u64)> = Vec::new();
    chunk_descriptors.push(("META".to_string(), 0));
    chunk_descriptors.push(("DOCM".to_string(), 0));
    for index in 0..plte_payloads.len() {
        chunk_descriptors.push(("PLTE".to_string(), index as u64));
    }
    for index in 0..pixl_payloads.len() {
        chunk_descriptors.push(("PIXL".to_string(), index as u64));
    }
    let mut extra_chunks_plan: Vec<(&'static str, u64)> = Vec::new();
    if options.include_thumbnail {
        extra_chunks_plan.push(("THMB", 0));
    }
    if options.include_preview {
        extra_chunks_plan.push(("PREV", 0));
    }
    if write_extn {
        extra_chunks_plan.push(("EXTN", 0));
    }
    for (fourcc, index) in &extra_chunks_plan {
        chunk_descriptors.push(((*fourcc).to_string(), *index));
    }

    let mut counts = JsonValue::object([
        ("layers", (document.sprite.layers.len() as u64).into()),
        ("frames", (document.sprite.frames.len() as u64).into()),
        ("cels", (document.sprite.cels.len() as u64).into()),
        ("contents", (ir.contents.len() as u64).into()),
        ("tags", (document.sprite.tags.len() as u64).into()),
        ("palettes", (plte_payloads.len() as u64).into()),
    ]);
    let _ = &mut counts;
    let mut meta_obj = JsonValue::object([
        (
            "pixora",
            JsonValue::object([
                (
                    "container",
                    format!("{PIXORA_CONTAINER_MAJOR}.{PIXORA_CONTAINER_MINOR}").into(),
                ),
                ("documentFormat", DOCUMENT_FORMAT_VERSION.into()),
            ]),
        ),
        (
            "app",
            JsonValue::object([("name", "Pixora".into()), ("version", "1.0.0".into())]),
        ),
        ("documentId", document.id.as_str().to_string().into()),
        (
            "title",
            document.metadata.title.clone().unwrap_or_default().into(),
        ),
        (
            "canvas",
            JsonValue::object([
                ("width", i64::from(document.sprite.canvas.width).into()),
                ("height", i64::from(document.sprite.canvas.height).into()),
                (
                    "pixelRatio",
                    JsonValue::object([
                        ("w", i64::from(document.sprite.canvas.pixel_ratio.w).into()),
                        ("h", i64::from(document.sprite.canvas.pixel_ratio.h).into()),
                    ]),
                ),
            ]),
        ),
        ("colorMode", document.sprite.color_mode.as_str().into()),
        ("counts", counts),
        ("contents", JsonValue::Array(contents_meta)),
        ("palettes", JsonValue::Array(palette_meta)),
        (
            "chunks",
            JsonValue::array(chunk_descriptors.iter().map(|(fourcc, index)| {
                JsonValue::object([("fourcc", fourcc.clone().into()), ("index", (*index).into())])
            })),
        ),
        (
            "features",
            JsonValue::object([
                ("required", JsonValue::array(["pixora.core".into()])),
                (
                    "optional",
                    JsonValue::array([
                        "ui.thumbnails".into(),
                        "ui.preview".into(),
                        "pixora.extensions".into(),
                    ]),
                ),
            ]),
        ),
        (
            "extensions",
            if write_extn {
                JsonValue::array(["EXTN".into()])
            } else {
                JsonValue::array([])
            },
        ),
    ]);
    if let Some(created) = &document.metadata.created_at {
        meta_obj.insert("createdAt", JsonValue::String(created.clone()));
    }
    if let Some(modified) = &document.metadata.modified_at {
        meta_obj.insert("modifiedAt", JsonValue::String(modified.clone()));
    }
    let meta_bytes = meta_obj.to_json_string().into_bytes();

    let mut chunks: Vec<ReadyChunk> = Vec::new();
    chunks.push(prepare_chunk(b"META", 0, &meta_bytes, true));
    chunks.push(prepare_chunk(b"DOCM", 0, &docm_bytes, true));
    for (index, payload) in plte_payloads.iter().enumerate() {
        chunks.push(prepare_chunk(b"PLTE", index as u32, payload, false));
    }
    for (index, (_, payload)) in pixl_payloads.iter().enumerate() {
        chunks.push(prepare_chunk(b"PIXL", index as u32, payload, true));
    }
    if options.include_thumbnail {
        let png = render_first_frame_png(document, Some(256))?;
        chunks.push(prepare_chunk(b"THMB", 0, &png, false));
    }
    if options.include_preview {
        let png = render_first_frame_png(document, None)?;
        chunks.push(prepare_chunk(b"PREV", 0, &png, false));
    }
    if write_extn {
        let extensions_payload = JsonValue::object([(
            "extensions",
            extensions_value.unwrap_or(JsonValue::empty_object()),
        )]);
        let bytes = extensions_payload.to_json_string().into_bytes();
        chunks.push(prepare_chunk(b"EXTN", 0, &bytes, true));
    }

    // Header (32 bytes).
    let mut header = Vec::with_capacity(PIXORA_HEADER_SIZE);
    header.extend_from_slice(&PIXORA_MAGIC);
    put_u16(&mut header, PIXORA_CONTAINER_MAJOR);
    put_u16(&mut header, PIXORA_CONTAINER_MINOR);
    put_u32(&mut header, 0); // flags
    put_u32(&mut header, PIXORA_HEADER_SIZE as u32);
    let header_crc = crc32c(&header[..20]);
    put_u32(&mut header, header_crc);
    put_u64(&mut header, 0); // reserved
    debug_assert_eq!(header.len(), PIXORA_HEADER_SIZE);

    let mut out = header;
    for chunk in &mut chunks {
        chunk.record_offset = out.len() as u64;
        out.extend_from_slice(&chunk.fourcc);
        put_u32(&mut out, chunk.index);
        put_u32(&mut out, chunk.flags);
        put_u64(&mut out, chunk.compressed.len() as u64);
        put_u32(&mut out, chunk.crc_stored);
        out.extend_from_slice(&chunk.compressed);
    }
    let toc_offset = out.len() as u64;
    let toc_start = out.len();
    put_u32(&mut out, chunks.len() as u32);
    for chunk in &chunks {
        out.extend_from_slice(&chunk.fourcc);
        put_u32(&mut out, chunk.index);
        put_u32(&mut out, chunk.flags);
        put_u32(&mut out, 0); // reserved
        put_u64(&mut out, chunk.record_offset);
        put_u64(&mut out, chunk.compressed.len() as u64);
        put_u64(&mut out, chunk.uncompressed_len);
        put_u32(&mut out, chunk.crc_stored);
        put_u32(&mut out, chunk.crc_uncompressed);
    }
    let toc_length = (out.len() - toc_start) as u64;
    let toc_crc = crc32c(&out[toc_start..]);
    put_u64(&mut out, toc_offset);
    put_u64(&mut out, toc_length);
    put_u32(&mut out, chunks.len() as u32);
    put_u32(&mut out, 0);
    put_u32(&mut out, toc_crc);
    put_u32(&mut out, 0);
    out.extend_from_slice(&PIXEND_MAGIC);
    Ok(out)
}

/// Serializes a `DocumentSnapshot` to `.pixora`.
pub fn write_pixora_snapshot(
    snapshot: &DocumentSnapshot,
    options: &PixoraWriteOptions,
) -> CoreResult<Vec<u8>> {
    write_pixora(snapshot.document(), options)
}

struct TocEntry {
    fourcc: [u8; 4],
    index: u32,
    flags: u32,
    record_offset: u64,
    stored_length: u64,
    uncompressed_length: u64,
    crc_stored: u32,
    crc_uncompressed: u32,
}

fn parse_toc_entry(bytes: &[u8], offset: usize) -> CoreResult<TocEntry> {
    let slice = bytes
        .get(offset..offset + TOC_ENTRY_SIZE)
        .ok_or_else(|| format_corrupt("TOC entry out of bounds"))?;
    let mut fourcc = [0u8; 4];
    fourcc.copy_from_slice(&slice[0..4]);
    Ok(TocEntry {
        fourcc,
        index: read_u32(slice, 4)?,
        flags: read_u32(slice, 8)?,
        record_offset: read_u64(slice, 16)?,
        stored_length: read_u64(slice, 24)?,
        uncompressed_length: read_u64(slice, 32)?,
        crc_stored: read_u32(slice, 40)?,
        crc_uncompressed: read_u32(slice, 44)?,
    })
}

fn validate_header(bytes: &[u8], warnings: &mut Vec<JsonValue>) -> CoreResult<()> {
    if bytes.len() < PIXORA_HEADER_SIZE + PIXORA_FOOTER_SIZE {
        return Err(format_corrupt("File is too short to be a .pixora container"));
    }
    if bytes[..8] != PIXORA_MAGIC {
        return Err(format_corrupt("Bad .pixora magic"));
    }
    let major = read_u16(bytes, 8)?;
    let minor = read_u16(bytes, 10)?;
    let header_size = read_u32(bytes, 16)? as usize;
    if header_size != PIXORA_HEADER_SIZE {
        return Err(format_unsupported(format!(
            "Unsupported .pixora header_size {header_size}"
        )));
    }
    let stored_crc = read_u32(bytes, 20)?;
    let actual_crc = crc32c(&bytes[..20]);
    if stored_crc != actual_crc {
        return Err(format_corrupt("Header CRC32C mismatch"));
    }
    if major > PIXORA_CONTAINER_MAJOR {
        return Err(format_unsupported(format!(
            "Unsupported .pixora container major {major} (supported {PIXORA_CONTAINER_MAJOR})"
        )));
    }
    if major == 0 {
        return Err(format_unsupported("Unsupported .pixora container major 0"));
    }
    if minor > PIXORA_CONTAINER_MINOR {
        warnings.push(warning(
            "UNSUPPORTED_MINOR_VERSION",
            format!("Container minor {minor} is newer than supported {PIXORA_CONTAINER_MINOR}"),
        ));
    }
    let flags = read_u32(bytes, 12)?;
    if flags != 0 {
        warnings.push(warning(
            "UNKNOWN_FLAGS_IGNORED",
            format!("Header flags {flags:#x} are reserved and ignored"),
        ));
    }
    Ok(())
}

fn decode_chunk_payload(
    flags: u32,
    stored: &[u8],
    uncompressed_length: u64,
    crc_stored: u32,
    crc_uncompressed: u32,
    max_uncompressed: usize,
) -> CoreResult<Vec<u8>> {
    if crc32c(stored) != crc_stored {
        return Err(format_corrupt("Chunk payload CRC32C mismatch"));
    }
    let codec = flags & 0x3;
    let payload = match codec {
        CODEC_RAW => {
            if uncompressed_length != 0 && uncompressed_length != stored.len() as u64 {
                return Err(format_corrupt("Raw chunk length mismatch"));
            }
            stored.to_vec()
        }
        CODEC_ZLIB => {
            if uncompressed_length > max_uncompressed as u64 {
                return Err(CoreError::new(
                    ErrorCode::LimitExceeded,
                    format!(
                        "Chunk uncompressed_length {uncompressed_length} exceeds limit {max_uncompressed}"
                    ),
                ));
            }
            let limit = (uncompressed_length as usize).min(max_uncompressed);
            let decoded = zlib_decompress(stored, limit.max(1))?;
            if decoded.len() as u64 != uncompressed_length {
                return Err(format_corrupt(
                    "Chunk uncompressed_length does not match decompressed size",
                ));
            }
            decoded
        }
        other => return Err(format_unsupported(format!("Unsupported chunk codec {other}"))),
    };
    if crc32c(&payload) != crc_uncompressed {
        return Err(format_corrupt("Chunk uncompressed CRC32C mismatch"));
    }
    Ok(payload)
}

struct ContainerParts {
    meta: JsonValue,
    docm: JsonValue,
    plte: BTreeMap<u32, Vec<u8>>,
    pixl: BTreeMap<u32, Vec<u8>>,
    exts: Option<JsonValue>,
    warnings: Vec<JsonValue>,
}

fn parse_plte_into_docm(
    docm: &mut JsonValue,
    plte: &BTreeMap<u32, Vec<u8>>,
    warnings: &mut Vec<JsonValue>,
) -> CoreResult<()> {
    let Some(JsonValue::Array(palettes)) = docm.as_object_mut().and_then(|m| m.get_mut("palettes")) else {
        return Ok(());
    };
    for palette in palettes.iter_mut() {
        let Some(pobj) = palette.as_object_mut() else {
            return Err(format_corrupt("DOCM palette is not an object"));
        };
        let chunk_index = pobj
            .remove("chunkIndex")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| format_corrupt("DOCM palette is missing chunkIndex"))?;
        let chunk_index =
            u32::try_from(chunk_index).map_err(|_| format_corrupt("DOCM palette chunkIndex is invalid"))?;
        let entry_count = pobj.remove("entryCount");
        let names = pobj.remove("entryNames");
        let payload = plte.get(&chunk_index).ok_or_else(|| {
            format_corrupt(format!("PLTE chunk {chunk_index} referenced by DOCM is missing"))
        })?;
        let colors = decode_plte(payload)?;
        if let Some(declared) = entry_count {
            match declared.as_i64() {
                Some(count) if count >= 0 && count as usize == colors.len() => {}
                _ => {
                    return Err(format_corrupt(
                        "DOCM palette entryCount does not match PLTE entry count",
                    ))
                }
            }
        }
        let mut entries = Vec::with_capacity(colors.len());
        for (index, color) in colors.into_iter().enumerate() {
            let name = names
                .as_ref()
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.get(index))
                .and_then(JsonValue::as_str)
                .map(str::to_string);
            let mut entry = JsonValue::object([("color", color.to_hex().into())]);
            if let Some(name) = name {
                entry.insert("name", JsonValue::String(name));
            }
            entries.push(entry);
        }
        pobj.insert("entries".to_string(), JsonValue::Array(entries));
    }
    if let Some(plte_obj) = docm.as_object() {
        let _ = plte_obj;
    }
    let _ = warnings;
    Ok(())
}

fn build_import_from_parts(
    parts: ContainerParts,
    policy: &Policy,
    recovered: bool,
) -> CoreResult<PixoraImport> {
    let mut warnings = parts.warnings;
    let meta = parts.meta;
    let mut docm = parts.docm;
    // Determine documentFormat from META (authoritative for migrations).
    let meta_doc_format = meta
        .get("pixora")
        .and_then(|p| p.get("documentFormat"))
        .and_then(JsonValue::as_i64)
        .unwrap_or(i64::from(DOCUMENT_FORMAT_VERSION));
    if meta_doc_format > i64::from(DOCUMENT_FORMAT_VERSION) {
        return Err(CoreError::new(
            ErrorCode::FormatUnsupported,
            format!(
                "Unsupported .pixora documentFormat {meta_doc_format} (supported {DOCUMENT_FORMAT_VERSION})"
            ),
        )
        .with_details(JsonValue::object([
            ("actualDocumentFormat", meta_doc_format.into()),
            (
                "supportedDocumentFormat",
                i64::from(DOCUMENT_FORMAT_VERSION).into(),
            ),
        ])));
    }
    if meta_doc_format < 0 {
        return Err(format_corrupt("Invalid documentFormat in META"));
    }
    if meta_doc_format < i64::from(DOCUMENT_FORMAT_VERSION) {
        let registry = MigrationRegistry::with_builtins();
        let mut migration_warnings = Vec::new();
        registry.migrate(
            &mut docm,
            meta_doc_format as u32,
            DOCUMENT_FORMAT_VERSION,
            &mut migration_warnings,
        )?;
        warnings.extend(migration_warnings);
    }
    let plte = parts.plte;
    // Validate that every PLTE chunk is referenced exactly once by a palette.
    let referenced_plte: BTreeMap<u32, usize> = {
        let mut map = BTreeMap::new();
        if let Some(JsonValue::Array(palettes)) = docm.get("palettes") {
            for palette in palettes {
                let Some(index) = palette
                    .get("chunkIndex")
                    .and_then(JsonValue::as_i64)
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    return Err(format_corrupt("DOCM palette is missing a valid chunkIndex"));
                };
                if map.insert(index, 1usize).is_some() {
                    return Err(format_corrupt(format!(
                        "PLTE chunk {index} is referenced by more than one palette"
                    )));
                }
            }
        }
        map
    };
    for index in referenced_plte.keys() {
        if !plte.contains_key(index) {
            return Err(format_corrupt(format!(
                "PLTE chunk {index} referenced by DOCM is missing"
            )));
        }
    }
    if plte.len() != referenced_plte.len() {
        return Err(format_corrupt("Container has PLTE chunks not referenced by DOCM"));
    }
    parse_plte_into_docm(&mut docm, &plte, &mut warnings)?;
    if let Some(extn) = &parts.exts {
        if let Some(ext_obj) = extn.get("extensions").and_then(JsonValue::as_object) {
            let meta_obj = docm
                .as_object_mut()
                .ok_or_else(|| format_corrupt("DOCM is not an object"))?;
            let metadata = meta_obj
                .entry("metadata".to_string())
                .or_insert_with(JsonValue::empty_object);
            if let Some(metadata_obj) = metadata.as_object_mut() {
                let extensions = metadata_obj
                    .entry("extensions".to_string())
                    .or_insert_with(JsonValue::empty_object);
                if let Some(extensions_obj) = extensions.as_object_mut() {
                    for (k, v) in ext_obj {
                        extensions_obj.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
            }
        }
    }
    let ir = ModelIr::from_json_with_policy(&docm, policy).map_err(|error| {
        if error.code == ErrorCode::FormatUnsupported {
            error
        } else {
            CoreError::new(
                ErrorCode::FormatCorrupt,
                format!("Invalid DOCM model: {}", error.message),
            )
            .with_details(error.details.clone().unwrap_or(JsonValue::Null))
        }
    })?;
    // META contents list maps contentId -> PIXL chunkIndex.
    let mut meta_contents_map: BTreeMap<String, (u32, String)> = BTreeMap::new();
    let mut used_content_chunks: BTreeSet<u32> = BTreeSet::new();
    if let Some(items) = meta.get("contents").and_then(JsonValue::as_array) {
        for item in items {
            let content_id = item
                .get("contentId")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| format_corrupt("META content without contentId"))?;
            let chunk_index = item
                .get("chunkIndex")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| format_corrupt("META content without chunkIndex"))?;
            let chunk_index =
                u32::try_from(chunk_index).map_err(|_| format_corrupt("Invalid META content chunkIndex"))?;
            let hash = item
                .get("pixelHash")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            if !used_content_chunks.insert(chunk_index) {
                return Err(format_corrupt(format!(
                    "PIXL chunk {chunk_index} is referenced by more than one content"
                )));
            }
            if meta_contents_map
                .insert(content_id.to_string(), (chunk_index, hash))
                .is_some()
            {
                return Err(format_corrupt(format!(
                    "Duplicate contentId {content_id} in META.contents"
                )));
            }
        }
    }
    if meta_contents_map.len() != parts.pixl.len() {
        return Err(format_corrupt(
            "META.contents does not match the number of PIXL chunks",
        ));
    }
    let arena = Arc::new(TileArena::new());
    let mut contents = ContentStore::new();
    let mut referenced_pixl: BTreeMap<u32, ()> = BTreeMap::new();
    for descriptor in &ir.contents {
        let key = descriptor.content_id.as_str().to_string();
        let Some((chunk_index, hash)) = meta_contents_map.get(&key) else {
            return Err(format_corrupt(format!(
                "PIXL mapping for content {} is missing in META",
                descriptor.content_id
            )));
        };
        referenced_pixl.insert(*chunk_index, ());
        let payload = parts
            .pixl
            .get(chunk_index)
            .ok_or_else(|| format_corrupt(format!("PIXL chunk {chunk_index} is missing")))?;
        match decode_pixl(
            payload,
            descriptor.format,
            descriptor.width,
            descriptor.height,
            Arc::clone(&arena),
        ) {
            Ok((buffer, _)) => {
                let raw_crc = format!("crc32c:{:08x}", crc32c(&buffer.to_raw()));
                if !hash.is_empty() && hash != &raw_crc {
                    return Err(format_corrupt(format!(
                        "Pixel hash mismatch for content {}",
                        descriptor.content_id
                    )));
                }
                contents.insert(CelContent::new(descriptor.content_id.clone(), buffer));
            }
            Err(error) if recovered => {
                warnings.push(warning(
                    "CONTENT_MISSING",
                    format!(
                        "Content {} could not be decoded ({}); substituted empty pixels",
                        descriptor.content_id, error.message
                    ),
                ));
                let bpp = descriptor.format.bytes_per_pixel() as usize;
                let raw = vec![0u8; descriptor.width as usize * descriptor.height as usize * bpp];
                let buffer = PixelBuffer::from_raw(
                    descriptor.format,
                    descriptor.width,
                    descriptor.height,
                    0,
                    &raw,
                    Arc::clone(&arena),
                )?;
                contents.insert(CelContent::new(descriptor.content_id.clone(), buffer));
            }
            Err(error) => return Err(error),
        }
    }
    if referenced_pixl.len() != parts.pixl.len() {
        return Err(format_corrupt(
            "Container has PIXL chunks not referenced by META.contents",
        ));
    }
    Ok(PixoraImport {
        model: ir,
        contents,
        warnings,
        recovered,
        source_document_id: meta
            .get("documentId")
            .and_then(JsonValue::as_str)
            .map(str::to_string),
        meta,
    })
}

fn read_strict(bytes: &[u8], policy: &Policy) -> CoreResult<PixoraImport> {
    let mut warnings = Vec::new();
    validate_header(bytes, &mut warnings)?;
    let len = bytes.len();
    if bytes[len - 8..] != PIXEND_MAGIC {
        return Err(format_corrupt("Missing PIXEND footer magic"));
    }
    let footer_start = len - PIXORA_FOOTER_SIZE;
    let toc_offset = read_u64(bytes, footer_start)? as usize;
    let toc_length = read_u64(bytes, footer_start + 8)? as usize;
    let entry_count = read_u32(bytes, footer_start + 16)? as usize;
    let toc_crc = read_u32(bytes, footer_start + 24)?;
    if toc_offset.checked_add(toc_length) != Some(footer_start) {
        return Err(format_corrupt("TOC bounds do not match footer"));
    }
    if toc_offset < PIXORA_HEADER_SIZE || toc_length < 4 {
        return Err(format_corrupt("Invalid TOC offset/length"));
    }
    if crc32c(&bytes[toc_offset..toc_offset + toc_length]) != toc_crc {
        return Err(format_corrupt("TOC CRC32C mismatch"));
    }
    let stored_entry_count = read_u32(bytes, toc_offset)? as usize;
    if stored_entry_count != entry_count {
        return Err(format_corrupt("TOC entry_count mismatch"));
    }
    if toc_length != 4 + entry_count.saturating_mul(TOC_ENTRY_SIZE) {
        return Err(format_corrupt("TOC length does not match entry count"));
    }
    let mut entries: BTreeMap<([u8; 4], u32), Vec<u8>> = BTreeMap::new();
    let mut seen_singletons: BTreeSet<[u8; 4]> = BTreeSet::new();
    for i in 0..entry_count {
        let entry = parse_toc_entry(bytes, toc_offset + 4 + i * TOC_ENTRY_SIZE)?;
        let key = (entry.fourcc, entry.index);
        if entries.contains_key(&key) {
            return Err(format_corrupt("Duplicate TOC entry"));
        }
        if matches!(&entry.fourcc, b"META" | b"DOCM" | b"THMB" | b"PREV" | b"EXTN") {
            if entry.index != 0 {
                return Err(format_corrupt("Singleton chunk must use index 0"));
            }
            if !seen_singletons.insert(entry.fourcc) {
                return Err(format_corrupt(format!(
                    "Duplicate {} chunk",
                    String::from_utf8_lossy(&entry.fourcc)
                )));
            }
        }
        let offset = entry.record_offset as usize;
        if offset < PIXORA_HEADER_SIZE || offset + CHUNK_HEADER_SIZE > toc_offset {
            return Err(format_corrupt("Chunk record offset out of bounds"));
        }
        if bytes[offset..offset + 4] != entry.fourcc {
            return Err(format_corrupt("Chunk record fourcc mismatch with TOC"));
        }
        if read_u32(bytes, offset + 4)? != entry.index
            || read_u32(bytes, offset + 8)? != entry.flags
            || read_u64(bytes, offset + 12)? != entry.stored_length
            || read_u32(bytes, offset + 20)? != entry.crc_stored
        {
            return Err(format_corrupt("Chunk record header mismatch with TOC"));
        }
        let payload_start = offset + CHUNK_HEADER_SIZE;
        let stored_len = entry.stored_length as usize;
        let payload_end = payload_start
            .checked_add(stored_len)
            .ok_or_else(|| format_corrupt("Chunk length overflow"))?;
        if payload_end > toc_offset {
            return Err(format_corrupt("Chunk payload overlaps TOC"));
        }
        let stored = &bytes[payload_start..payload_end];
        let known = matches!(
            &entry.fourcc,
            b"META" | b"DOCM" | b"PLTE" | b"PIXL" | b"THMB" | b"PREV" | b"EXTN"
        );
        if !known {
            if entry.flags & OPTIONAL_CHUNK_FLAG != 0 {
                warnings.push(warning(
                    "UNKNOWN_CHUNK_SKIPPED",
                    format!(
                        "Skipped unknown optional chunk {}",
                        String::from_utf8_lossy(&entry.fourcc)
                    ),
                ));
                continue;
            }
            return Err(format_unsupported(format!(
                "Unknown critical chunk {}",
                String::from_utf8_lossy(&entry.fourcc)
            )));
        }
        let payload = decode_chunk_payload(
            entry.flags,
            stored,
            entry.uncompressed_length,
            entry.crc_stored,
            entry.crc_uncompressed,
            policy.limits.max_uncompressed_bytes as usize,
        )?;
        entries.insert(key, payload);
    }
    let meta_bytes = entries
        .remove(&(*b"META", 0))
        .ok_or_else(|| format_corrupt("Required META chunk is missing"))?;
    let docm_bytes = entries
        .remove(&(*b"DOCM", 0))
        .ok_or_else(|| format_corrupt("Required DOCM chunk is missing"))?;
    let meta_str = std::str::from_utf8(&meta_bytes).map_err(|_| format_corrupt("META is not valid UTF-8"))?;
    let meta =
        JsonValue::parse(meta_str).map_err(|e| format_corrupt(format!("META JSON parse error: {e}")))?;
    let docm_str = std::str::from_utf8(&docm_bytes).map_err(|_| format_corrupt("DOCM is not valid UTF-8"))?;
    let docm =
        JsonValue::parse(docm_str).map_err(|e| format_corrupt(format!("DOCM JSON parse error: {e}")))?;
    let mut plte = BTreeMap::new();
    let mut pixl = BTreeMap::new();
    let mut exts = None;
    for ((fourcc, index), payload) in entries {
        match &fourcc {
            b"PLTE" => {
                plte.insert(index, payload);
            }
            b"PIXL" => {
                pixl.insert(index, payload);
            }
            b"EXTN" => {
                if index != 0 || exts.is_some() {
                    return Err(format_corrupt("Duplicate or invalid EXTN chunk"));
                }
                let text =
                    std::str::from_utf8(&payload).map_err(|_| format_corrupt("EXTN is not valid UTF-8"))?;
                let value = JsonValue::parse(text)
                    .map_err(|e| format_corrupt(format!("EXTN JSON parse error: {e}")))?;
                exts = Some(value);
            }
            b"THMB" | b"PREV" => {
                // Validate the PNG accelerator structure with a reasonable cap.
                let _ = super::png::decode_png(&payload, 16 * 1024 * 1024)
                    .map_err(|_| format_corrupt("Accelerator chunk is not a valid PNG"))?;
            }
            _ => {}
        }
    }
    build_import_from_parts(
        ContainerParts {
            meta,
            docm,
            plte,
            pixl,
            exts,
            warnings,
        },
        policy,
        false,
    )
}

fn read_recovery(bytes: &[u8], policy: &Policy) -> CoreResult<PixoraImport> {
    if bytes.len() < PIXORA_HEADER_SIZE || bytes[..8] != PIXORA_MAGIC {
        return Err(format_corrupt("Cannot recover: invalid .pixora header"));
    }
    let major = read_u16(bytes, 8)?;
    if major > PIXORA_CONTAINER_MAJOR {
        return Err(format_unsupported(format!(
            "Unsupported .pixora container major {major}"
        )));
    }
    let mut warnings = vec![warning(
        "RECOVERY_PARTIAL",
        "TOC/footer was damaged; document recovered by scanning chunk records",
    )];
    let mut chunks: BTreeMap<([u8; 4], u32), Vec<u8>> = BTreeMap::new();
    let mut pos = PIXORA_HEADER_SIZE;
    while pos + CHUNK_HEADER_SIZE <= bytes.len() {
        let fourcc_slice = &bytes[pos..pos + 4];
        if !fourcc_slice.iter().all(|b| b.is_ascii_uppercase()) {
            break;
        }
        let mut fourcc = [0u8; 4];
        fourcc.copy_from_slice(fourcc_slice);
        let index = match read_u32(bytes, pos + 4) {
            Ok(v) => v,
            Err(_) => break,
        };
        let flags = read_u32(bytes, pos + 8).unwrap_or(0);
        let stored_length = read_u64(bytes, pos + 12).unwrap_or(u64::MAX);
        if stored_length > (bytes.len() - pos - CHUNK_HEADER_SIZE) as u64 {
            warnings.push(warning(
                "CHUNK_CRC_MISMATCH",
                format!("Truncated chunk {:?} skipped during recovery", fourcc),
            ));
            break;
        }
        let crc_stored = read_u32(bytes, pos + 20).unwrap_or(0);
        let payload_start = pos + CHUNK_HEADER_SIZE;
        let payload_end = payload_start + stored_length as usize;
        let stored = &bytes[payload_start..payload_end];
        let known = matches!(
            &fourcc,
            b"META" | b"DOCM" | b"PLTE" | b"PIXL" | b"THMB" | b"PREV" | b"EXTN"
        );
        if known {
            let codec = flags & 0x3;
            let decoded = match codec {
                CODEC_RAW => {
                    if crc32c(stored) == crc_stored {
                        Some(stored.to_vec())
                    } else {
                        None
                    }
                }
                CODEC_ZLIB => {
                    if crc32c(stored) != crc_stored {
                        None
                    } else {
                        zlib_decompress(stored, policy.limits.max_uncompressed_bytes as usize).ok()
                    }
                }
                _ => None,
            };
            match decoded {
                Some(payload) => {
                    chunks.entry((fourcc, index)).or_insert(payload);
                }
                None => {
                    warnings.push(warning(
                        "CHUNK_CRC_MISMATCH",
                        format!("Skipped damaged chunk {:?} #{} during recovery", fourcc, index),
                    ));
                }
            }
        }
        pos = payload_end;
    }
    let meta_bytes = chunks
        .remove(&(*b"META", 0))
        .ok_or_else(|| format_corrupt("Cannot recover: META chunk is missing or corrupt"))?;
    let docm_bytes = chunks
        .remove(&(*b"DOCM", 0))
        .ok_or_else(|| format_corrupt("Cannot recover: DOCM chunk is missing or corrupt"))?;
    let meta = JsonValue::parse(
        std::str::from_utf8(&meta_bytes).map_err(|_| format_corrupt("Recovered META is not UTF-8"))?,
    )
    .map_err(|e| format_corrupt(format!("Recovered META JSON error: {e}")))?;
    let docm = JsonValue::parse(
        std::str::from_utf8(&docm_bytes).map_err(|_| format_corrupt("Recovered DOCM is not UTF-8"))?,
    )
    .map_err(|e| format_corrupt(format!("Recovered DOCM JSON error: {e}")))?;
    let mut plte = BTreeMap::new();
    let mut pixl = BTreeMap::new();
    let mut exts = None;
    for ((fourcc, index), payload) in chunks {
        match &fourcc {
            b"PLTE" => {
                plte.insert(index, payload);
            }
            b"PIXL" => {
                pixl.insert(index, payload);
            }
            b"EXTN" if index == 0 => {
                exts = JsonValue::parse(std::str::from_utf8(&payload).unwrap_or("{}")).ok();
            }
            _ => {}
        }
    }
    // Fill missing PIXL chunks with empty payloads so the importer can substitute
    // empty content with a CONTENT_MISSING warning.
    if let Some(meta_contents) = meta.get("contents").and_then(JsonValue::as_array) {
        for item in meta_contents {
            if let Some(index) = item
                .get("chunkIndex")
                .and_then(JsonValue::as_i64)
                .and_then(|v| u32::try_from(v).ok())
            {
                if let std::collections::btree_map::Entry::Vacant(entry) = pixl.entry(index) {
                    entry.insert(Vec::new());
                    warnings.push(warning(
                        "CONTENT_MISSING",
                        format!("PIXL chunk {index} is missing; content replaced with empty pixels"),
                    ));
                }
            }
        }
    }
    // build_import_from_parts will fail on empty payload if decoded as real error;
    // wrap: decode_pixl fails -> recovered branch substitutes empty content.
    build_import_from_parts(
        ContainerParts {
            meta,
            docm,
            plte,
            pixl,
            exts,
            warnings,
        },
        policy,
        true,
    )
}

/// Reads a `.pixora` file. When strict validation fails and `recover_partial`
/// is set, chunk records are scanned from the end of the header.
pub fn read_pixora(bytes: &[u8], policy: &Policy, recover_partial: bool) -> CoreResult<PixoraImport> {
    if bytes.len() as u64 > policy.limits.max_file_bytes {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!(
                "File size {} exceeds limit {}",
                bytes.len(),
                policy.limits.max_file_bytes
            ),
        ));
    }
    match read_strict(bytes, policy) {
        Ok(import) => Ok(import),
        Err(error) if recover_partial => match read_recovery(bytes, policy) {
            Ok(import) => Ok(import),
            Err(_) => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// Returns true when `bytes` starts with the `.pixora` magic.
pub fn looks_like_pixora(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes[..8] == PIXORA_MAGIC
}

type MigrationFn = fn(&mut JsonValue, &mut Vec<JsonValue>) -> CoreResult<()>;

/// Chain of `documentFormat` migrations applied sequentially by the reader.
#[derive(Default)]
pub struct MigrationRegistry {
    steps: BTreeMap<(u32, u32), MigrationFn>,
}

impl MigrationRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry with built-in migrations (`0 -> 1`).
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.register(0, 1, migrate_v0_to_v1);
        registry
    }

    /// Registers a migration step `from -> to`.
    pub fn register(&mut self, from: u32, to: u32, step: MigrationFn) {
        self.steps.insert((from, to), step);
    }

    /// Applies migrations from `from` up to `to`.
    pub fn migrate(
        &self,
        docm: &mut JsonValue,
        from: u32,
        to: u32,
        warnings: &mut Vec<JsonValue>,
    ) -> CoreResult<()> {
        let mut version = from;
        let mut guard = 0;
        while version < to {
            guard += 1;
            if guard > 1024 {
                return Err(format_corrupt("Migration chain did not converge"));
            }
            let next = version + 1;
            let step = self.steps.get(&(version, next)).ok_or_else(|| {
                CoreError::new(
                    ErrorCode::FormatUnsupported,
                    format!("No migration registered for documentFormat {version} -> {next}"),
                )
                .with_details(JsonValue::object([
                    ("actualDocumentFormat", version.into()),
                    ("supportedDocumentFormat", to.into()),
                ]))
            })?;
            step(docm, warnings)?;
            version = next;
        }
        Ok(())
    }
}

fn migrate_v0_to_v1(docm: &mut JsonValue, warnings: &mut Vec<JsonValue>) -> CoreResult<()> {
    let Some(obj) = docm.as_object_mut() else {
        return Err(format_corrupt("Cannot migrate DOCM: not an object"));
    };
    obj.insert("documentFormat".to_string(), JsonValue::Int(1));
    obj.entry("colorSpace".to_string())
        .or_insert_with(|| "sRGB".into());
    obj.entry("settings".to_string()).or_insert_with(|| {
        JsonValue::object([
            (
                "grid",
                JsonValue::object([
                    ("width", 16u64.into()),
                    ("height", 16u64.into()),
                    ("originX", 0i64.into()),
                    ("originY", 0i64.into()),
                ]),
            ),
            ("snapToGrid", false.into()),
            ("backgroundColorPreference", "checker".into()),
        ])
    });
    obj.entry("metadata".to_string())
        .or_insert_with(JsonValue::empty_object);
    warnings.push(warning(
        "FORMAT_MIGRATED",
        "Migrated documentFormat 0 -> 1 (defaults applied for missing optional fields)",
    ));
    Ok(())
}

/// Helper for callers that need the container version constants.
pub fn supported_container_version() -> (u16, u16) {
    (PIXORA_CONTAINER_MAJOR, PIXORA_CONTAINER_MINOR)
}

/// Convenience helper: serializes a ModelIr+contents into a document, mostly
/// used by tests of the container.
pub fn import_model_size(model: &ModelIr) -> (usize, usize) {
    (
        model.layers.len(),
        model.contents.len() + model.palettes.len() + 2,
    )
}

/// Returns `Ok(true)` if `frame` exists in `document` (small helper used by
/// preview chunk writer callers).
pub fn frame_exists(document: &Document, frame: &FrameId) -> bool {
    document.sprite.frame_index(frame).is_some()
}

/// Unused marker to keep `ColorMode` import meaningful in feature-gated code.
#[allow(dead_code)]
pub(crate) fn _color_mode_marker(_: ColorMode) {}
