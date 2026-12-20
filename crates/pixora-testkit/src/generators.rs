//! Seeded deterministic generators for pixel buffers and documents (P1-08).
//!
//! Generators use [`SplitMix64`] and [`DeterministicIdGenerator`] so repeated
//! calls with the same seed produce byte-identical inputs. They are intended for
//! property tests, golden tests and benchmarks in later stages.

use std::sync::Arc;

use pixora_core::color::{BlendMode, ColorMode, Palette, PaletteEntry, PaletteSet, PixelFormat, Rgba8};
use pixora_core::model::{
    CanvasSpec, Cel, Document, Frame, FrameTag, GridSpec, Layer, LayerKind, RgbColor, Sprite, TagDirection,
};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::policy::Policy;
use pixora_core::ports::IdGenerator;
use pixora_core::util::{CoreError, CoreResult, JsonValue};

use crate::ids::DeterministicIdGenerator;
use crate::rng::SplitMix64;

/// Deterministic pixel and color generator.
#[derive(Clone, Debug)]
pub struct PixelGen {
    rng: SplitMix64,
}

impl PixelGen {
    /// Creates a generator with the given seed.
    pub fn new(seed: u64) -> Self {
        Self {
            rng: SplitMix64::new(seed),
        }
    }

    /// Returns the next pseudo-random byte.
    pub fn next_u8(&mut self) -> u8 {
        (self.rng.next_u32() >> 8) as u8
    }

    /// Creates a random RGBA8 buffer.
    ///
    /// Each pixel is fully transparent with probability `transparent_percent`
    /// (clamped to `0..=100`) and an opaque random color otherwise.
    pub fn rgba_buffer(
        &mut self,
        width: u32,
        height: u32,
        transparent_percent: u8,
        arena: Arc<TileArena>,
    ) -> CoreResult<PixelBuffer> {
        let pixels = u64::from(width) * u64::from(height);
        let percent = u32::from(transparent_percent.min(100));
        let mut raw = Vec::with_capacity(usize::try_from(pixels).unwrap_or(0).saturating_mul(4));
        for _ in 0..pixels {
            if percent > 0 && self.rng.range_u32(0, 100) < percent {
                raw.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                raw.extend_from_slice(&[self.next_u8(), self.next_u8(), self.next_u8(), 255]);
            }
        }
        PixelBuffer::from_raw(PixelFormat::Rgba8, width, height, 0, &raw, arena)
    }

    /// Creates a random Indexed8 buffer with indices in `0..palette_entries`.
    ///
    /// `palette_entries` must be in `1..=256`. Empty pixels use
    /// `transparent_index`; non-transparent pixels receive a random valid index.
    pub fn indexed_buffer(
        &mut self,
        width: u32,
        height: u32,
        palette_entries: u16,
        transparent_percent: u8,
        transparent_index: u8,
        arena: Arc<TileArena>,
    ) -> CoreResult<PixelBuffer> {
        if !(1..=256).contains(&palette_entries) {
            return Err(CoreError::invalid_argument(format!(
                "palette_entries must be in 1..=256, got {palette_entries}"
            ))
            .with_details(JsonValue::object([(
                "palette_entries",
                u32::from(palette_entries).into(),
            )])));
        }
        let pixels = u64::from(width) * u64::from(height);
        let percent = u32::from(transparent_percent.min(100));
        let entries = u32::from(palette_entries);
        let mut raw = Vec::with_capacity(usize::try_from(pixels).unwrap_or(0));
        for _ in 0..pixels {
            if percent > 0 && self.rng.range_u32(0, 100) < percent {
                raw.push(transparent_index);
            } else {
                raw.push(self.rng.range_u32(0, entries) as u8);
            }
        }
        PixelBuffer::from_raw(
            PixelFormat::Indexed8,
            width,
            height,
            transparent_index,
            &raw,
            arena,
        )
    }

    /// Creates a random Gray8A buffer. Empty pixels are `(0, 0)`; opaque pixels
    /// have a random gray value and alpha in `128..=255`.
    pub fn gray_buffer(
        &mut self,
        width: u32,
        height: u32,
        transparent_percent: u8,
        arena: Arc<TileArena>,
    ) -> CoreResult<PixelBuffer> {
        let pixels = u64::from(width) * u64::from(height);
        let percent = u32::from(transparent_percent.min(100));
        let mut raw = Vec::with_capacity(usize::try_from(pixels).unwrap_or(0).saturating_mul(2));
        for _ in 0..pixels {
            if percent > 0 && self.rng.range_u32(0, 100) < percent {
                raw.extend_from_slice(&[0, 0]);
            } else {
                let value = self.next_u8();
                let alpha = 128 + self.rng.range_u32(0, 128) as u8;
                raw.extend_from_slice(&[value, alpha]);
            }
        }
        PixelBuffer::from_raw(PixelFormat::Gray8a, width, height, 0, &raw, arena)
    }

    /// Returns `count` opaque random RGBA colors (useful for quantization inputs).
    pub fn rgba_colors(&mut self, count: usize) -> Vec<Rgba8> {
        (0..count)
            .map(|_| Rgba8::opaque(self.next_u8(), self.next_u8(), self.next_u8()))
            .collect()
    }
}

/// Deterministic document generator.
///
/// The generated documents are valid under `Policy::production_defaults()` and
/// have canonical collection order (layers in tree order, cels ordered by frame
/// then layer, one palette, one tag covering all frames).
#[derive(Debug)]
pub struct DocGen {
    rng: SplitMix64,
    ids: DeterministicIdGenerator,
}

impl DocGen {
    /// Creates a document generator with the given seed.
    pub fn new(seed: u64) -> Self {
        Self {
            rng: SplitMix64::new(seed),
            ids: DeterministicIdGenerator::new(),
        }
    }

    /// Returns the deterministic id generator used by this document generator.
    pub fn ids(&self) -> &DeterministicIdGenerator {
        &self.ids
    }

    fn random_opaque(&mut self) -> Rgba8 {
        Rgba8::opaque(
            self.rng.next_u32() as u8,
            self.rng.next_u32() as u8,
            self.rng.next_u32() as u8,
        )
    }

    /// Generates a valid document with the requested canvas, frames and root image layers.
    ///
    /// `frame_count` and `layer_count` must be at least 1. Each cel content is
    /// generated at `min(width, 64) × min(height, 64)` with random pixels, a
    /// deterministic placement offset and opacity. Roughly a quarter of the
    /// `(layer, frame)` cells are left empty.
    pub fn document(
        &mut self,
        mode: ColorMode,
        width: u32,
        height: u32,
        frame_count: u16,
        layer_count: u16,
    ) -> CoreResult<Document> {
        if width == 0 || height == 0 {
            return Err(CoreError::invalid_argument(format!(
                "Generated canvas must be positive, got {width}x{height}"
            )));
        }
        if frame_count == 0 {
            return Err(CoreError::invalid_argument(
                "Generated document requires at least one frame",
            ));
        }
        if layer_count == 0 {
            return Err(CoreError::invalid_argument(
                "Generated document requires at least one layer",
            ));
        }

        let arena = Arc::new(TileArena::new());
        let mut contents = ContentStore::new();
        let mut pixel_gen = PixelGen::new(self.rng.next_u64());

        let mut layers = Vec::with_capacity(usize::from(layer_count));
        for index in 0..layer_count {
            let id = self.ids.next_layer_id();
            let mut layer = Layer::new(
                id,
                LayerKind::Image,
                format!("Layer {}", index + 1),
                u32::from(index),
            );
            if index % 3 == 2 {
                layer.opacity = 160 + self.rng.range_u32(0, 96) as u8;
                layer.blend_mode = BlendMode::Normal;
            }
            layers.push(layer);
        }

        let mut frames = Vec::with_capacity(usize::from(frame_count));
        for _ in 0..frame_count {
            let id = self.ids.next_frame_id();
            let duration = 80 + self.rng.range_u32(0, 41) as u16;
            frames.push(Frame::new(id, duration));
        }

        const INDEXED_ENTRIES: u16 = 16;
        let palette = match mode {
            ColorMode::Indexed => {
                let mut entries = Vec::with_capacity(usize::from(INDEXED_ENTRIES));
                entries.push(PaletteEntry::new(Rgba8::TRANSPARENT));
                for _ in 1..INDEXED_ENTRIES {
                    entries.push(PaletteEntry::new(self.random_opaque()));
                }
                Palette {
                    id: self.ids.next_palette_id(),
                    frame_id: frames[0].id.clone(),
                    entries,
                    name: Some("Generated".to_string()),
                    source: None,
                    transparent_index: Some(0),
                }
            }
            ColorMode::Rgba | ColorMode::Grayscale => {
                let entries = (0..8).map(|_| PaletteEntry::new(self.random_opaque())).collect();
                Palette {
                    id: self.ids.next_palette_id(),
                    frame_id: frames[0].id.clone(),
                    entries,
                    name: Some("Generated Reference".to_string()),
                    source: None,
                    transparent_index: None,
                }
            }
        };

        let content_width = width.min(64);
        let content_height = height.min(64);
        let mut cels = Vec::new();
        for (frame_index, frame) in frames.iter().enumerate() {
            for (layer_index, layer) in layers.iter().enumerate() {
                // Deterministically leave ~25% of cells empty, but always keep the first cell.
                let keep_first = frame_index == 0 && layer_index == 0;
                if !keep_first && self.rng.range_u32(0, 100) < 25 {
                    continue;
                }
                let content_id = self.ids.next_content_id();
                let buffer = match mode {
                    ColorMode::Rgba => {
                        pixel_gen.rgba_buffer(content_width, content_height, 35, Arc::clone(&arena))?
                    }
                    ColorMode::Indexed => pixel_gen.indexed_buffer(
                        content_width,
                        content_height,
                        INDEXED_ENTRIES,
                        35,
                        0,
                        Arc::clone(&arena),
                    )?,
                    ColorMode::Grayscale => {
                        pixel_gen.gray_buffer(content_width, content_height, 35, Arc::clone(&arena))?
                    }
                };
                contents.insert(CelContent::new(content_id.clone(), buffer));
                let x = self.rng.range_i32(-4, 5);
                let y = self.rng.range_i32(-4, 5);
                let opacity = 160 + self.rng.range_u32(0, 96) as u8;
                cels.push(Cel {
                    layer_id: layer.id.clone(),
                    frame_id: frame.id.clone(),
                    content_id,
                    x,
                    y,
                    opacity,
                    z_index: 0,
                });
            }
        }

        let palette_id = palette.id.clone();
        let tag = FrameTag {
            id: self.ids.next_tag_id(),
            name: "all".to_string(),
            start_frame_id: frames[0].id.clone(),
            end_frame_id: frames[frames.len() - 1].id.clone(),
            direction: TagDirection::Forward,
            repeat: 0,
            color: RgbColor::new(255, 170, 0),
            user_data: None,
        };

        let mut sprite = Sprite::new(CanvasSpec::new(width, height), mode);
        sprite.layers = layers;
        sprite.frames = frames;
        sprite.cels = cels;
        sprite.tags = vec![tag];
        sprite.palette_set = PaletteSet {
            palettes: vec![palette],
            active_palette_id: Some(palette_id),
        };
        sprite.grid = GridSpec::default();

        let mut document = Document::new(self.ids.next_document_id(), sprite, contents, arena);
        document.metadata.title = Some(format!("Generated {mode:?} {width}x{height}"));
        document.metadata.app_version = Some("testkit".to_string());
        document.validate(&Policy::production_defaults())?;
        Ok(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixora_core::model::ModelIr;
    use pixora_core::pixel::PixelDraft;

    #[test]
    fn pixel_gen_is_deterministic_and_format_correct() {
        let arena = Arc::new(TileArena::new());
        let mut a = PixelGen::new(42);
        let mut b = PixelGen::new(42);
        let rgba_a = a.rgba_buffer(17, 9, 30, Arc::clone(&arena)).unwrap();
        let rgba_b = b.rgba_buffer(17, 9, 30, Arc::clone(&arena)).unwrap();
        assert_eq!(rgba_a, rgba_b);
        assert_eq!(rgba_a.to_raw(), rgba_b.to_raw());
        assert_eq!((rgba_a.width(), rgba_a.height()), (17, 9));
        let mut c = PixelGen::new(43);
        let rgba_c = c.rgba_buffer(17, 9, 30, Arc::clone(&arena)).unwrap();
        assert_ne!(rgba_a.to_raw(), rgba_c.to_raw());

        let indexed = PixelGen::new(7)
            .indexed_buffer(70, 5, 16, 25, 3, Arc::clone(&arena))
            .unwrap();
        assert_eq!(indexed.format(), PixelFormat::Indexed8);
        assert_eq!(indexed.empty_value(), 3);
        assert!(indexed.to_raw().iter().all(|&value| value < 16));

        let gray = PixelGen::new(9)
            .gray_buffer(5, 70, 20, Arc::clone(&arena))
            .unwrap();
        assert_eq!(gray.format(), PixelFormat::Gray8a);
        assert_eq!(gray.to_raw().len(), 5 * 70 * 2);

        assert!(PixelGen::new(1).rgba_buffer(0, 4, 0, Arc::clone(&arena)).is_err());
        assert!(PixelGen::new(1).gray_buffer(3, 0, 0, Arc::clone(&arena)).is_err());
        assert!(PixelGen::new(1)
            .indexed_buffer(2, 2, 0, 0, 0, Arc::clone(&arena))
            .is_err());
        assert!(PixelGen::new(1)
            .indexed_buffer(2, 2, 257, 0, 0, Arc::clone(&arena))
            .is_err());
        assert_eq!(PixelGen::new(2).rgba_colors(4).len(), 4);
    }

    #[test]
    fn doc_gen_is_deterministic_and_valid_for_all_modes() {
        for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
            let mut gen_a = DocGen::new(2026);
            let mut gen_b = DocGen::new(2026);
            let doc_a = gen_a.document(mode, 40, 30, 3, 4).unwrap();
            let doc_b = gen_b.document(mode, 40, 30, 3, 4).unwrap();
            assert_eq!(doc_a, doc_b);
            assert_eq!(doc_a.to_ir().to_json_string(), doc_b.to_ir().to_json_string());
            doc_a.validate(&Policy::production_defaults()).unwrap();
            doc_a.validate(&Policy::for_tests()).unwrap();
            assert_eq!(doc_a.sprite.frames.len(), 3);
            assert_eq!(doc_a.sprite.layers.len(), 4);
            assert!(!doc_a.sprite.tags.is_empty());
            assert_eq!(doc_a.sprite.palette_set.palettes.len(), 1);
            assert!(!doc_a.contents.is_empty());

            // Generated documents round-trip through ModelIr.
            let ir = doc_a.to_ir();
            let parsed = ModelIr::from_json_with_policy(&ir.to_json(), &Policy::for_tests()).unwrap();
            let rebuilt = parsed
                .into_document_with_policy(
                    doc_a.id.clone(),
                    doc_a.revision,
                    doc_a.contents.clone(),
                    Arc::clone(&doc_a.tile_arena),
                    &Policy::for_tests(),
                )
                .unwrap();
            assert_eq!(rebuilt, doc_a);
        }
    }

    #[test]
    fn doc_gen_rejects_invalid_dimensions_and_different_seeds_differ() {
        let mut gen = DocGen::new(1);
        assert!(gen.document(ColorMode::Rgba, 0, 10, 1, 1).is_err());
        assert!(gen.document(ColorMode::Rgba, 10, 0, 1, 1).is_err());
        assert!(gen.document(ColorMode::Rgba, 10, 10, 0, 1).is_err());
        assert!(gen.document(ColorMode::Rgba, 10, 10, 1, 0).is_err());

        let doc_a = DocGen::new(100)
            .document(ColorMode::Indexed, 16, 16, 2, 2)
            .unwrap();
        let doc_b = DocGen::new(101)
            .document(ColorMode::Indexed, 16, 16, 2, 2)
            .unwrap();
        assert_ne!(doc_a.to_ir().to_json(), doc_b.to_ir().to_json());
    }

    #[test]
    fn generated_documents_can_be_edited_with_pixel_draft() {
        let mut gen = DocGen::new(77);
        let doc = gen.document(ColorMode::Rgba, 32, 32, 1, 1).unwrap();
        let first_content_id = doc.sprite.cels[0].content_id.clone();
        let content = doc.contents.get(&first_content_id).unwrap();
        let mut draft = PixelDraft::new(content.buffer());
        let pixel = pixora_core::color::PixelValue::Rgba(Rgba8::opaque(1, 2, 3));
        draft.set_pixel(0, 0, pixel).unwrap();
        let result = draft.finish(true);
        assert_eq!(result.buffer.get_pixel(0, 0), Some(pixel));
        assert!(!result.buffer.is_empty());
    }
}
