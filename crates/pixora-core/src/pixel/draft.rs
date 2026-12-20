//! Copy-on-write pixel editing draft, tile deltas and dirty regions.
//!
//! [`PixelDraft`] borrows an immutable [`PixelBuffer`]. Writes are applied to
//! private per-tile copies; the base buffer is never mutated. Finishing the
//! draft freezes changed tiles into the draft's arena, retains unchanged base
//! tiles and emits a [`TileDeltaSet`] that can be applied to or reverted from
//! the immutable buffers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::color::{PixelFormat, PixelValue};
use crate::geometry::{BitMask, IntRect, Rect, Region};
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use super::buffer::PixelBuffer;
use super::tile::{Tile, TileArena, TileGeometry, TileKey, TileRef};

struct WorkingTile {
    original: Option<TileRef>,
    width: u16,
    height: u16,
    bytes: Vec<u8>,
}

/// One entry of a [`TileDeltaSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileDelta {
    /// Tile coordinate.
    pub tile_key: TileKey,
    /// Tile reference in the base buffer (`None` when the tile was absent).
    pub old_ref: Option<TileRef>,
    /// Tile reference in the updated buffer (`None` when the tile became empty and was removed).
    pub new_ref: Option<TileRef>,
}

/// Difference between the base buffer and the buffer produced by a draft.
///
/// Deltas are sorted by tile key (column-major: `ty`, then `tx` via `TileKey`'s
/// derived ordering). The descriptor supports O(changed tiles) apply/revert
/// for same-sized buffers; it is the P1 foundation for history in P2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileDeltaSet {
    /// Pixel format of both buffers.
    pub format: PixelFormat,
    /// Base buffer width.
    pub old_width: u32,
    /// Base buffer height.
    pub old_height: u32,
    /// Updated buffer width.
    pub new_width: u32,
    /// Updated buffer height.
    pub new_height: u32,
    /// Tile replacements, sorted by [`TileKey`].
    pub deltas: Vec<TileDelta>,
}

impl TileDeltaSet {
    /// Number of changed tiles.
    pub fn len(&self) -> usize {
        self.deltas.len()
    }

    /// Returns `true` when no tile changed.
    pub fn is_empty(&self) -> bool {
        self.deltas.is_empty()
    }

    /// Delta for a specific tile, if it changed.
    pub fn delta_for(&self, key: TileKey) -> Option<&TileDelta> {
        self.deltas
            .binary_search_by_key(&key, |delta| delta.tile_key)
            .ok()
            .map(|index| &self.deltas[index])
    }

    /// Builds a descriptor of tile-reference differences between two buffers.
    ///
    /// Both buffers must have the same format and arena; sizes may differ (such
    /// a delta can be stored for diagnostics/serialization, but [`Self::apply`]
    /// and [`Self::revert`] require unchanged dimensions).
    pub fn between(base: &PixelBuffer, new: &PixelBuffer) -> CoreResult<Self> {
        if base.format() != new.format() {
            return Err(CoreError::invalid_argument(format!(
                "Cannot build TileDeltaSet between {} and {} buffers",
                base.format().as_str(),
                new.format().as_str()
            )));
        }
        if !Arc::ptr_eq(base.arena(), new.arena()) {
            return Err(CoreError::invalid_argument(
                "Cannot build TileDeltaSet between buffers from different tile arenas",
            ));
        }
        let mut keys: BTreeSet<TileKey> = BTreeSet::new();
        keys.extend(base.tile_map().keys().copied());
        keys.extend(new.tile_map().keys().copied());
        let mut deltas = Vec::new();
        for tile_key in keys {
            let old_ref = base.tile_ref(tile_key);
            let new_ref = new.tile_ref(tile_key);
            if old_ref == new_ref {
                continue;
            }
            deltas.push(TileDelta {
                tile_key,
                old_ref,
                new_ref,
            });
        }
        Ok(Self {
            format: base.format(),
            old_width: base.width(),
            old_height: base.height(),
            new_width: new.width(),
            new_height: new.height(),
            deltas,
        })
    }

    fn validate_same_size(
        &self,
        base: &PixelBuffer,
        width: u32,
        height: u32,
        is_old: bool,
    ) -> CoreResult<()> {
        if base.format() != self.format || base.width() != width || base.height() != height {
            return Err(CoreError::invalid_argument(format!(
                "TileDeltaSet does not match the supplied buffer ({} {}x{}, expected {} {}x{})",
                base.format().as_str(),
                base.width(),
                base.height(),
                self.format.as_str(),
                width,
                height
            ))
            .with_details(JsonValue::object([
                ("expectedFormat", self.format.as_str().into()),
                ("actualFormat", base.format().as_str().into()),
                ("expectedWidth", width.into()),
                ("expectedHeight", height.into()),
                ("actualWidth", base.width().into()),
                ("actualHeight", base.height().into()),
                ("side", if is_old { "base" } else { "updated" }.into()),
            ])));
        }
        if self.old_width != self.new_width || self.old_height != self.new_height {
            return Err(CoreError::new(
                ErrorCode::UnsupportedOperation,
                "TileDeltaSet apply/revert requires buffers with unchanged dimensions",
            )
            .with_details(JsonValue::object([
                ("oldWidth", self.old_width.into()),
                ("oldHeight", self.old_height.into()),
                ("newWidth", self.new_width.into()),
                ("newHeight", self.new_height.into()),
            ])));
        }
        Ok(())
    }

    fn mismatch(key: TileKey, expected: Option<TileRef>, actual: Option<TileRef>) -> CoreError {
        let mut details = JsonValue::object([
            ("tx", key.tx.into()),
            ("ty", key.ty.into()),
            ("expected", expected.map_or(JsonValue::Null, |r| r.index().into())),
            ("actual", actual.map_or(JsonValue::Null, |r| r.index().into())),
        ]);
        details.insert(
            "expectedGeneration",
            expected.map_or(JsonValue::Null, |r| r.generation().into()),
        );
        details.insert(
            "actualGeneration",
            actual.map_or(JsonValue::Null, |r| r.generation().into()),
        );
        CoreError::new(
            ErrorCode::Conflict,
            "TileDeltaSet does not match the supplied buffer contents",
        )
        .with_details(details)
    }

    /// Applies this delta set to `base`, returning the updated buffer.
    ///
    /// The result retains the new tile references; `base` is not modified.
    /// Returns `CONFLICT` when `base` does not contain the expected old refs
    /// or `INVALID_ARGUMENT` when format/dimensions do not match.
    pub fn apply(&self, base: &PixelBuffer) -> CoreResult<PixelBuffer> {
        self.validate_same_size(base, self.old_width, self.old_height, true)?;
        let mut result = base.clone();
        let arena = Arc::clone(base.arena());
        for delta in &self.deltas {
            if !TileGeometry::key_in_bounds(delta.tile_key, self.new_width, self.new_height) {
                return Err(CoreError::invalid_argument(format!(
                    "TileDeltaSet references an out-of-bounds tile ({}, {})",
                    delta.tile_key.tx, delta.tile_key.ty
                )));
            }
            let current = result.tile_map().get(&delta.tile_key).copied();
            if current != delta.old_ref {
                return Err(Self::mismatch(delta.tile_key, delta.old_ref, current));
            }
            if delta.old_ref.is_some() {
                if let Some(removed) = result.tiles_mut().remove(&delta.tile_key) {
                    arena.release(removed);
                }
            }
            if let Some(new_ref) = delta.new_ref {
                if !arena.retain(new_ref) {
                    return Err(CoreError::new(
                        ErrorCode::CorruptState,
                        "TileDeltaSet references a stale new tile",
                    )
                    .with_details(JsonValue::object([
                        ("tx", delta.tile_key.tx.into()),
                        ("ty", delta.tile_key.ty.into()),
                        ("index", new_ref.index().into()),
                    ])));
                }
                result.tiles_mut().insert(delta.tile_key, new_ref);
            }
        }
        Ok(result)
    }

    /// Reverts this delta set from `updated`, returning the base buffer.
    ///
    /// The result retains the old tile references; `updated` is not modified.
    pub fn revert(&self, updated: &PixelBuffer) -> CoreResult<PixelBuffer> {
        self.validate_same_size(updated, self.new_width, self.new_height, false)?;
        let mut result = updated.clone();
        let arena = Arc::clone(updated.arena());
        for delta in &self.deltas {
            if !TileGeometry::key_in_bounds(delta.tile_key, self.old_width, self.old_height) {
                return Err(CoreError::invalid_argument(format!(
                    "TileDeltaSet references an out-of-bounds tile ({}, {})",
                    delta.tile_key.tx, delta.tile_key.ty
                )));
            }
            let current = result.tile_map().get(&delta.tile_key).copied();
            if current != delta.new_ref {
                return Err(Self::mismatch(delta.tile_key, delta.new_ref, current));
            }
            if delta.new_ref.is_some() {
                if let Some(removed) = result.tiles_mut().remove(&delta.tile_key) {
                    arena.release(removed);
                }
            }
            if let Some(old_ref) = delta.old_ref {
                if !arena.retain(old_ref) {
                    return Err(CoreError::new(
                        ErrorCode::CorruptState,
                        "TileDeltaSet references a stale old tile",
                    )
                    .with_details(JsonValue::object([
                        ("tx", delta.tile_key.tx.into()),
                        ("ty", delta.tile_key.ty.into()),
                        ("index", old_ref.index().into()),
                    ])));
                }
                result.tiles_mut().insert(delta.tile_key, old_ref);
            }
        }
        Ok(result)
    }
}

/// Result of [`PixelDraft::finish`].
#[derive(Debug)]
pub struct DraftResult {
    /// New immutable buffer.
    pub buffer: PixelBuffer,
    /// Tile replacements between the base and `buffer`.
    pub delta: TileDeltaSet,
    /// Dirty region in buffer-local pixel coordinates.
    pub dirty: Region,
    /// `true` when the resulting buffer is pixel-identical to the base.
    pub no_op: bool,
}

impl DraftResult {
    /// Translates the dirty region into canvas coordinates for a cel placed at
    /// `(cel_x, cel_y)`. Returns `None` on coordinate overflow.
    pub fn dirty_in_canvas(&self, cel_x: i32, cel_y: i32) -> Option<Region> {
        self.dirty.translate(i64::from(cel_x), i64::from(cel_y))
    }
}

/// Copy-on-write editable draft over an immutable [`PixelBuffer`].
///
/// Tiles are copied at most once on their first write access; subsequent writes
/// reuse the draft's private tile buffer. Finishing freezes touched tiles into
/// new [`TileRef`]s and builds a fresh buffer that shares all untouched tiles
/// with the base.
pub struct PixelDraft<'a> {
    base: &'a PixelBuffer,
    arena: Arc<TileArena>,
    working: BTreeMap<TileKey, WorkingTile>,
    cow_copies: u64,
}

impl<'a> PixelDraft<'a> {
    /// Starts a draft over `base`. No tiles are copied until they are written.
    pub fn new(base: &'a PixelBuffer) -> Self {
        Self {
            base,
            arena: Arc::clone(base.arena()),
            working: BTreeMap::new(),
            cow_copies: 0,
        }
    }

    /// Base buffer being edited.
    pub fn base(&self) -> &'a PixelBuffer {
        self.base
    }

    /// Pixel format of the draft.
    pub fn format(&self) -> PixelFormat {
        self.base.format()
    }

    /// Buffer width in pixels.
    pub fn width(&self) -> u32 {
        self.base.width()
    }

    /// Buffer height in pixels.
    pub fn height(&self) -> u32 {
        self.base.height()
    }

    /// Buffer size as `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.base.width(), self.base.height())
    }

    /// Number of non-empty base tiles copied into the draft so far.
    ///
    /// Each existing base tile is copied at most once, regardless of how many
    /// write operations touch it. Newly created tiles on empty cells do not
    /// increment this counter.
    pub fn cow_copies(&self) -> u64 {
        self.cow_copies
    }

    /// Number of tiles currently materialized in the draft.
    pub fn working_tile_count(&self) -> usize {
        self.working.len()
    }

    fn out_of_bounds(&self, message: impl Into<String>, x: i64, y: i64) -> CoreError {
        CoreError::new(ErrorCode::OutOfBounds, message).with_details(JsonValue::object([
            ("x", x.into()),
            ("y", y.into()),
            ("width", self.base.width().into()),
            ("height", self.base.height().into()),
        ]))
    }

    fn validate_value(&self, value: PixelValue) -> CoreResult<()> {
        let expected = self.base.format();
        let actual = value.format();
        if actual != expected {
            return Err(CoreError::invalid_argument(format!(
                "Pixel value format {} does not match draft format {}",
                actual.as_str(),
                expected.as_str()
            ))
            .with_details(JsonValue::object([
                ("expectedFormat", expected.as_str().into()),
                ("actualFormat", actual.as_str().into()),
            ])));
        }
        Ok(())
    }

    fn ensure_working(&mut self, key: TileKey) -> CoreResult<()> {
        if self.working.contains_key(&key) {
            return Ok(());
        }
        if !TileGeometry::key_in_bounds(key, self.base.width(), self.base.height()) {
            return Err(self.out_of_bounds(
                format!("Tile ({}, {}) is outside the draft bounds", key.tx, key.ty),
                i64::from(key.tx) * i64::from(TileGeometry::TILE_SIZE),
                i64::from(key.ty) * i64::from(TileGeometry::TILE_SIZE),
            ));
        }
        let format = self.base.format();
        let bpp = format.bytes_per_pixel() as usize;
        let (tw, th) = TileGeometry::tile_size_at(key, self.base.width(), self.base.height());
        let expected_len = tw as usize * th as usize * bpp;
        let original = self.base.tile_ref(key);
        let bytes = if let Some(tile_ref) = original {
            let tile = self.arena.get(tile_ref).ok_or_else(|| {
                CoreError::new(ErrorCode::CorruptState, "Base buffer references a stale tile").with_details(
                    JsonValue::object([
                        ("tx", key.tx.into()),
                        ("ty", key.ty.into()),
                        ("index", tile_ref.index().into()),
                    ]),
                )
            })?;
            let bytes = tile.bytes().to_vec();
            if bytes.len() != expected_len {
                return Err(CoreError::new(
                    ErrorCode::CorruptState,
                    format!(
                        "Base tile ({}, {}) has {} bytes, expected {expected_len}",
                        key.tx,
                        key.ty,
                        bytes.len()
                    ),
                ));
            }
            self.cow_copies += 1;
            bytes
        } else {
            let mut out = vec![0u8; expected_len];
            if format == PixelFormat::Indexed8 {
                out.fill(self.base.empty_value());
            }
            out
        };
        self.working.insert(
            key,
            WorkingTile {
                original,
                width: tw as u16,
                height: th as u16,
                bytes,
            },
        );
        Ok(())
    }

    fn work(&self, key: TileKey) -> Option<&WorkingTile> {
        self.working.get(&key)
    }

    fn work_mut(&mut self, key: TileKey) -> Option<&mut WorkingTile> {
        self.working.get_mut(&key)
    }

    /// Returns mutable access to the private copy of tile `(tx, ty)`.
    ///
    /// The first access copies an existing base tile (CoW) or creates a fresh
    /// empty tile. Repeated accesses never copy the tile again.
    pub fn writable_tile(&mut self, tx: u32, ty: u32) -> CoreResult<WritableTile<'_>> {
        let key = TileKey { tx, ty };
        self.ensure_working(key)?;
        let (ox, oy) = TileGeometry::tile_origin(key);
        let format = self.base.format();
        let working = self
            .work_mut(key)
            .ok_or_else(|| CoreError::new(ErrorCode::InternalError, "Working tile missing after creation"))?;
        Ok(WritableTile {
            tile: working,
            key,
            format,
            origin_x: ox,
            origin_y: oy,
        })
    }

    /// Reads pixel `(x, y)` including uncommitted draft edits; `None` outside the buffer.
    pub fn read_pixel(&self, x: u32, y: u32) -> Option<PixelValue> {
        if x >= self.base.width() || y >= self.base.height() {
            return None;
        }
        let key = TileGeometry::tile_key(x, y);
        if let Some(working) = self.work(key) {
            let (ox, oy) = TileGeometry::tile_origin(key);
            let bpp = self.base.format().bytes_per_pixel() as usize;
            let offset = (((y - oy) as usize) * usize::from(working.width) + (x - ox) as usize) * bpp;
            let end = offset.checked_add(bpp)?;
            return PixelValue::from_bytes(self.base.format(), working.bytes.get(offset..end)?);
        }
        self.base.get_pixel(x, y)
    }

    /// Reads pixels `[x0, x1)` on row `y`, clipping to the buffer width.
    pub fn read_span(&self, y: u32, x0: u32, x1: u32) -> Vec<PixelValue> {
        if y >= self.base.height() || x0 >= x1 || x0 >= self.base.width() {
            return Vec::new();
        }
        let end = x1.min(self.base.width());
        (x0..end)
            .map(|x| self.read_pixel(x, y).unwrap_or_else(|| self.base.empty_pixel()))
            .collect()
    }

    /// Copies the intersection of `rect` with the draft into tightly packed raw bytes.
    pub fn copy_region(&self, rect: IntRect) -> Vec<u8> {
        let bounds = IntRect::new(0, 0, i64::from(self.base.width()), i64::from(self.base.height()));
        let Some(clipped) = bounds.and_then(|bounds| bounds.intersection(&rect)) else {
            return Vec::new();
        };
        let bpp = self.base.format().bytes_per_pixel() as usize;
        let mut out = Vec::with_capacity((clipped.width() as usize) * (clipped.height() as usize) * bpp);
        let mut buf = [0u8; 4];
        for y in clipped.y0..clipped.y1 {
            for x in clipped.x0..clipped.x1 {
                let value = self
                    .read_pixel(x as u32, y as u32)
                    .unwrap_or_else(|| self.base.empty_pixel());
                let n = value.write_to(self.base.format(), &mut buf);
                out.extend_from_slice(&buf[..n]);
            }
        }
        out
    }

    /// Copies the intersection of an API [`Rect`] with the draft into raw bytes.
    pub fn copy_region_rect(&self, rect: Rect) -> Vec<u8> {
        match rect.to_int_rect() {
            Some(int_rect) => self.copy_region(int_rect),
            None => Vec::new(),
        }
    }

    /// Writes one pixel. Returns `OUT_OF_BOUNDS` outside the buffer and
    /// `INVALID_ARGUMENT` for a value of a different pixel format.
    pub fn set_pixel(&mut self, x: u32, y: u32, value: PixelValue) -> CoreResult<()> {
        self.validate_value(value)?;
        if x >= self.base.width() || y >= self.base.height() {
            return Err(self.out_of_bounds(
                format!("Pixel ({x}, {y}) is outside the draft bounds"),
                i64::from(x),
                i64::from(y),
            ));
        }
        let key = TileGeometry::tile_key(x, y);
        self.ensure_working(key)?;
        let format = self.base.format();
        let (ox, oy) = TileGeometry::tile_origin(key);
        let bpp = format.bytes_per_pixel() as usize;
        let mut buf = [0u8; 4];
        let n = value.write_to(format, &mut buf);
        let working = self
            .work_mut(key)
            .ok_or_else(|| CoreError::new(ErrorCode::InternalError, "Working tile missing after creation"))?;
        let offset = (((y - oy) as usize) * usize::from(working.width) + (x - ox) as usize) * bpp;
        working.bytes[offset..offset + n].copy_from_slice(&buf[..n]);
        Ok(())
    }

    /// Writes `values` starting at `(x0, y)` on one row.
    ///
    /// The entire span must fit inside the buffer; `OUT_OF_BOUNDS` is returned
    /// otherwise. Format errors are detected before any pixel is modified.
    pub fn write_span(&mut self, y: u32, x0: u32, values: &[PixelValue]) -> CoreResult<()> {
        if y >= self.base.height() {
            return Err(self.out_of_bounds(format!("Row {y} is outside the draft bounds"), 0, i64::from(y)));
        }
        for &value in values {
            self.validate_value(value)?;
        }
        if values.is_empty() {
            return Ok(());
        }
        let end = u64::from(x0) + values.len() as u64;
        if end > u64::from(self.base.width()) {
            return Err(self.out_of_bounds(
                format!("Span [{x0}, {end}) exceeds draft width {}", self.base.width()),
                i64::try_from(end).unwrap_or(i64::MAX),
                i64::from(y),
            ));
        }
        let format = self.base.format();
        let bpp = format.bytes_per_pixel() as usize;
        let mut buf = [0u8; 4];
        let mut cursor = x0;
        let mut value_index = 0usize;
        while cursor < end as u32 {
            let key = TileGeometry::tile_key(cursor, y);
            let (ox, oy) = TileGeometry::tile_origin(key);
            let tile_end = (ox + TileGeometry::TILE_SIZE).min(self.base.width());
            let segment_end = (end as u32).min(tile_end);
            self.ensure_working(key)?;
            let working = self.work_mut(key).ok_or_else(|| {
                CoreError::new(ErrorCode::InternalError, "Working tile missing after creation")
            })?;
            for x in cursor..segment_end {
                let value = values[value_index];
                let n = value.write_to(format, &mut buf);
                let offset = (((y - oy) as usize) * usize::from(working.width) + (x - ox) as usize) * bpp;
                working.bytes[offset..offset + n].copy_from_slice(&buf[..n]);
                value_index += 1;
            }
            cursor = segment_end;
        }
        Ok(())
    }

    /// Fills pixels `[x0, x1)` on row `y` with `value`.
    ///
    /// Preconditions (validated by callers and debug-asserted here): the row is
    /// inside the buffer and `0 <= x0 < x1 <= width`.
    fn fill_run(&mut self, y: u32, x0: u32, x1: u32, value: PixelValue) -> CoreResult<()> {
        debug_assert!(y < self.base.height());
        debug_assert!(x0 < x1 && x1 <= self.base.width());
        let format = self.base.format();
        let bpp = format.bytes_per_pixel() as usize;
        let mut buf = [0u8; 4];
        let n = value.write_to(format, &mut buf);
        let mut cursor = x0;
        while cursor < x1 {
            let key = TileGeometry::tile_key(cursor, y);
            let (ox, oy) = TileGeometry::tile_origin(key);
            let tile_end = (ox + TileGeometry::TILE_SIZE).min(self.base.width());
            let segment_end = x1.min(tile_end);
            self.ensure_working(key)?;
            let working = self.work_mut(key).ok_or_else(|| {
                CoreError::new(ErrorCode::InternalError, "Working tile missing after creation")
            })?;
            for x in cursor..segment_end {
                let offset = (((y - oy) as usize) * usize::from(working.width) + (x - ox) as usize) * bpp;
                working.bytes[offset..offset + n].copy_from_slice(&buf[..n]);
            }
            cursor = segment_end;
        }
        Ok(())
    }

    /// Fills `rect` with `value`; the rectangle must lie completely inside the buffer.
    pub fn fill_rect(&mut self, rect: Rect, value: PixelValue) -> CoreResult<()> {
        self.validate_value(value)?;
        if rect.is_empty() {
            return Ok(());
        }
        if rect.x < 0
            || rect.y < 0
            || rect.x1() > i64::from(self.base.width())
            || rect.y1() > i64::from(self.base.height())
        {
            return Err(self.out_of_bounds(
                format!(
                    "Rectangle ({}, {}, {}x{}) exceeds draft bounds {}x{}",
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    self.base.width(),
                    self.base.height()
                ),
                i64::from(rect.x),
                i64::from(rect.y),
            ));
        }
        for y in rect.y as u32..rect.y1() as u32 {
            self.fill_run(y, rect.x as u32, rect.x1() as u32, value)?;
        }
        Ok(())
    }

    /// Fills the part of `rect` that lies inside the buffer (empty intersection is a no-op).
    pub fn fill_rect_clipped(&mut self, rect: Rect, value: PixelValue) -> CoreResult<()> {
        self.validate_value(value)?;
        if rect.is_empty() {
            return Ok(());
        }
        let x0 = rect.x0().max(0);
        let y0 = rect.y0().max(0);
        let x1 = rect.x1().min(i64::from(self.base.width()));
        let y1 = rect.y1().min(i64::from(self.base.height()));
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        for y in y0 as u32..y1 as u32 {
            self.fill_run(y, x0 as u32, x1 as u32, value)?;
        }
        Ok(())
    }

    fn validate_blit_source(&self, source: &PixelBuffer) -> CoreResult<IntRect> {
        if source.format() != self.base.format() {
            return Err(CoreError::invalid_argument(format!(
                "Blit source format {} does not match draft format {}",
                source.format().as_str(),
                self.base.format().as_str()
            ))
            .with_details(JsonValue::object([
                ("expectedFormat", self.base.format().as_str().into()),
                ("actualFormat", source.format().as_str().into()),
            ])));
        }
        IntRect::new(0, 0, i64::from(source.width()), i64::from(source.height()))
            .ok_or_else(|| CoreError::new(ErrorCode::CorruptState, "Source buffer is empty"))
    }

    fn blit_impl(
        &mut self,
        source: &PixelBuffer,
        src_rect: IntRect,
        dst_x: i32,
        dst_y: i32,
        mask: Option<&BitMask>,
    ) -> CoreResult<()> {
        let source_bounds = self.validate_blit_source(source)?;
        if let Some(mask) = mask {
            if mask.width() != self.base.width() || mask.height() != self.base.height() {
                return Err(CoreError::invalid_argument(format!(
                    "Blit mask dimensions {}x{} do not match draft dimensions {}x{}",
                    mask.width(),
                    mask.height(),
                    self.base.width(),
                    self.base.height()
                ))
                .with_details(JsonValue::object([
                    ("expectedWidth", self.base.width().into()),
                    ("expectedHeight", self.base.height().into()),
                    ("actualWidth", mask.width().into()),
                    ("actualHeight", mask.height().into()),
                ])));
            }
        }
        let Some(clipped) = source_bounds.intersection(&src_rect) else {
            return Ok(());
        };
        let dst_x0 = i64::from(dst_x);
        let dst_y0 = i64::from(dst_y);
        let dst_x1 = dst_x0 + clipped.width();
        let dst_y1 = dst_y0 + clipped.height();
        let valid_x0 = dst_x0.max(0);
        let valid_x1 = dst_x1.min(i64::from(self.base.width()));
        let valid_y0 = dst_y0.max(0);
        let valid_y1 = dst_y1.min(i64::from(self.base.height()));
        if valid_x0 >= valid_x1 || valid_y0 >= valid_y1 {
            return Ok(());
        }
        let mut buf = [0u8; 4];
        for dy in valid_y0..valid_y1 {
            let sy = clipped.y0 + (dy - dst_y0);
            for dx in valid_x0..valid_x1 {
                let dx_u32 = dx as u32;
                let dy_u32 = dy as u32;
                if let Some(mask) = mask {
                    if !mask.get(dx_u32, dy_u32) {
                        continue;
                    }
                }
                let sx = clipped.x0 + (dx - dst_x0);
                let value = source.get_pixel(sx as u32, sy as u32).ok_or_else(|| {
                    CoreError::new(ErrorCode::CorruptState, "Source pixel missing during blit")
                })?;
                let n = value.write_to(self.base.format(), &mut buf);
                let key = TileGeometry::tile_key(dx_u32, dy_u32);
                self.ensure_working(key)?;
                let (ox, oy) = TileGeometry::tile_origin(key);
                let bpp = n;
                let working = self.work_mut(key).ok_or_else(|| {
                    CoreError::new(ErrorCode::InternalError, "Working tile missing after creation")
                })?;
                let offset =
                    (((dy_u32 - oy) as usize) * usize::from(working.width) + (dx_u32 - ox) as usize) * bpp;
                working.bytes[offset..offset + bpp].copy_from_slice(&buf[..bpp]);
            }
        }
        Ok(())
    }

    /// Blits `src_rect` of `source` to `(dst_x, dst_y)` in draft-local coordinates.
    ///
    /// `src_rect` is clipped to the source bounds and the destination is clipped
    /// to the draft bounds. Formats must match. Empty intersections are no-ops.
    pub fn blit(
        &mut self,
        source: &PixelBuffer,
        src_rect: IntRect,
        dst_x: i32,
        dst_y: i32,
    ) -> CoreResult<()> {
        self.blit_impl(source, src_rect, dst_x, dst_y, None)
    }

    /// Masked blit. `mask` is aligned with destination (draft-local) coordinates
    /// and must have the same dimensions as the draft buffer; only pixels whose
    /// mask bit is set are copied.
    pub fn blit_masked(
        &mut self,
        source: &PixelBuffer,
        src_rect: IntRect,
        dst_x: i32,
        dst_y: i32,
        mask: &BitMask,
    ) -> CoreResult<()> {
        self.blit_impl(source, src_rect, dst_x, dst_y, Some(mask))
    }

    /// Freezes the draft into a new buffer and computes deltas and dirty areas.
    ///
    /// * When `track_exact_dirty` is `true`, `dirty` contains only pixels whose
    ///   final value differs from the base, merged into rectangles.
    /// * When `false`, `dirty` is the union of the full bounds of changed tiles.
    ///
    /// Tiles whose final bytes match the base (or which are empty and absent in
    /// the base) are not emitted in the delta set.
    pub fn finish(self, track_exact_dirty: bool) -> DraftResult {
        let base = self.base;
        let format = base.format();
        let arena = self.arena;
        let bpp = format.bytes_per_pixel() as usize;
        let empty_value = base.empty_value();
        let working = self.working;
        let mut working_keys: BTreeSet<TileKey> = BTreeSet::new();
        let mut tiles: BTreeMap<TileKey, TileRef> = BTreeMap::new();
        let mut deltas: Vec<TileDelta> = Vec::new();
        let mut dirty_rects: Vec<IntRect> = Vec::new();

        for (key, wt) in working {
            working_keys.insert(key);
            let base_tile = wt.original.and_then(|tile_ref| arena.get(tile_ref));
            let base_bytes = base_tile.as_ref().map(|tile| tile.bytes());
            let new_empty = tile_is_empty(format, empty_value, &wt.bytes);
            let same_as_base = match (wt.original, base_bytes) {
                (Some(_), Some(bytes)) => bytes == wt.bytes.as_slice(),
                (Some(_), None) => false,
                (None, _) => new_empty,
            };
            if same_as_base {
                if let Some(old_ref) = wt.original {
                    if arena.retain(old_ref) {
                        tiles.insert(key, old_ref);
                    }
                }
                continue;
            }

            // Record dirty pixels before moving the tile bytes into the arena.
            let (ox, oy) = TileGeometry::tile_origin(key);
            let tw = u32::from(wt.width);
            let th = u32::from(wt.height);
            if track_exact_dirty {
                collect_exact_rects(
                    key,
                    wt.width,
                    wt.height,
                    format,
                    empty_value,
                    base_bytes,
                    &wt.bytes,
                    &mut dirty_rects,
                );
            } else {
                if let Some(rect) = IntRect::new(
                    i64::from(ox),
                    i64::from(oy),
                    i64::from(ox) + i64::from(tw),
                    i64::from(oy) + i64::from(th),
                ) {
                    dirty_rects.push(rect);
                }
            }

            let new_ref = if new_empty {
                None
            } else {
                let tile = Tile::new(wt.width, wt.height, wt.bytes)
                    .expect("working tile dimensions are validated at creation");
                debug_assert_eq!(
                    tile.byte_len(),
                    usize::from(wt.width) * usize::from(wt.height) * bpp
                );
                Some(arena.alloc(tile))
            };
            deltas.push(TileDelta {
                tile_key: key,
                old_ref: wt.original,
                new_ref,
            });
            if let Some(new_ref) = new_ref {
                tiles.insert(key, new_ref);
            }
        }

        for (&key, &old_ref) in base.tile_map() {
            if working_keys.contains(&key) {
                continue;
            }
            if arena.retain(old_ref) {
                tiles.insert(key, old_ref);
            }
        }

        deltas.sort_by_key(|delta| delta.tile_key);
        let buffer = PixelBuffer::from_tiles_unchecked(
            format,
            base.width(),
            base.height(),
            empty_value,
            tiles,
            Arc::clone(&arena),
        );
        let delta = TileDeltaSet {
            format,
            old_width: base.width(),
            old_height: base.height(),
            new_width: base.width(),
            new_height: base.height(),
            deltas,
        };
        let dirty = Region::from_int_rects(dirty_rects);
        let no_op = delta.is_empty();
        DraftResult {
            buffer,
            delta,
            dirty,
            no_op,
        }
    }
}

impl std::fmt::Debug for PixelDraft<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PixelDraft")
            .field("format", &self.base.format())
            .field("width", &self.base.width())
            .field("height", &self.base.height())
            .field("working_tiles", &self.working.len())
            .field("cow_copies", &self.cow_copies)
            .finish()
    }
}

/// Mutable view over one private tile copy inside a [`PixelDraft`].
///
/// Coordinates are tile-local (`0..width`, `0..height`).
pub struct WritableTile<'a> {
    tile: &'a mut WorkingTile,
    key: TileKey,
    format: PixelFormat,
    origin_x: u32,
    origin_y: u32,
}

impl WritableTile<'_> {
    /// Tile coordinate.
    pub fn key(&self) -> TileKey {
        self.key
    }

    /// Top-left pixel of the tile in buffer coordinates.
    pub fn origin(&self) -> (u32, u32) {
        (self.origin_x, self.origin_y)
    }

    /// Tile width in pixels (`1..=64`).
    pub fn width(&self) -> u16 {
        self.tile.width
    }

    /// Tile height in pixels (`1..=64`).
    pub fn height(&self) -> u16 {
        self.tile.height
    }

    /// Pixel format.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    fn offset(&self, local_x: u32, local_y: u32) -> Option<usize> {
        if local_x >= u32::from(self.tile.width) || local_y >= u32::from(self.tile.height) {
            return None;
        }
        let bpp = self.format.bytes_per_pixel() as usize;
        Some((local_y as usize * usize::from(self.tile.width) + local_x as usize) * bpp)
    }

    /// Reads a tile-local pixel.
    pub fn get_pixel(&self, local_x: u32, local_y: u32) -> Option<PixelValue> {
        let offset = self.offset(local_x, local_y)?;
        let bpp = self.format.bytes_per_pixel() as usize;
        PixelValue::from_bytes(self.format, self.tile.bytes.get(offset..offset + bpp)?)
    }

    /// Writes a tile-local pixel.
    pub fn set_pixel(&mut self, local_x: u32, local_y: u32, value: PixelValue) -> CoreResult<()> {
        if value.format() != self.format {
            return Err(CoreError::invalid_argument(format!(
                "Pixel value format {} does not match tile format {}",
                value.format().as_str(),
                self.format.as_str()
            )));
        }
        let Some(offset) = self.offset(local_x, local_y) else {
            return Err(CoreError::new(
                ErrorCode::OutOfBounds,
                format!(
                    "Tile-local pixel ({local_x}, {local_y}) is outside {}x{}",
                    self.tile.width, self.tile.height
                ),
            )
            .with_details(JsonValue::object([
                ("x", local_x.into()),
                ("y", local_y.into()),
                ("width", self.tile.width.into()),
                ("height", self.tile.height.into()),
            ])));
        };
        let mut buf = [0u8; 4];
        let n = value.write_to(self.format, &mut buf);
        self.tile.bytes[offset..offset + n].copy_from_slice(&buf[..n]);
        Ok(())
    }

    /// Fills the whole tile with `value`.
    pub fn fill(&mut self, value: PixelValue) -> CoreResult<()> {
        if value.format() != self.format {
            return Err(CoreError::invalid_argument(format!(
                "Pixel value format {} does not match tile format {}",
                value.format().as_str(),
                self.format.as_str()
            )));
        }
        let mut buf = [0u8; 4];
        let n = value.write_to(self.format, &mut buf);
        let bpp = self.format.bytes_per_pixel() as usize;
        debug_assert_eq!(n, bpp);
        for pixel in self.tile.bytes.chunks_exact_mut(bpp) {
            pixel.copy_from_slice(&buf[..bpp]);
        }
        Ok(())
    }
}

impl std::fmt::Debug for WritableTile<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WritableTile")
            .field("key", &self.key)
            .field("width", &self.tile.width)
            .field("height", &self.tile.height)
            .field("format", &self.format)
            .finish()
    }
}

fn empty_byte(format: PixelFormat, empty_value: u8) -> u8 {
    match format {
        PixelFormat::Indexed8 => empty_value,
        PixelFormat::Rgba8 | PixelFormat::Gray8a => 0,
    }
}

fn tile_is_empty(format: PixelFormat, empty_value: u8, bytes: &[u8]) -> bool {
    let empty = empty_byte(format, empty_value);
    bytes.iter().all(|&byte| byte == empty)
}

fn pixel_is_empty(format: PixelFormat, empty_value: u8, pixel: &[u8]) -> bool {
    let empty = empty_byte(format, empty_value);
    pixel.iter().all(|&byte| byte == empty)
}

#[allow(clippy::too_many_arguments)]
fn collect_exact_rects(
    key: TileKey,
    width: u16,
    height: u16,
    format: PixelFormat,
    empty_value: u8,
    base: Option<&[u8]>,
    new: &[u8],
    out: &mut Vec<IntRect>,
) {
    let bpp = format.bytes_per_pixel() as usize;
    let tw = usize::from(width);
    let th = usize::from(height);
    let (ox, oy) = TileGeometry::tile_origin(key);
    let base_matches_len = base.is_some_and(|bytes| bytes.len() == new.len());
    for ly in 0..th {
        let mut run_start: Option<usize> = None;
        for lx in 0..tw {
            let start = (ly * tw + lx) * bpp;
            let end = start + bpp;
            let changed = if base_matches_len {
                base.map(|bytes| &bytes[start..end]) != Some(&new[start..end])
            } else {
                !pixel_is_empty(format, empty_value, &new[start..end])
            };
            match (changed, run_start) {
                (true, None) => run_start = Some(lx),
                (false, Some(start_lx)) => {
                    run_start = None;
                    if let Some(rect) = IntRect::new(
                        i64::from(ox) + start_lx as i64,
                        i64::from(oy) + ly as i64,
                        i64::from(ox) + lx as i64,
                        i64::from(oy) + ly as i64 + 1,
                    ) {
                        out.push(rect);
                    }
                }
                _ => {}
            }
        }
        if let Some(start_lx) = run_start {
            if let Some(rect) = IntRect::new(
                i64::from(ox) + start_lx as i64,
                i64::from(oy) + ly as i64,
                i64::from(ox) + tw as i64,
                i64::from(oy) + ly as i64 + 1,
            ) {
                out.push(rect);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgba8;
    use crate::geometry::IntRect;

    fn arena() -> Arc<TileArena> {
        Arc::new(TileArena::new())
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> PixelValue {
        PixelValue::Rgba(Rgba8::new(r, g, b, a))
    }

    fn buffer(
        width: u32,
        height: u32,
        format: PixelFormat,
        empty: u8,
        arena: &Arc<TileArena>,
    ) -> PixelBuffer {
        PixelBuffer::empty(format, width, height, empty, Arc::clone(arena)).unwrap()
    }

    #[test]
    fn draft_reads_base_before_writes() {
        let arena = arena();
        let base = PixelBuffer::from_raw(
            PixelFormat::Rgba8,
            4,
            3,
            0,
            &[
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
                26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48,
            ],
            arena,
        )
        .unwrap();
        let draft = PixelDraft::new(&base);
        assert_eq!(draft.read_pixel(0, 0), base.get_pixel(0, 0));
        assert_eq!(draft.read_pixel(3, 2), base.get_pixel(3, 2));
        assert_eq!(draft.read_pixel(4, 0), None);
        assert_eq!(draft.read_span(1, 1, 3), base.view().read_span(1, 1, 3));
        assert_eq!(draft.read_span(9, 0, 2), Vec::new());
        assert_eq!(draft.cow_copies(), 0);
        assert_eq!(draft.working_tile_count(), 0);
        let _ = draft.copy_region(IntRect::new(0, 0, 2, 2).unwrap());
    }

    #[test]
    fn set_pixel_span_and_fill_rect_across_tile_edges() {
        let arena = arena();
        let base = buffer(70, 66, PixelFormat::Rgba8, 0, &arena);
        let mut draft = PixelDraft::new(&base);
        let red = rgba(255, 0, 0, 255);
        draft.set_pixel(0, 0, red).unwrap();
        draft.set_pixel(63, 63, red).unwrap();
        draft.set_pixel(64, 64, red).unwrap();
        draft.set_pixel(69, 65, red).unwrap();
        assert_eq!(draft.cow_copies(), 0, "new tiles on empty base are not copies");

        draft.write_span(64, 60, &[red; 10]).unwrap();
        assert_eq!(draft.read_span(64, 60, 70), vec![red; 10]);
        draft
            .fill_rect(Rect::new(62, 62, 4, 4), rgba(0, 255, 0, 255))
            .unwrap();
        draft
            .fill_rect_clipped(Rect::new(-2, -2, 5, 5), rgba(0, 0, 255, 255))
            .unwrap();
        draft.fill_rect_clipped(Rect::new(100, 100, 5, 5), red).unwrap();

        let result = draft.finish(true);
        assert!(!result.no_op);
        assert_eq!(result.buffer.get_pixel(0, 0), Some(rgba(0, 0, 255, 255)));
        assert_eq!(result.buffer.get_pixel(2, 2), Some(rgba(0, 0, 255, 255)));
        assert_eq!(
            result.buffer.get_pixel(3, 3),
            Some(PixelValue::Rgba(Rgba8::TRANSPARENT))
        );
        assert_eq!(result.buffer.get_pixel(63, 63), Some(rgba(0, 255, 0, 255)));
        assert_eq!(result.buffer.get_pixel(64, 64), Some(rgba(0, 255, 0, 255)));
        assert_eq!(result.buffer.get_pixel(65, 64), Some(rgba(0, 255, 0, 255)));
        assert_eq!(result.buffer.get_pixel(69, 65), Some(rgba(255, 0, 0, 255)));
        assert_eq!(result.buffer.get_pixel(69, 64), Some(rgba(255, 0, 0, 255)));
        assert!(base.is_empty());
    }

    #[test]
    fn draft_never_mutates_base_and_cow_copies_once_per_tile() {
        let arena = arena();
        let mut raw = vec![0u8; 70 * 66 * 4];
        raw[0..4].copy_from_slice(&[10, 20, 30, 255]);
        raw[64 * 4..64 * 4 + 4].copy_from_slice(&[40, 50, 60, 255]);
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 70, 66, 0, &raw, Arc::clone(&arena)).unwrap();
        let base_raw_before = base.to_raw();
        let live_before = arena.live_tiles();
        let mut draft = PixelDraft::new(&base);
        let c = rgba(1, 2, 3, 255);
        for x in 0..10u32 {
            draft.set_pixel(x, 0, c).unwrap();
            draft.set_pixel(x, 1, c).unwrap();
        }
        assert_eq!(draft.cow_copies(), 1);
        {
            let tile = draft.writable_tile(0, 0).unwrap();
            assert_eq!((tile.width(), tile.height()), (64, 64));
            assert_eq!(tile.key(), TileKey { tx: 0, ty: 0 });
            assert_eq!(tile.origin(), (0, 0));
            assert_eq!(tile.get_pixel(0, 0), Some(c));
            assert_eq!(tile.get_pixel(64, 0), None);
        }
        // Touch the other existing base tile (tx=1,ty=0 is 6x64 at x=64).
        draft.set_pixel(64, 0, c).unwrap();
        draft.set_pixel(65, 0, c).unwrap();
        assert_eq!(draft.cow_copies(), 2);
        assert_eq!(base.to_raw(), base_raw_before, "base must stay immutable");
        assert_eq!(arena.live_tiles(), live_before);

        let result = draft.finish(false);
        assert!(!result.no_op);
        assert_eq!(arena.live_tiles(), 4, "base 2 + new 2");
        assert_eq!(base.to_raw(), base_raw_before);
        assert_eq!(result.buffer.get_pixel(0, 0), Some(c));
        assert_eq!(result.buffer.get_pixel(64, 0), Some(c));
        assert_eq!(result.buffer.get_pixel(63, 0), Some(rgba(0, 0, 0, 0)));
        // Unchanged bottom-right tile is shared with base.
        let base_key = TileKey { tx: 1, ty: 1 };
        assert_eq!(base.tile_ref(base_key), None);
        assert_eq!(result.buffer.tile_ref(base_key), None);
        // Deltas contain exactly the two changed tiles.
        assert_eq!(result.delta.len(), 2);
        assert!(result
            .delta
            .deltas
            .windows(2)
            .all(|w| w[0].tile_key < w[1].tile_key));
        assert!(result
            .delta
            .deltas
            .iter()
            .all(|d| d.old_ref.is_some() && d.new_ref.is_some()));
        // Dirty is the union of full changed tile rects when exact tracking is off.
        let dirty = result.dirty.bounds().unwrap();
        assert_eq!(dirty.x0, 0);
        assert_eq!(dirty.y0, 0);
        assert_eq!(dirty.x1, 70);
        assert_eq!(dirty.y1, 64);
    }

    #[test]
    fn untouched_tiles_are_retained_and_released_cleanly() {
        let arena = arena();
        let mut raw = vec![0u8; 70 * 70 * 4];
        raw[0..4].copy_from_slice(&[1, 2, 3, 255]);
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 70, 70, 0, &raw, Arc::clone(&arena)).unwrap();
        assert_eq!(arena.live_tiles(), 1);
        let mut draft = PixelDraft::new(&base);
        draft.set_pixel(65, 0, rgba(9, 9, 9, 255)).unwrap();
        let result = draft.finish(true);
        assert_eq!(arena.live_tiles(), 2);
        assert!(result.delta.deltas.iter().all(|d| d.old_ref.is_none()));
        let old_ref = base.tile_ref(TileKey { tx: 0, ty: 0 }).unwrap();
        let new_ref = result.buffer.tile_ref(TileKey { tx: 1, ty: 0 }).unwrap();
        assert_ne!(old_ref, new_ref);
        // Base holds 1 ref, result holds another retained ref.
        let stats = arena.stats();
        assert!(stats.retains >= 1);
        drop(result.buffer);
        drop(base);
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
    }

    #[test]
    fn no_op_when_writing_same_values_or_transparent_on_empty() {
        let arena = arena();
        let raw = [10u8, 20, 30, 255, 0, 0, 0, 0, 40, 50, 60, 128, 0, 0, 0, 0];
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &raw, arena).unwrap();
        let mut draft = PixelDraft::new(&base);
        draft.set_pixel(1, 1, rgba(0, 0, 0, 0)).unwrap();
        draft.set_pixel(0, 0, rgba(10, 20, 30, 255)).unwrap();
        let result = draft.finish(true);
        assert!(result.no_op);
        assert!(result.delta.is_empty());
        assert!(result.dirty.is_empty());
        assert_eq!(result.buffer, base);
        // No extra tile remains after finish: the unchanged tile is shared.
        let result_ref = result.buffer.tile_ref(TileKey { tx: 0, ty: 0 }).unwrap();
        assert_eq!(Some(result_ref), base.tile_ref(TileKey { tx: 0, ty: 0 }));
    }

    #[test]
    fn erase_existing_tile_removes_it_from_map_and_emits_none_delta() {
        let arena = arena();
        let mut raw = vec![0u8; 64 * 64 * 4];
        raw[0..4].copy_from_slice(&[1, 2, 3, 255]);
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 64, 64, 0, &raw, Arc::clone(&arena)).unwrap();
        let old_ref = base.tile_ref(TileKey { tx: 0, ty: 0 }).unwrap();
        let mut draft = PixelDraft::new(&base);
        draft.set_pixel(0, 0, rgba(0, 0, 0, 0)).unwrap();
        assert_eq!(draft.cow_copies(), 1);
        let result = draft.finish(true);
        assert!(!result.no_op);
        assert!(result.buffer.is_empty());
        assert_eq!(result.delta.len(), 1);
        let delta = result.delta.deltas[0];
        assert_eq!(delta.tile_key, TileKey { tx: 0, ty: 0 });
        assert_eq!(delta.old_ref, Some(old_ref));
        assert_eq!(delta.new_ref, None);
        assert_eq!(result.dirty.bounds(), Some(IntRect::new(0, 0, 1, 1).unwrap()));
        // Base still owns the old tile.
        assert_eq!(arena.live_tiles(), 1);
        assert_eq!(arena.live_bytes(), 64 * 64 * 4);
        drop(result.buffer);
        drop(base);
        assert_eq!(arena.live_tiles(), 0);
    }

    #[test]
    fn exact_dirty_differs_from_tile_dirty() {
        let arena = arena();
        let base = buffer(128, 128, PixelFormat::Rgba8, 0, &arena);
        let mut draft = PixelDraft::new(&base);
        let c = rgba(200, 100, 50, 255);
        draft.fill_rect(Rect::new(10, 20, 3, 2), c).unwrap();
        draft.fill_rect(Rect::new(100, 100, 1, 1), c).unwrap();
        let result = draft.finish(true);
        let expected = Region::from_int_rects([
            IntRect::new(10, 20, 13, 22).unwrap(),
            IntRect::new(100, 100, 101, 101).unwrap(),
        ]);
        assert_eq!(result.dirty, expected);
        assert_eq!(result.dirty.area(), 7);
        let canvas = result.dirty_in_canvas(-10, 5).unwrap();
        assert!(canvas.contains(0, 25));
        assert!(canvas.contains(90, 105));
        assert!(!canvas.contains(10, 20));

        // Same changes with tile-level dirty.
        let mut draft = PixelDraft::new(&base);
        draft.fill_rect(Rect::new(10, 20, 3, 2), c).unwrap();
        draft.fill_rect(Rect::new(100, 100, 1, 1), c).unwrap();
        let result = draft.finish(false);
        let expected_tiles = Region::from_int_rects([
            IntRect::new(0, 0, 64, 64).unwrap(),
            IntRect::new(64, 64, 128, 128).unwrap(),
        ]);
        assert_eq!(result.dirty, expected_tiles);
        assert_eq!(result.delta.len(), 2);
    }

    #[test]
    fn indexed_and_gray_drafts_use_format_empty_values() {
        let arena = arena();
        let indexed_base = buffer(65, 2, PixelFormat::Indexed8, 7, &arena);
        let mut draft = PixelDraft::new(&indexed_base);
        draft
            .write_span(0, 63, &[PixelValue::Indexed(1), PixelValue::Indexed(2)])
            .unwrap();
        assert_eq!(draft.read_span(0, 62, 66).len(), 3);
        assert_eq!(draft.read_span(0, 63, 65).len(), 2);
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(63, 0), Some(PixelValue::Indexed(1)));
        assert_eq!(result.buffer.get_pixel(64, 0), Some(PixelValue::Indexed(2)));
        assert_eq!(result.buffer.to_raw().len(), 65 * 2);
        // Erasing back to the transparent index removes the tile.
        let mut draft = PixelDraft::new(&result.buffer);
        draft.set_pixel(63, 0, PixelValue::Indexed(7)).unwrap();
        draft.set_pixel(64, 0, PixelValue::Indexed(7)).unwrap();
        let second = draft.finish(true);
        assert!(second.buffer.is_empty());
        assert!(second.delta.deltas[0].new_ref.is_none());

        let gray_base = buffer(3, 1, PixelFormat::Gray8a, 0, &arena);
        let mut draft = PixelDraft::new(&gray_base);
        draft.set_pixel(2, 0, PixelValue::GrayA(128, 200)).unwrap();
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(2, 0), Some(PixelValue::GrayA(128, 200)));
        assert_eq!(result.buffer.to_raw(), vec![0, 0, 0, 0, 128, 200]);
    }

    #[test]
    fn errors_leave_draft_untouched() {
        let arena = arena();
        let base = buffer(4, 2, PixelFormat::Rgba8, 0, &arena);
        let mut draft = PixelDraft::new(&base);
        assert_eq!(
            draft.set_pixel(4, 0, rgba(1, 2, 3, 4)).unwrap_err().code,
            ErrorCode::OutOfBounds
        );
        assert_eq!(
            draft.set_pixel(0, 0, PixelValue::Indexed(1)).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let bad = draft.write_span(0, 3, &[rgba(1, 1, 1, 1), rgba(2, 2, 2, 2)]);
        assert_eq!(bad.unwrap_err().code, ErrorCode::OutOfBounds);
        assert_eq!(draft.working_tile_count(), 0);
        // Format mismatch in a span is caught before any write.
        let err = draft.write_span(0, 0, &[rgba(1, 1, 1, 1), PixelValue::Indexed(0)]);
        assert_eq!(err.unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(draft.working_tile_count(), 0);
        let err = draft.fill_rect(Rect::new(-1, 0, 2, 2), rgba(1, 1, 1, 1));
        assert_eq!(err.unwrap_err().code, ErrorCode::OutOfBounds);
        assert_eq!(draft.read_pixel(0, 0), Some(PixelValue::Rgba(Rgba8::TRANSPARENT)));
        assert!(draft.finish(true).no_op);
    }

    #[test]
    fn blit_and_masked_blit_respect_clipping_and_formats() {
        let arena = arena();
        let src_raw = [
            1u8, 2, 3, 255, 10, 20, 30, 255, 100, 110, 120, 255, 200, 210, 220, 255,
        ];
        let source =
            PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &src_raw, Arc::clone(&arena)).unwrap();
        let base = buffer(5, 4, PixelFormat::Rgba8, 0, &arena);
        let mut draft = PixelDraft::new(&base);
        // Place 2x2 at (3, 2), clipped to a 2x2 destination corner.
        draft
            .blit(&source, IntRect::new(0, 0, 2, 2).unwrap(), 3, 2)
            .unwrap();
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(3, 2), source.get_pixel(0, 0));
        assert_eq!(result.buffer.get_pixel(4, 3), source.get_pixel(1, 1));
        assert_eq!(result.dirty.bounds(), Some(IntRect::new(3, 2, 5, 4).unwrap()));

        // Negative destination clips the source.
        let mut draft = PixelDraft::new(&base);
        draft
            .blit(&source, IntRect::new(0, 0, 2, 2).unwrap(), -1, -1)
            .unwrap();
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(0, 0), source.get_pixel(1, 1));
        assert_eq!(result.dirty.bounds(), Some(IntRect::new(0, 0, 1, 1).unwrap()));

        // Masked blit: mask is in destination-local coordinates.
        let mut mask = BitMask::new(5, 4);
        mask.set(3, 2, true);
        mask.set(4, 3, true);
        let mut draft = PixelDraft::new(&base);
        draft
            .blit_masked(&source, IntRect::new(0, 0, 2, 2).unwrap(), 3, 2, &mask)
            .unwrap();
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(3, 2), source.get_pixel(0, 0));
        assert_eq!(result.buffer.get_pixel(4, 3), source.get_pixel(1, 1));
        assert_eq!(
            result.buffer.get_pixel(4, 2),
            Some(PixelValue::Rgba(Rgba8::TRANSPARENT))
        );
        assert_eq!(
            result.buffer.get_pixel(3, 3),
            Some(PixelValue::Rgba(Rgba8::TRANSPARENT))
        );
        assert_eq!(result.dirty.bounds(), Some(IntRect::new(3, 2, 5, 4).unwrap()));
        assert_eq!(result.dirty.area(), 2);

        // Wrong mask size and wrong source format are rejected.
        let small_mask = BitMask::new(2, 2);
        let mut draft = PixelDraft::new(&base);
        let err = draft
            .blit_masked(&source, IntRect::new(0, 0, 2, 2).unwrap(), 0, 0, &small_mask)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let indexed = buffer(2, 2, PixelFormat::Indexed8, 0, &arena);
        let err = draft
            .blit(&indexed, IntRect::new(0, 0, 2, 2).unwrap(), 0, 0)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn delta_apply_and_revert_round_trip_without_leaks() {
        let arena = arena();
        let mut raw = vec![0u8; 70 * 66 * 4];
        raw[0..4].copy_from_slice(&[5, 6, 7, 255]);
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 70, 66, 0, &raw, Arc::clone(&arena)).unwrap();
        let mut draft = PixelDraft::new(&base);
        draft
            .fill_rect(Rect::new(0, 0, 65, 2), rgba(9, 8, 7, 255))
            .unwrap();
        let result = draft.finish(true);
        assert!(!result.no_op);
        let applied = result.delta.apply(&base).unwrap();
        assert_eq!(applied, result.buffer);
        let reverted = result.delta.revert(&result.buffer).unwrap();
        assert_eq!(reverted, base);
        drop(applied);
        drop(reverted);
        drop(result.buffer);
        drop(base);
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
    }

    #[test]
    fn delta_apply_rejects_mismatched_base_and_format() {
        let arena = arena();
        let base = buffer(4, 4, PixelFormat::Rgba8, 0, &arena);
        let mut draft = PixelDraft::new(&base);
        draft.set_pixel(0, 0, rgba(1, 2, 3, 4)).unwrap();
        let result = draft.finish(true);
        assert_eq!(result.delta.len(), 1);
        let different = buffer(4, 4, PixelFormat::Rgba8, 0, &arena);
        let err = result.delta.revert(&different).unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        let wrong_format = buffer(4, 4, PixelFormat::Indexed8, 0, &arena);
        let err = result.delta.apply(&wrong_format).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let wrong_size = buffer(5, 4, PixelFormat::Rgba8, 0, &arena);
        let err = result.delta.apply(&wrong_size).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let _ = result.delta.delta_for(TileKey { tx: 0, ty: 0 });
        assert!(result.delta.delta_for(TileKey { tx: 1, ty: 1 }).is_none());
    }

    #[test]
    fn delta_apply_and_revert_handle_added_and_removed_tiles() {
        let arena = arena();
        let mut raw = vec![0u8; 64 * 64 * 4];
        raw[0..4].copy_from_slice(&[1, 1, 1, 255]);
        let base = PixelBuffer::from_raw(PixelFormat::Rgba8, 64, 64, 0, &raw, Arc::clone(&arena)).unwrap();
        let mut draft = PixelDraft::new(&base);
        // Remove pixel (0,0) and add pixel (10,10) to the same tile: tile changes old->new.
        draft.set_pixel(0, 0, rgba(0, 0, 0, 0)).unwrap();
        let result = draft.finish(true);
        let applied = result.delta.apply(&base).unwrap();
        assert_eq!(applied, result.buffer);
        let reverted = result.delta.revert(&result.buffer).unwrap();
        assert_eq!(reverted, base);

        // Now an entirely new tile and an entirely removed tile.
        let mut draft = PixelDraft::new(&base);
        draft.set_pixel(63, 63, rgba(2, 2, 2, 255)).unwrap();
        draft.set_pixel(0, 0, rgba(0, 0, 0, 0)).unwrap();
        let result2 = draft.finish(true);
        let reverted2 = result2.delta.revert(&result2.buffer).unwrap();
        assert_eq!(reverted2, base);
        let applied2 = result2.delta.apply(&base).unwrap();
        assert_eq!(applied2, result2.buffer);
        drop(applied);
        drop(reverted);
        drop(applied2);
        drop(reverted2);
        drop(result.buffer);
        drop(result2.buffer);
        drop(base);
        assert_eq!(arena.live_tiles(), 0);
    }

    #[test]
    fn property_random_operations_match_reference_grid() {
        // Local deterministic LCG so core tests stay dependency-free.
        struct Lcg(u64);
        impl Lcg {
            fn next(&mut self) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn range(&mut self, max: u32) -> u32 {
                (self.next() % u64::from(max)) as u32
            }
        }
        let arena = arena();
        let (w, h) = (70u32, 66u32);
        let mut rng = Lcg(0xC0FF_EE12_3456_789A);
        for scenario in 0..40 {
            // Build a random base as raw bytes.
            let mut raw = vec![0u8; (w * h * 4) as usize];
            for _ in 0..30 {
                let x = rng.range(w);
                let y = rng.range(h);
                let off = ((y * w + x) * 4) as usize;
                raw[off..off + 4].copy_from_slice(&[rng.range(200) as u8, 1, 2, 255]);
            }
            let base = PixelBuffer::from_raw(PixelFormat::Rgba8, w, h, 0, &raw, Arc::clone(&arena)).unwrap();
            let mut reference = raw.clone();
            let mut draft = PixelDraft::new(&base);
            for _ in 0..80 {
                match rng.range(4) {
                    0 => {
                        let x = rng.range(w);
                        let y = rng.range(h);
                        let color = [rng.range(256) as u8, rng.range(256) as u8, 3, 255];
                        draft
                            .set_pixel(x, y, rgba(color[0], color[1], color[2], color[3]))
                            .unwrap();
                        let off = ((y * w + x) * 4) as usize;
                        reference[off..off + 4].copy_from_slice(&color);
                    }
                    1 => {
                        let y = rng.range(h);
                        let x0 = rng.range(w - 10);
                        let len = 1 + rng.range(10) as usize;
                        let color = [rng.range(256) as u8, 7, rng.range(256) as u8, 255];
                        let values = vec![rgba(color[0], color[1], color[2], color[3]); len];
                        draft.write_span(y, x0, &values).unwrap();
                        for i in 0..len {
                            let off = ((y * w + x0 + i as u32) * 4) as usize;
                            reference[off..off + 4].copy_from_slice(&color);
                        }
                    }
                    2 => {
                        let x = rng.range(w - 12);
                        let y = rng.range(h - 8);
                        let rw = 1 + rng.range(12);
                        let rh = 1 + rng.range(8);
                        let color = [
                            rng.range(256) as u8,
                            rng.range(256) as u8,
                            rng.range(256) as u8,
                            255,
                        ];
                        draft
                            .fill_rect(
                                Rect::new(x as i32, y as i32, rw, rh),
                                rgba(color[0], color[1], color[2], color[3]),
                            )
                            .unwrap();
                        for yy in y..y + rh {
                            for xx in x..x + rw {
                                let off = ((yy * w + xx) * 4) as usize;
                                reference[off..off + 4].copy_from_slice(&color);
                            }
                        }
                    }
                    _ => {
                        let x = rng.range(w);
                        let y = rng.range(h);
                        draft.set_pixel(x, y, rgba(0, 0, 0, 0)).unwrap();
                        let off = ((y * w + x) * 4) as usize;
                        reference[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
                    }
                }
            }
            let result = draft.finish(true);
            assert_eq!(result.buffer.to_raw(), reference, "scenario {scenario}");
            assert_eq!(base.to_raw(), raw, "base mutated in scenario {scenario}");
            let applied = result.delta.apply(&base).unwrap();
            assert_eq!(applied, result.buffer);
            let reverted = result.delta.revert(&result.buffer).unwrap();
            assert_eq!(reverted, base);
            drop(applied);
            drop(reverted);
            drop(result);
            drop(base);
            assert_eq!(arena.live_tiles(), 0, "leak in scenario {scenario}");
            arena.clear_pool();
        }
    }
}
