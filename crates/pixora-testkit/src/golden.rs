//! Golden-image infrastructure: minimal deterministic RGBA8 PNG codec and a golden store.
//!
//! The PNG codec here is deliberately tiny and dependency-free: it writes
//! valid RGBA8 PNG files using uncompressed ("stored") DEFLATE blocks with
//! deterministic chunk layout, and reads back PNG files produced by this
//! encoder. It is intended **only** for golden tests in the foundation stage.
//! The full PNG adapter (all color types, filters, compressed DEFLATE) arrives
//! with the File Format Engine in P6.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::naming::validate_simple_name;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
const COLOR_TYPE_RGBA: u8 = 6;

/// First differing pixel reported by a golden comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelDiff {
    /// X coordinate.
    pub x: u32,
    /// Y coordinate.
    pub y: u32,
    /// RGBA value stored in the golden file.
    pub expected: [u8; 4],
    /// RGBA value produced by the test.
    pub actual: [u8; 4],
}

/// Errors produced by the golden-image helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoldenError {
    /// Invalid golden name (must be a simple file name without path segments).
    InvalidName(String),
    /// Filesystem error.
    Io {
        /// Path involved.
        path: PathBuf,
        /// OS error message.
        message: String,
    },
    /// The PNG data is malformed or unsupported by the test codec.
    InvalidPng(String),
    /// Golden file exists but differs from the actual image.
    Mismatch {
        /// Golden name.
        name: String,
        /// Golden file path.
        path: PathBuf,
        /// Number of differing pixels (or max pixel count for size mismatch).
        differing_pixels: u64,
        /// Expected image dimensions.
        expected_size: (u32, u32),
        /// Actual image dimensions.
        actual_size: (u32, u32),
        /// First difference for same-size images.
        first_diff: Option<PixelDiff>,
    },
}

impl fmt::Display for GoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GoldenError::InvalidName(message) => write!(f, "invalid golden name: {message}"),
            GoldenError::Io { path, message } => write!(f, "I/O error at {}: {message}", path.display()),
            GoldenError::InvalidPng(message) => write!(f, "invalid/unsupported PNG: {message}"),
            GoldenError::Mismatch {
                name,
                path,
                differing_pixels,
                expected_size,
                actual_size,
                first_diff,
            } => {
                write!(
                    f,
                    "golden mismatch for '{name}' at {}: {differing_pixels} differing pixel(s), expected {}x{}, actual {}x{}",
                    path.display(),
                    expected_size.0,
                    expected_size.1,
                    actual_size.0,
                    actual_size.1
                )?;
                if let Some(diff) = first_diff {
                    write!(
                        f,
                        "; first diff at ({}, {}): expected {:?}, actual {:?}",
                        diff.x, diff.y, diff.expected, diff.actual
                    )?;
                }
                write!(f, " (set PIXORA_UPDATE_GOLDENS=1 to update)")
            }
        }
    }
}

impl std::error::Error for GoldenError {}

fn io_error(path: &Path, error: &std::io::Error) -> GoldenError {
    GoldenError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

/// Simple RGBA8 image (8 bits per channel, straight alpha, row-major).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl RgbaImage {
    /// Creates an image from raw RGBA8 bytes.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, GoldenError> {
        if width == 0 || height == 0 {
            return Err(GoldenError::InvalidPng(
                "image dimensions must be non-zero".into(),
            ));
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_IMAGE_PIXELS {
            return Err(GoldenError::InvalidPng(format!(
                "image is too large for the golden helper: {width}x{height}"
            )));
        }
        let expected =
            usize::try_from(pixels * 4).map_err(|_| GoldenError::InvalidPng("image too large".into()))?;
        if data.len() != expected {
            return Err(GoldenError::InvalidPng(format!(
                "RGBA buffer length mismatch: expected {expected} bytes for {width}x{height}, got {}",
                data.len()
            )));
        }
        Ok(Self { width, height, data })
    }

    /// Creates an image filled with one RGBA color.
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Result<Self, GoldenError> {
        let pixels = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 {
            return Err(GoldenError::InvalidPng(
                "image dimensions must be non-zero".into(),
            ));
        }
        if pixels > MAX_IMAGE_PIXELS {
            return Err(GoldenError::InvalidPng(
                "image is too large for the golden helper".into(),
            ));
        }
        let len =
            usize::try_from(pixels * 4).map_err(|_| GoldenError::InvalidPng("image too large".into()))?;
        let mut data = Vec::with_capacity(len);
        for _ in 0..pixels {
            data.extend_from_slice(&rgba);
        }
        Self::new(width, height, data)
    }

    /// Creates an image by evaluating a pixel function.
    pub fn from_fn(
        width: u32,
        height: u32,
        mut f: impl FnMut(u32, u32) -> [u8; 4],
    ) -> Result<Self, GoldenError> {
        let pixels = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 {
            return Err(GoldenError::InvalidPng(
                "image dimensions must be non-zero".into(),
            ));
        }
        if pixels > MAX_IMAGE_PIXELS {
            return Err(GoldenError::InvalidPng(
                "image is too large for the golden helper".into(),
            ));
        }
        let len =
            usize::try_from(pixels * 4).map_err(|_| GoldenError::InvalidPng("image too large".into()))?;
        let mut data = Vec::with_capacity(len);
        for y in 0..height {
            for x in 0..width {
                data.extend_from_slice(&f(x, y));
            }
        }
        Self::new(width, height, data)
    }

    /// Image width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Image height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw RGBA8 bytes (row-major).
    pub fn pixels(&self) -> &[u8] {
        &self.data
    }

    /// Returns the pixel at `(x, y)`.
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let slice = self.data.get(offset..offset + 4)?;
        Some([slice[0], slice[1], slice[2], slice[3]])
    }

    /// Sets the pixel at `(x, y)`; returns `false` if the coordinates are out of bounds.
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let offset = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let Some(slice) = self.data.get_mut(offset..offset + 4) else {
            return false;
        };
        slice.copy_from_slice(&rgba);
        true
    }

    /// Encodes the image as a deterministic RGBA8 PNG (stored DEFLATE blocks).
    pub fn encode_png(&self) -> Vec<u8> {
        let row_bytes = self.width as usize * 4;
        let mut raw = Vec::with_capacity((row_bytes + 1) * self.height as usize);
        for y in 0..self.height as usize {
            raw.push(0); // filter type: None
            let start = y * row_bytes;
            raw.extend_from_slice(&self.data[start..start + row_bytes]);
        }
        let zlib = zlib_encode_stored(&raw);

        let mut out = Vec::with_capacity(raw.len() + 128);
        out.extend_from_slice(&PNG_SIGNATURE);

        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&self.width.to_be_bytes());
        ihdr.extend_from_slice(&self.height.to_be_bytes());
        ihdr.extend_from_slice(&[8, COLOR_TYPE_RGBA, 0, 0, 0]);
        write_chunk(&mut out, b"IHDR", &ihdr);
        write_chunk(&mut out, b"IDAT", &zlib);
        write_chunk(&mut out, b"IEND", &[]);
        out
    }

    /// Decodes a PNG produced by [`RgbaImage::encode_png`].
    ///
    /// Only 8-bit RGBA, non-interlaced images with filter type 0 and stored
    /// DEFLATE blocks are supported.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, GoldenError> {
        if bytes.len() < PNG_SIGNATURE.len() + 12 || bytes[..8] != PNG_SIGNATURE {
            return Err(GoldenError::InvalidPng("bad PNG signature".into()));
        }
        let mut pos = 8usize;
        let mut header: Option<(u32, u32)> = None;
        let mut idat = Vec::new();
        let mut saw_iend = false;
        while pos < bytes.len() {
            if pos + 12 > bytes.len() {
                return Err(GoldenError::InvalidPng("truncated PNG chunk header".into()));
            }
            let length =
                u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
            let chunk_end = pos
                .checked_add(12)
                .and_then(|v| v.checked_add(length))
                .ok_or_else(|| GoldenError::InvalidPng("chunk length overflow".into()))?;
            if chunk_end > bytes.len() {
                return Err(GoldenError::InvalidPng("truncated PNG chunk data".into()));
            }
            let kind = &bytes[pos + 4..pos + 8];
            let data = &bytes[pos + 8..pos + 8 + length];
            let stored_crc = u32::from_be_bytes([
                bytes[pos + 8 + length],
                bytes[pos + 9 + length],
                bytes[pos + 10 + length],
                bytes[pos + 11 + length],
            ]);
            let computed_crc = crc32_ieee(&bytes[pos + 4..pos + 8 + length]);
            if stored_crc != computed_crc {
                return Err(GoldenError::InvalidPng(format!(
                    "CRC mismatch in chunk {:?}",
                    String::from_utf8_lossy(kind)
                )));
            }
            pos = chunk_end;
            match kind {
                b"IHDR" => {
                    if header.is_some() || length != 13 {
                        return Err(GoldenError::InvalidPng("invalid IHDR chunk".into()));
                    }
                    let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                    let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                    let bit_depth = data[8];
                    let color_type = data[9];
                    let compression = data[10];
                    let filter = data[11];
                    let interlace = data[12];
                    if bit_depth != 8 || color_type != COLOR_TYPE_RGBA {
                        return Err(GoldenError::InvalidPng(format!(
                            "unsupported PNG format: bit depth {bit_depth}, color type {color_type}; only RGBA8 is supported"
                        )));
                    }
                    if compression != 0 || filter != 0 || interlace != 0 {
                        return Err(GoldenError::InvalidPng(
                            "compression method, filter method and interlace must be 0".into(),
                        ));
                    }
                    if width == 0 || height == 0 {
                        return Err(GoldenError::InvalidPng("zero image dimensions".into()));
                    }
                    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
                        return Err(GoldenError::InvalidPng("image is too large".into()));
                    }
                    header = Some((width, height));
                }
                b"IDAT" => {
                    if header.is_none() {
                        return Err(GoldenError::InvalidPng("IDAT before IHDR".into()));
                    }
                    idat.extend_from_slice(data);
                }
                b"IEND" => {
                    if length != 0 {
                        return Err(GoldenError::InvalidPng("non-empty IEND chunk".into()));
                    }
                    saw_iend = true;
                    break;
                }
                _ => {
                    // Unknown/ancillary chunks are ignored for forward compatibility.
                }
            }
        }
        if !saw_iend {
            return Err(GoldenError::InvalidPng("missing IEND chunk".into()));
        }
        let (width, height) = header.ok_or_else(|| GoldenError::InvalidPng("missing IHDR chunk".into()))?;
        let raw = zlib_decode_stored(&idat)?;
        let row_bytes = width as usize * 4;
        let expected_raw = (row_bytes + 1)
            .checked_mul(height as usize)
            .ok_or_else(|| GoldenError::InvalidPng("image size overflow".into()))?;
        if raw.len() != expected_raw {
            return Err(GoldenError::InvalidPng(format!(
                "decompressed scanline length mismatch: expected {expected_raw}, got {}",
                raw.len()
            )));
        }
        let mut data = Vec::with_capacity(row_bytes * height as usize);
        for y in 0..height as usize {
            let row_start = y * (row_bytes + 1);
            let filter = raw[row_start];
            if filter != 0 {
                return Err(GoldenError::InvalidPng(format!(
                    "unsupported PNG filter type {filter}"
                )));
            }
            data.extend_from_slice(&raw[row_start + 1..row_start + 1 + row_bytes]);
        }
        RgbaImage::new(width, height, data)
    }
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

fn zlib_encode_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
    // CMF: deflate, 32K window. FLG: no preset dictionary, check bits so that (CMF*256+FLG) % 31 == 0.
    out.push(0x78);
    out.push(0x01);
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut chunks = raw.chunks(65_535).peekable();
        while let Some(chunk) = chunks.next() {
            let is_last = chunks.peek().is_none();
            out.push(if is_last { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn zlib_decode_stored(data: &[u8]) -> Result<Vec<u8>, GoldenError> {
    if data.len() < 6 {
        return Err(GoldenError::InvalidPng("zlib stream is too short".into()));
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0F != 8 {
        return Err(GoldenError::InvalidPng(
            "unsupported zlib compression method".into(),
        ));
    }
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(GoldenError::InvalidPng("invalid zlib header check bits".into()));
    }
    if flg & 0x20 != 0 {
        return Err(GoldenError::InvalidPng(
            "zlib preset dictionary is not supported".into(),
        ));
    }
    let mut pos = 2usize;
    let mut out = Vec::new();
    loop {
        if pos >= data.len() {
            return Err(GoldenError::InvalidPng("unterminated deflate stream".into()));
        }
        let header = data[pos];
        pos += 1;
        let is_final = header & 1 == 1;
        let block_type = (header >> 1) & 0x03;
        if block_type != 0 {
            return Err(GoldenError::InvalidPng(
                "only stored DEFLATE blocks are supported by the golden PNG helper".into(),
            ));
        }
        if pos + 4 > data.len() {
            return Err(GoldenError::InvalidPng(
                "truncated stored deflate block header".into(),
            ));
        }
        let len = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let nlen = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        pos += 4;
        if len != !nlen {
            return Err(GoldenError::InvalidPng(
                "corrupt stored deflate block length".into(),
            ));
        }
        let end = pos + usize::from(len);
        if end > data.len() {
            return Err(GoldenError::InvalidPng(
                "truncated stored deflate block data".into(),
            ));
        }
        let new_len = (out.len() as u64).saturating_add(u64::from(len));
        if new_len > MAX_IMAGE_PIXELS * 4 + MAX_IMAGE_PIXELS {
            return Err(GoldenError::InvalidPng("decompressed image is too large".into()));
        }
        out.extend_from_slice(&data[pos..end]);
        pos = end;
        if is_final {
            break;
        }
    }
    if pos + 4 != data.len() {
        return Err(GoldenError::InvalidPng(
            "unexpected trailing bytes after deflate stream".into(),
        ));
    }
    let expected = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    if adler32(&out) != expected {
        return Err(GoldenError::InvalidPng("Adler-32 checksum mismatch".into()));
    }
    Ok(out)
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

/// Result of comparing an actual image with a golden file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoldenStatus {
    /// Golden file did not exist and was created from the actual image.
    Created,
    /// Golden file existed, differed, and was overwritten because updates are enabled.
    Updated,
    /// Actual image matched the golden file.
    Matched,
}

/// Successful golden comparison/write report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoldenReport {
    /// What happened.
    pub status: GoldenStatus,
    /// Golden file path.
    pub path: PathBuf,
}

/// Directory-backed golden image store.
#[derive(Clone, Debug)]
pub struct GoldenStore {
    dir: PathBuf,
    update: Option<bool>,
}

impl GoldenStore {
    /// Creates a store in `dir`. Updating mismatches is controlled by the
    /// `PIXORA_UPDATE_GOLDENS=1` environment variable.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            update: None,
        }
    }

    /// Creates a store with an explicit update mode (overrides the environment).
    pub fn with_update(dir: impl Into<PathBuf>, update: bool) -> Self {
        Self {
            dir: dir.into(),
            update: Some(update),
        }
    }

    /// Golden directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn should_update(&self) -> bool {
        match self.update {
            Some(value) => value,
            None => std::env::var("PIXORA_UPDATE_GOLDENS")
                .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
        }
    }

    /// Resolves and validates the path of a golden file.
    pub fn path_for(&self, name: &str) -> Result<PathBuf, GoldenError> {
        validate_simple_name("golden", name).map_err(GoldenError::InvalidName)?;
        Ok(self.dir.join(format!("{name}.png")))
    }

    /// Writes an image as a golden file unconditionally.
    pub fn write(&self, name: &str, image: &RgbaImage) -> Result<PathBuf, GoldenError> {
        let path = self.path_for(name)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, &e))?;
        std::fs::write(&path, image.encode_png()).map_err(|e| io_error(&path, &e))?;
        Ok(path)
    }

    /// Compares `actual` with the golden file `name`.
    ///
    /// * missing golden → creates it and returns [`GoldenStatus::Created`];
    /// * equal → [`GoldenStatus::Matched`];
    /// * different with updates enabled → overwrites and returns [`GoldenStatus::Updated`];
    /// * different otherwise → [`GoldenError::Mismatch`].
    pub fn compare(&self, name: &str, actual: &RgbaImage) -> Result<GoldenReport, GoldenError> {
        let path = self.path_for(name)?;
        if !path.exists() {
            let path = self.write(name, actual)?;
            return Ok(GoldenReport {
                status: GoldenStatus::Created,
                path,
            });
        }
        let golden_bytes = std::fs::read(&path).map_err(|e| io_error(&path, &e))?;
        let expected = RgbaImage::decode_png(&golden_bytes)?;
        if expected == *actual {
            return Ok(GoldenReport {
                status: GoldenStatus::Matched,
                path,
            });
        }
        if self.should_update() {
            let path = self.write(name, actual)?;
            return Ok(GoldenReport {
                status: GoldenStatus::Updated,
                path,
            });
        }
        let expected_size = (expected.width(), expected.height());
        let actual_size = (actual.width(), actual.height());
        let mut differing_pixels = 0u64;
        let mut first_diff = None;
        if expected_size == actual_size {
            for y in 0..expected.height() {
                for x in 0..expected.width() {
                    let a = expected.get_pixel(x, y);
                    let b = actual.get_pixel(x, y);
                    if a != b {
                        differing_pixels += 1;
                        if first_diff.is_none() {
                            first_diff = Some(PixelDiff {
                                x,
                                y,
                                expected: a.unwrap_or([0; 4]),
                                actual: b.unwrap_or([0; 4]),
                            });
                        }
                    }
                }
            }
        } else {
            differing_pixels = u64::from(expected.width())
                .saturating_mul(u64::from(expected.height()))
                .max(u64::from(actual.width()).saturating_mul(u64::from(actual.height())));
        }
        Err(GoldenError::Mismatch {
            name: name.to_string(),
            path,
            differing_pixels,
            expected_size,
            actual_size,
            first_diff,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::TempWorkspace;

    fn pattern(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            [
                (x * 7 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x + y) % 256) as u8,
                if (x + y) % 3 == 0 { 0 } else { 255 },
            ]
        })
        .unwrap()
    }

    #[test]
    fn png_round_trip_small_and_edge_sizes() {
        for (w, h) in [(1u32, 1u32), (3, 2), (64, 64)] {
            let image = pattern(w, h);
            let png = image.encode_png();
            assert_eq!(&png[..8], &PNG_SIGNATURE);
            let decoded = RgbaImage::decode_png(&png).unwrap();
            assert_eq!(decoded, image);
            assert_eq!(decoded.width(), w);
            assert_eq!(decoded.height(), h);
            assert_eq!(decoded.get_pixel(w, 0), None);
            assert_eq!(decoded.get_pixel(0, h), None);
        }
    }

    #[test]
    fn png_round_trip_spans_multiple_stored_deflate_blocks() {
        // Raw size = 120 * (1 + 220*4) = 105_720 > 65_535 → at least 2 stored DEFLATE blocks.
        let image = pattern(220, 120);
        let raw_size = 120 * (1 + 220 * 4);
        assert!(raw_size > 65_535);
        let png = image.encode_png();
        assert!(png.len() > raw_size);
        let decoded = RgbaImage::decode_png(&png).unwrap();
        assert_eq!(decoded, image);
    }

    #[test]
    fn encoder_is_deterministic() {
        let image = pattern(16, 16);
        assert_eq!(image.encode_png(), image.encode_png());
    }

    #[test]
    fn image_helpers() {
        let mut image = RgbaImage::filled(2, 2, [1, 2, 3, 4]).unwrap();
        assert_eq!(image.get_pixel(1, 1), Some([1, 2, 3, 4]));
        assert!(image.set_pixel(1, 0, [9, 8, 7, 6]));
        assert_eq!(image.get_pixel(1, 0), Some([9, 8, 7, 6]));
        assert!(!image.set_pixel(2, 0, [0; 4]));
        assert_eq!(image.pixels().len(), 16);
        assert!(RgbaImage::filled(0, 1, [0; 4]).is_err());
        assert!(RgbaImage::new(1, 1, vec![0; 3]).is_err());
    }

    #[test]
    fn decoder_rejects_corruption() {
        let png = pattern(8, 8).encode_png();

        let mut bad_sig = png.clone();
        bad_sig[0] = 0;
        assert!(matches!(
            RgbaImage::decode_png(&bad_sig),
            Err(GoldenError::InvalidPng(_))
        ));

        let mut bad_crc = png.clone();
        let idx = bad_crc.len() - 20;
        bad_crc[idx] ^= 0xFF;
        assert!(matches!(
            RgbaImage::decode_png(&bad_crc),
            Err(GoldenError::InvalidPng(_))
        ));

        assert!(matches!(
            RgbaImage::decode_png(&png[..png.len() - 5]),
            Err(GoldenError::InvalidPng(_))
        ));

        // Replace the filter byte of the first scanline with an unsupported filter:
        // the IDAT payload starts after signature (8) + IHDR chunk (25) + IDAT header (8) + zlib header (2).
        let mut bad_filter = png.clone();
        let raw_first_byte = 8 + 25 + 8 + 2 + 5; // +5 = stored block header (1) + len/nlen (4)
        bad_filter[raw_first_byte] = 1;
        // Fix stored-block CRC/adler? Adler mismatch will also error; either way invalid.
        assert!(matches!(
            RgbaImage::decode_png(&bad_filter),
            Err(GoldenError::InvalidPng(_))
        ));
    }

    #[test]
    fn golden_store_created_matched_mismatch_updated() {
        let ws = TempWorkspace::new("golden-test");
        let store = GoldenStore::with_update(ws.path("goldens"), false);
        let first = pattern(8, 8);
        let report = store.compare("sample", &first).unwrap();
        assert_eq!(report.status, GoldenStatus::Created);
        assert!(report.path.exists());

        let report = store.compare("sample", &first).unwrap();
        assert_eq!(report.status, GoldenStatus::Matched);

        let mut changed = first.clone();
        changed.set_pixel(3, 4, [10, 20, 30, 40]);
        let err = store.compare("sample", &changed).unwrap_err();
        match err {
            GoldenError::Mismatch {
                name,
                differing_pixels,
                expected_size,
                actual_size,
                first_diff,
                ..
            } => {
                assert_eq!(name, "sample");
                assert_eq!(differing_pixels, 1);
                assert_eq!(expected_size, (8, 8));
                assert_eq!(actual_size, (8, 8));
                let diff = first_diff.unwrap();
                assert_eq!((diff.x, diff.y), (3, 4));
                assert_eq!(diff.expected, first.get_pixel(3, 4).unwrap());
                assert_eq!(diff.actual, [10, 20, 30, 40]);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // Different size mismatch reports sizes and no first_diff.
        let smaller = pattern(4, 4);
        match store.compare("sample", &smaller).unwrap_err() {
            GoldenError::Mismatch {
                differing_pixels,
                expected_size,
                actual_size,
                first_diff,
                ..
            } => {
                assert_eq!(differing_pixels, 64);
                assert_eq!(expected_size, (8, 8));
                assert_eq!(actual_size, (4, 4));
                assert!(first_diff.is_none());
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // Update mode overwrites and then matches.
        let updating = GoldenStore::with_update(ws.path("goldens"), true);
        let report = updating.compare("sample", &changed).unwrap();
        assert_eq!(report.status, GoldenStatus::Updated);
        let report = store.compare("sample", &changed).unwrap();
        assert_eq!(report.status, GoldenStatus::Matched);
    }

    #[test]
    fn golden_names_are_validated() {
        let ws = TempWorkspace::new("golden-names");
        let store = GoldenStore::new(ws.path("goldens"));
        let image = RgbaImage::filled(1, 1, [0; 4]).unwrap();
        for bad in ["../escape", "a/b", "", "with space", ".hidden"] {
            assert!(matches!(
                store.compare(bad, &image),
                Err(GoldenError::InvalidName(_))
            ));
        }
        let ok = store.compare("hero_idle-0", &image).unwrap();
        assert_eq!(ok.status, GoldenStatus::Created);
        assert!(ok.path.ends_with("hero_idle-0.png"));
    }
}
