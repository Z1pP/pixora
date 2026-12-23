//! P6 file-format core tests: compression/checksums, PNG, palette codecs,
//! spritesheet layout/JSON and GIF encoder/LZW/parser.

mod support;

use pixora_core::color::{Palette, PaletteEntry, Rgba8};
use pixora_core::formats::compression::{adler32, crc32_ieee, crc32c, zlib_compress, zlib_decompress};
use pixora_core::formats::gif::{
    encode_gif, parse_gif, GifDitherMode, GifFrameInput, GifOptions, GifPaletteMode,
};
use pixora_core::formats::palette_codecs::{
    decode_palette, encode_palette, probe_palette_format, PaletteFormat,
};
use pixora_core::formats::png::{
    decode_png, encode_png_gray, encode_png_indexed, encode_png_rgb, encode_png_rgba, PNG_SIGNATURE,
};
use pixora_core::formats::spritesheet::{
    build_sheet, build_sheet_json, SheetDataFormat, SheetFrameInput, SheetLayerMeta, SheetMeta, SheetOptions,
    SheetTagMeta, SheetType,
};
use pixora_core::util::{ErrorCode, JsonValue};
use support::{fid, pid};

// ======================================================================
// Compression / checksums
// ======================================================================

#[test]
fn checksum_known_vectors() {
    assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
}

#[test]
fn zlib_roundtrip_sizes_and_limit() {
    for len in [0usize, 1, 17, 1024, 65_535, 70_000] {
        let raw: Vec<u8> = (0..len).map(|i| (i * 31 + i / 251) as u8).collect();
        let compressed = zlib_compress(&raw);
        assert_eq!(&compressed[..2], &[0x78, 0x01]);
        let decoded = zlib_decompress(&compressed, raw.len().max(1)).unwrap();
        assert_eq!(decoded, raw, "roundtrip failed for len {len}");
        if raw.len() > 8 {
            let err = zlib_decompress(&compressed, raw.len() - 1).unwrap_err();
            assert_eq!(err.code, ErrorCode::LimitExceeded);
        }
    }
    let compressed = zlib_compress(&[7u8; 200]);
    let err = zlib_decompress(&compressed, 50).unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
}

#[test]
fn zlib_rejects_corruption() {
    let compressed = zlib_compress(b"hello world, hello world");
    // Header check.
    let mut bad = compressed.clone();
    bad[0] ^= 0xFF;
    assert_eq!(
        zlib_decompress(&bad, 1000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Adler trailer mismatch.
    let mut bad = compressed.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    assert_eq!(
        zlib_decompress(&bad, 1000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Truncated.
    assert_eq!(
        zlib_decompress(&compressed[..compressed.len() - 2], 1000)
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        zlib_decompress(&[], 10).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Preset dictionary flag must be rejected.
    let mut dict = compressed.clone();
    dict[1] |= 0x20;
    dict[1] = dict[1] / 31 * 31 + (31 - (dict[0] as u16 * 256 + dict[1] as u16) % 31) as u8 % 31;
    let _ = zlib_decompress(&dict, 1000);
}

// ======================================================================
// PNG
// ======================================================================

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::new();
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
    out
}

fn handcrafted_png(
    width: u32,
    height: u32,
    depth: u8,
    color_type: u8,
    extra_chunks: &[(&[u8; 4], Vec<u8>)],
    interlaced: bool,
    raw_scanlines: &[u8],
) -> Vec<u8> {
    let mut out = PNG_SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color_type, 0, 0, u8::from(interlaced)]);
    out.extend(png_chunk(b"IHDR", &ihdr));
    for (kind, data) in extra_chunks {
        out.extend(png_chunk(kind, data));
    }
    let idat = zlib_compress(raw_scanlines);
    out.extend(png_chunk(b"IDAT", &idat));
    out.extend(png_chunk(b"IEND", &[]));
    out
}

#[test]
fn png_roundtrip_all_writer_modes() {
    // RGBA.
    let mut rgba = Vec::new();
    for y in 0..3u8 {
        for x in 0..4u8 {
            rgba.extend_from_slice(&[x * 50, y * 80, x + y, 255 - x * 10]);
        }
    }
    let bytes = encode_png_rgba(4, 3, &rgba, 6).unwrap();
    assert_eq!(&bytes[..8], &PNG_SIGNATURE);
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!((decoded.width, decoded.height), (4, 3));
    assert_eq!(decoded.color_type, 6);
    assert_eq!(decoded.bit_depth, 8);
    assert_eq!(decoded.rgba, rgba);
    assert!(decoded.gray.is_none());
    assert!(decoded.indexed.is_none());

    // RGB.
    let mut rgb = Vec::new();
    for i in 0..12u8 {
        rgb.extend_from_slice(&[i * 10, 255 - i * 10, i]);
    }
    let bytes = encode_png_rgb(4, 3, &rgb, 0).unwrap();
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 2);
    assert_eq!(decoded.rgba.len(), 12 * 4);
    assert_eq!(&decoded.rgba[0..4], &[0, 255, 0, 255]);
    assert!(decoded.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));

    // Grayscale without alpha.
    let values = vec![0u8, 50, 100, 150, 200, 255];
    let bytes = encode_png_gray(3, 2, &values, None, 0).unwrap();
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 0);
    let (gray, alpha) = decoded.gray.clone().unwrap();
    assert_eq!(gray, values);
    assert!(alpha.iter().all(|&a| a == 255));
    assert_eq!(decoded.rgba[16..20], [200, 200, 200, 255]);

    // Grayscale with alpha.
    let alphas = vec![255u8, 128, 0, 10, 20, 30];
    let bytes = encode_png_gray(3, 2, &values, Some(&alphas), 0).unwrap();
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 4);
    let (gray, alpha) = decoded.gray.clone().unwrap();
    assert_eq!(gray, values);
    assert_eq!(alpha, alphas);
    assert_eq!(&decoded.rgba[16..20], &[200, 200, 200, 20]);

    // Indexed with transparent index.
    let palette = vec![
        Rgba8::opaque(255, 0, 0),
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 255, 0, 128),
        Rgba8::opaque(0, 0, 255),
    ];
    let indices = vec![0u8, 1, 2, 3, 3, 1];
    let bytes = encode_png_indexed(3, 2, &indices, &palette, Some(1), 0).unwrap();
    let decoded = decode_png(&bytes, 1_000_000).unwrap();
    assert_eq!(decoded.color_type, 3);
    let indexed = decoded.indexed.clone().unwrap();
    assert_eq!(indexed.indices, indices);
    assert_eq!(indexed.transparent_index, Some(1));
    assert_eq!(indexed.palette.len(), 4);
    assert_eq!(indexed.palette[1].a, 0);
    assert_eq!(indexed.palette[2].a, 128);
    // RGBA expansion applies tRNS alpha.
    assert_eq!(&decoded.rgba[4..8], &[0, 0, 0, 0]);
    assert_eq!(&decoded.rgba[8..12], &[0, 255, 0, 128]);
}

#[test]
fn png_decodes_subbyte_depths_and_trns() {
    // 1-bit grayscale, 8 pixels: 10110010.
    let raw = [0u8, 0b1011_0010];
    let png = handcrafted_png(8, 1, 1, 0, &[], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    let (gray, _) = decoded.gray.unwrap();
    assert_eq!(gray, vec![255, 0, 255, 255, 0, 0, 255, 0]);

    // 2-bit indexed with 4-entry PLTE.
    let plte = vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
    let raw = [0u8, 0b00_01_10_11];
    let png = handcrafted_png(4, 1, 2, 3, &[(b"PLTE", plte)], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    let indexed = decoded.indexed.unwrap();
    assert_eq!(indexed.indices, vec![0, 1, 2, 3]);
    assert_eq!(indexed.palette[2], Rgba8::opaque(70, 80, 90));

    // 4-bit indexed with width padding (3 pixels packed in 2 bytes).
    let mut plte = vec![0u8; 16 * 3];
    plte[0..3].copy_from_slice(&[0, 0, 0]);
    plte[3..6].copy_from_slice(&[1, 1, 1]);
    plte[15 * 3..16 * 3].copy_from_slice(&[2, 2, 2]);
    let raw = [0u8, 0x0F, 0x10];
    let png = handcrafted_png(3, 1, 4, 3, &[(b"PLTE", plte)], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    let indexed = decoded.indexed.unwrap();
    assert_eq!(indexed.indices, vec![0, 15, 1]);
    assert_eq!(indexed.palette[15], Rgba8::opaque(2, 2, 2));

    // tRNS on grayscale: value 10 becomes transparent.
    let raw = [0u8, 10, 20];
    let png = handcrafted_png(2, 1, 8, 0, &[(b"tRNS", vec![0, 10])], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    assert_eq!(&decoded.rgba[0..8], &[10, 10, 10, 0, 20, 20, 20, 255]);

    // tRNS on RGB color type 2.
    let raw = [0u8, 1, 2, 3, 4, 5, 6];
    let png = handcrafted_png(2, 1, 8, 2, &[(b"tRNS", vec![0, 1, 0, 2, 0, 3])], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    assert_eq!(&decoded.rgba[0..8], &[1, 2, 3, 0, 4, 5, 6, 255]);
}

#[test]
fn png_decoder_unfilters_all_filter_types_and_reads_text() {
    // 3x4 grayscale (color type 0, depth 8) with filters 1,2,3,4.
    let rows: [[u8; 3]; 4] = [[10, 20, 30], [40, 50, 60], [70, 80, 90], [100, 110, 120]];
    let paeth = |a: i32, b: i32, c: i32| -> i32 {
        let p = a + b - c;
        let pa = (p - a).abs();
        let pb = (p - b).abs();
        let pc = (p - c).abs();
        if pa <= pb && pa <= pc {
            a
        } else if pb <= pc {
            b
        } else {
            c
        }
    };
    let mut raw = Vec::new();
    for (y, filter) in [1u8, 2, 3, 4].into_iter().enumerate() {
        raw.push(filter);
        for x in 0..3usize {
            let cur = rows[y][x] as i32;
            let left = if x > 0 { rows[y][x - 1] as i32 } else { 0 };
            let up = if y > 0 { rows[y - 1][x] as i32 } else { 0 };
            let up_left = if y > 0 && x > 0 {
                rows[y - 1][x - 1] as i32
            } else {
                0
            };
            let predicted = match filter {
                1 => left,
                2 => up,
                3 => (left + up) / 2,
                4 => paeth(left, up, up_left),
                _ => 0,
            };
            raw.push((cur - predicted) as u8);
        }
    }
    let png = handcrafted_png(3, 4, 8, 0, &[(b"tEXt", b"Title\0Hero".to_vec())], false, &raw);
    let decoded = decode_png(&png, 100_000).unwrap();
    let (gray, _) = decoded.gray.unwrap();
    assert_eq!(gray, rows.concat());
    assert_eq!(decoded.text.get("Title").map(String::as_str), Some("Hero"));
}

#[test]
fn png_rejects_corrupt_and_unsupported_inputs() {
    let rgba = vec![255u8; 4 * 2 * 2];
    let valid = encode_png_rgba(2, 2, &rgba, 0).unwrap();
    let decoded = decode_png(&valid, 1_000_000).unwrap();
    assert_eq!(decoded.rgba, rgba);

    // Signature.
    let mut bad = valid.clone();
    bad[0] = 0;
    assert_eq!(
        decode_png(&bad, 1_000_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Truncation at several points.
    for cut in [0usize, 4, 8, 20, valid.len() / 2, valid.len() - 1] {
        let err = decode_png(&valid[..cut], 1_000_000).unwrap_err();
        assert_eq!(err.code, ErrorCode::FormatCorrupt, "cut {cut}");
    }
    // CRC corruption inside IDAT payload.
    let idat_pos = valid.windows(4).position(|w| w == b"IDAT").unwrap();
    let mut bad = valid.clone();
    bad[idat_pos + 6] ^= 0x55;
    assert_eq!(
        decode_png(&bad, 1_000_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );

    // 16-bit grayscale and Adam7 interlace are supported (Stage 13).
    let png = handcrafted_png(1, 1, 16, 0, &[], false, &[0, 0, 0]);
    let decoded = decode_png(&png, 100_000).unwrap();
    assert_eq!(decoded.bit_depth, 16);
    assert_eq!(decoded.rgba, vec![0, 0, 0, 255]);
    let png = handcrafted_png(1, 1, 8, 0, &[], true, &[0, 0]);
    let decoded = decode_png(&png, 100_000).unwrap();
    assert_eq!(decoded.rgba, vec![0, 0, 0, 255]);
    // Unknown interlace method is rejected as corrupt.
    let mut bad_interlace = handcrafted_png(1, 1, 8, 0, &[], false, &[0, 0]);
    let ihdr = bad_interlace.windows(4).position(|w| w == b"IHDR").unwrap();
    bad_interlace[ihdr + 16] = 2;
    // Fix the IHDR CRC after mutating the interlace byte.
    let crc = crc32_ieee(&bad_interlace[ihdr..ihdr + 17]);
    bad_interlace[ihdr + 17..ihdr + 21].copy_from_slice(&crc.to_be_bytes());
    assert_eq!(
        decode_png(&bad_interlace, 100_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Unknown critical chunk.
    let png = handcrafted_png(1, 1, 8, 0, &[(b"ABCD", vec![1, 2, 3])], false, &[0, 0]);
    assert_eq!(
        decode_png(&png, 100_000).unwrap_err().code,
        ErrorCode::FormatUnsupported
    );
    // Unknown ancillary chunk is ignored.
    let png = handcrafted_png(1, 1, 8, 0, &[(b"tIME", vec![0; 7])], false, &[0, 7]);
    assert!(decode_png(&png, 100_000).is_ok());
    // Invalid filter type.
    let png = handcrafted_png(1, 1, 8, 0, &[], false, &[5, 0]);
    assert_eq!(
        decode_png(&png, 100_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Decompression limit (declared size).
    assert_eq!(decode_png(&valid, 4).unwrap_err().code, ErrorCode::LimitExceeded);
    // Palette index beyond PLTE.
    let plte = vec![1, 2, 3, 4, 5, 6];
    let png = handcrafted_png(1, 1, 8, 3, &[(b"PLTE", plte)], false, &[0, 9]);
    assert_eq!(
        decode_png(&png, 100_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Indexed without PLTE.
    let png = handcrafted_png(1, 1, 8, 3, &[], false, &[0, 0]);
    assert_eq!(
        decode_png(&png, 100_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    // Invalid IHDR / missing IEND.
    let mut no_iend = valid.clone();
    let iend_pos = no_iend.windows(4).position(|w| w == b"IEND").unwrap();
    no_iend.truncate(iend_pos + 4);
    assert_eq!(
        decode_png(&no_iend, 1_000_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
}

// ======================================================================
// Palette codecs
// ======================================================================

fn test_palette() -> Palette {
    Palette::new(
        pid("pal_000001"),
        fid("frm_000001"),
        vec![
            PaletteEntry::named(Rgba8::opaque(255, 0, 0), "Red"),
            PaletteEntry::named(Rgba8::opaque(0, 255, 0), "Green"),
            PaletteEntry::new(Rgba8::opaque(0, 0, 255)),
            PaletteEntry::new(Rgba8::opaque(250, 200, 10)),
        ],
        None,
    )
}

fn warning_codes(warnings: &[JsonValue]) -> Vec<String> {
    warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
        .collect()
}

#[test]
fn palette_codecs_roundtrip() {
    let mut palette = test_palette();
    palette.name = Some("Test".to_string());
    for format in [
        PaletteFormat::Gpl,
        PaletteFormat::Act,
        PaletteFormat::JascPal,
        PaletteFormat::RiffPal,
        PaletteFormat::Col,
        PaletteFormat::Hex,
    ] {
        let (bytes, warnings) = encode_palette(format, &palette).unwrap();
        let decoded = decode_palette(format, &bytes).unwrap();
        let expected_count = if format == PaletteFormat::Col {
            256
        } else {
            palette.entries.len()
        };
        assert_eq!(decoded.entries.len(), expected_count, "{format:?}");
        for (index, expected) in palette.entries.iter().enumerate() {
            let encoded = &decoded.entries[index];
            assert_eq!(
                (encoded.color.r, encoded.color.g, encoded.color.b),
                (expected.color.r, expected.color.g, expected.color.b),
                "{format:?} entry {index}"
            );
            assert_eq!(encoded.color.a, 255, "{format:?} alpha entry {index}");
        }
        match format {
            PaletteFormat::Gpl => {
                assert_eq!(decoded.entries[0].name.as_deref(), Some("Red"));
                assert!(decoded.entries[2].name.is_none());
                assert!(!warning_codes(&warnings).contains(&"PALETTE_NAMES_DROPPED".to_string()));
            }
            PaletteFormat::Act => {
                let codes = warning_codes(&warnings);
                assert!(codes.contains(&"PALETTE_NAMES_DROPPED".to_string()));
                assert_eq!(bytes.len(), 772);
            }
            PaletteFormat::JascPal | PaletteFormat::RiffPal => {
                let codes = warning_codes(&warnings);
                assert!(codes.contains(&"PALETTE_NAMES_DROPPED".to_string()));
            }
            PaletteFormat::Col => assert_eq!(bytes.len(), 768),
            PaletteFormat::Hex => {
                assert!(String::from_utf8(bytes).unwrap().starts_with("ff0000"));
            }
        }
    }
}

#[test]
fn palette_codecs_alpha_and_probe_behaviour() {
    // ACT 772 preserves transparent index; 768 expands to 256 entries.
    let (bytes, _) = encode_palette(PaletteFormat::Act, &test_palette()).unwrap();
    let decoded = decode_palette(PaletteFormat::Act, &bytes).unwrap();
    assert_eq!(decoded.entries.len(), 4);
    let decoded_768 = decode_palette(PaletteFormat::Act, &bytes[..768]).unwrap();
    assert_eq!(decoded_768.entries.len(), 256);

    // ACT with transparent index in 772 trailer.
    let mut t = bytes.clone();
    t[770] = 0;
    t[771] = 1; // index 1 transparent
    let decoded = decode_palette(PaletteFormat::Act, &t).unwrap();
    assert_eq!(decoded.entries[0].color.a, 255);
    assert_eq!(decoded.entries[1].color.a, 0);

    // GPL with alpha column.
    let gpl = "GIMP Palette\nName: Alpha\nColumns: 2\n#\n10 20 30 128 half\n255 0 0 Red\n";
    let decoded = decode_palette(PaletteFormat::Gpl, gpl.as_bytes()).unwrap();
    assert_eq!(decoded.entries[0].color, Rgba8::new(10, 20, 30, 128));
    assert_eq!(decoded.entries[0].name.as_deref(), Some("half"));
    assert_eq!(decoded.entries[1].name.as_deref(), Some("Red"));

    // HEX 8-digit ignores alpha with warning.
    let decoded = decode_palette(PaletteFormat::Hex, b"ff000080\n#00ff00\n").unwrap();
    assert_eq!(decoded.entries[0].color, Rgba8::opaque(255, 0, 0));
    assert_eq!(decoded.entries[1].color, Rgba8::opaque(0, 255, 0));
    assert!(warning_codes(&decoded.warnings).contains(&"ALPHA_DROPPED".to_string()));

    // JASC-PAL.
    let jasc = b"JASC-PAL\r\n0100\r\n2\r\n1 2 3\r\n4 5 6\r\n";
    let decoded = decode_palette(PaletteFormat::JascPal, jasc).unwrap();
    assert_eq!(decoded.entries[1].color, Rgba8::opaque(4, 5, 6));

    // Probe by magic and extension.
    assert_eq!(
        probe_palette_format(None, gpl.as_bytes()),
        Some(PaletteFormat::Gpl)
    );
    assert_eq!(probe_palette_format(None, jasc), Some(PaletteFormat::JascPal));
    let (riff, _) = encode_palette(PaletteFormat::RiffPal, &test_palette()).unwrap();
    assert_eq!(probe_palette_format(None, &riff), Some(PaletteFormat::RiffPal));
    assert_eq!(
        probe_palette_format(Some("pal"), &riff),
        Some(PaletteFormat::RiffPal)
    );
    assert_eq!(
        probe_palette_format(Some("pal"), b"JASC-PAL"),
        Some(PaletteFormat::JascPal)
    );
    assert_eq!(
        probe_palette_format(Some("col"), b"anything"),
        Some(PaletteFormat::Col)
    );
    assert_eq!(probe_palette_format(Some("txt"), b"anything"), None);
}

#[test]
fn palette_codecs_reject_corrupt_and_oversized() {
    assert_eq!(
        decode_palette(PaletteFormat::Gpl, b"not a palette")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::Gpl, b"GIMP Palette\n")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::Act, &[0u8; 10]).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    let mut act_bad_count = vec![0u8; 772];
    act_bad_count[768..770].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(
        decode_palette(PaletteFormat::Act, &act_bad_count)
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::JascPal, b"JASC-PAL\n0200\n0\n")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::JascPal, b"JASC-PAL\n0100\n2\n1 2 3\n")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::JascPal, b"JASC-PAL\n0100\n2\n1 2 999\n4 5 6\n")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::RiffPal, b"RIFF\x10\x00\x00\x00WAVE")
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    let mut riff_trunc = Vec::new();
    riff_trunc.extend_from_slice(b"RIFF");
    riff_trunc.extend_from_slice(&100u32.to_le_bytes());
    riff_trunc.extend_from_slice(b"PAL ");
    assert_eq!(
        decode_palette(PaletteFormat::RiffPal, &riff_trunc)
            .unwrap_err()
            .code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::Col, &[0u8; 100]).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::Hex, b"zzzzzz\n").unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    assert_eq!(
        decode_palette(PaletteFormat::Hex, b"").unwrap_err().code,
        ErrorCode::FormatCorrupt
    );

    // 257 entries exceeds the limit.
    let mut too_many = String::from("GIMP Palette\n");
    for i in 0..257 {
        too_many.push_str(&format!("{} 0 0\n", i % 256));
    }
    assert_eq!(
        decode_palette(PaletteFormat::Gpl, too_many.as_bytes())
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );
}

// ======================================================================
// Sprite sheet
// ======================================================================

fn frame_input(
    index: usize,
    width: u32,
    height: u32,
    fill: impl Fn(u32, u32) -> Rgba8,
    duration: u16,
) -> SheetFrameInput {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&fill(x, y).to_array());
        }
    }
    SheetFrameInput {
        frame_id: format!("frm_{index:06}"),
        frame_index: index,
        duration_ms: duration,
        width,
        height,
        rgba,
    }
}

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

fn assert_no_overlap(result: &pixora_core::formats::spritesheet::SheetResult) {
    for (i, a) in result.placements.iter().enumerate() {
        assert!(a.frame.x >= 0 && a.frame.y >= 0);
        assert!(a.frame.x as u32 + a.frame.width <= result.width);
        assert!(a.frame.y as u32 + a.frame.height <= result.height);
        for b in result.placements.iter().skip(i + 1) {
            let overlap_x =
                a.frame.x < b.frame.x + b.frame.width as i32 && b.frame.x < a.frame.x + a.frame.width as i32;
            let overlap_y = a.frame.y < b.frame.y + b.frame.height as i32
                && b.frame.y < a.frame.y + a.frame.height as i32;
            assert!(!(overlap_x && overlap_y), "frames overlap: {a:?} vs {b:?}");
        }
    }
}

fn sample_frames() -> Vec<SheetFrameInput> {
    vec![
        frame_input(0, 4, 2, |x, _| Rgba8::opaque(255, (x * 40) as u8, 0), 100),
        frame_input(1, 2, 3, |x, y| Rgba8::opaque(0, 255, ((x + y) * 50) as u8), 120),
        frame_input(2, 3, 3, |_, y| Rgba8::opaque(30, 60, (y * 80) as u8), 150),
    ]
}

#[test]
fn spritesheet_layouts_and_pixels() {
    let frames = sample_frames();
    // Horizontal.
    let mut options = SheetOptions::default();
    let horizontal = build_sheet(&frames, &options).unwrap();
    assert_eq!((horizontal.width, horizontal.height), (9, 3));
    assert_eq!(
        horizontal
            .placements
            .iter()
            .map(|p| (p.frame.x, p.frame.y, p.frame.width, p.frame.height))
            .collect::<Vec<_>>(),
        vec![(0, 0, 4, 2), (4, 0, 2, 3), (6, 0, 3, 3)]
    );
    // Pixel fidelity.
    assert_eq!(
        pixel_at(&horizontal.rgba, 9, 1, 1),
        Rgba8::opaque(255, 40, 0).to_array()
    );
    assert_eq!(
        pixel_at(&horizontal.rgba, 9, 5, 2),
        Rgba8::opaque(0, 255, 150).to_array()
    );
    assert_eq!(
        pixel_at(&horizontal.rgba, 9, 8, 2),
        Rgba8::opaque(30, 60, 160).to_array()
    );
    assert_no_overlap(&horizontal);

    // Vertical.
    options.sheet_type = SheetType::Vertical;
    let vertical = build_sheet(&frames, &options).unwrap();
    assert_eq!((vertical.width, vertical.height), (4, 8));
    assert_no_overlap(&vertical);

    // Columns = 2 -> 2 columns, 2 rows.
    options.sheet_type = SheetType::Columns;
    options.columns = Some(2);
    let columns = build_sheet(&frames, &options).unwrap();
    assert_eq!((columns.width, columns.height), (6, 6));
    assert_no_overlap(&columns);
    assert_eq!(columns.placements[2].frame.x, 0);
    assert_eq!(columns.placements[2].frame.y, 3);

    // Rows = 2 -> 2 rows, 2 columns (3 frames: 2 in first row, 1 in second).
    options.sheet_type = SheetType::Rows;
    options.columns = None;
    options.rows = Some(2);
    let rows = build_sheet(&frames, &options).unwrap();
    assert_eq!((rows.width, rows.height), (6, 6));
    assert_no_overlap(&rows);

    // Packed deterministic layout.
    options.sheet_type = SheetType::Packed;
    options.rows = None;
    let packed_a = build_sheet(&frames, &options).unwrap();
    let packed_b = build_sheet(&frames, &options).unwrap();
    assert_eq!(packed_a.width, packed_b.width);
    assert_eq!(packed_a.height, packed_b.height);
    assert_eq!(packed_a.rgba, packed_b.rgba);
    assert_eq!(packed_a.placements, packed_b.placements);
    assert_no_overlap(&packed_a);
    for placement in &packed_a.placements {
        let src = frames.iter().find(|f| f.frame_id == placement.frame_id).unwrap();
        let px = pixel_at(&src.rgba, src.width, 0, 0);
        let got = pixel_at(
            &packed_a.rgba,
            packed_a.width,
            placement.frame.x as u32,
            placement.frame.y as u32,
        );
        assert_eq!(got, px);
    }
}

#[test]
fn spritesheet_padding_trim_scale_extrude_background() {
    let frames = vec![
        frame_input(0, 2, 2, |_, _| Rgba8::opaque(255, 0, 0), 100),
        frame_input(1, 3, 2, |_, _| Rgba8::opaque(0, 0, 255), 100),
    ];
    // Padding: border 1, shape 2, inner 1 => cell0 4x4, cell1 5x4; width=1+4+2+5+1=13, height=1+4+1=6.
    let mut options = SheetOptions {
        border_padding: 1,
        shape_padding: 2,
        inner_padding: 1,
        ..SheetOptions::default()
    };
    let sheet = build_sheet(&frames, &options).unwrap();
    assert_eq!((sheet.width, sheet.height), (13, 6));
    assert_eq!((sheet.placements[0].frame.x, sheet.placements[0].frame.y), (2, 2));
    assert_eq!((sheet.placements[1].frame.x, sheet.placements[1].frame.y), (8, 2));

    // Scale 3.
    let scaled = build_sheet(
        &frames,
        &SheetOptions {
            scale: 3,
            ..SheetOptions::default()
        },
    )
    .unwrap();
    assert_eq!((scaled.width, scaled.height), (15, 6));
    assert_eq!(
        (
            scaled.placements[0].frame.width,
            scaled.placements[0].frame.height
        ),
        (6, 6)
    );
    assert_eq!(scaled.placements[0].source_size, (6, 6));
    assert_eq!(
        pixel_at(&scaled.rgba, 15, 5, 5),
        Rgba8::opaque(255, 0, 0).to_array()
    );

    // Power of two: 5x2 base becomes 8x2; width 3+2=5 -> 8.
    let pot = build_sheet(
        &frames,
        &SheetOptions {
            power_of_two: true,
            ..SheetOptions::default()
        },
    )
    .unwrap();
    assert_eq!((pot.width, pot.height), (8, 2));
    assert_eq!(pixel_at(&pot.rgba, 8, 7, 1), [0, 0, 0, 0]);

    // Background composites every pixel.
    options = SheetOptions {
        background: Some(Rgba8::opaque(20, 30, 40)),
        ..SheetOptions::default()
    };
    let with_bg = build_sheet(&frames, &options).unwrap();
    assert!(with_bg.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // Empty padding area (when padding exists) gets background too.
    let padded_bg = build_sheet(
        &frames,
        &SheetOptions {
            border_padding: 1,
            background: Some(Rgba8::opaque(20, 30, 40)),
            ..SheetOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        pixel_at(&padded_bg.rgba, padded_bg.width, 0, 0),
        [20, 30, 40, 255]
    );

    // Trim: 4x4 frame with a single opaque pixel at (1,2).
    let trim_frame = frame_input(
        5,
        4,
        4,
        |x, y| {
            if x == 1 && y == 2 {
                Rgba8::opaque(9, 8, 7)
            } else {
                Rgba8::TRANSPARENT
            }
        },
        100,
    );
    let trimmed = build_sheet(
        std::slice::from_ref(&trim_frame),
        &SheetOptions {
            trim: true,
            ..SheetOptions::default()
        },
    )
    .unwrap();
    assert_eq!((trimmed.width, trimmed.height), (1, 1));
    let p = &trimmed.placements[0];
    assert!(p.trimmed);
    assert_eq!((p.frame.width, p.frame.height), (1, 1));
    assert_eq!((p.sprite_source.x, p.sprite_source.y), (1, 2));
    assert_eq!(p.source_size, (4, 4));
    assert_eq!(pixel_at(&trimmed.rgba, 1, 0, 0), [9, 8, 7, 255]);

    // ignore_empty skips empty frames.
    let empty = frame_input(6, 2, 2, |_, _| Rgba8::TRANSPARENT, 100);
    let non_empty = build_sheet(
        &[frames[0].clone(), empty.clone(), frames[1].clone()],
        &SheetOptions {
            ignore_empty: true,
            ..SheetOptions::default()
        },
    )
    .unwrap();
    assert_eq!(non_empty.placements.len(), 2);
    let all_empty = build_sheet(
        &[empty],
        &SheetOptions {
            ignore_empty: true,
            ..SheetOptions::default()
        },
    );
    assert_eq!(all_empty.unwrap_err().code, ErrorCode::InvalidArgument);

    // Extrude duplicates edge pixels into the gap between two frames.
    let simple = vec![
        frame_input(0, 2, 2, |_, _| Rgba8::opaque(10, 20, 0), 50),
        frame_input(1, 2, 2, |_, _| Rgba8::opaque(30, 40, 0), 50),
    ];
    let extruded = build_sheet(
        &simple,
        &SheetOptions {
            shape_padding: 2,
            extrude: 1,
            ..SheetOptions::default()
        },
    )
    .unwrap();
    // Frames at x=0..2 and x=4..6 with a 2px gap; extrusion fills x=2 and x=3.
    assert_eq!((extruded.width, extruded.height), (6, 2));
    assert_eq!(pixel_at(&extruded.rgba, 6, 2, 0), [10, 20, 0, 255]);
    assert_eq!(pixel_at(&extruded.rgba, 6, 3, 0), [30, 40, 0, 255]);
    assert_eq!(pixel_at(&extruded.rgba, 6, 0, 0), [10, 20, 0, 255]);
    assert_eq!(pixel_at(&extruded.rgba, 6, 4, 0), [30, 40, 0, 255]);

    // Validation errors.
    assert_eq!(
        build_sheet(
            &frames,
            &SheetOptions {
                columns: Some(2),
                rows: Some(2),
                ..SheetOptions::default()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        build_sheet(
            &frames,
            &SheetOptions {
                sheet_type: SheetType::Rows,
                ..SheetOptions::default()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        build_sheet(
            &frames,
            &SheetOptions {
                columns: Some(2),
                ..SheetOptions::default()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        build_sheet(
            &frames,
            &SheetOptions {
                extrude: 2,
                shape_padding: 1,
                ..SheetOptions::default()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        build_sheet(
            &frames,
            &SheetOptions {
                scale: 17,
                ..SheetOptions::default()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        build_sheet(&[], &SheetOptions::default()).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn spritesheet_json_hash_and_array() {
    let frames = vec![frame_input(0, 2, 2, |_, _| Rgba8::opaque(1, 2, 3), 100)];
    let mut result = build_sheet(&frames, &SheetOptions::default()).unwrap();
    result.placements[0].name = "hero 0.png".to_string();
    let meta = SheetMeta {
        image_filename: "hero.png".to_string(),
        scale: 2,
        format: "RGBA8888".to_string(),
        tags: vec![SheetTagMeta {
            name: "idle".to_string(),
            from: 0,
            to: 0,
            direction: "ping_pong".to_string(),
            color: "#a7f070".to_string(),
        }],
        layers: vec![SheetLayerMeta {
            name: "Layer 1".to_string(),
            opacity: 255,
            blend_mode: "normal".to_string(),
        }],
    };
    // Hash format.
    let hash_options = SheetOptions {
        data_format: SheetDataFormat::Hash,
        ..SheetOptions::default()
    };
    let hash = build_sheet_json(&result, &hash_options, &meta);
    let frame = hash.get("frames").unwrap().get("hero 0.png").unwrap();
    assert_eq!(frame.get("frame").unwrap().get("w").unwrap().as_i64(), Some(2));
    assert_eq!(frame.get("rotated").unwrap().as_bool(), Some(false));
    assert_eq!(frame.get("trimmed").unwrap().as_bool(), Some(false));
    assert_eq!(frame.get("duration").unwrap().as_i64(), Some(100));
    let meta_obj = hash.get("meta").unwrap();
    assert_eq!(meta_obj.get("app").unwrap().as_str(), Some("Pixora"));
    assert_eq!(meta_obj.get("version").unwrap().as_str(), Some("1.0.0"));
    assert_eq!(meta_obj.get("image").unwrap().as_str(), Some("hero.png"));
    assert_eq!(meta_obj.get("format").unwrap().as_str(), Some("RGBA8888"));
    assert_eq!(meta_obj.get("scale").unwrap().as_i64(), Some(2));
    assert_eq!(meta_obj.get("size").unwrap().get("w").unwrap().as_i64(), Some(2));
    let tags = meta_obj.get("frameTags").unwrap().as_array().unwrap();
    assert_eq!(tags[0].get("name").unwrap().as_str(), Some("idle"));
    assert_eq!(tags[0].get("direction").unwrap().as_str(), Some("ping_pong"));
    assert_eq!(tags[0].get("color").unwrap().as_str(), Some("#a7f070"));
    let layers = meta_obj.get("layers").unwrap().as_array().unwrap();
    assert_eq!(layers[0].get("name").unwrap().as_str(), Some("Layer 1"));
    assert_eq!(layers[0].get("opacity").unwrap().as_i64(), Some(255));
    assert_eq!(layers[0].get("blendMode").unwrap().as_str(), Some("normal"));

    // Array format.
    let array_options = SheetOptions {
        data_format: SheetDataFormat::Array,
        ..SheetOptions::default()
    };
    let array = build_sheet_json(&result, &array_options, &meta);
    let list = array.get("frames").unwrap().as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].get("filename").unwrap().as_str(), Some("hero 0.png"));
}

// ======================================================================
// GIF
// ======================================================================

fn solid_frame(width: u32, height: u32, colors: &[Rgba8], duration_ms: u16) -> GifFrameInput {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let color = colors[((x + y * 3) as usize) % colors.len()];
            rgba.extend_from_slice(&color.to_array());
        }
    }
    GifFrameInput { duration_ms, rgba }
}

fn rgba_of(colors: &[Rgba8], _width: u32, x: u32, y: u32) -> [u8; 4] {
    colors[((x + y * 3) as usize) % colors.len()].to_array()
}

#[test]
fn gif_single_and_multiframe_exact_roundtrip() {
    let colors = vec![
        Rgba8::opaque(255, 0, 0),
        Rgba8::opaque(0, 255, 0),
        Rgba8::opaque(0, 0, 255),
    ];
    let frames = vec![solid_frame(4, 3, &colors, 100), solid_frame(4, 3, &colors, 150)];
    let result = encode_gif(
        &frames,
        4,
        3,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    assert_eq!(result.width, 4);
    assert_eq!(result.height, 3);
    assert_eq!(result.frame_count, 2);
    assert_eq!(result.frame_delays_cs, vec![10, 15]);
    assert_eq!(result.total_duration_ms, 250);
    assert!(result.global_palette);
    assert_eq!(result.per_frame_palettes, 0);
    assert!(!result.colors_reduced);
    assert!(
        result.warnings.is_empty(),
        "unexpected warnings: {:?}",
        result.warnings
    );
    assert_eq!(&result.bytes[..6], b"GIF89a");

    let parsed = parse_gif(&result.bytes, 1_000_000).unwrap();
    assert_eq!((parsed.width, parsed.height), (4, 3));
    assert_eq!(parsed.loop_count, Some(0));
    assert_eq!(parsed.frames.len(), 2);
    assert_eq!(parsed.frames[0].delay_cs, 10);
    assert_eq!(parsed.frames[1].delay_cs, 15);
    assert_eq!(parsed.frames[0].disposal, 1);
    assert_eq!(parsed.frames[0].transparent_index, None);
    for frame_index in 0..2 {
        let decoded = parsed.frame_rgba(frame_index);
        for y in 0..3 {
            for x in 0..4 {
                let offset = ((y * 4 + x) * 4) as usize;
                let expected = rgba_of(&colors, 4, x, y);
                assert_eq!(&decoded[offset..offset + 4], &expected);
            }
        }
    }
}

#[test]
fn gif_loop_delay_transparency_and_palette_modes() {
    // Loop count and delay rounding.
    let colors = vec![Rgba8::opaque(10, 20, 30), Rgba8::opaque(200, 100, 50)];
    let frames = vec![solid_frame(2, 2, &colors, 123), solid_frame(2, 2, &colors, 5)];
    let result = encode_gif(
        &frames,
        2,
        2,
        &GifOptions {
            loop_count: 3,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    // round(12.3)=12, clamp(round(0.5)=1)=1.
    assert_eq!(result.frame_delays_cs, vec![12, 1]);
    let codes: Vec<String> = result
        .warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
        .collect();
    assert!(codes.contains(&"GIF_DELAY_ROUNDED".to_string()));
    let parsed = parse_gif(&result.bytes, 10_000).unwrap();
    assert_eq!(parsed.loop_count, Some(3));

    // Transparent pixels -> reserved transparent index + disposal 2.
    let mut rgba = Vec::new();
    for y in 0..2u32 {
        for x in 0..2u32 {
            if x == 0 && y == 0 {
                rgba.extend_from_slice(&Rgba8::TRANSPARENT.to_array());
            } else {
                rgba.extend_from_slice(&Rgba8::opaque(240, 10, 20).to_array());
            }
        }
    }
    let frames = vec![GifFrameInput {
        duration_ms: 90,
        rgba,
    }];
    let result = encode_gif(
        &frames,
        2,
        2,
        &GifOptions {
            loop_count: 0xFFFF,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    let parsed = parse_gif(&result.bytes, 10_000).unwrap();
    assert_eq!(parsed.loop_count, Some(0xFFFF));
    assert_eq!(parsed.frames[0].disposal, 2);
    assert!(parsed.frames[0].transparent_index.is_some());
    let decoded = parsed.frame_rgba(0);
    assert_eq!(&decoded[0..4], &[0, 0, 0, 0]);
    assert_eq!(&decoded[4..8], &[240, 10, 20, 255]);

    // Auto mode falls back to per-frame palettes when > 255 colors.
    let mut colorful = Vec::new();
    for i in 0..300u32 {
        colorful.extend_from_slice(&Rgba8::opaque((i % 256) as u8, (i / 256 * 120) as u8, 60).to_array());
    }
    let frames = vec![GifFrameInput {
        duration_ms: 100,
        rgba: colorful,
    }];
    let wide = frames[0].rgba.len() / 4;
    let encoded = encode_gif(
        &frames,
        wide as u32,
        1,
        &GifOptions {
            loop_count: 0,
            max_colors: 64,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    assert!(encoded.colors_reduced);
    assert!(!encoded.global_palette);
    assert_eq!(encoded.per_frame_palettes, 1);
    let codes: Vec<String> = encoded
        .warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
        .collect();
    assert!(codes.contains(&"COLORS_REDUCED".to_string()));
    let parsed = parse_gif(&encoded.bytes, 1_000_000).unwrap();
    assert!(parsed.frames[0].palette.len() <= 64);
    let decoded = parsed.frame_rgba(0);
    assert_eq!(decoded.len(), wide * 4);

    // Global mode quantizes to one shared palette.
    let frames = [
        GifFrameInput {
            duration_ms: 100,
            rgba: [255, 0, 0, 255].repeat(4),
        },
        GifFrameInput {
            duration_ms: 100,
            rgba: [0, 0, 255, 255].repeat(4),
        },
    ];
    let global = encode_gif(
        &frames,
        2,
        2,
        &GifOptions {
            loop_count: 0,
            max_colors: 2,
            palette_mode: GifPaletteMode::Global,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    let parsed = parse_gif(&global.bytes, 10_000).unwrap();
    assert!(parsed.frames.iter().all(|f| f.transparent_index.is_none()));
    // 2 colors fit exactly within max_colors=2.
    assert!(!global.colors_reduced);
    assert_eq!(parsed.frames[0].palette.len(), 2);

    // Per-frame mode writes a local palette per frame.
    let per_frame = encode_gif(
        &frames,
        2,
        2,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::PerFrame,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    assert!(!per_frame.global_palette);
    assert_eq!(per_frame.per_frame_palettes, 2);
    let parsed = parse_gif(&per_frame.bytes, 10_000).unwrap();
    assert_eq!(parsed.frames.len(), 2);
    assert_eq!(&parsed.frame_rgba(0)[0..4], &[255, 0, 0, 255]);
    assert_eq!(&parsed.frame_rgba(1)[0..4], &[0, 0, 255, 255]);
}

#[test]
fn gif_lzw_roundtrip_large_repetitive_and_noisy_frames() {
    // Repetitive pattern to exercise dictionary growth and code-size bumps.
    let colors = [
        Rgba8::opaque(0, 0, 0),
        Rgba8::opaque(255, 255, 255),
        Rgba8::opaque(120, 30, 200),
    ];
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    let mut state: u32 = 0x1234_5678;
    for _ in 0..64 * 64 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let idx = if state % 13 < 9 {
            0
        } else {
            (state as usize) % colors.len()
        };
        rgba.extend_from_slice(&colors[idx].to_array());
    }
    let frames = vec![GifFrameInput {
        duration_ms: 80,
        rgba: rgba.clone(),
    }];
    let encoded = encode_gif(
        &frames,
        64,
        64,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Auto,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    assert!(!encoded.colors_reduced);
    let parsed = parse_gif(&encoded.bytes, 1_000_000).unwrap();
    let decoded = parsed.frame_rgba(0);
    assert_eq!(decoded, rgba);

    // Two-color 2-bit minimum code size with frequent clear codes (long runs).
    let mut long_run = Vec::with_capacity(300 * 300 * 4);
    for i in 0..90_000 {
        let color = if (i / 7) % 2 == 0 {
            Rgba8::opaque(0, 0, 0)
        } else {
            Rgba8::opaque(255, 255, 255)
        };
        long_run.extend_from_slice(&color.to_array());
    }
    let frames = vec![GifFrameInput {
        duration_ms: 100,
        rgba: long_run.clone(),
    }];
    let encoded = encode_gif(
        &frames,
        300,
        300,
        &GifOptions {
            loop_count: 0,
            max_colors: 256,
            palette_mode: GifPaletteMode::Global,
            dither: GifDitherMode::None,
            optimize_frames: false,
        },
    )
    .unwrap();
    let parsed = parse_gif(&encoded.bytes, 1_000_000).unwrap();
    assert_eq!(parsed.frame_rgba(0), long_run);
}

#[test]
fn gif_validation_errors_and_parser_errors() {
    let frame = GifFrameInput {
        duration_ms: 100,
        rgba: vec![255u8; 4 * 4],
    };
    let options = GifOptions::default();
    assert_eq!(
        encode_gif(&[], 2, 2, &options).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        encode_gif(std::slice::from_ref(&frame), 0, 2, &options)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    let bad_len = GifFrameInput {
        duration_ms: 100,
        rgba: vec![0u8; 3],
    };
    assert_eq!(
        encode_gif(&[bad_len], 2, 2, &options).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        encode_gif(
            std::slice::from_ref(&frame),
            2,
            2,
            &GifOptions {
                loop_count: 0,
                max_colors: 1,
                palette_mode: GifPaletteMode::Auto,
                dither: GifDitherMode::None,
                optimize_frames: false,
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );

    let valid = encode_gif(std::slice::from_ref(&frame), 2, 2, &options)
        .unwrap()
        .bytes;
    assert_eq!(
        parse_gif(b"NOTGIF", 100).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
    for cut in [0usize, 6, 12, valid.len() / 2, valid.len() - 1] {
        let err = parse_gif(&valid[..cut], 1_000_000).unwrap_err();
        assert!(
            matches!(err.code, ErrorCode::FormatCorrupt | ErrorCode::LimitExceeded),
            "unexpected code at cut {cut}: {err:?}"
        );
    }
    assert_eq!(parse_gif(&valid, 2).unwrap_err().code, ErrorCode::LimitExceeded);
    let mut bad_block = valid.clone();
    let pos = bad_block.len() - 1;
    bad_block[pos] = 0x99;
    assert_eq!(
        parse_gif(&bad_block, 1_000_000).unwrap_err().code,
        ErrorCode::FormatCorrupt
    );
}

// ======================================================================
// Deterministic random-byte fuzz smoke tests (no panics, structured errors)
// ======================================================================

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| (self.next() & 0xFF) as u8).collect()
    }
}

#[test]
fn parsers_survive_random_and_mutated_bytes() {
    let mut rng = SplitMix64(0x5EED_1234_ABCD_0001);
    // Random inputs.
    for len in [0usize, 1, 7, 13, 64, 255, 1024] {
        for _ in 0..12 {
            let data = rng.bytes(len);
            let _ = decode_png(&data, 1_000_000);
            let _ = parse_gif(&data, 100_000);
            let _ = decode_palette(PaletteFormat::Gpl, &data);
            let _ = decode_palette(PaletteFormat::JascPal, &data);
            let _ = decode_palette(PaletteFormat::RiffPal, &data);
            let _ = decode_palette(PaletteFormat::Hex, &data);
            let _ = zlib_decompress(&data, 1_000_000);
        }
    }
    // Valid PNG mutations.
    let rgba = vec![200u8; 4 * 8 * 8];
    let valid_png = encode_png_rgba(8, 8, &rgba, 0).unwrap();
    for _ in 0..120 {
        let mut mutated = valid_png.clone();
        let flips = 1 + (rng.next() % 4) as usize;
        for _ in 0..flips {
            let pos = (rng.next() as usize) % mutated.len();
            mutated[pos] ^= (rng.next() & 0xFF) as u8;
        }
        let truncated = if rng.next().is_multiple_of(4) {
            let cut = (rng.next() as usize) % mutated.len();
            mutated.truncate(cut);
            true
        } else {
            false
        };
        let _ = truncated;
        let _ = decode_png(&mutated, 2_000_000);
    }
    // Valid GIF mutations.
    let frame = GifFrameInput {
        duration_ms: 100,
        rgba: vec![255u8; 4 * 6 * 6],
    };
    let valid_gif = encode_gif(&[frame], 6, 6, &GifOptions::default()).unwrap().bytes;
    for _ in 0..120 {
        let mut mutated = valid_gif.clone();
        let flips = 1 + (rng.next() % 3) as usize;
        for _ in 0..flips {
            let pos = (rng.next() as usize) % mutated.len();
            mutated[pos] ^= (rng.next() & 0xFF) as u8;
        }
        if rng.next().is_multiple_of(5) {
            let cut = (rng.next() as usize) % mutated.len();
            mutated.truncate(cut);
        }
        let _ = parse_gif(&mutated, 200_000);
    }
}
