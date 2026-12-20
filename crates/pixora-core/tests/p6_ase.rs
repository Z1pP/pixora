//! P6 ASE/ASEPRITE adapter tests: sample fixture import, round-trips in all
//! color modes, linked cels, textures/options, corruption and fuzz smoke.

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use pixora_core::color::{BlendMode, ColorMode, PixelFormat, Rgba8};
use pixora_core::formats::ase::{read_ase, write_ase, AseImport, AseReadOptions, AseWriteOptions};
use pixora_core::model::{
    Assets, BackgroundPreference, ColorSpace, Document, DocumentMetadata, DocumentSettings, Frame, GridSpec,
    Layer, LayerFlags, LayerKind, RgbColor, TagDirection,
};
use pixora_core::pixel::TileArena;
use pixora_core::policy::Policy;
use pixora_core::render::{Compositor, RenderBackground, RenderRequest};
use pixora_core::util::{DocumentId, ErrorCode, FrameId, JsonValue, LayerId, PaletteId};
use support::p2::*;
use support::*;

fn sample_ase_bytes() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.aseprite");
    std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn import_to_document(import: AseImport, policy: &Policy) -> Document {
    let AseImport { model, contents, .. } = import;
    model
        .into_document_with_policy(
            DocumentId::parse("doc_000001").unwrap(),
            1,
            contents,
            Arc::new(TileArena::new()),
            policy,
        )
        .unwrap()
}

fn render_all(doc: &Document) -> Vec<Vec<u8>> {
    doc.sprite
        .frames
        .iter()
        .map(|frame| {
            let request =
                RenderRequest::scene(frame.id.clone()).with_background(RenderBackground::Transparent);
            Compositor::render(doc, &request).unwrap().into_bytes()
        })
        .collect()
}

fn warning_codes(warnings: &[JsonValue]) -> Vec<String> {
    warnings
        .iter()
        .filter_map(|w| w.get("code").and_then(JsonValue::as_str).map(str::to_string))
        .collect()
}

fn cel_position(doc: &Document, layer_order_index: usize, frame_index: usize) -> (i32, i32, u8) {
    let layer_id = &doc.sprite.layers[layer_order_index].id;
    let frame_id = &doc.sprite.frames[frame_index].id;
    let cel = doc
        .sprite
        .cels
        .iter()
        .find(|c| &c.layer_id == layer_id && &c.frame_id == frame_id)
        .unwrap();
    (cel.x, cel.y, cel.opacity)
}

// ======================================================================
// Synthetic ASE builder
// ======================================================================

fn ase_string(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

fn layer_chunk_payload(
    flags: u16,
    kind: u16,
    child_level: u16,
    blend: u16,
    opacity: u8,
    name: &str,
    tileset_index: Option<u32>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&child_level.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&blend.to_le_bytes());
    out.push(opacity);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&ase_string(name));
    if let Some(index) = tileset_index {
        out.extend_from_slice(&index.to_le_bytes());
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn cel_raw_payload(layer: u16, x: i16, y: i16, opacity: u8, z: i16, w: u16, h: u16, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&layer.to_le_bytes());
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.push(opacity);
    out.extend_from_slice(&0u16.to_le_bytes()); // raw
    out.extend_from_slice(&z.to_le_bytes());
    out.extend_from_slice(&[0u8; 5]);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(raw);
    out
}

fn cel_linked_payload(layer: u16, x: i16, y: i16, opacity: u8, z: i16, target: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&layer.to_le_bytes());
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.push(opacity);
    out.extend_from_slice(&1u16.to_le_bytes()); // linked
    out.extend_from_slice(&z.to_le_bytes());
    out.extend_from_slice(&[0u8; 5]);
    out.extend_from_slice(&target.to_le_bytes());
    out
}

type FrameChunksSpec = (u16, Vec<(u16, Vec<u8>)>);

struct AseSpec {
    width: u16,
    height: u16,
    depth: u16,
    flags: u32,
    speed: u16,
    transparent_index: u8,
    ncolors: u16,
    frames: Vec<FrameChunksSpec>,
}

fn build_ase(spec: &AseSpec) -> Vec<u8> {
    let mut body = Vec::new();
    for (duration, chunks) in &spec.frames {
        let frame_start = body.len();
        body.extend_from_slice(&[0u8; 16]);
        for (kind, payload) in chunks {
            body.extend_from_slice(&((payload.len() + 6) as u32).to_le_bytes());
            body.extend_from_slice(&kind.to_le_bytes());
            body.extend_from_slice(payload);
        }
        let frame_len = (body.len() - frame_start) as u32;
        body[frame_start..frame_start + 4].copy_from_slice(&frame_len.to_le_bytes());
        body[frame_start + 4..frame_start + 6].copy_from_slice(&0xF1FAu16.to_le_bytes());
        let old_count = if chunks.len() <= u16::MAX as usize {
            chunks.len() as u16
        } else {
            0xFFFF
        };
        body[frame_start + 6..frame_start + 8].copy_from_slice(&old_count.to_le_bytes());
        body[frame_start + 8..frame_start + 10].copy_from_slice(&duration.to_le_bytes());
        body[frame_start + 12..frame_start + 16].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
    }
    let mut header = vec![0u8; 128];
    let file_size = (128 + body.len()) as u32;
    header[0..4].copy_from_slice(&file_size.to_le_bytes());
    header[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    header[6..8].copy_from_slice(&(spec.frames.len() as u16).to_le_bytes());
    header[8..10].copy_from_slice(&spec.width.to_le_bytes());
    header[10..12].copy_from_slice(&spec.height.to_le_bytes());
    header[12..14].copy_from_slice(&spec.depth.to_le_bytes());
    header[14..18].copy_from_slice(&spec.flags.to_le_bytes());
    header[18..20].copy_from_slice(&spec.speed.to_le_bytes());
    header[28] = spec.transparent_index;
    header[32..34].copy_from_slice(&spec.ncolors.to_le_bytes());
    header[34] = 1;
    header[35] = 1;
    let mut out = header;
    out.extend_from_slice(&body);
    out
}

// ======================================================================
// Sample fixture import
// ======================================================================

#[test]
fn ase_import_sample_fixture() {
    let bytes = sample_ase_bytes();
    assert_eq!(bytes.len(), 2136);
    let policy = Policy::for_tests();
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    assert!(import.warnings.is_empty(), "warnings: {:?}", import.warnings);
    let model = &import.model;
    assert_eq!(model.color_mode, ColorMode::Rgba);
    assert_eq!((model.canvas.width, model.canvas.height), (64, 64));
    assert_eq!((model.canvas.pixel_ratio.w, model.canvas.pixel_ratio.h), (1, 1));
    assert_eq!(model.frames.len(), 4);
    let durations: Vec<u16> = model.frames.iter().map(|f| f.duration_ms).collect();
    assert_eq!(durations, vec![120, 100, 160, 100]);

    assert_eq!(model.layers.len(), 3);
    let names: Vec<&str> = model.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, vec!["Background", "Hero", "FX"]);
    let opacities: Vec<u8> = model.layers.iter().map(|l| l.opacity).collect();
    assert_eq!(opacities, vec![255, 255, 200]);
    for layer in &model.layers {
        assert_eq!(layer.kind, LayerKind::Image);
        assert!(layer.flags.visible);
        assert!(!layer.flags.locked);
        assert_eq!(layer.blend_mode, BlendMode::Normal);
        assert!(layer.parent_id.is_none());
    }
    let orders: Vec<u32> = model.layers.iter().map(|l| l.order).collect();
    assert_eq!(orders, vec![0, 1, 2]);

    assert_eq!(model.tags.len(), 1);
    let tag = &model.tags[0];
    assert_eq!(tag.name, "bounce");
    assert_eq!(tag.start_frame_id, model.frames[0].id);
    assert_eq!(tag.end_frame_id, model.frames[3].id);
    assert_eq!(tag.direction, TagDirection::PingPong);
    assert_eq!(tag.repeat, 0);
    assert_eq!(tag.color, RgbColor::new(0xA7, 0xF0, 0x70));

    assert_eq!(model.palettes.len(), 1);
    let palette = &model.palettes[0];
    assert_eq!(palette.frame_id, model.frames[0].id);
    assert_eq!(palette.entries.len(), 16);
    assert_eq!(palette.entries[0].color, Rgba8::opaque(26, 28, 44));
    assert_eq!(palette.entries[0].name.as_deref(), Some("night"));
    assert_eq!(palette.entries[15].color, Rgba8::opaque(51, 60, 87));
    assert_eq!(palette.entries[5].name.as_deref(), Some("lime_hi"));
    assert_eq!(palette.entries[6].name.as_deref(), Some("slime_green"));
    assert_eq!(palette.entries[14].color, Rgba8::opaque(86, 108, 134));
    assert_eq!(palette.entries[14].name.as_deref(), Some("slate"));
    assert_eq!(palette.entries[15].color, Rgba8::opaque(51, 60, 87));
    assert_eq!(palette.entries[15].name, None);
    assert_eq!(palette.transparent_index, None);

    assert_eq!(import.contents.len(), 12);
    assert_eq!(model.cels.len(), 12);
    let hero_positions = [(10, 28), (22, 24), (34, 28), (46, 24)];
    let fx_positions = [(8, 18), (20, 14), (32, 18), (44, 14)];
    for frame_index in 0..4 {
        let (bg_x, bg_y, _) = cel_position(&document_from_model(&import), 0, frame_index);
        assert_eq!((bg_x, bg_y), (0, 0));
        let (hero_x, hero_y, hero_opacity) = cel_position(&document_from_model(&import), 1, frame_index);
        assert_eq!((hero_x, hero_y), hero_positions[frame_index]);
        assert_eq!(hero_opacity, 255);
        let (fx_x, fx_y, fx_opacity) = cel_position(&document_from_model(&import), 2, frame_index);
        assert_eq!((fx_x, fx_y), fx_positions[frame_index]);
        assert_eq!(fx_opacity, 255);
    }

    // Model builds a valid document and renders all frames.
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    let doc = import_to_document(import, &policy);
    doc.validate(&policy).unwrap();
    assert_eq!(doc.sprite.canvas.width, 64);
    let renders = render_all(&doc);
    assert_eq!(renders.len(), 4);
    assert!(renders.iter().all(|r| r.len() == 64 * 64 * 4));
    // Frames differ visually (hero and FX move).
    assert_ne!(renders[0], renders[1]);
}

fn document_from_model(import: &AseImport) -> Document {
    import
        .model
        .clone()
        .into_document_with_policy(
            DocumentId::parse("doc_000001").unwrap(),
            1,
            import.contents.clone(),
            Arc::new(TileArena::new()),
            &Policy::for_tests(),
        )
        .unwrap()
}

#[test]
fn ase_sample_export_roundtrip_renders_identically() {
    let bytes = sample_ase_bytes();
    let policy = Policy::for_tests();
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    let doc1 = import_to_document(import, &policy);
    let renders1 = render_all(&doc1);

    let export = write_ase(&doc1, &AseWriteOptions::default()).unwrap();
    assert_eq!(export.frame_count, 4);
    assert_eq!(export.layer_count, 3);
    assert_eq!(export.cel_count, 12);
    assert_eq!(export.tags_written, 1);
    assert_eq!(export.palettes_written, 1);
    assert_eq!(export.layers_written, 3);
    assert_eq!(export.cels_written, 12);
    assert!(!export.bytes.is_empty());

    let import2 = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
    let doc2 = import_to_document(import2, &policy);
    let renders2 = render_all(&doc2);
    assert_eq!(renders1, renders2);
    assert_eq!(doc2.sprite.layers.len(), 3);
    assert_eq!(doc2.sprite.frames.len(), 4);
    assert_eq!(doc2.sprite.tags.len(), 1);
    assert_eq!(doc2.sprite.tags[0].name, "bounce");
    assert_eq!(doc2.sprite.tags[0].direction, TagDirection::PingPong);
    assert_eq!(doc2.sprite.tags[0].color, RgbColor::new(0xA7, 0xF0, 0x70));
    assert_eq!(doc2.sprite.layers[2].opacity, 200);
    let palette = &doc2.sprite.palette_set.palettes[0];
    assert_eq!(palette.entries.len(), 16);
    assert_eq!(palette.entries[0].name.as_deref(), Some("night"));
    assert_eq!(palette.entries[5].name.as_deref(), Some("lime_hi"));
}

// ======================================================================
// Round-trips (RGBA / Indexed / Grayscale) and linked cels
// ======================================================================

type LayerPropTuple = (String, u8, String, bool, bool, bool, bool);

#[test]
fn ase_roundtrip_all_color_modes_preserves_layers_and_render() {
    let policy = Policy::for_tests();
    for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
        let (mut doc, _) = fixture(mode);
        // ASE has no clipping-layer flag; disable clipping for a lossless
        // structural comparison (rendering still exercises groups).
        for layer in &mut doc.sprite.layers {
            layer.clipping = false;
        }
        doc.validate(&policy).unwrap();
        let renders1 = render_all(&doc);
        let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
        let codes = warning_codes(&export.warnings);
        assert!(codes.contains(&"METADATA_NOT_EXPORTED".to_string()), "{codes:?}");
        let import = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
        let doc2 = import_to_document(import, &policy);
        doc2.validate(&policy).unwrap();
        assert_eq!(doc2.sprite.color_mode, mode);
        assert_eq!(doc2.sprite.canvas.width, doc.sprite.canvas.width);
        assert_eq!(doc2.sprite.canvas.height, doc.sprite.canvas.height);
        assert_eq!(doc2.sprite.layers.len(), doc.sprite.layers.len(), "{mode:?}");
        // Layer properties round-trip.
        let props = |d: &Document| -> BTreeMap<String, LayerPropTuple> {
            d.sprite
                .layers
                .iter()
                .map(|l| {
                    (
                        l.name.clone(),
                        (
                            l.kind.as_str().to_string(),
                            l.opacity,
                            l.blend_mode.as_str().to_string(),
                            l.flags.visible,
                            l.flags.locked,
                            l.flags.background,
                            l.clipping,
                        ),
                    )
                })
                .collect()
        };
        assert_eq!(props(&doc2), props(&doc), "layer props differ for {mode:?}");
        // Group tree is restored via child levels.
        let group = doc
            .sprite
            .layers
            .iter()
            .find(|l| l.kind == LayerKind::Group)
            .unwrap();
        let group2 = doc2.sprite.layers.iter().find(|l| l.name == group.name).unwrap();
        let children: Vec<&str> = doc
            .sprite
            .layers
            .iter()
            .filter(|l| l.parent_id.as_ref() == Some(&group.id))
            .map(|l| l.name.as_str())
            .collect();
        let children2: Vec<&str> = doc2
            .sprite
            .layers
            .iter()
            .filter(|l| l.parent_id.as_ref() == Some(&group2.id))
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(children2, children, "children differ for {mode:?}");
        // Frames/durations/tags.
        let durations1: Vec<u16> = doc.sprite.frames.iter().map(|f| f.duration_ms).collect();
        let durations2: Vec<u16> = doc2.sprite.frames.iter().map(|f| f.duration_ms).collect();
        assert_eq!(durations2, durations1);
        assert_eq!(doc2.sprite.tags.len(), 1);
        let t1 = &doc.sprite.tags[0];
        let t2 = &doc2.sprite.tags[0];
        assert_eq!(t2.name, t1.name);
        assert_eq!(t2.direction, t1.direction);
        assert_eq!(t2.repeat, t1.repeat);
        assert_eq!(t2.color, t1.color);
        // Palettes.
        assert_eq!(doc2.sprite.palette_set.palettes.len(), 1);
        let p1 = &doc.sprite.palette_set.palettes[0];
        let p2 = &doc2.sprite.palette_set.palettes[0];
        let colors1: Vec<Rgba8> = p1.entries.iter().map(|e| e.color).collect();
        let colors2: Vec<Rgba8> = p2.entries.iter().map(|e| e.color).collect();
        assert_eq!(colors2, colors1);
        let names2: Vec<Option<&str>> = p2.entries.iter().map(|e| e.name.as_deref()).collect();
        let names1: Vec<Option<&str>> = p1.entries.iter().map(|e| e.name.as_deref()).collect();
        assert_eq!(names2, names1);
        assert_eq!(p2.transparent_index, p1.transparent_index);
        // Cels rendered identically.
        let renders2 = render_all(&doc2);
        assert_eq!(
            renders2, renders1,
            "render mismatch after ASE roundtrip for {mode:?}"
        );
    }
}

fn two_frame_doc(second_x: i32) -> Document {
    let mut doc = empty_doc(ColorMode::Rgba, 8, 8);
    doc.metadata = DocumentMetadata::default();
    doc.settings = DocumentSettings {
        snap_to_grid: false,
        background_preference: BackgroundPreference::Checker,
        user_data: None,
    };
    insert_rgba_solid(&mut doc, "cnt_1", 2, 2, Rgba8::opaque(255, 0, 0));
    doc.sprite
        .frames
        .push(Frame::new(FrameId::parse("frm_2").unwrap(), 80));
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 1, 1, 255, 0);
    push_cel(&mut doc, "lyr_1", "frm_2", "cnt_1", second_x, 1, 255, 0);
    doc
}

#[test]
fn ase_links_identical_cels_and_detaches_moved_ones() {
    let policy = Policy::for_tests();
    // Same layer, content and placement -> linked cel (type 1) on export.
    let doc = two_frame_doc(1);
    doc.validate(&policy).unwrap();
    let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
    let import = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.contents.len(), 1, "identical cel must be a linked cel");
    assert_eq!(import.model.cels.len(), 2);
    assert_eq!(
        import.model.cels[0].content_id, import.model.cels[1].content_id,
        "linked cels share a ContentId"
    );
    assert_eq!((import.model.cels[0].x, import.model.cels[0].y), (1, 1));
    assert_eq!((import.model.cels[1].x, import.model.cels[1].y), (1, 1));
    let doc1 = import_to_document(import, &policy);
    assert_eq!(render_all(&doc1), render_all(&doc));

    // Different placement -> independent cel (type 2) with correct positions.
    let doc = two_frame_doc(4);
    doc.validate(&policy).unwrap();
    let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
    let import = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.contents.len(), 2, "moved cel must not be linked");
    let positions: Vec<(i32, i32)> = import.model.cels.iter().map(|c| (c.x, c.y)).collect();
    assert!(positions.contains(&(1, 1)) && positions.contains(&(4, 1)));
    assert_ne!(import.model.cels[0].content_id, import.model.cels[1].content_id);
}

#[test]
fn ase_imports_forward_linked_cel_with_target_placement() {
    let spec = AseSpec {
        width: 4,
        height: 4,
        depth: 32,
        flags: 1,
        speed: 100,
        transparent_index: 0,
        ncolors: 0,
        frames: vec![
            (
                100,
                vec![
                    (0x2004, layer_chunk_payload(3, 0, 0, 0, 255, "L", None)),
                    (0x2005, cel_linked_payload(0, 9, 9, 111, 0, 1)),
                ],
            ),
            (
                50,
                vec![(
                    0x2005,
                    cel_raw_payload(
                        0,
                        1,
                        2,
                        255,
                        0,
                        2,
                        2,
                        &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255],
                    ),
                )],
            ),
        ],
    };
    let bytes = build_ase(&spec);
    let policy = Policy::for_tests();
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.contents.len(), 1);
    assert_eq!(import.model.cels.len(), 2);
    assert_eq!(import.model.cels[0].content_id, import.model.cels[1].content_id);
    // Both cels inherit the target frame's placement/opacity.
    for cel in &import.model.cels {
        assert_eq!((cel.x, cel.y, cel.opacity), (1, 2, 255));
    }
    let doc = import_to_document(import, &policy);
    doc.validate(&policy).unwrap();
    let renders = render_all(&doc);
    assert_eq!(renders[0], renders[1]);
}

#[test]
fn ase_write_validation_errors_and_tilemaps() {
    // Out-of-range cel x / y / zIndex -> VALUE_OUT_OF_RANGE.
    for (x, y, z) in [(40_000, 0, 0), (0, -40_000, 0), (0, 0, 70_000)] {
        let mut doc = two_frame_doc(1);
        doc.sprite.cels[0].x = x;
        doc.sprite.cels[0].y = y;
        doc.sprite.cels[0].z_index = z;
        let err = write_ase(&doc, &AseWriteOptions::default()).err().unwrap();
        assert_eq!(err.code, ErrorCode::ValueOutOfRange, "case {x},{y},{z}");
    }
    // Missing content -> FORMAT_CORRUPT.
    let mut doc = two_frame_doc(1);
    doc.contents = pixora_core::pixel::ContentStore::new();
    let err = write_ase(&doc, &AseWriteOptions::default()).err().unwrap();
    assert_eq!(err.code, ErrorCode::FormatCorrupt);

    // Tilemap layer without tileset -> UNSUPPORTED_LAYER unless skipped.
    let mut doc = two_frame_doc(1);
    let tilemap_id = LayerId::parse("lyr_tiles").unwrap();
    let mut tilemap = Layer::new(tilemap_id.clone(), LayerKind::Tilemap, "Tiles", 1);
    tilemap.flags = LayerFlags::default();
    doc.sprite.layers.push(tilemap);
    doc.sprite.grid = GridSpec::default();
    doc.sprite.assets = Assets::default();
    let err = write_ase(&doc, &AseWriteOptions::default()).err().unwrap();
    assert_eq!(err.code, ErrorCode::UnsupportedLayer);
    let export = write_ase(
        &doc,
        &AseWriteOptions {
            skip_unsupported_layers: true,
        },
    )
    .unwrap();
    assert!(warning_codes(&export.warnings).contains(&"UNSUPPORTED_LAYER_SKIPPED".to_string()));
    assert_eq!(export.layer_count, 1);
    let import = read_ase(&export.bytes, &Policy::for_tests(), &AseReadOptions::default()).unwrap();
    assert!(import.model.layers.iter().all(|l| l.kind != LayerKind::Tilemap));
}

#[test]
fn ase_tilemap_layer_import_and_options() {
    let policy = Policy::for_tests();
    let spec = AseSpec {
        width: 8,
        height: 8,
        depth: 32,
        flags: 1,
        speed: 100,
        transparent_index: 0,
        ncolors: 0,
        frames: vec![(
            100,
            vec![(0x2004, layer_chunk_payload(3, 2, 0, 0, 255, "Tiles", Some(0)))],
        )],
    };
    let bytes = build_ase(&spec);
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.model.layers.len(), 1);
    assert_eq!(import.model.layers[0].kind, LayerKind::Tilemap);
    assert_eq!(import.model.layers[0].name, "Tiles");

    // skip tilemaps + allow_partial -> empty fallback layer + warning.
    let import = read_ase(
        &bytes,
        &policy,
        &AseReadOptions {
            import_tilemaps: false,
            allow_partial: true,
            ..AseReadOptions::default()
        },
    )
    .unwrap();
    assert!(warning_codes(&import.warnings).contains(&"TILEMAP_UNRESOLVED".to_string()));
    assert_eq!(import.model.layers.len(), 1);
    assert_eq!(import.model.layers[0].kind, LayerKind::Image);

    // keep_groups=false flattens groups with a warning.
    let (doc, _) = fixture(ColorMode::Rgba);
    let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
    let import = read_ase(
        &export.bytes,
        &policy,
        &AseReadOptions {
            keep_groups: false,
            ..AseReadOptions::default()
        },
    )
    .unwrap();
    assert!(warning_codes(&import.warnings).contains(&"GROUP_PROPERTIES_DROPPED".to_string()));
    assert!(import.model.layers.iter().all(|l| l.kind != LayerKind::Group));
    assert!(import.model.layers.iter().all(|l| l.parent_id.is_none()));

    // preserve_indexed=false converts indexed cels to RGBA.
    let (doc, _) = fixture(ColorMode::Indexed);
    let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
    let import = read_ase(
        &export.bytes,
        &policy,
        &AseReadOptions {
            preserve_indexed: false,
            ..AseReadOptions::default()
        },
    )
    .unwrap();
    assert!(warning_codes(&import.warnings).contains(&"INDEXED_TO_RGBA".to_string()));
    assert_eq!(import.model.color_mode, ColorMode::Rgba);
    assert!(import.model.palettes.is_empty());
    for descriptor in &import.model.contents {
        assert_eq!(descriptor.format, PixelFormat::Rgba8);
    }
    let content = import.contents.iter().next().unwrap().1;
    assert_eq!(content.buffer().format(), PixelFormat::Rgba8);
}

// ======================================================================
// Palettes (per-frame changes, old chunks), color profile, user data
// ======================================================================

#[test]
fn ase_old_palette_chunks_and_palette_changes_per_frame() {
    let policy = Policy::for_tests();
    // Old 0x0011 palette with 6-bit components, two frames.
    let mut old_palette = Vec::new();
    old_palette.extend_from_slice(&1u16.to_le_bytes());
    old_palette.push(0); // skip
    old_palette.push(2); // count
    old_palette.extend_from_slice(&[0, 0, 0, 63, 21, 0]);
    let spec = AseSpec {
        width: 4,
        height: 4,
        depth: 8,
        flags: 1,
        speed: 100,
        transparent_index: 0,
        ncolors: 2,
        frames: vec![
            (
                100,
                vec![
                    (0x0011, old_palette.clone()),
                    (0x2004, layer_chunk_payload(3, 0, 0, 0, 255, "Layer", None)),
                ],
            ),
            (
                100,
                vec![(0x2004, layer_chunk_payload(3, 0, 0, 0, 255, "Extra", None))],
            ),
        ],
    };
    let bytes = build_ase(&spec);
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.model.color_mode, ColorMode::Indexed);
    // Old palette scales 6-bit values to 8-bit.
    let palette = &import.model.palettes[0];
    assert_eq!(palette.entries.len(), 2);
    assert_eq!(palette.entries[1].color, Rgba8::opaque(255, 85, 0));
    assert_eq!(palette.transparent_index, Some(0));

    // Per-frame palette chunks via the exporter.
    let mut doc = empty_doc(ColorMode::Indexed, 4, 4);
    let frame2 = FrameId::parse("frm_2").unwrap();
    doc.sprite.frames.push(Frame::new(frame2.clone(), 90));
    let palette1 = pixora_core::color::Palette::new(
        PaletteId::parse("pal_1").unwrap(),
        FrameId::parse("frm_1").unwrap(),
        vec![
            pixora_core::color::PaletteEntry::new(Rgba8::TRANSPARENT),
            pixora_core::color::PaletteEntry::named(Rgba8::opaque(255, 0, 0), "red"),
        ],
        Some(0),
    );
    let palette2 = pixora_core::color::Palette::new(
        PaletteId::parse("pal_2").unwrap(),
        frame2.clone(),
        vec![
            pixora_core::color::PaletteEntry::new(Rgba8::TRANSPARENT),
            pixora_core::color::PaletteEntry::new(Rgba8::opaque(0, 0, 255)),
        ],
        Some(0),
    );
    doc.sprite.palette_set = pixora_core::color::PaletteSet {
        palettes: vec![palette1, palette2],
        active_palette_id: Some(PaletteId::parse("pal_1").unwrap()),
    };
    doc.validate(&policy).unwrap();
    let export = write_ase(&doc, &AseWriteOptions::default()).unwrap();
    assert_eq!(
        export.palettes_written, 2,
        "palette change at frame 2 must be written"
    );
    let import = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.model.palettes.len(), 2);
    assert_eq!(
        import.model.palettes[0].frame_id,
        FrameId::parse("frm_000001").unwrap()
    );
    assert_eq!(
        import.model.palettes[1].frame_id,
        FrameId::parse("frm_000002").unwrap()
    );
    assert_eq!(
        import.model.palettes[0].entries[1].color,
        Rgba8::opaque(255, 0, 0)
    );
    assert_eq!(
        import.model.palettes[1].entries[1].color,
        Rgba8::opaque(0, 0, 255)
    );
}

#[test]
fn ase_color_profile_and_user_data_chunks() {
    let policy = Policy::for_tests();
    // Color profile type 2 (ICC) with raw bytes.
    let mut profile = Vec::new();
    profile.extend_from_slice(&2u16.to_le_bytes()); // ICC
    profile.extend_from_slice(&0u16.to_le_bytes()); // flags
    profile.extend_from_slice(&0i32.to_le_bytes()); // gamma
    profile.extend_from_slice(&[0u8; 8]);
    let icc = b"FAKE-ICC-PROFILE";
    profile.extend_from_slice(&(icc.len() as u32).to_le_bytes());
    profile.extend_from_slice(icc);

    // Sprite user data: flags=1 (text) + string.
    let mut user_data = Vec::new();
    user_data.extend_from_slice(&1u32.to_le_bytes());
    user_data.extend_from_slice(&ase_string("hello"));

    let spec = AseSpec {
        width: 4,
        height: 4,
        depth: 32,
        flags: 1,
        speed: 100,
        transparent_index: 0,
        ncolors: 0,
        frames: vec![(
            100,
            vec![
                (0x2007, profile),
                (0x2020, user_data),
                (0x2004, layer_chunk_payload(3, 0, 0, 0, 255, "L", None)),
            ],
        )],
    };
    let bytes = build_ase(&spec);
    let import = read_ase(&bytes, &policy, &AseReadOptions::default()).unwrap();
    let ase_ext = import
        .model
        .metadata
        .extensions
        .as_ref()
        .and_then(|e| e.get("ase"))
        .unwrap();
    let raw_chunks = ase_ext.get("rawChunks").unwrap().as_array().unwrap();
    assert_eq!(raw_chunks.len(), 1);
    assert_eq!(raw_chunks[0].get("type").unwrap().as_i64(), Some(0x2007));
    assert_eq!(
        raw_chunks[0].get("icc_bytes").unwrap().as_i64(),
        Some(icc.len() as i64)
    );
    let user_data = ase_ext.get("userData").unwrap().as_array().unwrap();
    assert_eq!(user_data.len(), 1);
    assert_eq!(user_data[0].get("subject").unwrap().as_str(), Some("sprite"));
    assert_eq!(
        user_data[0].get("value").unwrap().get("text").unwrap().as_str(),
        Some("hello")
    );

    // Export preserves raw chunks (ICC) by re-emitting them.
    let export = write_ase(&doc_from_import(&import, &policy), &AseWriteOptions::default()).unwrap();
    let import2 = read_ase(&export.bytes, &policy, &AseReadOptions::default()).unwrap();
    let raw2 = import2
        .model
        .metadata
        .extensions
        .as_ref()
        .and_then(|e| e.get("ase"))
        .and_then(|a| a.get("rawChunks"))
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(raw2.len(), 1);
    assert_eq!(raw2[0].get("type").unwrap().as_i64(), Some(0x2007));

    // Fixed sRGB color profile sets colorSpace.
    let mut srgb_profile = Vec::new();
    srgb_profile.extend_from_slice(&1u16.to_le_bytes());
    srgb_profile.extend_from_slice(&0u16.to_le_bytes());
    srgb_profile.extend_from_slice(&0i32.to_le_bytes());
    srgb_profile.extend_from_slice(&[0u8; 8]);
    let spec = AseSpec {
        width: 4,
        height: 4,
        depth: 32,
        flags: 1,
        speed: 100,
        transparent_index: 0,
        ncolors: 0,
        frames: vec![(
            100,
            vec![
                (0x2007, srgb_profile),
                (0x2004, layer_chunk_payload(3, 0, 0, 0, 255, "L", None)),
            ],
        )],
    };
    let import = read_ase(&build_ase(&spec), &policy, &AseReadOptions::default()).unwrap();
    assert_eq!(import.model.color_space, ColorSpace::Srgb);
}

fn doc_from_import(import: &AseImport, policy: &Policy) -> Document {
    import
        .model
        .clone()
        .into_document_with_policy(
            DocumentId::parse("doc_000001").unwrap(),
            1,
            import.contents.clone(),
            Arc::new(TileArena::new()),
            policy,
        )
        .unwrap()
}

// ======================================================================
// Corruption, limits and fuzz smoke
// ======================================================================

#[test]
fn ase_corrupt_and_unsupported_inputs() {
    let policy = Policy::for_tests();
    let valid = sample_ase_bytes();
    for cut in [
        0usize,
        1,
        100,
        127,
        128,
        130,
        200,
        0x80 + 10,
        valid.len() / 2,
        valid.len() - 1,
    ] {
        let err = read_ase(&valid[..cut], &policy, &AseReadOptions::default()).err();
        assert!(err.is_some(), "truncation at {cut} must fail");
    }
    // Bad magic.
    let mut bad = valid.clone();
    bad[4] = 0;
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FormatCorrupt
    );
    // Unsupported color depth.
    let mut bad = valid.clone();
    bad[12..14].copy_from_slice(&24u16.to_le_bytes());
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FormatUnsupported
    );
    // Frame magic.
    let mut bad = valid.clone();
    bad[132] ^= 0xFF;
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FormatCorrupt
    );
    // Chunk size exceeds frame boundary.
    let mut bad = valid.clone();
    bad[0x90..0x94].copy_from_slice(&0x1000u32.to_le_bytes());
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FormatCorrupt
    );
    // Zlib stream corruption inside a cel.
    let mut bad = valid.clone();
    bad[0x1C9] ^= 0xFF;
    let err = read_ase(&bad, &policy, &AseReadOptions::default()).err().unwrap();
    assert_eq!(err.code, ErrorCode::FormatCorrupt);
    // Huge cel dimensions exceed decompression limit.
    let mut bad = valid.clone();
    bad[0x1C5..0x1C7].copy_from_slice(&4096u16.to_le_bytes());
    bad[0x1C7..0x1C9].copy_from_slice(&4096u16.to_le_bytes());
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::LimitExceeded
    );
    // Tag range out of bounds.
    let mut bad = valid.clone();
    // Tags chunk payload starts at 0x186 + 6; count/future = 10 bytes; first tag's `to` at +2.
    let tag_to = 0x186 + 6 + 10 + 2;
    bad[tag_to..tag_to + 2].copy_from_slice(&10u16.to_le_bytes());
    assert_eq!(
        read_ase(&bad, &policy, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::FormatCorrupt
    );
    // Policy canvas pixel limit.
    let mut tiny = Policy::for_tests();
    tiny.limits.max_canvas_pixels = 100;
    assert_eq!(
        read_ase(&valid, &tiny, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::LimitExceeded
    );
    // Policy file size limit.
    let mut tiny = Policy::for_tests();
    tiny.limits.max_file_bytes = 100;
    assert_eq!(
        read_ase(&valid, &tiny, &AseReadOptions::default())
            .err()
            .unwrap()
            .code,
        ErrorCode::LimitExceeded
    );
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[test]
fn ase_read_survives_random_and_mutated_bytes() {
    let policy = Policy::for_tests();
    let mut rng = SplitMix64(0xA5E0_1111_2222_3333);
    for len in [0usize, 1, 6, 64, 127, 128, 200, 512, 2048] {
        for _ in 0..8 {
            let data: Vec<u8> = (0..len).map(|_| (rng.next() & 0xFF) as u8).collect();
            let _ = read_ase(&data, &policy, &AseReadOptions::default());
        }
    }
    let valid = sample_ase_bytes();
    for _ in 0..120 {
        let mut mutated = valid.clone();
        let flips = 1 + (rng.next() % 4) as usize;
        for _ in 0..flips {
            let pos = (rng.next() as usize) % mutated.len();
            mutated[pos] ^= (rng.next() & 0xFF) as u8;
        }
        if rng.next().is_multiple_of(4) {
            let cut = (rng.next() as usize) % mutated.len();
            mutated.truncate(cut);
        }
        let _ = read_ase(&mutated, &policy, &AseReadOptions::default());
        let _ = read_ase(
            &mutated,
            &policy,
            &AseReadOptions {
                allow_partial: true,
                ..AseReadOptions::default()
            },
        );
    }
}
