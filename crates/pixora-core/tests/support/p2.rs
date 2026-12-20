//! P2 test helpers: deterministic ports and document/pixel builders.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pixora_core::color::{BlendMode, ColorMode, Palette, PaletteEntry, PaletteSet, PixelFormat, Rgba8};
use pixora_core::model::{CanvasSpec, Cel, Document, Frame, GridSpec, Layer, LayerKind, Selection, Sprite};
use pixora_core::pixel::{CelContent, PixelBuffer, TileArena};
use pixora_core::policy::Policy;
use pixora_core::ports::{Clock, IdGenerator};
use pixora_core::util::{ContentId, FrameId, IdKind, LayerId};

/// Deterministic id generator local to core tests (`cnt_0001`, `lyr_0001`, ...).
#[derive(Debug, Default)]
pub struct FixedIds {
    counters: Mutex<BTreeMap<IdKind, u64>>,
}

impl FixedIds {
    pub fn new() -> Self {
        Self::default()
    }
}

impl IdGenerator for FixedIds {
    fn next_suffix(&self, kind: IdKind) -> String {
        let mut counters = self.counters.lock().unwrap();
        let counter = counters.entry(kind).or_insert(0);
        *counter += 1;
        format!("{:04}", *counter)
    }
}

/// Deterministic clock starting at a fixed millisecond timestamp.
#[derive(Clone, Debug)]
pub struct FixedClock {
    now_ms: Arc<AtomicU64>,
}

impl FixedClock {
    pub fn new(start_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(start_ms)),
        }
    }

    pub fn advance_ms(&self, delta: u64) {
        self.now_ms.fetch_add(delta, Ordering::SeqCst);
    }

    pub fn set_ms(&self, value: u64) {
        self.now_ms.store(value, Ordering::SeqCst);
    }
}

impl Clock for FixedClock {
    fn now_unix_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// Valid empty document with one root image layer `lyr_1` and one frame `frm_1`.
pub fn empty_doc(mode: ColorMode, width: u32, height: u32) -> Document {
    let arena = Arc::new(TileArena::new());
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), mode);
    sprite.layers = vec![Layer::new(
        LayerId::parse("lyr_1").unwrap(),
        LayerKind::Image,
        "Layer 1",
        0,
    )];
    let frame_id = FrameId::parse("frm_1").unwrap();
    sprite.frames = vec![Frame::new(frame_id.clone(), 100)];
    if mode == ColorMode::Indexed {
        let palette = Palette {
            id: pixora_core::util::PaletteId::parse("pal_1").unwrap(),
            frame_id: frame_id.clone(),
            entries: vec![
                PaletteEntry::new(Rgba8::TRANSPARENT),
                PaletteEntry::new(Rgba8::opaque(255, 0, 0)),
                PaletteEntry::new(Rgba8::opaque(0, 255, 0)),
                PaletteEntry::new(Rgba8::opaque(0, 0, 255)),
                PaletteEntry::new(Rgba8::opaque(255, 255, 255)),
                PaletteEntry::new(Rgba8::new(255, 255, 0, 128)),
            ],
            name: None,
            source: None,
            transparent_index: Some(0),
        };
        let id = palette.id.clone();
        sprite.palette_set = PaletteSet {
            palettes: vec![palette],
            active_palette_id: Some(id),
        };
    }
    sprite.grid = GridSpec::default();
    let mut document = Document::new(
        pixora_core::util::DocumentId::parse("doc_1").unwrap(),
        sprite,
        pixora_core::pixel::ContentStore::new(),
        arena,
    );
    document.selection = Selection::empty(width, height);
    document
}

/// Builds an RGBA8 buffer from row-major pixels.
pub fn rgba_buffer(arena: &Arc<TileArena>, width: u32, height: u32, pixels: &[Rgba8]) -> PixelBuffer {
    let mut raw = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        raw.extend_from_slice(&pixel.to_array());
    }
    PixelBuffer::from_raw(PixelFormat::Rgba8, width, height, 0, &raw, Arc::clone(arena)).unwrap()
}

/// Builds an RGBA8 buffer filled with one color.
pub fn rgba_solid(arena: &Arc<TileArena>, width: u32, height: u32, color: Rgba8) -> PixelBuffer {
    let pixels = vec![color; (width as usize) * (height as usize)];
    rgba_buffer(arena, width, height, &pixels)
}

/// Builds an Indexed8 buffer from indices.
pub fn indexed_buffer(
    arena: &Arc<TileArena>,
    width: u32,
    height: u32,
    indices: &[u8],
    transparent_index: u8,
) -> PixelBuffer {
    PixelBuffer::from_raw(
        PixelFormat::Indexed8,
        width,
        height,
        transparent_index,
        indices,
        Arc::clone(arena),
    )
    .unwrap()
}

/// Builds a Gray8A buffer from `(value, alpha)` pixels.
pub fn gray_buffer(arena: &Arc<TileArena>, width: u32, height: u32, pixels: &[(u8, u8)]) -> PixelBuffer {
    let mut raw = Vec::with_capacity(pixels.len() * 2);
    for (value, alpha) in pixels {
        raw.push(*value);
        raw.push(*alpha);
    }
    PixelBuffer::from_raw(PixelFormat::Gray8a, width, height, 0, &raw, Arc::clone(arena)).unwrap()
}

/// Inserts content into the document store and returns its `Arc`.
pub fn insert_content(document: &mut Document, id: &str, buffer: PixelBuffer) -> Arc<CelContent> {
    let content_id = ContentId::parse(id).unwrap();
    document
        .contents
        .insert(CelContent::new(content_id.clone(), buffer));
    document.contents.get_shared(&content_id).unwrap()
}

/// Builds a solid RGBA8 buffer from the document arena and inserts it.
pub fn insert_rgba_solid(
    document: &mut Document,
    id: &str,
    width: u32,
    height: u32,
    color: Rgba8,
) -> Arc<CelContent> {
    let buffer = rgba_solid(&document.tile_arena, width, height, color);
    insert_content(document, id, buffer)
}

/// Builds an RGBA8 pixel buffer from the document arena and inserts it.
pub fn insert_rgba_pixels(
    document: &mut Document,
    id: &str,
    width: u32,
    height: u32,
    pixels: &[Rgba8],
) -> Arc<CelContent> {
    let buffer = rgba_buffer(&document.tile_arena, width, height, pixels);
    insert_content(document, id, buffer)
}

/// Builds an Indexed8 buffer from the document arena and inserts it.
pub fn insert_indexed(
    document: &mut Document,
    id: &str,
    width: u32,
    height: u32,
    indices: &[u8],
    transparent_index: u8,
) -> Arc<CelContent> {
    let buffer = indexed_buffer(&document.tile_arena, width, height, indices, transparent_index);
    insert_content(document, id, buffer)
}

/// Builds a Gray8A buffer from the document arena and inserts it.
pub fn insert_gray(
    document: &mut Document,
    id: &str,
    width: u32,
    height: u32,
    pixels: &[(u8, u8)],
) -> Arc<CelContent> {
    let buffer = gray_buffer(&document.tile_arena, width, height, pixels);
    insert_content(document, id, buffer)
}

/// Adds a cel referencing existing content.
#[allow(clippy::too_many_arguments)]
pub fn push_cel(
    document: &mut Document,
    layer: &str,
    frame: &str,
    content: &str,
    x: i32,
    y: i32,
    opacity: u8,
    z_index: i32,
) {
    document.sprite.cels.push(Cel {
        layer_id: LayerId::parse(layer).unwrap(),
        frame_id: FrameId::parse(frame).unwrap(),
        content_id: ContentId::parse(content).unwrap(),
        x,
        y,
        opacity,
        z_index,
    });
}

/// Policy with small, fast limits for history/render tests.
pub fn p2_policy() -> Policy {
    Policy::for_tests()
}

/// Default blend mode helper.
pub fn normal() -> BlendMode {
    BlendMode::Normal
}
