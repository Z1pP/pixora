//! 8-bit RGBA color value, strict hex parsing/canonicalization and the API `ColorValue`.

use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use super::math::luma601;

/// Straight-alpha 8-bit RGBA color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rgba8 {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel (straight, not premultiplied).
    pub a: u8,
}

impl Rgba8 {
    /// Transparent black `(0, 0, 0, 0)` — the canonical empty RGBA8 pixel.
    pub const TRANSPARENT: Rgba8 = Rgba8 {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    /// Opaque black.
    pub const BLACK: Rgba8 = Rgba8 {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    /// Opaque white.
    pub const WHITE: Rgba8 = Rgba8 {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    /// Creates a color from channel values.
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Creates an opaque color.
    pub const fn opaque(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Returns `[r, g, b, a]`.
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Creates a color from `[r, g, b, a]`.
    pub const fn from_array(v: [u8; 4]) -> Self {
        Self {
            r: v[0],
            g: v[1],
            b: v[2],
            a: v[3],
        }
    }

    /// Returns a copy with a different alpha channel.
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Luma approximation `(77R + 150G + 29B + 128) >> 8`.
    pub const fn luma(self) -> u8 {
        luma601(self.r, self.g, self.b)
    }

    /// Parses `#RRGGBB` (opaque) or `#RRGGBBAA`. `#RGB` and malformed strings are rejected.
    pub fn parse_hex(input: &str) -> CoreResult<Self> {
        let invalid = || {
            CoreError::new(
                ErrorCode::InvalidColor,
                format!("Invalid color hex string: {input:?}"),
            )
            .with_details(JsonValue::object([("value", input.into())]))
        };
        let Some(hex) = input.strip_prefix('#') else {
            return Err(invalid());
        };
        let bytes = hex.as_bytes();
        if (bytes.len() != 6 && bytes.len() != 8) || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(invalid());
        }
        let nibble = |i: usize| -> u8 {
            let b = bytes[i];
            match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => unreachable!("validated hex digit"),
            }
        };
        let byte = |i: usize| -> u8 { (nibble(i) << 4) | nibble(i + 1) };
        let a = if bytes.len() == 8 { byte(6) } else { 255 };
        Ok(Self {
            r: byte(0),
            g: byte(2),
            b: byte(4),
            a,
        })
    }

    /// Canonical hex string: `#RRGGBB` for opaque colors, `#RRGGBBAA` otherwise.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// JSON object `{ "r": ..., "g": ..., "b": ..., "a": ... }`.
    pub fn to_json_components(self) -> JsonValue {
        JsonValue::object([
            ("r", self.r.into()),
            ("g", self.g.into()),
            ("b", self.b.into()),
            ("a", self.a.into()),
        ])
    }

    /// Parses `{ "r", "g", "b", "a" }` with all four channels required.
    pub fn from_json_components(value: &JsonValue, path: &str) -> CoreResult<Self> {
        let obj = value.as_object().ok_or_else(|| {
            CoreError::invalid_argument(format!("{path}: expected an object with r, g, b, a"))
                .with_details(JsonValue::object([("path", path.into())]))
        })?;
        for key in obj.keys() {
            if !matches!(key.as_str(), "r" | "g" | "b" | "a") {
                return Err(CoreError::invalid_argument(format!(
                    "{path}: unknown field '{key}' in RGBA object"
                ))
                .with_details(JsonValue::object([("path", format!("{path}.{key}").into())])));
            }
        }
        let channel = |name: &str| -> CoreResult<u8> {
            let raw = obj.get(name).and_then(JsonValue::as_i64).ok_or_else(|| {
                CoreError::invalid_argument(format!("{path}.{name}: expected integer 0..=255"))
                    .with_details(JsonValue::object([("path", format!("{path}.{name}").into())]))
            })?;
            u8::try_from(raw).map_err(|_| {
                CoreError::invalid_argument(format!("{path}.{name}: value {raw} out of range 0..=255"))
                    .with_details(JsonValue::object([("path", format!("{path}.{name}").into())]))
            })
        };
        Ok(Self {
            r: channel("r")?,
            g: channel("g")?,
            b: channel("b")?,
            a: channel("a")?,
        })
    }
}

impl Default for Rgba8 {
    fn default() -> Self {
        Self::TRANSPARENT
    }
}

/// API `ColorValue`: hex and/or RGBA components plus an optional palette index.
///
/// Canonical form produced by constructors: `hex` (uppercase canonical) and
/// `rgba` always set together; `palette_index` is set only when explicitly
/// provided or when created from an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorValue {
    /// Canonical hex string (`#RRGGBB` or `#RRGGBBAA`).
    pub hex: Option<String>,
    /// RGBA components.
    pub rgba: Option<Rgba8>,
    /// Palette index (0..=255), meaningful for indexed documents.
    pub palette_index: Option<u8>,
}

impl ColorValue {
    /// Creates a color value from RGBA components.
    pub fn from_rgba(rgba: Rgba8) -> Self {
        Self {
            hex: Some(rgba.to_hex()),
            rgba: Some(rgba),
            palette_index: None,
        }
    }

    /// Parses a hex string.
    pub fn from_hex(input: &str) -> CoreResult<Self> {
        Ok(Self::from_rgba(Rgba8::parse_hex(input)?))
    }

    /// Creates a color value that references a palette index only.
    pub fn from_palette_index(index: u8) -> Self {
        Self {
            hex: None,
            rgba: None,
            palette_index: Some(index),
        }
    }

    /// Returns the RGBA value if hex or rgba components are present.
    pub fn rgba(&self) -> Option<Rgba8> {
        self.rgba
    }

    /// Parses a JSON `ColorValue` object (`hex`, `rgba`, `palette_index`).
    ///
    /// Rules: at least one field is required; `hex` and `rgba` must agree when
    /// both are present (`COLOR_MISMATCH`); `palette_index` must be 0..=255.
    pub fn from_json(value: &JsonValue) -> CoreResult<Self> {
        let obj = value.as_object().ok_or_else(|| {
            CoreError::invalid_argument("ColorValue: expected an object")
                .with_details(JsonValue::object([("path", "color".into())]))
        })?;
        for key in obj.keys() {
            if !matches!(key.as_str(), "hex" | "rgba" | "palette_index") {
                return Err(
                    CoreError::invalid_argument(format!("ColorValue: unknown field '{key}'"))
                        .with_details(JsonValue::object([("path", format!("color.{key}").into())])),
                );
            }
        }
        let hex_value = match obj.get("hex") {
            Some(v) => Some(
                v.as_str()
                    .ok_or_else(|| CoreError::invalid_argument("color.hex: expected string"))?,
            ),
            None => None,
        };
        let rgba_value = match obj.get("rgba") {
            Some(v) => Some(Rgba8::from_json_components(v, "color.rgba")?),
            None => None,
        };
        let palette_index = match obj.get("palette_index") {
            Some(v) => {
                let raw = v.as_i64().ok_or_else(|| {
                    CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        "color.palette_index: expected integer",
                    )
                })?;
                Some(u8::try_from(raw).map_err(|_| {
                    CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        format!("color.palette_index: value {raw} out of range 0..=255"),
                    )
                })?)
            }
            None => None,
        };
        if hex_value.is_none() && rgba_value.is_none() && palette_index.is_none() {
            return Err(CoreError::new(
                ErrorCode::InvalidColor,
                "ColorValue requires at least one of hex, rgba or palette_index",
            ));
        }
        let hex_rgba = match hex_value {
            Some(hex) => Some(Rgba8::parse_hex(hex)?),
            None => None,
        };
        let rgba = match (hex_rgba, rgba_value) {
            (Some(h), Some(r)) if h != r => {
                return Err(CoreError::new(
                    ErrorCode::ColorMismatch,
                    "ColorValue hex and rgba components do not match",
                )
                .with_details(JsonValue::object([
                    ("hex", h.to_hex().into()),
                    ("rgba", r.to_json_components()),
                ])));
            }
            (Some(h), _) => Some(h),
            (None, Some(r)) => Some(r),
            (None, None) => None,
        };
        Ok(Self {
            hex: rgba.map(Rgba8::to_hex),
            rgba,
            palette_index,
        })
    }

    /// Serializes to a canonical JSON object.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::empty_object();
        if let Some(rgba) = self.rgba {
            obj.insert("hex", rgba.to_hex());
            obj.insert("rgba", rgba.to_json_components());
        } else if let Some(hex) = &self.hex {
            obj.insert("hex", hex.clone());
        }
        if let Some(index) = self.palette_index {
            obj.insert("palette_index", index);
        }
        obj
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_accepts_six_and_eight_digits_case_insensitively() {
        let c = Rgba8::parse_hex("#1a2B3c").unwrap();
        assert_eq!(c, Rgba8::opaque(0x1A, 0x2B, 0x3C));
        assert_eq!(c.to_hex(), "#1A2B3C");
        let t = Rgba8::parse_hex("#00000000").unwrap();
        assert_eq!(t, Rgba8::TRANSPARENT);
        assert_eq!(t.to_hex(), "#00000000");
        let half = Rgba8::parse_hex("#AABBCC80").unwrap();
        assert_eq!(half, Rgba8::new(0xAA, 0xBB, 0xCC, 0x80));
        assert_eq!(half.to_hex(), "#AABBCC80");
    }

    #[test]
    fn parse_hex_rejects_malformed_values() {
        for bad in [
            "",
            "1A2B3C",
            "#123",
            "#1234",
            "#12345",
            "#GGGGGG",
            "#1122334",
            "#112233445",
            "# 112233",
            "#11223-",
            " #112233",
        ] {
            let err = Rgba8::parse_hex(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidColor, "{bad:?}");
            assert!(err.details.is_some());
        }
    }

    #[test]
    fn rgba_helpers_and_luma() {
        let c = Rgba8::new(1, 2, 3, 4);
        assert_eq!(c.to_array(), [1, 2, 3, 4]);
        assert_eq!(Rgba8::from_array([1, 2, 3, 4]), c);
        assert_eq!(c.with_alpha(255), Rgba8::new(1, 2, 3, 255));
        assert_eq!(Rgba8::default(), Rgba8::TRANSPARENT);
        assert_eq!(Rgba8::opaque(255, 0, 0).luma(), 77);
        assert_eq!(Rgba8::WHITE.luma(), 255);
        assert_eq!(Rgba8::BLACK.luma(), 0);
        assert_eq!(Rgba8::BLACK.with_alpha(0), Rgba8::TRANSPARENT);
    }

    #[test]
    fn rgba_json_components_round_trip_and_strictness() {
        let c = Rgba8::new(10, 20, 30, 40);
        let json = c.to_json_components();
        assert_eq!(Rgba8::from_json_components(&json, "color.rgba").unwrap(), c);
        assert!(Rgba8::from_json_components(&JsonValue::object([("r", 1.into())]), "x").is_err());
        assert!(Rgba8::from_json_components(
            &JsonValue::object([
                ("r", 1.into()),
                ("g", 2.into()),
                ("b", 3.into()),
                ("a", 256.into())
            ]),
            "x"
        )
        .is_err());
        assert!(Rgba8::from_json_components(
            &JsonValue::object([
                ("r", 1.into()),
                ("g", 2.into()),
                ("b", 3.into()),
                ("a", 4.into()),
                ("x", 5.into())
            ]),
            "x"
        )
        .is_err());
        assert!(Rgba8::from_json_components(&JsonValue::Null, "x").is_err());
    }

    #[test]
    fn color_value_constructors_and_json_round_trip() {
        let cv = ColorValue::from_hex("#ff3366").unwrap();
        assert_eq!(cv.hex.as_deref(), Some("#FF3366"));
        assert_eq!(cv.rgba, Some(Rgba8::opaque(255, 51, 102)));
        assert_eq!(cv.palette_index, None);
        let json = cv.to_json();
        assert_eq!(json.get("hex").and_then(JsonValue::as_str), Some("#FF3366"));
        assert_eq!(ColorValue::from_json(&json).unwrap(), cv);

        let idx = ColorValue::from_palette_index(7);
        assert_eq!(idx.to_json().to_json_string(), r#"{"palette_index":7}"#);
        assert_eq!(ColorValue::from_json(&idx.to_json()).unwrap(), idx);

        let composed = ColorValue {
            hex: Some("#FF000080".into()),
            rgba: Some(Rgba8::new(255, 0, 0, 128)),
            palette_index: Some(3),
        };
        assert_eq!(ColorValue::from_json(&composed.to_json()).unwrap(), composed);
    }

    #[test]
    fn color_value_json_errors() {
        let empty = JsonValue::empty_object();
        assert_eq!(
            ColorValue::from_json(&empty).unwrap_err().code,
            ErrorCode::InvalidColor
        );

        let mismatch = JsonValue::object([
            ("hex", "#FF0000".into()),
            ("rgba", Rgba8::opaque(0, 255, 0).to_json_components()),
        ]);
        assert_eq!(
            ColorValue::from_json(&mismatch).unwrap_err().code,
            ErrorCode::ColorMismatch
        );

        let bad_hex = JsonValue::object([("hex", "#123".into())]);
        assert_eq!(
            ColorValue::from_json(&bad_hex).unwrap_err().code,
            ErrorCode::InvalidColor
        );

        let bad_index = JsonValue::object([("palette_index", 256i64.into())]);
        assert_eq!(
            ColorValue::from_json(&bad_index).unwrap_err().code,
            ErrorCode::InvalidPaletteIndex
        );

        let unknown = JsonValue::object([("hex", "#FFFFFF".into()), ("alpha", 1.into())]);
        assert_eq!(
            ColorValue::from_json(&unknown).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let not_object = JsonValue::String("#FFFFFF".into());
        assert!(ColorValue::from_json(&not_object).is_err());
    }

    #[test]
    fn hex_rgba_agreement_uses_exact_rgba() {
        let v = JsonValue::object([
            ("hex", "#01020304".into()),
            ("rgba", Rgba8::new(1, 2, 3, 4).to_json_components()),
        ]);
        let cv = ColorValue::from_json(&v).unwrap();
        assert_eq!(cv.rgba, Some(Rgba8::new(1, 2, 3, 4)));
    }
}
