//! Immutable cel content and the shared content store.
//!
//! `CelContent` combines a content identifier with an immutable [`PixelBuffer`].
//! Linked cels reference the same content id; the store owns `Arc<CelContent>`
//! handles, so cloning a handle retains the content and dropping all handles
//! releases its tile references.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::color::PixelFormat;
use crate::util::{ContentId, CoreError, CoreResult, ErrorCode, JsonValue};

use super::buffer::{PixelBuffer, PixelView};
use super::tile::TileRef;

/// Immutable pixel content referenced by cels (`cnt_...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CelContent {
    id: ContentId,
    format: PixelFormat,
    width: u32,
    height: u32,
    buffer: PixelBuffer,
}

impl CelContent {
    /// Wraps an immutable buffer. Format and dimensions are derived from the buffer.
    pub fn new(id: ContentId, buffer: PixelBuffer) -> Self {
        let format = buffer.format();
        let width = buffer.width();
        let height = buffer.height();
        Self {
            id,
            format,
            width,
            height,
            buffer,
        }
    }

    /// Content identifier (`cnt_...`).
    pub fn id(&self) -> &ContentId {
        &self.id
    }

    /// Pixel format of the buffer.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Content width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Content height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Immutable pixel buffer.
    pub fn buffer(&self) -> &PixelBuffer {
        &self.buffer
    }

    /// Read-only view over the buffer.
    pub fn view(&self) -> PixelView<'_> {
        self.buffer.view()
    }

    /// Consumes the wrapper and returns the underlying buffer.
    pub fn into_buffer(self) -> PixelBuffer {
        self.buffer
    }

    /// Validates that the cached descriptor fields match the buffer.
    ///
    /// [`CelContent::new`] always satisfies this; the check is useful for
    /// validators and defensive diagnostics.
    pub fn validate(&self) -> CoreResult<()> {
        if self.format != self.buffer.format()
            || self.width != self.buffer.width()
            || self.height != self.buffer.height()
        {
            return Err(CoreError::new(
                ErrorCode::CorruptState,
                format!("CelContent {} descriptor does not match its PixelBuffer", self.id),
            )
            .with_details(JsonValue::object([
                ("contentId", self.id.as_str().into()),
                ("format", self.format.as_str().into()),
                ("bufferFormat", self.buffer.format().as_str().into()),
                ("width", self.width.into()),
                ("bufferWidth", self.buffer.width().into()),
                ("height", self.height.into()),
                ("bufferHeight", self.buffer.height().into()),
            ])));
        }
        Ok(())
    }
}

/// Map of [`ContentId`] to immutable [`CelContent`].
///
/// The store uses `Arc` for shared ownership: [`ContentStore::get`] exposes a
/// borrowed `Arc` and [`ContentStore::get_shared`] clones it (a retain). When
/// the store and all external handles are dropped, tile references held by the
/// content buffers are released by the arena.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentStore {
    contents: BTreeMap<ContentId, Arc<CelContent>>,
}

impl ContentStore {
    /// Creates an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts content, returning the previous content with the same id if any.
    pub fn insert(&mut self, content: CelContent) -> Option<Arc<CelContent>> {
        self.contents.insert(content.id.clone(), Arc::new(content))
    }

    /// Inserts an already shared content handle.
    pub fn insert_shared(&mut self, content: Arc<CelContent>) -> Option<Arc<CelContent>> {
        let id = content.id.clone();
        self.contents.insert(id, content)
    }

    /// Borrows the shared handle for `id` without changing its refcount.
    pub fn get(&self, id: &ContentId) -> Option<&Arc<CelContent>> {
        self.contents.get(id)
    }

    /// Clones the shared handle for `id` (increments the `Arc` refcount).
    pub fn get_shared(&self, id: &ContentId) -> Option<Arc<CelContent>> {
        self.contents.get(id).cloned()
    }

    /// Returns `true` if content with `id` exists.
    pub fn contains(&self, id: &ContentId) -> bool {
        self.contents.contains_key(id)
    }

    /// Removes content, returning its handle if it existed.
    pub fn remove(&mut self, id: &ContentId) -> Option<Arc<CelContent>> {
        self.contents.remove(id)
    }

    /// Number of stored contents.
    pub fn len(&self) -> usize {
        self.contents.len()
    }

    /// Returns `true` if the store has no contents.
    pub fn is_empty(&self) -> bool {
        self.contents.is_empty()
    }

    /// Iterates over contents in ascending `ContentId` order.
    pub fn iter(&self) -> impl Iterator<Item = (&ContentId, &Arc<CelContent>)> {
        self.contents.iter()
    }

    /// Content identifiers in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = &ContentId> {
        self.contents.keys()
    }

    /// Sum of stored tile bytes per buffer (shared tiles counted per buffer).
    pub fn logical_bytes(&self) -> u64 {
        self.contents
            .values()
            .map(|content| content.buffer.stored_bytes())
            .sum()
    }

    /// Bytes occupied by distinct tiles referenced by stored contents
    /// (de-duplicated across buffers and arenas).
    pub fn unique_bytes(&self) -> u64 {
        let mut seen: BTreeSet<(usize, TileRef)> = BTreeSet::new();
        let mut total = 0u64;
        for content in self.contents.values() {
            let buffer = &content.buffer;
            let arena_key = Arc::as_ptr(buffer.arena()) as usize;
            for &tile_ref in buffer.tile_map().values() {
                if !seen.insert((arena_key, tile_ref)) {
                    continue;
                }
                if let Some(tile) = buffer.arena().get(tile_ref) {
                    total += tile.byte_len() as u64;
                }
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::TileArena;

    fn cid(value: &str) -> ContentId {
        ContentId::parse(value).unwrap()
    }

    fn content(id: &str, arena: &Arc<TileArena>, raw: &[u8], width: u32, height: u32) -> CelContent {
        let buffer =
            PixelBuffer::from_raw(PixelFormat::Rgba8, width, height, 0, raw, Arc::clone(arena)).unwrap();
        CelContent::new(cid(id), buffer)
    }

    #[test]
    fn cel_content_metadata_and_validation() {
        let arena = Arc::new(TileArena::new());
        let raw = [1u8, 2, 3, 255, 0, 0, 0, 0, 4, 5, 6, 255, 0, 0, 0, 0];
        let content = content("cnt_1", &arena, &raw, 2, 2);
        assert_eq!(content.id(), &cid("cnt_1"));
        assert_eq!(content.format(), PixelFormat::Rgba8);
        assert_eq!((content.width(), content.height()), (2, 2));
        assert_eq!(content.buffer().width(), 2);
        assert_eq!(content.view().get_pixel(0, 0).unwrap().to_rgba(None).r, 1);
        content.validate().unwrap();
        let buffer = content.clone().into_buffer();
        assert_eq!(buffer.width(), 2);
        drop(buffer);
    }

    #[test]
    fn content_store_insert_get_remove_and_deterministic_iteration() {
        let arena = Arc::new(TileArena::new());
        let raw_a = [1u8, 2, 3, 255, 0, 0, 0, 0];
        let raw_b = [0u8; 8];
        let mut store = ContentStore::new();
        assert!(store.is_empty());
        assert!(store.insert(content("cnt_b", &arena, &raw_a, 2, 1)).is_none());
        assert!(store.insert(content("cnt_a", &arena, &raw_b, 2, 1)).is_none());
        assert!(store.insert(content("cnt_a", &arena, &raw_a, 2, 1)).is_some());
        assert_eq!(store.len(), 2);
        assert!(store.contains(&cid("cnt_a")));
        assert!(store.get(&cid("cnt_missing")).is_none());
        let ids: Vec<&str> = store.ids().map(ContentId::as_str).collect();
        assert_eq!(ids, vec!["cnt_a", "cnt_b"]);
        assert_eq!(store.iter().count(), 2);

        let shared = store.get_shared(&cid("cnt_a")).unwrap();
        assert!(Arc::ptr_eq(&shared, store.get(&cid("cnt_a")).unwrap()));
        assert_eq!(shared.buffer().to_raw(), raw_a);

        let old = store.insert_shared(shared.clone());
        assert!(old.is_some());
        assert_eq!(store.len(), 2);

        let removed = store.remove(&cid("cnt_b")).unwrap();
        assert_eq!(removed.id(), &cid("cnt_b"));
        assert!(!store.contains(&cid("cnt_b")));
        assert_eq!(store.len(), 1);
        drop(shared);
        drop(removed);
    }

    #[test]
    fn content_store_byte_accounting_deduplicates_shared_tiles() {
        let arena = Arc::new(TileArena::new());
        let mut raw = vec![0u8; 64 * 64 * 4];
        raw[0..4].copy_from_slice(&[1, 2, 3, 255]);
        let content = content("cnt_1", &arena, &raw, 64, 64);
        let buffer_clone = content.buffer().clone();
        let shared_content = CelContent::new(cid("cnt_2"), buffer_clone);
        let mut store = ContentStore::new();
        store.insert(content);
        store.insert(shared_content);
        // Both contents reference the same tile ref in the same arena.
        assert_eq!(store.logical_bytes(), 2 * 64 * 64 * 4);
        assert_eq!(store.unique_bytes(), 64 * 64 * 4); // 16 KiB
        assert_eq!(arena.live_tiles(), 1);
        drop(store);
        assert_eq!(arena.live_tiles(), 0);
    }
}
