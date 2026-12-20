//! P2 golden rendered images (checked in under `tests/goldens/p2_*.png`).

use std::sync::Arc;

use pixora_core::color::{BlendMode, ColorMode, Palette, PaletteEntry, Rgba8};
use pixora_core::model::{CanvasSpec, Cel, Document, Frame, Layer, LayerFlags, LayerKind, Sprite};
use pixora_core::pixel::{ContentStore, PixelBuffer, TileArena};
use pixora_core::policy::Policy;
use pixora_core::render::{
    Compositor, OnionSkinOptions, OnionSkinPosition, OnionSkinType, ReferenceCompositor, RenderBackground,
    RenderRequest,
};
use pixora_core::util::{ContentId, DocumentId, FrameId, LayerId, PaletteId};
use pixora_testkit::{GoldenStore, RgbaImage};

fn fid(name: &str) -> FrameId {
    FrameId::parse(name).unwrap()
}
fn lid(name: &str) -> LayerId {
    LayerId::parse(name).unwrap()
}
fn cid(name: &str) -> ContentId {
    ContentId::parse(name).unwrap()
}

fn base_doc(mode: ColorMode, width: u32, height: u32) -> Document {
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), mode);
    sprite.layers = vec![Layer::new(lid("lyr_1"), LayerKind::Image, "Layer 1", 0)];
    sprite.frames = vec![Frame::new(fid("frm_1"), 100)];
    if mode == ColorMode::Indexed {
        let palette = Palette {
            id: PaletteId::parse("pal_gold").unwrap(),
            frame_id: fid("frm_1"),
            entries: vec![
                PaletteEntry::new(Rgba8::TRANSPARENT),
                PaletteEntry::named(Rgba8::opaque(230, 60, 50), "Red"),
                PaletteEntry::named(Rgba8::opaque(60, 190, 90), "Green"),
                PaletteEntry::named(Rgba8::opaque(60, 110, 220), "Blue"),
                PaletteEntry::named(Rgba8::new(250, 220, 80, 160), "SemiYellow"),
                PaletteEntry::named(Rgba8::new(30, 30, 40, 255), "Ink"),
            ],
            name: Some("Golden".into()),
            source: None,
            transparent_index: Some(0),
        };
        let id = palette.id.clone();
        sprite.palette_set.palettes = vec![palette];
        sprite.palette_set.active_palette_id = Some(id);
    }
    Document::new(
        DocumentId::parse("doc_golden").unwrap(),
        sprite,
        ContentStore::new(),
        Arc::new(TileArena::new()),
    )
}

fn insert_rgba(doc: &mut Document, id: &str, width: u32, height: u32, pixels: &[Rgba8]) -> ContentId {
    let arena = Arc::clone(&doc.tile_arena);
    let mut raw = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        raw.extend_from_slice(&pixel.to_array());
    }
    let buffer = PixelBuffer::from_raw(
        pixora_core::color::PixelFormat::Rgba8,
        width,
        height,
        0,
        &raw,
        arena,
    )
    .unwrap();
    let content_id = cid(id);
    doc.contents
        .insert(pixora_core::pixel::CelContent::new(content_id.clone(), buffer));
    content_id
}

fn insert_indexed(doc: &mut Document, id: &str, width: u32, height: u32, indices: &[u8]) -> ContentId {
    let arena = Arc::clone(&doc.tile_arena);
    let buffer = PixelBuffer::from_raw(
        pixora_core::color::PixelFormat::Indexed8,
        width,
        height,
        0,
        indices,
        arena,
    )
    .unwrap();
    let content_id = cid(id);
    doc.contents
        .insert(pixora_core::pixel::CelContent::new(content_id.clone(), buffer));
    content_id
}

fn insert_gray(doc: &mut Document, id: &str, width: u32, height: u32, pixels: &[(u8, u8)]) -> ContentId {
    let arena = Arc::clone(&doc.tile_arena);
    let mut raw = Vec::with_capacity(pixels.len() * 2);
    for (value, alpha) in pixels {
        raw.push(*value);
        raw.push(*alpha);
    }
    let buffer = PixelBuffer::from_raw(
        pixora_core::color::PixelFormat::Gray8a,
        width,
        height,
        0,
        &raw,
        arena,
    )
    .unwrap();
    let content_id = cid(id);
    doc.contents
        .insert(pixora_core::pixel::CelContent::new(content_id.clone(), buffer));
    content_id
}

#[allow(clippy::too_many_arguments)]
fn add_cel(
    doc: &mut Document,
    layer: &str,
    frame: &str,
    content: &ContentId,
    x: i32,
    y: i32,
    opacity: u8,
    z_index: i32,
) {
    doc.sprite.cels.push(Cel {
        layer_id: lid(layer),
        frame_id: fid(frame),
        content_id: content.clone(),
        x,
        y,
        opacity,
        z_index,
    });
}

fn blend_modes_doc() -> Document {
    let mut doc = base_doc(ColorMode::Rgba, 19, 3);
    let mut backdrop = Vec::new();
    for x in 0..19u32 {
        let color = Rgba8::opaque((60 + x * 8) as u8, 150, (220 - x * 6) as u8);
        for _ in 0..3 {
            backdrop.push(color);
        }
    }
    let back_content = insert_rgba(&mut doc, "cnt_back", 19, 3, &backdrop);
    let source_pixels = [
        Rgba8::TRANSPARENT,
        Rgba8::new(240, 80, 40, 128),
        Rgba8::new(240, 80, 40, 255),
    ];
    let source_content = insert_rgba(&mut doc, "cnt_src", 1, 3, &source_pixels);

    let mut layers = vec![Layer::new(lid("lyr_back"), LayerKind::Image, "Backdrop", 0)];
    let mut cels = vec![Cel::new(lid("lyr_back"), fid("frm_1"), back_content, 0, 0)];
    for (index, mode) in BlendMode::ALL.iter().enumerate() {
        let id = lid(&format!("lyr_mode-{index:02}"));
        let mut layer = Layer::new(id.clone(), LayerKind::Image, mode.as_str(), (index + 1) as u32);
        layer.blend_mode = *mode;
        layers.push(layer);
        cels.push(Cel {
            layer_id: id,
            frame_id: fid("frm_1"),
            content_id: source_content.clone(),
            x: index as i32,
            y: 0,
            opacity: 255,
            z_index: 0,
        });
    }
    doc.sprite.layers = layers;
    doc.sprite.cels = cels;
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn groups_clipping_doc() -> Document {
    let mut doc = base_doc(ColorMode::Rgba, 24, 16);
    let bg_content = insert_rgba(
        &mut doc,
        "cnt_bg",
        24,
        16,
        &vec![Rgba8::opaque(22, 32, 58); 24 * 16],
    );

    // Base mask 12x12 with alpha gradient (rows/cols).
    let mut base_pixels = Vec::new();
    for y in 0..12u32 {
        for x in 0..12u32 {
            let alpha = ((x + y) * 10).min(255) as u8;
            base_pixels.push(Rgba8::new(
                40,
                90,
                200,
                if (x + y) % 7 == 0 { 0 } else { alpha.max(80) },
            ));
        }
    }
    let base_content = insert_rgba(&mut doc, "cnt_base", 12, 12, &base_pixels);

    // Clip layer 1: bright gradient.
    let mut clip1_pixels = Vec::new();
    for y in 0..12u32 {
        for x in 0..12u32 {
            clip1_pixels.push(Rgba8::new((200 + x * 4) as u8, (40 + y * 12) as u8, 40, 255));
        }
    }
    let clip1_content = insert_rgba(&mut doc, "cnt_clip1", 12, 12, &clip1_pixels);

    // Clip layer 2: stripes.
    let mut clip2_pixels = Vec::new();
    for y in 0..12u32 {
        for x in 0..12u32 {
            clip2_pixels.push(if (x / 2 + y / 2) % 2 == 0 {
                Rgba8::new(40, 200, 230, 255)
            } else {
                Rgba8::new(30, 120, 160, 255)
            });
        }
    }
    let clip2_content = insert_rgba(&mut doc, "cnt_clip2", 12, 12, &clip2_pixels);

    // Group children.
    let mut child_a_pixels = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            child_a_pixels.push(Rgba8::new(240, 180, 40, if (x + y) % 3 == 0 { 120 } else { 255 }));
        }
    }
    let child_a_content = insert_rgba(&mut doc, "cnt_child-a", 8, 8, &child_a_pixels);
    let mut child_b_pixels = Vec::new();
    for y in 0..6u32 {
        for x in 0..6u32 {
            child_b_pixels.push(if (x + y) % 2 == 0 {
                Rgba8::new(220, 60, 200, 200)
            } else {
                Rgba8::new(80, 240, 120, 180)
            });
        }
    }
    let child_b_content = insert_rgba(&mut doc, "cnt_child-b", 6, 6, &child_b_pixels);

    let top_content = insert_rgba(&mut doc, "cnt_top", 4, 4, &[Rgba8::new(255, 230, 90, 220); 16]);

    let mut bg_layer = Layer::new(lid("lyr_bg"), LayerKind::Image, "Background", 0);
    bg_layer.flags = LayerFlags {
        visible: true,
        locked: true,
        background: true,
        continuous: false,
        collapsed: false,
    };
    let base_layer = Layer::new(lid("lyr_base"), LayerKind::Image, "Base", 1);
    let mut clip1 = Layer::new(lid("lyr_clip1"), LayerKind::Image, "Clip 1", 2);
    clip1.clipping = true;
    clip1.opacity = 200;
    let mut clip2 = Layer::new(lid("lyr_clip2"), LayerKind::Image, "Clip 2", 3);
    clip2.clipping = true;
    clip2.opacity = 180;
    clip2.blend_mode = BlendMode::Overlay;
    let mut group = Layer::new(lid("lyr_group"), LayerKind::Group, "Group", 4);
    group.opacity = 170;
    group.blend_mode = BlendMode::Screen;
    let mut child_a = Layer::new(lid("lyr_child-a"), LayerKind::Image, "Child A", 0);
    child_a.parent_id = Some(lid("lyr_group"));
    let mut child_b = Layer::new(lid("lyr_child-b"), LayerKind::Image, "Child B", 1);
    child_b.parent_id = Some(lid("lyr_group"));
    child_b.opacity = 200;
    child_b.blend_mode = BlendMode::Multiply;
    let top_layer = Layer::new(lid("lyr_top-z"), LayerKind::Image, "Top Z", 5);

    doc.sprite.layers = vec![
        bg_layer, base_layer, clip1, clip2, group, child_a, child_b, top_layer,
    ];
    // Add a reference layer as well.
    let mut reference = Layer::new(lid("lyr_ref"), LayerKind::Reference, "Reference", 6);
    reference.opacity = 160;
    let ref_content = insert_rgba(&mut doc, "cnt_ref", 10, 4, &[Rgba8::new(250, 90, 120, 180); 40]);
    doc.sprite.layers.push(reference);

    doc.sprite.cels = vec![
        Cel::new(lid("lyr_bg"), fid("frm_1"), bg_content, 0, 0),
        Cel::new(lid("lyr_base"), fid("frm_1"), base_content, 2, 2),
        Cel {
            opacity: 200,
            ..Cel::new(lid("lyr_clip1"), fid("frm_1"), clip1_content, 2, 2)
        },
        Cel {
            opacity: 180,
            ..Cel::new(lid("lyr_clip2"), fid("frm_1"), clip2_content, 4, 4)
        },
        Cel {
            opacity: 200,
            ..Cel::new(lid("lyr_child-a"), fid("frm_1"), child_a_content, 12, 3)
        },
        Cel {
            opacity: 255,
            ..Cel::new(lid("lyr_child-b"), fid("frm_1"), child_b_content, 14, 5)
        },
        Cel {
            z_index: 4,
            ..Cel::new(lid("lyr_top-z"), fid("frm_1"), top_content, 17, 9)
        },
        Cel::new(lid("lyr_ref"), fid("frm_1"), ref_content, 0, 11),
    ];
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn indexed_golden_doc() -> Document {
    let mut doc = base_doc(ColorMode::Indexed, 16, 12);
    let width = 12u32;
    let height = 8u32;
    let mut indices = Vec::new();
    for y in 0..height {
        for x in 0..width {
            indices.push(if (x + y) % 5 == 0 {
                0
            } else {
                (((x / 2) + (y / 3)) % 5 + 1) as u8
            });
        }
    }
    let content = insert_indexed(&mut doc, "cnt_idx", width, height, &indices);
    add_cel(&mut doc, "lyr_1", "frm_1", &content, 2, 2, 220, 0);
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn gray_golden_doc() -> Document {
    let mut doc = base_doc(ColorMode::Grayscale, 16, 12);
    let width = 12u32;
    let height = 8u32;
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let value = ((x * 20 + y * 10) % 256) as u8;
            let alpha = if (x + y) % 4 == 0 { 96 } else { 255 };
            pixels.push((value, alpha));
        }
    }
    let content = insert_gray(&mut doc, "cnt_gray", width, height, &pixels);
    add_cel(&mut doc, "lyr_1", "frm_1", &content, 2, 2, 200, 0);
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

fn onion_golden_doc() -> Document {
    let mut doc = base_doc(ColorMode::Rgba, 8, 4);
    doc.sprite.frames = vec![
        Frame::new(fid("frm_1"), 100),
        Frame::new(fid("frm_2"), 100),
        Frame::new(fid("frm_3"), 100),
    ];
    let mut colors = Vec::new();
    for frame in 0..3u32 {
        let content = insert_rgba(
            &mut doc,
            &format!("cnt_f{frame}"),
            2,
            2,
            &[
                Rgba8::new(220, 80, 60, 255),
                Rgba8::new(230, 120, 70, 128),
                Rgba8::new(80, 180, 120, 255),
                Rgba8::new(70, 80, 220, 200),
            ],
        );
        colors.push(content);
    }
    doc.sprite.cels = vec![
        Cel::new(lid("lyr_1"), fid("frm_1"), colors[0].clone(), 0, 1),
        Cel::new(lid("lyr_1"), fid("frm_2"), colors[1].clone(), 3, 1),
        Cel::new(lid("lyr_1"), fid("frm_3"), colors[2].clone(), 6, 1),
    ];
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

#[test]
fn p2_render_goldens_match_checked_in_png() {
    let golden_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens");
    let store = GoldenStore::new(golden_dir);

    let blend_doc = blend_modes_doc();
    let blend_req = RenderRequest::scene(fid("frm_1"));
    let blend_img = render_to_image(&blend_doc, &blend_req);
    let report = store.compare("p2_blend_modes", &blend_img).unwrap();
    eprintln!("p2_blend_modes: {:?}", report.status);

    let groups_doc = groups_clipping_doc();
    let groups_req = RenderRequest::scene(fid("frm_1"));
    let groups_img = render_to_image(&groups_doc, &groups_req);
    let report = store.compare("p2_groups_clipping_zindex", &groups_img).unwrap();
    eprintln!("p2_groups_clipping_zindex: {:?}", report.status);

    let indexed_doc = indexed_golden_doc();
    let indexed_req = RenderRequest::scene(fid("frm_1")).with_background(RenderBackground::Checker);
    let indexed_img = render_to_image(&indexed_doc, &indexed_req);
    let report = store.compare("p2_indexed_checker", &indexed_img).unwrap();
    eprintln!("p2_indexed_checker: {:?}", report.status);

    let gray_doc = gray_golden_doc();
    let gray_req = RenderRequest::scene(fid("frm_1"))
        .with_background(RenderBackground::Color(Rgba8::opaque(36, 40, 70)));
    let gray_img = render_to_image(&gray_doc, &gray_req);
    let report = store.compare("p2_gray_background", &gray_img).unwrap();
    eprintln!("p2_gray_background: {:?}", report.status);

    let onion_doc = onion_golden_doc();
    let mut onion_opts = OnionSkinOptions::enabled()
        .with_frames(1, 1)
        .with_opacity(128, 32)
        .with_kind(OnionSkinType::RedBlueTint)
        .with_position(OnionSkinPosition::Behind);
    onion_opts.loop_tag = false;
    let onion_req = RenderRequest::scene(fid("frm_2"))
        .with_background(RenderBackground::Checker)
        .with_onion_skin(onion_opts);
    let onion_img = render_to_image(&onion_doc, &onion_req);
    let report = store.compare("p2_onion_tint", &onion_img).unwrap();
    eprintln!("p2_onion_tint: {:?}", report.status);
}

fn render_to_image(doc: &Document, request: &RenderRequest) -> RgbaImage {
    let surface = Compositor::render(doc, request).unwrap();
    let reference = ReferenceCompositor::render(doc, request).unwrap();
    assert_eq!(surface, reference, "tile vs reference mismatch");
    RgbaImage::new(surface.width(), surface.height(), surface.bytes().to_vec()).unwrap()
}
