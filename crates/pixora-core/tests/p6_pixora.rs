//! P6 `.pixora` container tests: golden bytes, round-trips, corruption,
//! recovery, migrations, unknown chunks and deterministic writer output.

mod support;

use std::path::PathBuf;
use std::sync::Arc;

use pixora_core::color::ColorMode;
use pixora_core::formats::compression::{crc32c, zlib_compress, zlib_decompress};
use pixora_core::formats::pixora::{
    looks_like_pixora, read_pixora, write_pixora, PixoraWriteOptions, PIXORA_HEADER_SIZE, PIXORA_MAGIC,
};
use pixora_core::formats::png::decode_png;
use pixora_core::model::BackgroundPreference;
use pixora_core::pixel::TileArena;
use pixora_core::policy::Policy;
use pixora_core::render::{Compositor, RenderBackground, RenderRequest};
use pixora_core::util::{ErrorCode, FrameId, JsonValue};
use support::*;

// ======================================================================
// Independent test-side container reader/builder
// ======================================================================

#[derive(Clone, Debug)]
struct TestChunk {
    fourcc: [u8; 4],
    index: u32,
    payload: Vec<u8>,
    compress: bool,
    optional: bool,
}

impl TestChunk {
    fn new(fourcc: &[u8; 4], index: u32, payload: Vec<u8>, compress: bool) -> Self {
        Self {
            fourcc: *fourcc,
            index,
            payload,
            compress,
            optional: false,
        }
    }
}

fn build_container(major: u16, minor: u16, header_flags: u32, chunks: &[TestChunk]) -> Vec<u8> {
    let mut header = Vec::with_capacity(32);
    header.extend_from_slice(&PIXORA_MAGIC);
    header.extend_from_slice(&major.to_le_bytes());
    header.extend_from_slice(&minor.to_le_bytes());
    header.extend_from_slice(&header_flags.to_le_bytes());
    header.extend_from_slice(&(PIXORA_HEADER_SIZE as u32).to_le_bytes());
    let crc = crc32c(&header[..20]);
    header.extend_from_slice(&crc.to_le_bytes());
    header.extend_from_slice(&0u64.to_le_bytes());
    assert_eq!(header.len(), PIXORA_HEADER_SIZE);

    let mut out = header;
    let mut records: Vec<(u64, u64, u64, u32, u32, u32, u32)> = Vec::new();
    for chunk in chunks {
        let stored = if chunk.compress {
            zlib_compress(&chunk.payload)
        } else {
            chunk.payload.clone()
        };
        let mut flags = if chunk.compress { 1u32 } else { 0u32 };
        if chunk.optional {
            flags |= 1 << 8;
        }
        let record_offset = out.len() as u64;
        out.extend_from_slice(&chunk.fourcc);
        out.extend_from_slice(&chunk.index.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u64).to_le_bytes());
        out.extend_from_slice(&crc32c(&stored).to_le_bytes());
        out.extend_from_slice(&stored);
        records.push((
            record_offset,
            stored.len() as u64,
            chunk.payload.len() as u64,
            crc32c(&stored),
            crc32c(&chunk.payload),
            flags,
            chunk.index,
        ));
    }
    let toc_offset = out.len() as u64;
    let toc_start = out.len();
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    for (chunk, (record_offset, stored_len, unc_len, crc_stored, crc_unc, flags, index)) in
        chunks.iter().zip(records.iter())
    {
        out.extend_from_slice(&chunk.fourcc);
        out.extend_from_slice(&index.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&record_offset.to_le_bytes());
        out.extend_from_slice(&stored_len.to_le_bytes());
        out.extend_from_slice(&unc_len.to_le_bytes());
        out.extend_from_slice(&crc_stored.to_le_bytes());
        out.extend_from_slice(&crc_unc.to_le_bytes());
    }
    let toc_length = (out.len() - toc_start) as u64;
    let toc_crc = crc32c(&out[toc_start..]);
    out.extend_from_slice(&toc_offset.to_le_bytes());
    out.extend_from_slice(&toc_length.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&toc_crc.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(b"PIXEND\r\n");
    out
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn write_u32_le(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u64_le(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn obj_mut(value: &mut JsonValue) -> &mut std::collections::BTreeMap<String, JsonValue> {
    match value {
        JsonValue::Object(map) => map,
        _ => panic!("expected JSON object"),
    }
}

fn array_mut(value: &mut JsonValue) -> &mut Vec<JsonValue> {
    match value {
        JsonValue::Array(items) => items,
        _ => panic!("expected JSON array"),
    }
}

fn resign_toc(bytes: &mut [u8]) {
    let footer = bytes.len() - 40;
    let toc_offset = read_u64_le(bytes, footer) as usize;
    let toc_length = read_u64_le(bytes, footer + 8) as usize;
    let crc = crc32c(&bytes[toc_offset..toc_offset + toc_length]);
    write_u32_le(bytes, footer + 24, crc);
}

fn resign_header(bytes: &mut [u8]) {
    let crc = crc32c(&bytes[..20]);
    write_u32_le(bytes, 20, crc);
}

/// Decodes all chunks from a valid container into uncompressed payloads.
fn chunks_of(bytes: &[u8]) -> (u16, u16, u32, Vec<TestChunk>) {
    assert!(looks_like_pixora(bytes));
    let major = u16::from_le_bytes([bytes[8], bytes[9]]);
    let minor = u16::from_le_bytes([bytes[10], bytes[11]]);
    let header_flags = read_u32_le(bytes, 12);
    let footer = bytes.len() - 40;
    let toc_offset = read_u64_le(bytes, footer) as usize;
    let count = read_u32_le(bytes, toc_offset) as usize;
    let mut chunks = Vec::with_capacity(count);
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        let fourcc = [bytes[base], bytes[base + 1], bytes[base + 2], bytes[base + 3]];
        let index = read_u32_le(bytes, base + 4);
        let flags = read_u32_le(bytes, base + 8);
        let record_offset = read_u64_le(bytes, base + 16) as usize;
        let stored_length = read_u64_le(bytes, base + 24) as usize;
        let stored = &bytes[record_offset + 24..record_offset + 24 + stored_length];
        let compress = (flags & 0x3) == 1;
        let payload = if compress {
            zlib_decompress(stored, 64 * 1024 * 1024).unwrap()
        } else {
            stored.to_vec()
        };
        chunks.push(TestChunk {
            fourcc,
            index,
            payload,
            compress,
            optional: flags & (1 << 8) != 0,
        });
    }
    (major, minor, header_flags, chunks)
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
        .join(name)
}

fn write_options() -> PixoraWriteOptions {
    PixoraWriteOptions {
        include_preview: true,
        include_thumbnail: true,
        include_extn: true,
    }
}

fn render_frame(doc: &pixora_core::model::Document, frame_id: &FrameId) -> Vec<u8> {
    let request = RenderRequest::scene(frame_id.clone()).with_background(RenderBackground::Transparent);
    Compositor::render(doc, &request).unwrap().into_bytes()
}

// ======================================================================
// Round-trip, determinism, golden bytes
// ======================================================================

#[test]
fn pixora_roundtrip_all_color_modes_and_render_parity() {
    for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
        let (doc, policy) = fixture(mode);
        let bytes = write_pixora(&doc, &write_options()).unwrap();
        let bytes_again = write_pixora(&doc, &write_options()).unwrap();
        assert_eq!(bytes, bytes_again, "writer is not deterministic for {mode:?}");
        assert!(looks_like_pixora(&bytes));

        // Expected chunk set.
        let (_, _, _, chunks) = chunks_of(&bytes);
        let fourccs: Vec<[u8; 4]> = chunks.iter().map(|c| c.fourcc).collect();
        assert!(fourccs.contains(b"META"));
        assert!(fourccs.contains(b"DOCM"));
        assert!(fourccs.contains(b"PLTE"));
        assert_eq!(
            fourccs.iter().filter(|f| **f == *b"PIXL").count(),
            1,
            "linked cels must share one PIXL chunk"
        );
        assert!(fourccs.contains(b"THMB"));
        assert!(fourccs.contains(b"PREV"));
        // Canonical TOC order: META, DOCM, PLTE, PIXL, THMB, PREV.
        let meta_pos = fourccs.iter().position(|f| f == b"META").unwrap();
        let docm_pos = fourccs.iter().position(|f| f == b"DOCM").unwrap();
        assert_eq!(meta_pos, 0);
        assert_eq!(docm_pos, 1);

        // Preview and thumbnail chunks are valid PNGs of the canvas.
        let prev = chunks.iter().find(|c| &c.fourcc == b"PREV").unwrap();
        let decoded_prev = decode_png(&prev.payload, 1_000_000).unwrap();
        assert_eq!((decoded_prev.width, decoded_prev.height), (8, 6));
        let thmb = chunks.iter().find(|c| &c.fourcc == b"THMB").unwrap();
        let decoded_thmb = decode_png(&thmb.payload, 1_000_000).unwrap();
        assert_eq!((decoded_thmb.width, decoded_thmb.height), (8, 6));

        // Read back and compare model + pixels + rendering.
        let import = read_pixora(&bytes, &policy, false).unwrap();
        assert!(!import.recovered);
        assert!(import.warnings.is_empty(), "warnings: {:?}", import.warnings);
        assert_eq!(import.source_document_id.as_deref(), Some("doc_1"));
        assert_eq!(import.model, doc.to_ir(), "model mismatch for {mode:?}");
        let content_id = cid("cnt_1");
        let original = doc.contents.get(&content_id).unwrap();
        let decoded = import.contents.get(&content_id).unwrap();
        assert_eq!(decoded.buffer().to_raw(), original.buffer().to_raw());
        assert_eq!(decoded.width(), original.width());
        assert_eq!(decoded.height(), original.height());
        assert_eq!(decoded.format(), original.format());

        let rebuilt = import
            .model
            .clone()
            .into_document_with_policy(
                doc.id.clone(),
                doc.revision,
                import.contents,
                Arc::new(TileArena::new()),
                &policy,
            )
            .unwrap();
        assert_eq!(rebuilt.to_ir(), doc.to_ir());
        assert_eq!(rebuilt.settings, doc.settings);
        assert_eq!(rebuilt.metadata, doc.metadata);
        for frame in &doc.sprite.frames {
            assert_eq!(
                render_frame(&rebuilt, &frame.id),
                render_frame(&doc, &frame.id),
                "render mismatch for {mode:?} frame {}",
                frame.id
            );
        }
    }
}

#[test]
fn pixora_golden_bytes_for_fixed_documents() {
    for (mode, name) in [
        (ColorMode::Rgba, "p6_fixture_rgba.pixora"),
        (ColorMode::Indexed, "p6_fixture_indexed.pixora"),
    ] {
        let (doc, _policy) = fixture(mode);
        let bytes = write_pixora(&doc, &write_options()).unwrap();
        let path = golden_path(name);
        if std::env::var_os("PIXORA_UPDATE_GOLDENS").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &bytes).unwrap();
        }
        let golden = std::fs::read(&path).unwrap_or_else(|_| {
            panic!(
                "missing golden {}; run with PIXORA_UPDATE_GOLDENS=1 to regenerate",
                path.display()
            )
        });
        assert_eq!(bytes, golden, "golden mismatch for {name}");
    }
}

#[test]
fn pixora_writer_options_extension_thumbnail_and_empty_slots() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.metadata.extensions = Some(JsonValue::object([(
        "customTool",
        JsonValue::object([("flag", true.into()), ("count", 3i64.into())]),
    )]));
    let bytes = write_pixora(&doc, &write_options()).unwrap();
    let (_, _, _, chunks) = chunks_of(&bytes);
    assert!(chunks.iter().any(|c| &c.fourcc == b"EXTN"));
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert_eq!(import.model.metadata.extensions, doc.metadata.extensions);

    // Disabling EXTN loses extensions and omits the chunk.
    let no_extn = write_pixora(
        &doc,
        &PixoraWriteOptions {
            include_preview: false,
            include_thumbnail: false,
            include_extn: false,
        },
    )
    .unwrap();
    let (_, _, _, chunks) = chunks_of(&no_extn);
    assert!(!chunks.iter().any(|c| &c.fourcc == b"EXTN"));
    assert!(!chunks.iter().any(|c| &c.fourcc == b"THMB"));
    assert!(!chunks.iter().any(|c| &c.fourcc == b"PREV"));
    let import = read_pixora(&no_extn, &policy, false).unwrap();
    assert_eq!(import.model.metadata.extensions, None);

    // Empty content (all pixels empty_value) produces a PIXL with 0 tiles.
    let (mut doc, policy) = fixture(ColorMode::Indexed);
    let empty_raw = vec![0u8; 4 * 4];
    let arena = Arc::new(TileArena::new());
    let buffer = pixora_core::pixel::PixelBuffer::from_raw(
        pixora_core::color::PixelFormat::Indexed8,
        4,
        4,
        0,
        &empty_raw,
        arena,
    )
    .unwrap();
    let content = doc.contents.get(&cid("cnt_1")).unwrap().clone();
    let _ = content;
    // Replace content with an all-empty indexed buffer sharing the same id.
    let empty_content = pixora_core::pixel::CelContent::new(cid("cnt_1"), buffer);
    let mut store = pixora_core::pixel::ContentStore::new();
    store.insert(empty_content);
    doc.contents = store;
    let bytes = write_pixora(&doc, &PixoraWriteOptions::default()).unwrap();
    let (_, _, _, chunks) = chunks_of(&bytes);
    let pixl = chunks.iter().find(|c| &c.fourcc == b"PIXL").unwrap();
    assert_eq!(read_u32_le(&pixl.payload, 16), 0, "no present tiles expected");
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert_eq!(import.model, doc.to_ir());
    let buf = import.contents.get(&cid("cnt_1")).unwrap().buffer();
    assert_eq!(buf.to_raw(), empty_raw);
}

// ======================================================================
// Unknown chunks, versions, migrations
// ======================================================================

fn fixture_chunks() -> (Policy, Vec<TestChunk>) {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let bytes = write_pixora(&doc, &PixoraWriteOptions::default()).unwrap();
    let (_, _, _, chunks) = chunks_of(&bytes);
    (policy, chunks)
}

fn chunk_index(chunks: &[TestChunk], fourcc: &[u8; 4]) -> usize {
    chunks.iter().position(|c| &c.fourcc == fourcc).unwrap()
}

#[test]
fn pixora_unknown_chunks_and_optional_flag() {
    let (policy, mut chunks) = fixture_chunks();
    let mut unknown_optional = TestChunk::new(b"ZZZZ", 0, b"payload".to_vec(), false);
    unknown_optional.optional = true;
    chunks.push(unknown_optional);
    let bytes = build_container(1, 0, 0, &chunks);
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert!(import
        .warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("UNKNOWN_CHUNK_SKIPPED")));

    // Critical unknown chunk without the optional flag.
    let (policy, mut chunks) = fixture_chunks();
    chunks.push(TestChunk::new(b"ZZZZ", 0, b"payload".to_vec(), false));
    let bytes = build_container(1, 0, 0, &chunks);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatUnsupported
    );
}

#[test]
fn pixora_container_and_document_versions() {
    let (policy, chunks) = fixture_chunks();
    // Future container major.
    let bytes = build_container(2, 0, 0, &chunks);
    let err = read_pixora(&bytes, &policy, false).err().unwrap();
    assert_eq!(err.code, ErrorCode::FormatUnsupported);
    // Minor newer -> warning only.
    let bytes = build_container(1, 3, 0, &chunks);
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert!(import
        .warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("UNSUPPORTED_MINOR_VERSION")));
    // Reserved header flags -> warning only.
    let bytes = build_container(1, 0, 0x8, &chunks);
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert!(import
        .warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("UNKNOWN_FLAGS_IGNORED")));
    // Container major 0 unsupported.
    let bytes = build_container(0, 0, 0, &chunks);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatUnsupported
    );

    // Future documentFormat in META.
    let (policy, mut chunks) = fixture_chunks();
    let meta_idx = chunk_index(&chunks, b"META");
    let mut meta = JsonValue::parse(std::str::from_utf8(&chunks[meta_idx].payload).unwrap()).unwrap();
    let pixora = meta
        .as_object_mut()
        .unwrap()
        .get_mut("pixora")
        .unwrap()
        .as_object_mut()
        .unwrap();
    pixora.insert("documentFormat".to_string(), 2i64.into());
    chunks[meta_idx].payload = meta.to_json_string().into_bytes();
    let bytes = build_container(1, 0, 0, &chunks);
    let err = read_pixora(&bytes, &policy, false).err().unwrap();
    assert_eq!(err.code, ErrorCode::FormatUnsupported);
    let details = err.details.unwrap();
    assert_eq!(
        details.get("actualDocumentFormat").and_then(JsonValue::as_i64),
        Some(2)
    );
    assert_eq!(
        details.get("supportedDocumentFormat").and_then(JsonValue::as_i64),
        Some(1)
    );
}

#[test]
fn pixora_migration_v0_to_v1_and_unsupported_chain() {
    let (_, mut chunks) = fixture_chunks();
    let meta_idx = chunk_index(&chunks, b"META");
    let docm_idx = chunk_index(&chunks, b"DOCM");
    let mut meta = JsonValue::parse(std::str::from_utf8(&chunks[meta_idx].payload).unwrap()).unwrap();
    let mut docm = JsonValue::parse(std::str::from_utf8(&chunks[docm_idx].payload).unwrap()).unwrap();
    // Downgrade to documentFormat 0: remove fields added by the migration.
    if let Some(p) = obj_mut(&mut meta)
        .get_mut("pixora")
        .and_then(JsonValue::as_object_mut)
    {
        p.insert("documentFormat".to_string(), 0i64.into());
    }
    let docm_obj = docm.as_object_mut().unwrap();
    docm_obj.insert("documentFormat".to_string(), 0i64.into());
    docm_obj.remove("colorSpace");
    docm_obj.remove("settings");
    docm_obj.remove("metadata");
    chunks[meta_idx].payload = meta.to_json_string().into_bytes();
    chunks[docm_idx].payload = docm.to_json_string().into_bytes();
    let bytes = build_container(1, 0, 0, &chunks);
    let policy = Policy::for_tests();
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert!(import
        .warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("FORMAT_MIGRATED")));
    assert!(!import.model.settings.snap_to_grid);
    assert_eq!(import.model.grid.width, 16);
    assert_eq!(
        import.model.settings.background_preference,
        BackgroundPreference::Checker
    );
    assert!(import.model.metadata.title.is_none());
    assert_eq!(import.model.document_format, 1);
    assert_eq!(import.model.layers.len(), 5);
    assert_eq!(import.model.frames.len(), 2);
}

// ======================================================================
// Corruption tests
// ======================================================================

#[test]
fn pixora_header_footer_toc_corruption() {
    let (policy, chunks) = fixture_chunks();
    let valid = build_container(1, 0, 0, &chunks);

    // Bad magic -> corrupt.
    let mut bad = valid.clone();
    bad[0] = b'X';
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    // Header CRC mismatch.
    let mut bad = valid.clone();
    bad[21] ^= 0x01;
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    // Footer magic.
    let mut bad = valid.clone();
    let len = bad.len();
    bad[len - 1] ^= 0xFF;
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    // TOC CRC mismatch.
    let mut bad = valid.clone();
    let toc_offset = read_u64_le(&bad, bad.len() - 40) as usize;
    bad[toc_offset + 4] ^= 0x01;
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    // Record offset points elsewhere in TOC -> corrupt.
    let mut bad = valid.clone();
    let first_record = read_u64_le(&bad, toc_offset + 4 + 16);
    write_u64_le(&mut bad, toc_offset + 4 + 16, first_record + 1);
    resign_toc(&mut bad);
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    // TOC length does not end at footer.
    let mut bad = valid.clone();
    let footer = bad.len() - 40;
    let toc_len = read_u64_le(&bad, footer + 8);
    write_u64_le(&mut bad, footer + 8, toc_len + 4);
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // Truncation at many positions.
    for cut in [
        0usize,
        4,
        16,
        31,
        32,
        40,
        80,
        valid.len() / 2,
        valid.len() - 41,
        valid.len() - 1,
    ] {
        let err = read_pixora(&valid[..cut], &policy, false).err();
        assert!(err.is_some(), "truncation at {cut} must fail");
        let code = err.unwrap().code;
        assert!(
            matches!(code, ErrorCode::FormatCorrupt | ErrorCode::FormatUnsupported),
            "cut {cut}: {code:?}"
        );
    }
}

#[test]
fn pixora_payload_crc_and_uncompressed_crc_are_checked() {
    let (policy, chunks) = fixture_chunks();
    let valid = build_container(1, 0, 0, &chunks);

    // Flip a byte inside the stored PIXL payload (stored CRC mismatch).
    let toc_offset = read_u64_le(&valid, valid.len() - 40) as usize;
    let count = read_u32_le(&valid, toc_offset) as usize;
    let mut pixl_record = None;
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        if &valid[base..base + 4] == b"PIXL" {
            pixl_record = Some(read_u64_le(&valid, base + 16) as usize);
        }
    }
    let record = pixl_record.unwrap();
    let mut bad = valid.clone();
    bad[record + 24 + 30] ^= 0x40;
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // Bad uncompressed CRC in TOC (only TOC CRC re-signed).
    let mut bad = valid.clone();
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        if &bad[base..base + 4] == b"DOCM" {
            let crc = read_u32_le(&bad, base + 44);
            write_u32_le(&mut bad, base + 44, crc ^ 0xDEAD_BEEF);
        }
    }
    resign_toc(&mut bad);
    assert_eq!(
        read_pixora(&bad, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
}

#[test]
fn pixora_zip_bomb_and_uncompressed_length_limits() {
    let (mut policy, chunks) = fixture_chunks();
    let valid = build_container(1, 0, 0, &chunks);
    let footer = valid.len() - 40;
    let toc_offset = read_u64_le(&valid, footer) as usize;
    let count = read_u32_le(&valid, toc_offset) as usize;

    // Huge declared uncompressed_length -> LIMIT_EXCEEDED before inflate.
    let mut bomb = valid.clone();
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        if &bomb[base..base + 4] == b"DOCM" {
            write_u64_le(&mut bomb, base + 32, 1u64 << 40);
        }
    }
    resign_toc(&mut bomb);
    let err = read_pixora(&bomb, &policy, false).err().unwrap();
    assert_eq!(err.code, ErrorCode::LimitExceeded);

    // Declared length smaller than the actual stream -> inflate output limit.
    let mut bomb = valid.clone();
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        if &bomb[base..base + 4] == b"DOCM" {
            write_u64_le(&mut bomb, base + 32, 8);
        }
    }
    resign_toc(&mut bomb);
    let err = read_pixora(&bomb, &policy, false).err().unwrap();
    assert!(
        matches!(err.code, ErrorCode::LimitExceeded | ErrorCode::FormatCorrupt),
        "unexpected code: {err:?}"
    );
    let _ = &mut policy;

    // File size limit.
    let mut small = Policy::for_tests();
    small.limits.max_file_bytes = 16;
    let err = read_pixora(&valid, &small, false).err().unwrap();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
}

#[test]
fn pixora_structural_validation_of_chunks() {
    let policy = Policy::for_tests();
    let (_, chunks) = fixture_chunks();

    // Duplicate singleton chunks in TOC (same fourcc/index and different index).
    let mut dup = chunks.clone();
    dup.push(chunks[0].clone());
    let bytes = build_container(1, 0, 0, &dup);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    let mut dup = chunks.clone();
    let mut meta_copy = chunks[0].clone();
    meta_copy.index = 1;
    dup.push(meta_copy);
    let bytes = build_container(1, 0, 0, &dup);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // PIXL format code unknown -> FORMAT_UNSUPPORTED.
    let mut p = chunks.clone();
    let pixl_idx = chunk_index(&p, b"PIXL");
    p[pixl_idx].payload[0] = 9;
    let bytes = build_container(1, 0, 0, &p);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatUnsupported
    );

    // PIXL tile_size != 64 -> FORMAT_UNSUPPORTED.
    let mut p = chunks.clone();
    p[pixl_idx].payload[2..4].copy_from_slice(&32u16.to_le_bytes());
    let bytes = build_container(1, 0, 0, &p);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatUnsupported
    );

    // present_count mismatch -> FORMAT_CORRUPT.
    let mut p = chunks.clone();
    write_u32_le(&mut p[pixl_idx].payload, 16, 2);
    let bytes = build_container(1, 0, 0, &p);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // Truncated PIXL payload (present tile data missing) -> FORMAT_CORRUPT.
    let mut p = chunks.clone();
    let truncated_len = p[pixl_idx].payload.len() - 10;
    p[pixl_idx].payload.truncate(truncated_len);
    let bytes = build_container(1, 0, 0, &p);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // pixelHash mismatch in META -> FORMAT_CORRUPT.
    let mut p = chunks.clone();
    let meta_idx = chunk_index(&p, b"META");
    let mut meta = JsonValue::parse(std::str::from_utf8(&p[meta_idx].payload).unwrap()).unwrap();
    let contents = array_mut(obj_mut(&mut meta).get_mut("contents").unwrap());
    let entry = contents[0].as_object_mut().unwrap();
    entry.insert("pixelHash".to_string(), "crc32c:00000000".into());
    p[meta_idx].payload = meta.to_json_string().into_bytes();
    let bytes = build_container(1, 0, 0, &p);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );

    // Missing PLTE chunk for indexed document -> FORMAT_CORRUPT.
    let (_, indexed_chunks) = {
        let (doc, _) = fixture(ColorMode::Indexed);
        let bytes = write_pixora(&doc, &PixoraWriteOptions::default()).unwrap();
        let (_, _, _, chunks) = chunks_of(&bytes);
        (Policy::for_tests(), chunks)
    };
    let filtered: Vec<TestChunk> = indexed_chunks
        .into_iter()
        .filter(|c| &c.fourcc != b"PLTE")
        .collect();
    let bytes = build_container(1, 0, 0, &filtered);
    assert_eq!(
        read_pixora(&bytes, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
}

// ======================================================================
// Recovery mode
// ======================================================================

#[test]
fn pixora_recovery_from_damaged_toc_or_footer() {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let options = PixoraWriteOptions {
        include_preview: false,
        include_thumbnail: false,
        include_extn: false,
    };
    let valid = write_pixora(&doc, &options).unwrap();
    let footer = valid.len() - 40;
    let toc_offset = read_u64_le(&valid, footer) as usize;

    // Corrupt TOC bytes.
    let mut damaged = valid.clone();
    damaged[toc_offset + 2] ^= 0xFF;
    assert!(read_pixora(&damaged, &policy, false).is_err());
    let recovered = read_pixora(&damaged, &policy, true).unwrap();
    assert!(recovered.recovered);
    assert_eq!(recovered.model, doc.to_ir());
    assert!(recovered
        .warnings
        .iter()
        .any(|w| w.get("code").and_then(JsonValue::as_str) == Some("RECOVERY_PARTIAL")));

    // Corrupt footer magic.
    let mut damaged = valid.clone();
    let last = damaged.len() - 1;
    damaged[last] = b'X';
    assert!(read_pixora(&damaged, &policy, false).is_err());
    let recovered = read_pixora(&damaged, &policy, true).unwrap();
    assert!(recovered.recovered);
    assert_eq!(recovered.model, doc.to_ir());
    let original_raw = doc.contents.get(&cid("cnt_1")).unwrap().buffer().to_raw();
    let recovered_raw = recovered.contents.get(&cid("cnt_1")).unwrap().buffer().to_raw();
    assert_eq!(recovered_raw, original_raw);
}

#[test]
fn pixora_recovery_replaces_damaged_pixl_with_empty_content() {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let options = PixoraWriteOptions {
        include_preview: false,
        include_thumbnail: false,
        include_extn: false,
    };
    let valid = write_pixora(&doc, &options).unwrap();

    // Locate the PIXL stored payload and flip a byte (CRC mismatch).
    let toc_offset = read_u64_le(&valid, valid.len() - 40) as usize;
    let count = read_u32_le(&valid, toc_offset) as usize;
    let mut pixl_record = None;
    for i in 0..count {
        let base = toc_offset + 4 + i * 48;
        if &valid[base..base + 4] == b"PIXL" {
            pixl_record = Some(read_u64_le(&valid, base + 16) as usize);
        }
    }
    let record = pixl_record.unwrap();
    let mut damaged = valid.clone();
    damaged[record + 24 + 40] ^= 0x55;
    assert_eq!(
        read_pixora(&damaged, &policy, false).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
    let recovered = read_pixora(&damaged, &policy, true).unwrap();
    assert!(recovered.recovered);
    assert_eq!(recovered.model, doc.to_ir());
    let codes: Vec<String> = recovered
        .warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
        .collect();
    assert!(codes.contains(&"RECOVERY_PARTIAL".to_string()), "{codes:?}");
    assert!(codes.contains(&"CHUNK_CRC_MISMATCH".to_string()), "{codes:?}");
    assert!(codes.contains(&"CONTENT_MISSING".to_string()), "{codes:?}");
    let buffer = recovered.contents.get(&cid("cnt_1")).unwrap().buffer();
    assert!(buffer.to_raw().iter().all(|&b| b == 0));
}

#[test]
fn pixora_recovery_fails_when_meta_or_docm_unrecoverable() {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let valid = write_pixora(
        &doc,
        &PixoraWriteOptions {
            include_preview: false,
            include_thumbnail: false,
            include_extn: false,
        },
    )
    .unwrap();
    let toc_offset = read_u64_le(&valid, valid.len() - 40) as usize;
    let count = read_u32_le(&valid, toc_offset) as usize;
    for fourcc in [b"META", b"DOCM"] {
        let mut damaged = valid.clone();
        for i in 0..count {
            let base = toc_offset + 4 + i * 48;
            if &valid[base..base + 4] == fourcc {
                let record = read_u64_le(&valid, base + 16) as usize;
                damaged[record + 24 + 8] ^= 0xFF;
            }
        }
        // Also break TOC so recovery scan is attempted.
        damaged[toc_offset + 1] ^= 0xFF;
        let err = read_pixora(&damaged, &policy, true).err().unwrap();
        assert_eq!(err.code, ErrorCode::FormatCorrupt);
    }
    // Garbage payload with valid header + magic.
    let mut garbage = valid.clone();
    for byte in &mut garbage[32..] {
        *byte = 0;
    }
    assert_eq!(
        read_pixora(&garbage, &policy, true).err().unwrap().code,
        ErrorCode::FormatCorrupt
    );
}

#[test]
fn pixora_header_and_footer_helpers_are_consistent() {
    let (policy, chunks) = fixture_chunks();
    let mut bytes = build_container(1, 0, 0, &chunks);
    // Resigning helpers keep the file valid.
    resign_toc(&mut bytes);
    resign_header(&mut bytes);
    let import = read_pixora(&bytes, &policy, false).unwrap();
    assert_eq!(import.model.frames.len(), 2);
    let (_, _, _, parsed) = chunks_of(&bytes);
    let sum: usize = parsed.iter().map(|c| c.payload.len()).sum();
    assert!(sum > 0);
}
