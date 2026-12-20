//! Immutable tiles, tile geometry and the reference-counted tile arena.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::color::PixelFormat;
use crate::util::{CoreError, CoreResult, JsonValue};

/// Side length of a storage tile in pixels (fixed constant of v1.0, hidden behind [`TileGeometry`]).
pub const TILE_SIZE: u32 = 64;

/// Tile coordinate inside a pixel buffer (`tx = x / 64`, `ty = y / 64`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    /// Tile column.
    pub tx: u32,
    /// Tile row.
    pub ty: u32,
}

/// Geometric helpers hiding the concrete tile size from callers.
#[derive(Clone, Copy, Debug)]
pub struct TileGeometry;

impl TileGeometry {
    /// Tile side in pixels.
    pub const TILE_SIZE: u32 = TILE_SIZE;

    /// Number of tile columns needed for `width` pixels.
    pub const fn tiles_x(width: u32) -> u32 {
        width.div_ceil(TILE_SIZE)
    }

    /// Number of tile rows needed for `height` pixels.
    pub const fn tiles_y(height: u32) -> u32 {
        height.div_ceil(TILE_SIZE)
    }

    /// Tile containing pixel `(x, y)`.
    pub const fn tile_key(x: u32, y: u32) -> TileKey {
        TileKey {
            tx: x / TILE_SIZE,
            ty: y / TILE_SIZE,
        }
    }

    /// Top-left pixel of a tile inside the buffer.
    pub const fn tile_origin(key: TileKey) -> (u32, u32) {
        (key.tx * TILE_SIZE, key.ty * TILE_SIZE)
    }

    /// Pixel dimensions of a tile clipped to the buffer bounds (edge tiles may be smaller).
    pub const fn tile_size_at(key: TileKey, buffer_width: u32, buffer_height: u32) -> (u32, u32) {
        let x0 = key.tx * TILE_SIZE;
        let y0 = key.ty * TILE_SIZE;
        if x0 >= buffer_width || y0 >= buffer_height {
            return (0, 0);
        }
        let w = buffer_width - x0;
        let h = buffer_height - y0;
        (
            if w < TILE_SIZE { w } else { TILE_SIZE },
            if h < TILE_SIZE { h } else { TILE_SIZE },
        )
    }

    /// Returns `true` if the tile lies inside a `width × height` buffer.
    pub const fn key_in_bounds(key: TileKey, width: u32, height: u32) -> bool {
        key.tx < Self::tiles_x(width) && key.ty < Self::tiles_y(height)
    }
}

/// Immutable tile contents. `width`/`height` are `1..=64`; `bytes` length is
/// validated by `PixelBuffer` against the pixel format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    width: u16,
    height: u16,
    bytes: Vec<u8>,
}

impl Tile {
    /// Creates a tile, validating dimensions. Byte length is validated by the caller.
    pub fn new(width: u16, height: u16, bytes: Vec<u8>) -> CoreResult<Self> {
        let side = TILE_SIZE as u16;
        if width == 0 || height == 0 || width > side || height > side {
            return Err(CoreError::invalid_argument(format!(
                "Invalid tile dimensions {width}x{height}; expected 1..={side}"
            ))
            .with_details(JsonValue::object([
                ("width", width.into()),
                ("height", height.into()),
                ("max", u64::from(side).into()),
            ])));
        }
        Ok(Self { width, height, bytes })
    }

    /// Tile width in pixels.
    pub fn width(&self) -> u16 {
        self.width
    }

    /// Tile height in pixels.
    pub fn height(&self) -> u16 {
        self.height
    }

    /// Raw pixel bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Byte length of the tile payload.
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

/// Opaque reference to a tile stored in a [`TileArena`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileRef {
    index: u32,
    generation: u32,
}

impl TileRef {
    /// Arena slot index (diagnostics/tests).
    pub fn index(self) -> u32 {
        self.index
    }

    /// Arena slot generation (diagnostics/tests).
    pub fn generation(self) -> u32 {
        self.generation
    }
}

/// Snapshot of tile arena counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArenaStats {
    /// Number of live tile slots holding a tile.
    pub live_tiles: u64,
    /// Bytes held by live tiles.
    pub live_bytes: u64,
    /// Number of recycled buffers in the pool.
    pub pool_buffers: u64,
    /// Bytes held by recycled buffers in the pool.
    pub pool_bytes: u64,
    /// Cumulative allocations.
    pub allocations: u64,
    /// Cumulative frees (references reaching zero).
    pub frees: u64,
    /// Cumulative `retain` calls.
    pub retains: u64,
    /// Cumulative `release` calls.
    pub releases: u64,
}

const MAX_POOL_BUFFERS: u64 = 256;
const MAX_POOL_BYTES: u64 = 8 * 1024 * 1024;

struct Slot {
    generation: u32,
    refs: u32,
    tile: Option<Arc<Tile>>,
}

#[derive(Default)]
struct ArenaInner {
    slots: Vec<Slot>,
    free: Vec<u32>,
    pool: BTreeMap<usize, Vec<Vec<u8>>>,
    pool_buffers: u64,
    pool_bytes: u64,
    live_tiles: u64,
    live_bytes: u64,
    allocations: u64,
    frees: u64,
    retains: u64,
    releases: u64,
}

impl ArenaInner {
    fn take_pooled_buffer(&mut self, len: usize) -> Vec<u8> {
        if let Some(bucket) = self.pool.get_mut(&len) {
            if let Some(buffer) = bucket.pop() {
                if bucket.is_empty() {
                    self.pool.remove(&len);
                }
                self.pool_buffers = self.pool_buffers.saturating_sub(1);
                self.pool_bytes = self.pool_bytes.saturating_sub(len as u64);
                return buffer;
            }
        }
        Vec::with_capacity(len)
    }

    fn recycle_buffer(&mut self, bytes: Vec<u8>) {
        let len = bytes.len();
        if self.pool_buffers >= MAX_POOL_BUFFERS
            || self.pool_bytes.saturating_add(len as u64) > MAX_POOL_BYTES
        {
            return;
        }
        self.pool_bytes += len as u64;
        self.pool_buffers += 1;
        self.pool.entry(len).or_default().push(bytes);
    }

    fn valid_slot(&self, tile_ref: TileRef) -> Option<&Slot> {
        let slot = self.slots.get(tile_ref.index as usize)?;
        if slot.generation != tile_ref.generation || slot.refs == 0 || slot.tile.is_none() {
            None
        } else {
            Some(slot)
        }
    }
}

/// Reference-counted storage for immutable [`Tile`]s.
///
/// The arena validates every [`TileRef`] by index + generation. References are
/// owned by `PixelBuffer`s: cloning a buffer retains its tiles, dropping it
/// releases them. When the last reference is released, the tile bytes may be
/// recycled into a bounded buffer pool.
pub struct TileArena {
    inner: Mutex<ArenaInner>,
}

impl Default for TileArena {
    fn default() -> Self {
        Self::new()
    }
}

impl TileArena {
    /// Creates an empty arena.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ArenaInner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ArenaInner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stores a tile and returns an owned reference (`refs = 1`).
    pub fn alloc(&self, tile: Tile) -> TileRef {
        let mut inner = self.lock();
        let index = if let Some(index) = inner.free.pop() {
            let slot = &mut inner.slots[index as usize];
            slot.generation = slot.generation.wrapping_add(1);
            if slot.generation == 0 {
                slot.generation = 1;
            }
            index
        } else {
            let index = u32::try_from(inner.slots.len()).expect("tile arena slot overflow");
            inner.slots.push(Slot {
                generation: 1,
                refs: 0,
                tile: None,
            });
            index
        };
        let slot = &mut inner.slots[index as usize];
        let tile_ref = TileRef {
            index,
            generation: slot.generation,
        };
        let len = tile.bytes.len() as u64;
        slot.refs = 1;
        slot.tile = Some(Arc::new(tile));
        inner.live_tiles += 1;
        inner.live_bytes += len;
        inner.allocations += 1;
        tile_ref
    }

    /// Allocates a tile from raw bytes using a pooled buffer when possible.
    pub fn alloc_tile(
        &self,
        format: PixelFormat,
        width: u16,
        height: u16,
        data: &[u8],
    ) -> CoreResult<TileRef> {
        let expected = usize::from(width) * usize::from(height) * format.bytes_per_pixel() as usize;
        if data.len() != expected {
            return Err(CoreError::invalid_argument(format!(
                "Tile data length mismatch: expected {expected} bytes for {width}x{height} {}, got {}",
                format.as_str(),
                data.len()
            )));
        }
        let mut bytes = {
            let mut inner = self.lock();
            inner.take_pooled_buffer(expected)
        };
        bytes.clear();
        bytes.extend_from_slice(data);
        let tile = Tile::new(width, height, bytes)?;
        Ok(self.alloc(tile))
    }

    /// Returns a handle to the tile. The returned `Arc` keeps the bytes alive
    /// even if all arena references are released while it is held.
    pub fn get(&self, tile_ref: TileRef) -> Option<Arc<Tile>> {
        let inner = self.lock();
        inner.valid_slot(tile_ref).and_then(|slot| slot.tile.clone())
    }

    /// Increments the reference count. Returns `false` for stale/invalid handles.
    pub fn retain(&self, tile_ref: TileRef) -> bool {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let Some(slot) = inner.slots.get_mut(tile_ref.index as usize) else {
            return false;
        };
        if slot.generation != tile_ref.generation || slot.refs == 0 || slot.tile.is_none() {
            return false;
        }
        slot.refs = slot.refs.saturating_add(1);
        inner.retains += 1;
        true
    }

    /// Decrements the reference count. Returns `true` if this call released the
    /// last reference (the slot becomes free and reused handles become stale).
    pub fn release(&self, tile_ref: TileRef) -> bool {
        let mut inner = self.lock();
        let Some(slot_index) = inner.slots.get(tile_ref.index as usize).and_then(|slot| {
            if slot.generation == tile_ref.generation && slot.refs > 0 && slot.tile.is_some() {
                Some(tile_ref.index as usize)
            } else {
                None
            }
        }) else {
            return false;
        };
        inner.releases += 1;
        let slot = &mut inner.slots[slot_index];
        slot.refs -= 1;
        if slot.refs > 0 {
            return false;
        }
        let tile = slot.tile.take();
        if let Some(tile) = tile {
            let len = tile.bytes.len() as u64;
            inner.live_tiles = inner.live_tiles.saturating_sub(1);
            inner.live_bytes = inner.live_bytes.saturating_sub(len);
            if let Ok(tile) = Arc::try_unwrap(tile) {
                inner.recycle_buffer(tile.bytes);
            }
        }
        inner.free.push(tile_ref.index);
        inner.frees += 1;
        true
    }

    /// Current arena counters.
    pub fn stats(&self) -> ArenaStats {
        let inner = self.lock();
        ArenaStats {
            live_tiles: inner.live_tiles,
            live_bytes: inner.live_bytes,
            pool_buffers: inner.pool_buffers,
            pool_bytes: inner.pool_bytes,
            allocations: inner.allocations,
            frees: inner.frees,
            retains: inner.retains,
            releases: inner.releases,
        }
    }

    /// Bytes held by live tiles.
    pub fn live_bytes(&self) -> u64 {
        self.lock().live_bytes
    }

    /// Number of live tiles.
    pub fn live_tiles(&self) -> u64 {
        self.lock().live_tiles
    }

    /// Permanently clears the buffer pool (useful in tests/diagnostics).
    pub fn clear_pool(&self) {
        let mut inner = self.lock();
        inner.pool.clear();
        inner.pool_buffers = 0;
        inner.pool_bytes = 0;
    }
}

impl std::fmt::Debug for TileArena {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileArena").field("stats", &self.stats()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::PixelBuffer;
    use crate::util::ErrorCode;

    fn tile(w: u16, h: u16, bpp: usize, fill: u8) -> Tile {
        Tile::new(w, h, vec![fill; usize::from(w) * usize::from(h) * bpp]).unwrap()
    }

    #[test]
    fn tile_geometry_helpers() {
        assert_eq!(TILE_SIZE, 64);
        assert_eq!(TileGeometry::tiles_x(1), 1);
        assert_eq!(TileGeometry::tiles_x(64), 1);
        assert_eq!(TileGeometry::tiles_x(65), 2);
        assert_eq!(TileGeometry::tiles_y(129), 3);
        assert_eq!(TileGeometry::tile_key(0, 0), TileKey { tx: 0, ty: 0 });
        assert_eq!(TileGeometry::tile_key(63, 64), TileKey { tx: 0, ty: 1 });
        assert_eq!(TileGeometry::tile_key(128, 127), TileKey { tx: 2, ty: 1 });
        assert_eq!(TileGeometry::tile_origin(TileKey { tx: 2, ty: 1 }), (128, 64));
        assert_eq!(
            TileGeometry::tile_size_at(TileKey { tx: 0, ty: 0 }, 100, 70),
            (64, 64)
        );
        assert_eq!(
            TileGeometry::tile_size_at(TileKey { tx: 1, ty: 1 }, 100, 70),
            (36, 6)
        );
        assert_eq!(
            TileGeometry::tile_size_at(TileKey { tx: 3, ty: 0 }, 100, 70),
            (0, 0)
        );
        assert!(TileGeometry::key_in_bounds(TileKey { tx: 1, ty: 1 }, 100, 70));
        assert!(!TileGeometry::key_in_bounds(TileKey { tx: 2, ty: 0 }, 100, 70));
    }

    #[test]
    fn tile_dimension_validation() {
        assert!(Tile::new(64, 64, vec![0; 64 * 64 * 4]).is_ok());
        for (w, h) in [(0, 1), (1, 0), (65, 1), (1, 65)] {
            let err = Tile::new(w, h, vec![]).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument);
        }
        let t = tile(1, 1, 4, 9);
        assert_eq!(t.width(), 1);
        assert_eq!(t.height(), 1);
        assert_eq!(t.bytes(), &[9, 9, 9, 9]);
        assert_eq!(t.byte_len(), 4);
    }

    #[test]
    fn alloc_retain_release_and_generation_reuse() {
        let arena = TileArena::new();
        let r1 = arena.alloc(tile(4, 4, 4, 1));
        assert_eq!(arena.live_tiles(), 1);
        assert_eq!(arena.live_bytes(), 64);
        let handle = arena.get(r1).unwrap();
        assert_eq!(handle.bytes()[0], 1);
        // Reader holds an Arc: releasing the last arena reference frees the slot
        // but the Arc data stays alive for the reader.
        assert!(arena.release(r1));
        assert!(!arena.retain(r1));
        assert!(arena.get(r1).is_none());
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
        assert_eq!(handle.bytes()[0], 1);
        assert!(arena.get(r1).is_none());
        drop(handle);

        // Slot reuse bumps generation so the old handle is stale.
        let r2 = arena.alloc(tile(4, 4, 4, 2));
        assert_eq!(r2.index(), r1.index());
        assert_ne!(r2.generation(), r1.generation());
        assert!(arena.get(r1).is_none());
        assert_eq!(arena.get(r2).unwrap().bytes()[0], 2);
        assert!(!arena.retain(r1));
        assert!(!arena.release(r1));

        // Retain/release with multiple owners.
        assert!(arena.retain(r2));
        assert!(!arena.release(r2));
        assert!(arena.get(r2).is_some());
        assert!(arena.release(r2));
        assert!(arena.get(r2).is_none());
        assert!(!arena.release(r2)); // double release is ignored
        let stats = arena.stats();
        assert_eq!(stats.allocations, 2);
        assert_eq!(stats.frees, 2);
        assert_eq!(stats.retains, 1);
        assert_eq!(stats.live_tiles, 0);
    }

    #[test]
    fn allocation_uses_pool_and_bounds_cache() {
        let arena = TileArena::new();
        let data = vec![7u8; 16 * 4];
        let r1 = arena.alloc_tile(PixelFormat::Rgba8, 4, 4, &data).unwrap();
        let r2 = arena.alloc_tile(PixelFormat::Rgba8, 4, 4, &data).unwrap();
        assert_ne!(r1, r2);
        assert!(arena.release(r1));
        let stats = arena.stats();
        assert_eq!(stats.pool_buffers, 1);
        assert_eq!(stats.pool_bytes, 64);
        let r3 = arena.alloc_tile(PixelFormat::Rgba8, 4, 4, &data).unwrap();
        assert_eq!(arena.stats().pool_buffers, 0);
        assert_eq!(arena.stats().pool_bytes, 0);
        assert_eq!(arena.get(r3).unwrap().bytes(), &data[..]);
        assert!(arena.release(r2));
        assert!(arena.release(r3));
        // Pool is bounded.
        for _ in 0..(MAX_POOL_BUFFERS + 10) {
            let r = arena.alloc(tile(1, 1, 4, 0));
            assert!(arena.release(r));
        }
        let stats = arena.stats();
        assert!(stats.pool_buffers <= MAX_POOL_BUFFERS);
        arena.clear_pool();
        assert_eq!(arena.stats().pool_buffers, 0);
    }

    #[test]
    fn arena_is_send_sync_and_supports_concurrent_alloc_release() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<TileArena>();
        assert_send_sync::<PixelBuffer>();

        let arena = Arc::new(TileArena::new());
        let mut handles = Vec::new();
        for thread_index in 0..4u8 {
            let arena = Arc::clone(&arena);
            handles.push(std::thread::spawn(move || {
                let mut refs = Vec::new();
                for i in 0..100u32 {
                    let data = vec![thread_index.wrapping_add(i as u8); 16 * 4];
                    let tile_ref = arena.alloc_tile(PixelFormat::Rgba8, 4, 4, &data).unwrap();
                    refs.push(tile_ref);
                }
                assert_eq!(arena.get(refs[0]).unwrap().bytes()[0], thread_index);
                let mut freed = 0u32;
                for tile_ref in refs {
                    if arena.release(tile_ref) {
                        freed += 1;
                    }
                }
                assert_eq!(freed, 100);
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(arena.live_tiles(), 0);
        assert_eq!(arena.live_bytes(), 0);
        assert_eq!(arena.stats().allocations, 400);
        assert_eq!(arena.stats().frees, 400);
    }

    #[test]
    fn alloc_tile_validates_length_and_format() {
        let arena = TileArena::new();
        let err = arena
            .alloc_tile(PixelFormat::Rgba8, 2, 2, &[0u8; 15])
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let indexed = arena
            .alloc_tile(PixelFormat::Indexed8, 2, 2, &[1, 2, 3, 4])
            .unwrap();
        let gray = arena
            .alloc_tile(PixelFormat::Gray8a, 2, 2, &[1, 2, 3, 4, 5, 6, 7, 8])
            .unwrap();
        assert_eq!(arena.get(indexed).unwrap().bytes(), &[1, 2, 3, 4]);
        assert_eq!(arena.get(gray).unwrap().byte_len(), 8);
        assert!(arena.release(indexed));
        assert!(arena.release(gray));
    }
}
