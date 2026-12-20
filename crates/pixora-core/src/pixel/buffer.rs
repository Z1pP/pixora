//! Immutable tiled pixel buffer with copy-on-write storage.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::color::{PixelFormat, PixelValue};
use crate::geometry::{IntRect, Rect};
use crate::util::{CoreError, CoreResult, JsonValue};

use super::tile::{TileArena, TileGeometry, TileKey, TileRef};

/// Immutable, sparse, tiled pixel storage.
///
/// A buffer owns one reference to each tile in its map; cloning the buffer
/// retains the tile references (copy-on-write), dropping it releases them.
/// Missing tiles read as the canonical empty value:
/// RGBA8 `(0,0,0,0)`, Indexed8 `empty_value` (transparent index), Gray8A `(0,0)`.
pub struct PixelBuffer {
    format: PixelFormat,
    width: u32,
    height: u32,
    empty_value: u8,
    tiles: BTreeMap<TileKey, TileRef>,
    arena: Arc<TileArena>,
}

impl Clone for PixelBuffer {
    fn clone(&self) -> Self {
        for tile_ref in self.tiles.values() {
            self.arena.retain(*tile_ref);
        }
        Self {
            format: self.format,
            width: self.width,
            height: self.height,
            empty_value: self.empty_value,
            tiles: self.tiles.clone(),
            arena: Arc::clone(&self.arena),
        }
    }
}

impl Drop for PixelBuffer {
    fn drop(&mut self) {
        for tile_ref in self.tiles.values() {
            self.arena.release(*tile_ref);
        }
    }
}

impl std::fmt::Debug for PixelBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PixelBuffer")
            .field("format", &self.format)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("empty_value", &self.empty_value)
            .field("tiles", &self.tiles.len())
            .finish()
    }
}

impl PartialEq for PixelBuffer {
    fn eq(&self, other: &Self) -> bool {
        self.format == other.format
            && self.width == other.width
            && self.height == other.height
            && self.empty_value == other.empty_value
            && self.to_raw() == other.to_raw()
    }
}

impl Eq for PixelBuffer {}

impl PixelBuffer {
    fn validate_dimensions(width: u32, height: u32) -> CoreResult<()> {
        if width == 0 || height == 0 {
            return Err(CoreError::invalid_argument(format!(
                "PixelBuffer dimensions must be positive, got {width}x{height}"
            ))
            .with_details(JsonValue::object([
                ("width", width.into()),
                ("height", height.into()),
            ])));
        }
        Ok(())
    }

    /// The empty value byte for a format (`transparent_index` for Indexed8, otherwise 0).
    pub const fn empty_value_for(format: PixelFormat, transparent_index: u8) -> u8 {
        match format {
            PixelFormat::Indexed8 => transparent_index,
            PixelFormat::Rgba8 | PixelFormat::Gray8a => 0,
        }
    }

    /// Creates a fully transparent buffer with no allocated tiles.
    ///
    /// `transparent_index` is only meaningful for [`PixelFormat::Indexed8`].
    pub fn empty(
        format: PixelFormat,
        width: u32,
        height: u32,
        transparent_index: u8,
        arena: Arc<TileArena>,
    ) -> CoreResult<Self> {
        Self::validate_dimensions(width, height)?;
        Ok(Self {
            format,
            width,
            height,
            empty_value: Self::empty_value_for(format, transparent_index),
            tiles: BTreeMap::new(),
            arena,
        })
    }

    /// Creates a buffer from row-major raw pixel bytes.
    ///
    /// Fully empty tiles are not stored. `transparent_index` is used only for
    /// [`PixelFormat::Indexed8`].
    pub fn from_raw(
        format: PixelFormat,
        width: u32,
        height: u32,
        transparent_index: u8,
        data: &[u8],
        arena: Arc<TileArena>,
    ) -> CoreResult<Self> {
        Self::validate_dimensions(width, height)?;
        let bpp = format.bytes_per_pixel() as usize;
        let expected = u64::from(width) * u64::from(height) * bpp as u64;
        if data.len() as u64 != expected {
            return Err(CoreError::invalid_argument(format!(
                "Raw buffer length mismatch: expected {expected} bytes for {width}x{height} {}, got {}",
                format.as_str(),
                data.len()
            ))
            .with_details(JsonValue::object([
                ("expected", expected.into()),
                ("actual", (data.len() as u64).into()),
                ("format", format.as_str().into()),
            ])));
        }
        Self::from_raw_unchecked(format, width, height, transparent_index, data, arena)
    }

    pub(crate) fn from_raw_unchecked(
        format: PixelFormat,
        width: u32,
        height: u32,
        transparent_index: u8,
        data: &[u8],
        arena: Arc<TileArena>,
    ) -> CoreResult<Self> {
        let bpp = format.bytes_per_pixel() as usize;
        let empty_byte = Self::empty_value_for(format, transparent_index);
        let mut tiles = BTreeMap::new();
        let tiles_x = TileGeometry::tiles_x(width);
        let tiles_y = TileGeometry::tiles_y(height);
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let key = TileKey { tx, ty };
                let (tw, th) = TileGeometry::tile_size_at(key, width, height);
                if tw == 0 || th == 0 {
                    continue;
                }
                let (ox, oy) = TileGeometry::tile_origin(key);
                let row_bytes = tw as usize * bpp;
                let mut tile_bytes = Vec::with_capacity(row_bytes * th as usize);
                for ly in 0..th {
                    let src_start = ((oy + ly) as usize * width as usize + ox as usize) * bpp;
                    tile_bytes.extend_from_slice(&data[src_start..src_start + row_bytes]);
                }
                let is_empty = match format {
                    PixelFormat::Indexed8 => tile_bytes.iter().all(|&b| b == empty_byte),
                    PixelFormat::Rgba8 | PixelFormat::Gray8a => tile_bytes.iter().all(|&b| b == 0),
                };
                if is_empty {
                    continue;
                }
                let tile_ref = arena.alloc_tile(format, tw as u16, th as u16, &tile_bytes)?;
                tiles.insert(key, tile_ref);
            }
        }
        Ok(Self {
            format,
            width,
            height,
            empty_value: empty_byte,
            tiles,
            arena,
        })
    }

    /// Pixel format.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Buffer width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Buffer height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Buffer size as `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Empty value byte (`transparent_index` for Indexed8, otherwise 0).
    pub fn empty_value(&self) -> u8 {
        self.empty_value
    }

    /// Shared tile arena.
    pub fn arena(&self) -> &Arc<TileArena> {
        &self.arena
    }

    /// Number of stored (non-empty) tiles.
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Returns `true` if no tiles are stored.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub(crate) fn from_tiles_unchecked(
        format: PixelFormat,
        width: u32,
        height: u32,
        empty_value: u8,
        tiles: BTreeMap<TileKey, TileRef>,
        arena: Arc<TileArena>,
    ) -> Self {
        Self {
            format,
            width,
            height,
            empty_value,
            tiles,
            arena,
        }
    }

    pub(crate) fn tiles_mut(&mut self) -> &mut BTreeMap<TileKey, TileRef> {
        &mut self.tiles
    }

    /// Bytes occupied by the stored (non-empty) tiles of this buffer.
    ///
    /// Shared tiles referenced by several buffers are counted once per buffer
    /// here; use arena or [`crate::pixel::ContentStore::unique_bytes`] for
    /// de-duplicated accounting.
    pub fn stored_bytes(&self) -> u64 {
        self.tiles
            .values()
            .filter_map(|tile_ref| self.arena.get(*tile_ref))
            .map(|tile| tile.byte_len() as u64)
            .sum()
    }

    /// Read-only access to the sparse tile map.
    pub fn tile_map(&self) -> &BTreeMap<TileKey, TileRef> {
        &self.tiles
    }

    /// Tile reference at `key`, if stored.
    pub fn tile_ref(&self, key: TileKey) -> Option<TileRef> {
        self.tiles.get(&key).copied()
    }

    /// The canonical empty pixel value of this buffer.
    pub fn empty_pixel(&self) -> PixelValue {
        PixelValue::empty(self.format, self.empty_value)
    }

    /// Reads pixel `(x, y)`; returns `None` outside `[0, width) × [0, height)`.
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<PixelValue> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let key = TileGeometry::tile_key(x, y);
        let Some(tile_ref) = self.tiles.get(&key).copied() else {
            return Some(self.empty_pixel());
        };
        let Some(tile) = self.arena.get(tile_ref) else {
            return Some(self.empty_pixel());
        };
        let (ox, oy) = TileGeometry::tile_origin(key);
        let tw = usize::from(tile.width());
        let bpp = self.format.bytes_per_pixel() as usize;
        let offset = ((y - oy) as usize * tw + (x - ox) as usize) * bpp;
        let bytes = tile.bytes();
        if offset + bpp > bytes.len() {
            return Some(self.empty_pixel());
        }
        PixelValue::from_bytes(self.format, &bytes[offset..offset + bpp])
    }

    /// Converts the entire buffer to row-major raw bytes (empty pixels included).
    pub fn to_raw(&self) -> Vec<u8> {
        let bpp = self.format.bytes_per_pixel() as usize;
        let len = self.width as usize * self.height as usize * bpp;
        let mut out = vec![0u8; len];
        if self.format == PixelFormat::Indexed8 && self.empty_value != 0 {
            out.fill(self.empty_value);
        }
        for (&key, &tile_ref) in &self.tiles {
            let Some(tile) = self.arena.get(tile_ref) else {
                continue;
            };
            let tw = tile.width() as usize;
            let th = tile.height() as usize;
            let (ox, oy) = TileGeometry::tile_origin(key);
            let row_bytes = tw * bpp;
            let src = tile.bytes();
            if src.len() < row_bytes * th {
                continue;
            }
            for ly in 0..th {
                let dst_start = ((oy as usize + ly) * self.width as usize + ox as usize) * bpp;
                let dst_end = dst_start + row_bytes;
                if dst_end > out.len() {
                    break;
                }
                out[dst_start..dst_end].copy_from_slice(&src[ly * row_bytes..(ly + 1) * row_bytes]);
            }
        }
        out
    }

    /// Returns a read-only view over the buffer.
    pub fn view(&self) -> PixelView<'_> {
        PixelView { buffer: self }
    }

    /// Creates a new buffer whose local `(0, 0)` corresponds to old local
    /// coordinate `(new_origin_x, new_origin_y)`.
    ///
    /// Content outside the overlapping area is clipped; new areas are empty.
    /// The new buffer shares the same arena and empty value.
    pub fn expanded(
        &self,
        new_origin_x: i64,
        new_origin_y: i64,
        new_width: u32,
        new_height: u32,
    ) -> CoreResult<PixelBuffer> {
        Self::validate_dimensions(new_width, new_height)?;
        let bpp = self.format.bytes_per_pixel() as usize;
        let new_len = new_width as usize * new_height as usize * bpp;
        let mut out = vec![0u8; new_len];
        if self.format == PixelFormat::Indexed8 && self.empty_value != 0 {
            out.fill(self.empty_value);
        }
        let old = self.to_raw();
        let old_w = i64::from(self.width);
        let old_h = i64::from(self.height);
        let new_x1 = new_origin_x + i64::from(new_width);
        let new_y1 = new_origin_y + i64::from(new_height);
        let ix0 = 0i64.max(new_origin_x);
        let iy0 = 0i64.max(new_origin_y);
        let ix1 = old_w.min(new_x1);
        let iy1 = old_h.min(new_y1);
        if ix0 < ix1 && iy0 < iy1 {
            let copy_w = (ix1 - ix0) as usize;
            let row_bytes = copy_w * bpp;
            for y in iy0..iy1 {
                let dst_x = (ix0 - new_origin_x) as usize;
                let dst_y = (y - new_origin_y) as usize;
                let src_start = (y as usize * self.width as usize + ix0 as usize) * bpp;
                let dst_start = (dst_y * new_width as usize + dst_x) * bpp;
                out[dst_start..dst_start + row_bytes].copy_from_slice(&old[src_start..src_start + row_bytes]);
            }
        }
        Self::from_raw_unchecked(
            self.format,
            new_width,
            new_height,
            self.empty_value,
            &out,
            Arc::clone(&self.arena),
        )
    }

    /// Trims fully empty outer rows/columns.
    ///
    /// Returns the trimmed buffer and the offset `(dx, dy)` of its local origin
    /// in the original buffer coordinates. A fully empty buffer trims to a
    /// single empty pixel with offset `(0, 0)`.
    pub fn trimmed(&self) -> CoreResult<TrimResult> {
        if self.is_empty() {
            return Ok(TrimResult {
                buffer: PixelBuffer::empty(self.format, 1, 1, self.empty_value, Arc::clone(&self.arena))?,
                dx: 0,
                dy: 0,
            });
        }
        let bpp = self.format.bytes_per_pixel() as usize;
        let mut min_x = self.width;
        let mut min_y = self.height;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut any = false;
        for (&key, &tile_ref) in &self.tiles {
            let Some(tile) = self.arena.get(tile_ref) else {
                continue;
            };
            let tw = u32::from(tile.width());
            let th = u32::from(tile.height());
            let (ox, oy) = TileGeometry::tile_origin(key);
            let bytes = tile.bytes();
            for ly in 0..th {
                for lx in 0..tw {
                    let start = ((ly * tw + lx) as usize) * bpp;
                    let Some(pixel) = bytes.get(start..start + bpp) else {
                        continue;
                    };
                    let empty = match self.format {
                        PixelFormat::Indexed8 => pixel.iter().all(|&b| b == self.empty_value),
                        PixelFormat::Rgba8 | PixelFormat::Gray8a => pixel.iter().all(|&b| b == 0),
                    };
                    if !empty {
                        any = true;
                        let x = ox + lx;
                        let y = oy + ly;
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
            }
        }
        if !any {
            return Ok(TrimResult {
                buffer: PixelBuffer::empty(self.format, 1, 1, self.empty_value, Arc::clone(&self.arena))?,
                dx: 0,
                dy: 0,
            });
        }
        let width = max_x - min_x + 1;
        let height = max_y - min_y + 1;
        let buffer = self.expanded(i64::from(min_x), i64::from(min_y), width, height)?;
        Ok(TrimResult {
            buffer,
            dx: i64::from(min_x),
            dy: i64::from(min_y),
        })
    }
}

/// Result of [`PixelBuffer::trimmed`].
#[derive(Debug)]
pub struct TrimResult {
    /// Trimmed buffer (or a 1×1 empty buffer when the source was empty).
    pub buffer: PixelBuffer,
    /// X offset of the trimmed buffer's origin in source coordinates.
    pub dx: i64,
    /// Y offset of the trimmed buffer's origin in source coordinates.
    pub dy: i64,
}

/// Read-only view over a [`PixelBuffer`] (or a region of it).
#[derive(Clone, Copy)]
pub struct PixelView<'a> {
    buffer: &'a PixelBuffer,
}

impl<'a> PixelView<'a> {
    /// Wrapped buffer.
    pub fn buffer(&self) -> &'a PixelBuffer {
        self.buffer
    }

    /// Pixel format.
    pub fn format(&self) -> PixelFormat {
        self.buffer.format
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.buffer.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.buffer.height
    }

    /// Buffer size as `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.buffer.width, self.buffer.height)
    }

    /// Reads a pixel; `None` outside the buffer.
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<PixelValue> {
        self.buffer.get_pixel(x, y)
    }

    /// Reads pixels `[x0, x1)` on row `y`, clipped to the buffer width.
    pub fn read_span(&self, y: u32, x0: u32, x1: u32) -> Vec<PixelValue> {
        if y >= self.buffer.height || x0 >= x1 || x0 >= self.buffer.width {
            return Vec::new();
        }
        let end = x1.min(self.buffer.width);
        (x0..end)
            .map(|x| {
                self.buffer
                    .get_pixel(x, y)
                    .unwrap_or_else(|| self.buffer.empty_pixel())
            })
            .collect()
    }

    /// Copies the intersection of `rect` with the buffer into tightly packed raw bytes.
    ///
    /// Returns an empty vector when the intersection is empty.
    pub fn copy_region(&self, rect: IntRect) -> Vec<u8> {
        let bpp = self.buffer.format.bytes_per_pixel() as usize;
        let bounds = IntRect::new(0, 0, i64::from(self.buffer.width), i64::from(self.buffer.height));
        let Some(clipped) = bounds.and_then(|b| b.intersection(&rect)) else {
            return Vec::new();
        };
        let raw = self.buffer.to_raw();
        let mut out = Vec::with_capacity((clipped.width() as usize) * (clipped.height() as usize) * bpp);
        for y in clipped.y0..clipped.y1 {
            let start = (y as usize * self.buffer.width as usize + clipped.x0 as usize) * bpp;
            let len = clipped.width() as usize * bpp;
            out.extend_from_slice(&raw[start..start + len]);
        }
        out
    }

    /// Copies the intersection of an API [`Rect`] with the buffer into raw bytes.
    ///
    /// Empty rectangles and rectangles outside the buffer return an empty vector.
    pub fn copy_region_rect(&self, rect: Rect) -> Vec<u8> {
        match rect.to_int_rect() {
            Some(int_rect) => self.copy_region(int_rect),
            None => Vec::new(),
        }
    }

    /// Whole buffer as row-major raw bytes.
    pub fn to_raw(&self) -> Vec<u8> {
        self.buffer.to_raw()
    }
}

impl std::fmt::Debug for PixelView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PixelView")
            .field("format", &self.buffer.format)
            .field("width", &self.buffer.width)
            .field("height", &self.buffer.height)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgba8;
    use crate::util::ErrorCode;

    fn arena() -> Arc<TileArena> {
        Arc::new(TileArena::new())
    }

    fn rgba_buffer(width: u32, height: u32) -> PixelBuffer {
        PixelBuffer::empty(PixelFormat::Rgba8, width, height, 0, arena()).unwrap()
    }

    #[test]
    fn empty_buffer_has_no_tiles_and_reads_empty_pixels() {
        let arena = arena();
        let buf = PixelBuffer::empty(PixelFormat::Rgba8, 4, 3, 0, Arc::clone(&arena)).unwrap();
        assert_eq!(buf.width(), 4);
        assert_eq!(buf.height(), 3);
        assert_eq!(buf.tile_count(), 0);
        assert!(buf.is_empty());
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
        assert_eq!(buf.get_pixel(0, 0), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));
        assert_eq!(buf.get_pixel(3, 2), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));
        assert_eq!(buf.get_pixel(4, 0), None);
        assert_eq!(buf.get_pixel(0, 3), None);
        assert_eq!(buf.to_raw(), vec![0u8; 4 * 3 * 4]);
        assert!(PixelBuffer::empty(PixelFormat::Rgba8, 0, 5, 0, arena.clone()).is_err());
        assert!(PixelBuffer::empty(PixelFormat::Rgba8, 5, 0, 0, arena).is_err());
    }

    #[test]
    fn indexed_empty_value_is_used_for_missing_tiles_and_raw() {
        let arena = arena();
        let buf = PixelBuffer::empty(PixelFormat::Indexed8, 3, 2, 9, arena.clone()).unwrap();
        assert_eq!(buf.empty_value(), 9);
        assert_eq!(buf.get_pixel(1, 1), Some(PixelValue::Indexed(9)));
        assert_eq!(buf.to_raw(), vec![9u8; 6]);
        assert_eq!(buf.tile_count(), 0);

        // RGBA and grayscale ignore transparent_index and store 0.
        let rgba = PixelBuffer::empty(PixelFormat::Rgba8, 1, 1, 9, arena.clone()).unwrap();
        assert_eq!(rgba.empty_value(), 0);
        let gray = PixelBuffer::empty(PixelFormat::Gray8a, 1, 1, 9, arena.clone()).unwrap();
        assert_eq!(gray.empty_value(), 0);
        assert_eq!(gray.get_pixel(0, 0), Some(PixelValue::GrayA(0, 0)));
    }

    #[test]
    fn from_raw_round_trip_and_sparse_tiles() {
        let arena = arena();
        let (w, h) = (70u32, 66u32);
        let mut raw = vec![0u8; w as usize * h as usize * 4];
        // Set one pixel in each corner tile region and one in the interior.
        let mut set = |x: u32, y: u32, c: [u8; 4]| {
            let off = (y as usize * w as usize + x as usize) * 4;
            raw[off..off + 4].copy_from_slice(&c);
        };
        set(0, 0, [1, 2, 3, 255]);
        set(63, 63, [4, 5, 6, 255]);
        set(64, 0, [7, 8, 9, 255]);
        set(0, 64, [10, 11, 12, 255]);
        set(69, 65, [13, 14, 15, 255]);
        let buf = PixelBuffer::from_raw(PixelFormat::Rgba8, w, h, 0, &raw, Arc::clone(&arena)).unwrap();
        // 2×2 tiles => all 4 edge tiles are non-empty.
        assert_eq!(buf.tile_count(), 4);
        assert_eq!(buf.to_raw(), raw);
        assert_eq!(
            buf.get_pixel(63, 63),
            Some(PixelValue::Rgba(Rgba8::new(4, 5, 6, 255)))
        );
        assert_eq!(
            buf.get_pixel(64, 0),
            Some(PixelValue::Rgba(Rgba8::new(7, 8, 9, 255)))
        );
        assert_eq!(
            buf.get_pixel(69, 65),
            Some(PixelValue::Rgba(Rgba8::new(13, 14, 15, 255)))
        );
        assert_eq!(buf.get_pixel(20, 20), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));

        // Empty interior tiles are not stored.
        let empty =
            PixelBuffer::from_raw(PixelFormat::Rgba8, 130, 130, 0, &vec![0u8; 130 * 130 * 4], arena).unwrap();
        assert_eq!(empty.tile_count(), 0);
    }

    #[test]
    fn from_raw_validates_length() {
        let arena = arena();
        let err = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &[0u8; 15], arena.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let err =
            PixelBuffer::from_raw(PixelFormat::Indexed8, 1, 1, 0, &[0u8; 2], arena.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let ok = PixelBuffer::from_raw(PixelFormat::Indexed8, 2, 1, 5, &[5, 5], arena).unwrap();
        assert!(ok.is_empty(), "all-transparent indexed buffer must stay sparse");
    }

    #[test]
    fn clone_retains_and_drop_releases_tiles() {
        let arena = arena();
        let raw = {
            let mut raw = vec![0u8; 16 * 16 * 4];
            raw[0..4].copy_from_slice(&[9, 8, 7, 255]);
            raw
        };
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 16, 16, 0, &raw, Arc::clone(&arena)).unwrap();
        assert_eq!(arena.live_tiles(), 1);
        let clone = base.clone();
        assert_eq!(arena.live_tiles(), 1);
        assert_eq!(arena.stats().retains, 1);
        assert_eq!(clone.to_raw(), raw);
        drop(base);
        assert_eq!(arena.live_tiles(), 1);
        assert_eq!(arena.stats().releases, 1);
        assert_eq!(
            clone.get_pixel(0, 0).unwrap().to_rgba(None),
            Rgba8::new(9, 8, 7, 255)
        );
        drop(clone);
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
        assert_eq!(arena.stats().releases, 2);
        // Buffer bytes were recycled into the pool.
        assert_eq!(arena.stats().pool_buffers, 1);
    }

    #[test]
    fn equality_is_pixel_based() {
        let arena = arena();
        let raw = [1u8, 2, 3, 255, 0, 0, 0, 0];
        let a = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 1, 0, &raw, arena.clone()).unwrap();
        let b = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 1, 0, &raw, arena.clone()).unwrap();
        assert_eq!(a, b);
        let c = PixelBuffer::from_raw(
            PixelFormat::Rgba8,
            2,
            1,
            0,
            &[1, 2, 3, 255, 0, 0, 0, 1],
            arena.clone(),
        )
        .unwrap();
        assert_ne!(a, c);
        let d = PixelBuffer::from_raw(PixelFormat::Indexed8, 2, 1, 0, &[0, 0], arena).unwrap();
        assert_ne!(a, d);
    }

    #[test]
    fn expanded_places_old_content_at_requested_origin() {
        let raw = [
            10u8, 11, 12, 255, 20, 21, 22, 255, 30, 31, 32, 255, 40, 41, 42, 255,
        ];
        let buf = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &raw, arena()).unwrap();

        // Expand with origin (-1, -2): old (0,0) lands at new (1,2).
        let big = buf.expanded(-1, -2, 5, 4).unwrap();
        assert_eq!((big.width(), big.height()), (5, 4));
        for y in 0..2u32 {
            for x in 0..2u32 {
                let old = buf.get_pixel(x, y).unwrap();
                let new = big.get_pixel(x + 1, y + 2).unwrap();
                assert_eq!(old, new, "pixel ({x},{y})");
            }
        }
        assert_eq!(big.get_pixel(0, 0), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));
        assert_eq!(big.get_pixel(3, 3), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));

        // Crop via positive origin: new (0,0) corresponds to old (1,1).
        let crop = buf.expanded(1, 1, 1, 1).unwrap();
        assert_eq!(
            crop.get_pixel(0, 0),
            Some(PixelValue::Rgba(Rgba8::new(40, 41, 42, 255)))
        );
        // Completely disjoint rect yields an empty buffer of requested size.
        let far = buf.expanded(100, 100, 3, 2).unwrap();
        assert!(far.is_empty());
        assert!(buf.expanded(0, 0, 0, 1).is_err());
    }

    #[test]
    fn trimmed_returns_bounding_box_and_offset() {
        let arena = arena();
        let (w, h) = (70u32, 10u32);
        let mut raw = vec![0u8; w as usize * h as usize * 4];
        let set = |raw: &mut Vec<u8>, x: u32, y: u32, c: [u8; 4]| {
            let off = (y as usize * w as usize + x as usize) * 4;
            raw[off..off + 4].copy_from_slice(&c);
        };
        set(&mut raw, 64, 3, [1, 2, 3, 255]);
        set(&mut raw, 67, 6, [4, 5, 6, 255]);
        let buf = PixelBuffer::from_raw(PixelFormat::Rgba8, w, h, 0, &raw, Arc::clone(&arena)).unwrap();
        let trimmed = buf.trimmed().unwrap();
        assert_eq!((trimmed.dx, trimmed.dy), (64, 3));
        assert_eq!((trimmed.buffer.width(), trimmed.buffer.height()), (4, 4));
        assert_eq!(
            trimmed.buffer.get_pixel(0, 0),
            Some(PixelValue::Rgba(Rgba8::new(1, 2, 3, 255)))
        );
        assert_eq!(
            trimmed.buffer.get_pixel(3, 3),
            Some(PixelValue::Rgba(Rgba8::new(4, 5, 6, 255)))
        );
        assert_eq!(
            trimmed.buffer.get_pixel(1, 1),
            Some(PixelValue::Rgba(Rgba8::TRANSPARENT))
        );

        let empty = rgba_buffer(5, 5);
        let trimmed = empty.trimmed().unwrap();
        assert_eq!((trimmed.dx, trimmed.dy), (0, 0));
        assert_eq!((trimmed.buffer.width(), trimmed.buffer.height()), (1, 1));
        assert!(trimmed.buffer.is_empty());
    }

    #[test]
    fn trimmed_works_for_indexed_and_gray() {
        let arena = arena();
        let raw: Vec<u8> = vec![9, 9, 9, 9, 9, 9, 9, 9, 9]; // 3x3 all transparent index 9
        let empty = PixelBuffer::from_raw(PixelFormat::Indexed8, 3, 3, 9, &raw, arena.clone()).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.trimmed().unwrap().buffer.width(), 1);

        let mut raw = raw;
        raw[4] = 2; // center pixel (1,1) non-empty
        let buf = PixelBuffer::from_raw(PixelFormat::Indexed8, 3, 3, 9, &raw, arena.clone()).unwrap();
        let trimmed = buf.trimmed().unwrap();
        assert_eq!((trimmed.dx, trimmed.dy), (1, 1));
        assert_eq!((trimmed.buffer.width(), trimmed.buffer.height()), (1, 1));
        assert_eq!(trimmed.buffer.get_pixel(0, 0), Some(PixelValue::Indexed(2)));

        let gray_raw = [0u8, 0, 0, 0, 0, 0, 0, 0, 128, 255, 0, 0, 0, 0, 0, 0, 0, 0];
        let gray = PixelBuffer::from_raw(PixelFormat::Gray8a, 3, 3, 0, &gray_raw, arena).unwrap();
        let trimmed = gray.trimmed().unwrap();
        assert_eq!((trimmed.dx, trimmed.dy), (1, 1));
        assert_eq!(trimmed.buffer.get_pixel(0, 0), Some(PixelValue::GrayA(128, 255)));
    }

    #[test]
    fn pixel_view_reads_and_copies_regions() {
        let raw = [1u8, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        let buf = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &raw, arena()).unwrap();
        let view = buf.view();
        assert_eq!(view.width(), 2);
        assert_eq!(view.height(), 2);
        assert_eq!(view.buffer().width(), 2);
        assert_eq!(
            view.get_pixel(1, 1).unwrap().to_rgba(None),
            Rgba8::new(10, 11, 12, 255)
        );
        assert_eq!(view.read_span(0, 0, 2).len(), 2);
        assert_eq!(view.read_span(0, 1, 99).len(), 1);
        assert!(view.read_span(2, 0, 2).is_empty());
        assert!(view.read_span(0, 5, 2).is_empty());
        assert_eq!(view.to_raw(), raw);

        let region = IntRect::new(1, 1, 5, 5).unwrap(); // clipped to 1..2 x 1..2
        assert_eq!(view.copy_region(region), vec![10, 11, 12, 255]);
        assert!(view.copy_region(IntRect::new(5, 5, 6, 6).unwrap()).is_empty());
        let whole = IntRect::new(0, 0, 2, 2).unwrap();
        assert_eq!(view.copy_region(whole), raw);
        let _ = view.format();
    }
}
