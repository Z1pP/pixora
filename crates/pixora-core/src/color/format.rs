//! Color modes, pixel formats and packed pixel values.

use crate::util::{CoreError, JsonValue};

use super::palette::Palette;
use super::rgba::Rgba8;

/// Document color mode (`rgba`, `indexed`, `grayscale`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColorMode {
    /// Full RGBA8 (straight alpha).
    Rgba,
    /// 8-bit palette indices.
    Indexed,
    /// Grayscale + alpha.
    Grayscale,
}

impl ColorMode {
    /// Wire name used in API/MCP/format documents.
    pub const fn as_str(self) -> &'static str {
        match self {
            ColorMode::Rgba => "rgba",
            ColorMode::Indexed => "indexed",
            ColorMode::Grayscale => "grayscale",
        }
    }

    /// Parses a wire name.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        match input {
            "rgba" => Ok(ColorMode::Rgba),
            "indexed" => Ok(ColorMode::Indexed),
            "grayscale" => Ok(ColorMode::Grayscale),
            other => Err(
                CoreError::invalid_argument(format!("Unknown color mode: {other:?}")).with_details(
                    JsonValue::object([("field", "color_mode".into()), ("value", other.into())]),
                ),
            ),
        }
    }

    /// Pixel format used by content buffers of this mode.
    pub const fn pixel_format(self) -> PixelFormat {
        match self {
            ColorMode::Rgba => PixelFormat::Rgba8,
            ColorMode::Indexed => PixelFormat::Indexed8,
            ColorMode::Grayscale => PixelFormat::Gray8a,
        }
    }
}

/// Storage format of pixel buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PixelFormat {
    /// 4 bytes per pixel: `[R, G, B, A]`.
    Rgba8,
    /// 1 byte per pixel: palette index.
    Indexed8,
    /// 2 bytes per pixel: `[V, A]`.
    Gray8a,
}

impl PixelFormat {
    /// Bytes per pixel.
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            PixelFormat::Rgba8 => 4,
            PixelFormat::Indexed8 => 1,
            PixelFormat::Gray8a => 2,
        }
    }

    /// Wire name (`rgba8`, `indexed8`, `gray8a`).
    pub const fn as_str(self) -> &'static str {
        match self {
            PixelFormat::Rgba8 => "rgba8",
            PixelFormat::Indexed8 => "indexed8",
            PixelFormat::Gray8a => "gray8a",
        }
    }

    /// Parses a wire name.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        match input {
            "rgba8" => Ok(PixelFormat::Rgba8),
            "indexed8" => Ok(PixelFormat::Indexed8),
            "gray8a" => Ok(PixelFormat::Gray8a),
            other => Err(
                CoreError::invalid_argument(format!("Unknown pixel format: {other:?}")).with_details(
                    JsonValue::object([("field", "pixel_format".into()), ("value", other.into())]),
                ),
            ),
        }
    }

    /// Pixel format for a color mode.
    pub const fn from_color_mode(mode: ColorMode) -> Self {
        mode.pixel_format()
    }
}

/// A single decoded pixel value in its buffer format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelValue {
    /// RGBA8 pixel.
    Rgba(Rgba8),
    /// Palette index.
    Indexed(u8),
    /// Grayscale value + alpha.
    GrayA(u8, u8),
}

/// Converts RGBA8 to grayscale + alpha using luma (`77/150/29` weights).
pub const fn rgba_to_gray(rgba: Rgba8) -> (u8, u8) {
    (rgba.luma(), rgba.a)
}

/// Converts grayscale + alpha to opaque-gray RGBA8.
pub const fn gray_to_rgba(value: u8, alpha: u8) -> Rgba8 {
    Rgba8::new(value, value, value, alpha)
}

impl PixelValue {
    /// Format of this value.
    pub const fn format(self) -> PixelFormat {
        match self {
            PixelValue::Rgba(_) => PixelFormat::Rgba8,
            PixelValue::Indexed(_) => PixelFormat::Indexed8,
            PixelValue::GrayA(_, _) => PixelFormat::Gray8a,
        }
    }

    /// The canonical empty pixel value for a format.
    pub const fn empty(format: PixelFormat, transparent_index: u8) -> Self {
        match format {
            PixelFormat::Rgba8 => PixelValue::Rgba(Rgba8::TRANSPARENT),
            PixelFormat::Indexed8 => PixelValue::Indexed(transparent_index),
            PixelFormat::Gray8a => PixelValue::GrayA(0, 0),
        }
    }

    /// Encodes the value into up to 4 bytes; returns the number of bytes written.
    pub fn write_to(self, format: PixelFormat, out: &mut [u8]) -> usize {
        match (self, format) {
            (PixelValue::Rgba(c), PixelFormat::Rgba8) => {
                out[..4].copy_from_slice(&c.to_array());
                4
            }
            (PixelValue::Indexed(i), PixelFormat::Indexed8) => {
                out[0] = i;
                1
            }
            (PixelValue::GrayA(v, a), PixelFormat::Gray8a) => {
                out[0] = v;
                out[1] = a;
                2
            }
            _ => 0,
        }
    }

    /// Decodes a pixel from a byte slice; returns `None` when the slice is too short.
    pub fn from_bytes(format: PixelFormat, bytes: &[u8]) -> Option<Self> {
        match format {
            PixelFormat::Rgba8 => {
                let slice = bytes.get(..4)?;
                Some(PixelValue::Rgba(Rgba8::new(
                    slice[0], slice[1], slice[2], slice[3],
                )))
            }
            PixelFormat::Indexed8 => bytes.first().copied().map(PixelValue::Indexed),
            PixelFormat::Gray8a => {
                let slice = bytes.get(..2)?;
                Some(PixelValue::GrayA(slice[0], slice[1]))
            }
        }
    }

    /// The canonical empty pixel value for the value's own format.
    pub fn empty_like(format: PixelFormat, transparent_index: u8) -> Self {
        Self::empty(format, transparent_index)
    }

    /// Converts the pixel to RGBA using `palette` for indexed values.
    ///
    /// Missing palette entries and out-of-range indices resolve to transparent
    /// black (validation prevents this in valid documents).
    pub fn to_rgba(self, palette: Option<&Palette>) -> Rgba8 {
        match self {
            PixelValue::Rgba(c) => c,
            PixelValue::Indexed(index) => match palette {
                Some(palette) => super::palette::indexed_to_rgba(index, palette),
                None => Rgba8::TRANSPARENT,
            },
            PixelValue::GrayA(v, a) => gray_to_rgba(v, a),
        }
    }

    /// Returns `true` if this value is transparent (empty tile value semantics).
    pub fn is_transparent(self, palette: Option<&Palette>) -> bool {
        match self {
            PixelValue::Rgba(c) => c.a == 0,
            PixelValue::GrayA(_, a) => a == 0,
            PixelValue::Indexed(index) => palette
                .map(|palette| palette.transparent_index == Some(index))
                .unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ErrorCode;

    #[test]
    fn color_mode_and_format_parsing() {
        for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
            assert_eq!(ColorMode::parse(mode.as_str()).unwrap(), mode);
            let format = mode.pixel_format();
            assert_eq!(PixelFormat::parse(format.as_str()).unwrap(), format);
            assert_eq!(PixelFormat::from_color_mode(mode), format);
        }
        assert_eq!(ColorMode::Rgba.pixel_format(), PixelFormat::Rgba8);
        assert_eq!(ColorMode::Indexed.pixel_format(), PixelFormat::Indexed8);
        assert_eq!(ColorMode::Grayscale.pixel_format(), PixelFormat::Gray8a);
        assert_eq!(PixelFormat::Rgba8.bytes_per_pixel(), 4);
        assert_eq!(PixelFormat::Indexed8.bytes_per_pixel(), 1);
        assert_eq!(PixelFormat::Gray8a.bytes_per_pixel(), 2);
        assert_eq!(
            ColorMode::parse("cmyk").unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            PixelFormat::parse("rgba16").unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn pixel_value_pack_unpack_round_trip() {
        let rgba = PixelValue::Rgba(Rgba8::new(1, 2, 3, 4));
        let mut buf = [0u8; 4];
        assert_eq!(rgba.write_to(PixelFormat::Rgba8, &mut buf), 4);
        assert_eq!(buf, [1, 2, 3, 4]);
        assert_eq!(PixelValue::from_bytes(PixelFormat::Rgba8, &buf).unwrap(), rgba);
        assert_eq!(rgba.format(), PixelFormat::Rgba8);

        let indexed = PixelValue::Indexed(42);
        let mut buf = [0u8; 4];
        assert_eq!(indexed.write_to(PixelFormat::Indexed8, &mut buf), 1);
        assert_eq!(buf[0], 42);
        assert_eq!(
            PixelValue::from_bytes(PixelFormat::Indexed8, &buf[..1]).unwrap(),
            indexed
        );

        let gray = PixelValue::GrayA(77, 200);
        let mut buf = [0u8; 4];
        assert_eq!(gray.write_to(PixelFormat::Gray8a, &mut buf), 2);
        assert_eq!(&buf[..2], &[77, 200]);
        assert_eq!(
            PixelValue::from_bytes(PixelFormat::Gray8a, &buf[..2]).unwrap(),
            gray
        );
        assert_eq!(gray.format(), PixelFormat::Gray8a);

        // Format mismatch writes nothing/decodes nothing.
        assert_eq!(rgba.write_to(PixelFormat::Indexed8, &mut buf), 0);
        assert!(PixelValue::from_bytes(PixelFormat::Rgba8, &[0, 0, 0]).is_none());
        assert!(PixelValue::from_bytes(PixelFormat::Gray8a, &[0]).is_none());
        assert!(PixelValue::from_bytes(PixelFormat::Indexed8, &[]).is_none());
    }

    #[test]
    fn empty_values_and_transparency() {
        let empty_rgba = PixelValue::empty(PixelFormat::Rgba8, 7);
        assert_eq!(empty_rgba, PixelValue::Rgba(Rgba8::TRANSPARENT));
        let empty_indexed = PixelValue::empty(PixelFormat::Indexed8, 7);
        assert_eq!(empty_indexed, PixelValue::Indexed(7));
        let empty_gray = PixelValue::empty(PixelFormat::Gray8a, 7);
        assert_eq!(empty_gray, PixelValue::GrayA(0, 0));
        assert!(empty_rgba.is_transparent(None));
        assert!(empty_gray.is_transparent(None));
        assert!(!PixelValue::Indexed(7).is_transparent(None));
    }

    #[test]
    fn gray_conversions() {
        assert_eq!(rgba_to_gray(Rgba8::new(255, 0, 0, 128)), (77, 128));
        assert_eq!(gray_to_rgba(77, 128), Rgba8::new(77, 77, 77, 128));
        assert_eq!(
            PixelValue::GrayA(10, 20).to_rgba(None),
            Rgba8::new(10, 10, 10, 20)
        );
        assert_eq!(
            PixelValue::Rgba(Rgba8::new(1, 2, 3, 4)).to_rgba(None),
            Rgba8::new(1, 2, 3, 4)
        );
        assert_eq!(PixelValue::Indexed(3).to_rgba(None), Rgba8::TRANSPARENT);
    }
}
