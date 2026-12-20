//! Shared builders for P1 integration tests (model, validation and ModelIr).
#![allow(dead_code)] // Each integration test binary uses a different subset of helpers.

pub mod p2;

use std::sync::Arc;

use pixora_core::color::{ColorMode, Palette, PaletteEntry, PaletteSet, Rgba8};
use pixora_core::geometry::BitMask;
use pixora_core::model::{
    BackgroundPreference, CanvasSpec, Cel, ColorSpace, Document, DocumentMetadata, DocumentSettings, Frame,
    FrameTag, GridSpec, Layer, LayerFlags, LayerKind, RgbColor, Selection, Sprite, TagDirection,
};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::policy::Policy;
use pixora_core::util::{ContentId, DocumentId, FrameId, JsonValue, LayerId, PaletteId, TagId};

pub fn cid(s: &str) -> ContentId {
    ContentId::parse(s).unwrap()
}
pub fn doc_id(s: &str) -> DocumentId {
    DocumentId::parse(s).unwrap()
}
pub fn fid(s: &str) -> FrameId {
    FrameId::parse(s).unwrap()
}
pub fn lid(s: &str) -> LayerId {
    LayerId::parse(s).unwrap()
}
pub fn pid(s: &str) -> PaletteId {
    PaletteId::parse(s).unwrap()
}
pub fn tid(s: &str) -> TagId {
    TagId::parse(s).unwrap()
}

fn content_raw(mode: ColorMode) -> Vec<u8> {
    match mode {
        ColorMode::Rgba => {
            let mut raw = Vec::with_capacity(4 * 4 * 4);
            for y in 0..4u8 {
                for x in 0..4u8 {
                    raw.extend_from_slice(&[x * 16 + 3, y * 16 + 5, x * 7 + y * 11 + 1, 255]);
                }
            }
            raw
        }
        ColorMode::Indexed => {
            let mut raw = Vec::with_capacity(4 * 4);
            for y in 0..4u8 {
                for x in 0..4u8 {
                    raw.push((x + y) % 4);
                }
            }
            raw
        }
        ColorMode::Grayscale => {
            let mut raw = Vec::with_capacity(4 * 4 * 2);
            for y in 0..4u8 {
                for x in 0..4u8 {
                    raw.push(x * 30 + y * 15);
                    raw.push(255);
                }
            }
            raw
        }
    }
}

/// Builds a valid document in canonical collection order.
pub fn fixture(mode: ColorMode) -> (Document, Policy) {
    let arena = Arc::new(TileArena::new());
    let mut contents = ContentStore::new();
    let raw = content_raw(mode);
    let buffer = PixelBuffer::from_raw(mode.pixel_format(), 4, 4, 0, &raw, Arc::clone(&arena)).unwrap();
    let content = CelContent::new(cid("cnt_1"), buffer);
    contents.insert(content);

    let mut bg = Layer::new(lid("lyr_bg"), LayerKind::Image, "Background", 0);
    bg.flags = LayerFlags {
        visible: true,
        locked: true,
        background: true,
        continuous: false,
        collapsed: false,
    };

    let mut layer_a = Layer::new(lid("lyr_a"), LayerKind::Image, "Layer 1", 1);
    layer_a.user_data = Some(JsonValue::object([("role", "hero".into())]));

    let group = Layer::new(lid("lyr_group"), LayerKind::Group, "Group", 2);

    let mut child = Layer::new(lid("lyr_child"), LayerKind::Image, "Child", 0);
    child.parent_id = Some(lid("lyr_group"));

    let mut clip = Layer::new(lid("lyr_clip"), LayerKind::Image, "Clip", 1);
    clip.parent_id = Some(lid("lyr_group"));
    clip.clipping = true;

    let layers = vec![bg, layer_a, group, child, clip];

    let frames = vec![Frame::new(fid("frm_1"), 100), Frame::new(fid("frm_2"), 150)];

    let cels = vec![
        Cel {
            layer_id: lid("lyr_a"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_1"),
            x: -2,
            y: 1,
            opacity: 255,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_child"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_1"),
            x: 0,
            y: 0,
            opacity: 200,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_clip"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_1"),
            x: 1,
            y: 1,
            opacity: 255,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_a"),
            frame_id: fid("frm_2"),
            content_id: cid("cnt_1"),
            x: 3,
            y: -1,
            opacity: 128,
            z_index: 2,
        },
        Cel {
            layer_id: lid("lyr_child"),
            frame_id: fid("frm_2"),
            content_id: cid("cnt_1"),
            x: 0,
            y: 1,
            opacity: 255,
            z_index: -1,
        },
    ];

    let tag = FrameTag {
        id: tid("tag_walk"),
        name: "walk".to_string(),
        start_frame_id: fid("frm_1"),
        end_frame_id: fid("frm_2"),
        direction: TagDirection::Forward,
        repeat: 0,
        color: RgbColor::new(255, 136, 0),
        user_data: Some(JsonValue::object([("loop", true.into())])),
    };

    let palette = match mode {
        ColorMode::Indexed => Palette {
            id: pid("pal_1"),
            frame_id: fid("frm_1"),
            entries: vec![
                PaletteEntry::new(Rgba8::TRANSPARENT),
                PaletteEntry::named(Rgba8::opaque(255, 0, 0), "Red"),
                PaletteEntry::named(Rgba8::opaque(0, 255, 0), "Green"),
                PaletteEntry::new(Rgba8::opaque(0, 0, 255)),
            ],
            name: Some("Main".to_string()),
            source: Some("pixora".to_string()),
            transparent_index: Some(0),
        },
        ColorMode::Rgba | ColorMode::Grayscale => Palette {
            id: pid("pal_ref"),
            frame_id: fid("frm_1"),
            entries: vec![
                PaletteEntry::named(Rgba8::opaque(255, 0, 0), "Red"),
                PaletteEntry::named(Rgba8::opaque(0, 255, 0), "Green"),
            ],
            name: Some("Reference".to_string()),
            source: None,
            transparent_index: None,
        },
    };
    let palette_id = palette.id.clone();
    let palette_set = PaletteSet {
        palettes: vec![palette],
        active_palette_id: Some(palette_id),
    };

    let mut sprite = Sprite::new(CanvasSpec::new(8, 6), mode);
    sprite.color_space = ColorSpace::Srgb;
    sprite.layers = layers;
    sprite.frames = frames;
    sprite.cels = cels;
    sprite.tags = vec![tag];
    sprite.palette_set = palette_set;
    sprite.grid = GridSpec::new(8, 8, 0, 0);

    let mut document = Document::new(doc_id("doc_1"), sprite, contents, arena);
    document.revision = 2;
    document.selection = Selection {
        mask: BitMask::new(8, 6),
        bounds: None,
        mask_revision: 0,
    };
    document.settings = DocumentSettings {
        snap_to_grid: true,
        background_preference: BackgroundPreference::Checker,
        user_data: Some(JsonValue::object([("gridVisible", true.into())])),
    };
    document.metadata = DocumentMetadata {
        title: Some("Hero".to_string()),
        created_at: Some("2026-12-19T10:00:00Z".to_string()),
        modified_at: Some("2026-12-19T10:05:00Z".to_string()),
        app_version: Some("1.0.0".to_string()),
        custom: Some(JsonValue::object([("author", "pixel-artist".into())])),
        extensions: None,
    };
    (document, Policy::for_tests())
}

pub fn layer_index(doc: &Document, layer_id: &str) -> usize {
    doc.sprite
        .layers
        .iter()
        .position(|layer| layer.id.as_str() == layer_id)
        .unwrap()
}

pub fn cel_index(doc: &Document, layer_id: &str, frame_id: &str) -> usize {
    doc.sprite
        .cels
        .iter()
        .position(|cel| cel.layer_id.as_str() == layer_id && cel.frame_id.as_str() == frame_id)
        .unwrap()
}

pub fn error_path(error: &pixora_core::CoreError) -> Option<String> {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("path"))
        .and_then(JsonValue::as_str)
        .map(str::to_string)
}
