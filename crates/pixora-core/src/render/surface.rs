//! RGBA8 straight-alpha pixel surface used by the CPU renderer.

use crate::color::Rgba8;
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// Row-major RGBA8 surface (straight alpha, sRGB-encoded values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

impl Surface {
    /// Creates a surface filled with `fill`.
    pub fn new(width: u32, height: u32, fill: Rgba8) -> Self {
        let len = usize::try_from(u64::from(width) * u64::from(height) * 4).unwrap_or(0);
        let mut bytes = Vec::with_capacity(len);
        let pixel = fill.to_array();
        for _ in 0..len / 4 {
            bytes.extend_from_slice(&pixel);
        }
        Self { width, height, bytes }
    }

    /// Creates a transparent surface.
    pub fn empty(width: u32, height: u32) -> Self {
        Self::new(width, height, Rgba8::TRANSPARENT)
    }

    /// Builds a surface from raw row-major RGBA8 bytes.
    pub fn from_bytes(width: u32, height: u32, bytes: Vec<u8>) -> CoreResult<Self> {
        let expected = u64::from(width) * u64::from(height) * 4;
        if bytes.len() as u64 != expected {
            return Err(CoreError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "Surface byte length mismatch: expected {expected} bytes for {width}x{height}, got {}",
                    bytes.len()
                ),
            )
            .with_details(JsonValue::object([
                ("expected", expected.into()),
                ("actual", (bytes.len() as u64).into()),
            ])));
        }
        Ok(Self { width, height, bytes })
    }

    /// Builds a surface from RGBA pixels.
    pub fn from_pixels(width: u32, height: u32, pixels: &[Rgba8]) -> CoreResult<Self> {
        let expected = u64::from(width) * u64::from(height);
        if pixels.len() as u64 != expected {
            return Err(CoreError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "Surface pixel count mismatch: expected {expected} pixels for {width}x{height}, got {}",
                    pixels.len()
                ),
            ));
        }
        let mut bytes = Vec::with_capacity(pixels.len() * 4);
        for pixel in pixels {
            bytes.extend_from_slice(&pixel.to_array());
        }
        Ok(Self { width, height, bytes })
    }

    /// Surface width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Surface height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Surface size as `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Raw row-major RGBA8 bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the surface and returns raw bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Reads a pixel (`None` outside bounds).
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<Rgba8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = ((y as usize) * (self.width as usize) + x as usize) * 4;
        let slice = self.bytes.get(offset..offset + 4)?;
        Some(Rgba8::new(slice[0], slice[1], slice[2], slice[3]))
    }

    /// Writes a pixel; returns `false` outside bounds.
    pub fn set_pixel(&mut self, x: u32, y: u32, color: Rgba8) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let offset = ((y as usize) * (self.width as usize) + x as usize) * 4;
        let Some(slice) = self.bytes.get_mut(offset..offset + 4) else {
            return false;
        };
        slice.copy_from_slice(&color.to_array());
        true
    }

    /// Fills the whole surface with `color`.
    pub fn fill(&mut self, color: Rgba8) {
        let pixel = color.to_array();
        for chunk in self.bytes.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&pixel);
        }
    }

    /// Copies a rectangular sub-surface (clipped to bounds). Returns `None` for empty intersection.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Option<Surface> {
        if x >= self.width || y >= self.height || width == 0 || height == 0 {
            return None;
        }
        let w = width.min(self.width - x);
        let h = height.min(self.height - y);
        let mut bytes = Vec::with_capacity(w as usize * h as usize * 4);
        for row in 0..h {
            let start = ((y + row) as usize * self.width as usize + x as usize) * 4;
            bytes.extend_from_slice(&self.bytes[start..start + w as usize * 4]);
        }
        Some(Surface {
            width: w,
            height: h,
            bytes,
        })
    }
}
