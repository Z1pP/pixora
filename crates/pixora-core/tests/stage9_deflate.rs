//! Stage 9: real DEFLATE encoder (LZ77 + fixed/dynamic Huffman) tests.

use pixora_core::formats::compression::{adler32, zlib_compress, zlib_decompress};
use pixora_core::formats::png::{decode_png, encode_png_rgba};
use pixora_core::util::ErrorCode;

fn deflate_block_type(zlib: &[u8]) -> u8 {
    assert!(zlib.len() >= 3, "zlib stream too short");
    (zlib[2] >> 1) & 0x03
}

fn stored_zlib(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut offset = 0usize;
        while offset < raw.len() {
            let end = (offset + 65_535).min(raw.len());
            let chunk = &raw[offset..end];
            out.push(if end == raw.len() { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
            offset = end;
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn lcg_bytes(count: usize, mut seed: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push((seed >> 33) as u8);
    }
    out
}

#[test]
fn deflate_roundtrip_determinism_block_types_and_limits() {
    let mut long_match = Vec::new();
    for _ in 0..100 {
        long_match.extend_from_slice(b"abcdefghijklmnopqrstuvwxyz0123456789");
    }
    let mut window_match = lcg_bytes(30_000, 42);
    let first = window_match.clone();
    window_match.extend_from_slice(&first);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("one", b"a".to_vec()),
        ("hello", b"hello world, hello world".to_vec()),
        ("repeat100k", vec![b'A'; 100_000]),
        ("zeros64k", vec![0u8; 65_536]),
        ("random70k", lcg_bytes(70_000, 7)),
        (
            "ramp70k",
            (0..70_000usize).map(|i| (i * 31 + i / 251) as u8).collect(),
        ),
        ("longmatch", long_match),
        ("window_match", window_match),
        ("all_bytes", (0..=255u8).cycle().take(10_000).collect()),
    ];
    for (name, raw) in &cases {
        let compressed = zlib_compress(raw);
        let again = zlib_compress(raw);
        assert_eq!(compressed, again, "{name}: encoder is not deterministic");
        assert_eq!(&compressed[..2], &[0x78, 0x01], "{name}: zlib header");
        let decoded = zlib_decompress(&compressed, raw.len().max(1)).unwrap();
        assert_eq!(&decoded, raw, "{name}: roundtrip mismatch");
        if raw.len() > 8 {
            let err = zlib_decompress(&compressed, raw.len() - 1).unwrap_err();
            assert_eq!(err.code, ErrorCode::LimitExceeded, "{name}: limit");
        }
    }

    // The smallest-of-three selector exercises stored, fixed and dynamic blocks.
    assert_eq!(deflate_block_type(&zlib_compress(&cases[1].1)), 1);
    assert_eq!(deflate_block_type(&zlib_compress(&cases[3].1)), 2);
    assert_eq!(deflate_block_type(&zlib_compress(&cases[4].1)), 2);
    assert_eq!(deflate_block_type(&zlib_compress(&cases[5].1)), 0);

    // Compression ratio expectations (deterministic algorithm, generous bounds).
    assert!(zlib_compress(&[b'A'; 100_000]).len() < 500);
    assert!(zlib_compress(&vec![0u8; 65_536]).len() < 500);
    let ramp = zlib_compress(&cases[6].1);
    assert!(ramp.len() < 5_000, "ramp compressed to {}", ramp.len());
    let random = zlib_compress(&cases[5].1);
    assert!(random.len() >= cases[5].1.len());
    assert!(random.len() < cases[5].1.len() + 32);
    let window = zlib_compress(&cases[8].1);
    assert!(
        window.len() < 40_000,
        "window match compressed to {}",
        window.len()
    );
}

#[test]
fn legacy_stored_and_compressed_streams_remain_readable() {
    // Old writers emitted stored blocks only; readers must keep accepting them.
    for raw in [
        b"legacy stored payload".to_vec(),
        Vec::new(),
        vec![0xABu8; 130_000],
    ] {
        let legacy = stored_zlib(&raw);
        assert_eq!(deflate_block_type(&legacy), 0);
        assert_eq!(zlib_decompress(&legacy, raw.len().max(1)).unwrap(), raw);
        // New encoder is deterministic and round-trips the same payload.
        let modern = zlib_compress(&raw);
        assert_eq!(zlib_decompress(&modern, raw.len().max(1)).unwrap(), raw);
        if raw.len() > 32 {
            assert!(
                modern.len() < legacy.len(),
                "compressed stream should beat stored for {} bytes",
                raw.len()
            );
        }
    }
}

#[test]
fn png_writer_uses_compressed_deflate_and_decodes_identically() {
    let width = 64u32;
    let height = 64u32;
    let rgba = [12u8, 34, 56, 255].repeat((width * height) as usize);
    let png = encode_png_rgba(width, height, &rgba, 0).unwrap();
    assert!(
        png.len() < 1_500,
        "solid 64x64 PNG should be compressed, got {} bytes",
        png.len()
    );
    let decoded = decode_png(&png, 1_000_000).unwrap();
    assert_eq!(decoded.width, width);
    assert_eq!(decoded.height, height);
    assert_eq!(decoded.rgba, rgba);

    // Gradient-like data still round-trips and beats stored for repetitive rows.
    let mut gradient = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            gradient.extend_from_slice(&[x as u8, y as u8, ((x + y) * 2) as u8, 255]);
        }
    }
    let png = encode_png_rgba(64, 64, &gradient, 0).unwrap();
    let decoded = decode_png(&png, 1_000_000).unwrap();
    assert_eq!(decoded.rgba, gradient);
}
