//! P2 rendering tests: golden vectors, groups/clipping/zIndex, formats,
//! onion skin, compositor vs reference, tiling, cache and invalidation.

mod support;

use std::sync::Arc;

use pixora_core::color::{
    composite_pixel, onion_tint, BlendMode, ColorMode, Palette, PaletteEntry, PixelValue, Rgba8,
};
use pixora_core::document::DocumentSnapshot;
use pixora_core::geometry::{BitMask, Rect};
use pixora_core::history::{CommitOptions, HistoryEngine, HistoryOrigin};
use pixora_core::model::{
    CanvasSpec, Cel, Document, Frame, FrameTag, Layer, LayerFlags, LayerKind, RgbColor, Selection,
    TagDirection,
};
use pixora_core::pixel::{PixelBuffer, TileKey};
use pixora_core::policy::Policy;
use pixora_core::render::{
    Compositor, OnionSkinOptions, OnionSkinPosition, OnionSkinType, ReferenceCompositor, RenderBackground,
    RenderRequest, RenderService, SceneTileOptions, Surface,
};
use pixora_core::util::{ContentId, CoreError, ErrorCode, FrameId, LayerId, PaletteId, TagId};
use support::p2::*;

fn fid(name: &str) -> FrameId {
    FrameId::parse(name).unwrap()
}
fn lid(name: &str) -> LayerId {
    LayerId::parse(name).unwrap()
}
fn cid(name: &str) -> ContentId {
    ContentId::parse(name).unwrap()
}

fn scene(frame: &str) -> RenderRequest {
    RenderRequest::scene(fid(frame))
}

fn blank_doc(mode: ColorMode, width: u32, height: u32) -> Document {
    let mut doc = empty_doc(mode, width, height);
    doc.sprite.layers.clear();
    doc.sprite.cels.clear();
    doc
}

fn mk_layer(id: &str, order: u32, parent: Option<&str>, kind: LayerKind) -> Layer {
    let mut layer = Layer::new(lid(id), kind, id, order);
    layer.parent_id = parent.map(lid);
    layer
}

fn assert_engines_agree(doc: &Document, request: &RenderRequest) {
    let tile = Compositor::render(doc, request).unwrap();
    let reference = ReferenceCompositor::render(doc, request).unwrap();
    assert_eq!(tile, reference, "tile compositor != reference for {request:?}");
    let parallel = Compositor::render_parallel(doc, request, 3).unwrap();
    assert_eq!(tile, parallel, "parallel compositor != sequential");
}

#[test]
fn single_layer_mapping_background_checker_and_regions() {
    let mut doc = empty_doc(ColorMode::Rgba, 16, 16);
    let pattern = [
        Rgba8::opaque(255, 0, 0),
        Rgba8::new(0, 255, 0, 128),
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 0, 255, 64),
        Rgba8::new(255, 255, 0, 200),
        Rgba8::new(0, 255, 255, 255),
        Rgba8::new(255, 0, 255, 30),
        Rgba8::new(10, 20, 30, 40),
        Rgba8::opaque(1, 2, 3),
        Rgba8::opaque(4, 5, 6),
        Rgba8::opaque(7, 8, 9),
        Rgba8::opaque(11, 12, 13),
        Rgba8::new(100, 110, 120, 130),
        Rgba8::new(101, 111, 121, 131),
        Rgba8::new(102, 112, 122, 132),
        Rgba8::new(103, 113, 123, 133),
    ];
    let buffer = rgba_buffer(&doc.tile_arena, 4, 4, &pattern);
    insert_content(&mut doc, "cnt_1", buffer);
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 2, 3, 255, 0);
    doc.validate(&Policy::for_tests()).unwrap();

    let request = scene("frm_1");
    let full = Compositor::render(&doc, &request).unwrap();
    assert_eq!(full.size(), (16, 16));
    assert_eq!(full.get_pixel(0, 0), Some(Rgba8::TRANSPARENT));
    assert_eq!(full.get_pixel(2, 3), Some(pattern[0]));
    assert_eq!(full.get_pixel(3, 3), Some(pattern[1]));
    assert_eq!(full.get_pixel(4, 3), Some(Rgba8::TRANSPARENT));
    assert_eq!(full.get_pixel(5, 3), Some(pattern[3]));
    assert_eq!(full.get_pixel(2, 4), Some(pattern[4]));
    assert_eq!(full.get_pixel(5, 6), Some(pattern[15]));
    assert_eq!(full.get_pixel(6, 6), Some(Rgba8::TRANSPARENT));
    assert_engines_agree(&doc, &request);

    // Solid background.
    let bg = Rgba8::opaque(0x33, 0x66, 0x99);
    let request_bg = scene("frm_1").with_background(RenderBackground::Color(bg));
    let with_bg = Compositor::render(&doc, &request_bg).unwrap();
    assert_eq!(with_bg.get_pixel(0, 0), Some(bg));
    assert_eq!(with_bg.get_pixel(2, 3), Some(pattern[0]));
    assert_eq!(
        with_bg.get_pixel(3, 3),
        Some(composite_pixel(BlendMode::Normal, bg, pattern[1], 255))
    );
    assert_eq!(with_bg.get_pixel(4, 3), Some(bg));
    assert_engines_agree(&doc, &request_bg);

    // Checker background: 8x8 cells, absolute canvas coordinates.
    let request_checker = scene("frm_1").with_background(RenderBackground::Checker);
    let checker = Compositor::render(&doc, &request_checker).unwrap();
    assert_eq!(checker.get_pixel(0, 0), Some(Rgba8::new(255, 255, 255, 255)));
    assert_eq!(checker.get_pixel(7, 7), Some(Rgba8::new(255, 255, 255, 255)));
    assert_eq!(checker.get_pixel(8, 0), Some(Rgba8::new(204, 204, 204, 255)));
    assert_eq!(checker.get_pixel(0, 8), Some(Rgba8::new(204, 204, 204, 255)));
    assert_eq!(checker.get_pixel(8, 8), Some(Rgba8::new(255, 255, 255, 255)));
    assert_engines_agree(&doc, &request_checker);

    // Partial region render.
    let request_region = scene("frm_1").with_region(Rect::new(1, 2, 4, 3));
    let region = Compositor::render(&doc, &request_region).unwrap();
    assert_eq!(region.size(), (4, 3));
    assert_eq!(region.get_pixel(1, 1), Some(pattern[0])); // canvas (2,3)
    assert_eq!(region.get_pixel(3, 2), Some(pattern[6])); // canvas (4,4) -> content local (2,1)
    assert_engines_agree(&doc, &request_region);

    // Negative placement clips at canvas edge.
    doc.sprite.cels[0].x = -1;
    doc.sprite.cels[0].y = 1;
    let clipped = Compositor::render(&doc, &scene("frm_1")).unwrap();
    // Local (1,0) (pattern[1]) maps to canvas (0,1).
    assert_eq!(clipped.get_pixel(0, 1), Some(pattern[1]));
    assert_eq!(clipped.get_pixel(0, 0), Some(Rgba8::TRANSPARENT));
    // Canvas (2,1) corresponds to content local (3,0) = pattern[3].
    assert_eq!(clipped.get_pixel(2, 1), Some(pattern[3]));
    assert_engines_agree(&doc, &scene("frm_1"));
}

#[test]
fn indexed_grayscale_formats_and_render_errors() {
    // Indexed format with transparent index, palette entries with alpha and cel opacity.
    let mut doc = empty_doc(ColorMode::Indexed, 8, 8);
    let indices = [0u8, 1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5, 0, 1, 2, 3];
    let buffer = indexed_buffer(&doc.tile_arena, 4, 4, &indices, 0);
    insert_content(&mut doc, "cnt_1", buffer);
    push_cel(&mut doc, "lyr_1", "frm_1", "cnt_1", 1, 1, 128, 0);
    doc.validate(&Policy::for_tests()).unwrap();

    let request = scene("frm_1");
    let rendered = Compositor::render(&doc, &request).unwrap();
    assert_eq!(rendered.get_pixel(1, 1), Some(Rgba8::TRANSPARENT));
    assert_eq!(rendered.get_pixel(2, 1), Some(Rgba8::new(255, 0, 0, 128)));
    assert_eq!(rendered.get_pixel(3, 1), Some(Rgba8::new(0, 255, 0, 128)));
    assert_eq!(rendered.get_pixel(4, 1), Some(Rgba8::new(0, 0, 255, 128)));
    // Second row: index 4 (white) then index 5 = (255,255,0,128) with cel opacity 128 -> alpha mul8(128,128)=64.
    assert_eq!(rendered.get_pixel(1, 2), Some(Rgba8::new(255, 255, 255, 128)));
    assert_eq!(rendered.get_pixel(2, 2), Some(Rgba8::new(255, 255, 0, 64)));
    assert_eq!(rendered.get_pixel(5, 1), Some(Rgba8::TRANSPARENT));
    assert_engines_agree(&doc, &request);
    let bg = Rgba8::opaque(0, 0, 0);
    assert_engines_agree(&doc, &scene("frm_1").with_background(RenderBackground::Color(bg)));

    // Grayscale format.
    let mut gray_doc = empty_doc(ColorMode::Grayscale, 4, 4);
    let gray_pixels = [(0u8, 0u8), (64, 255), (128, 128), (255, 0)];
    let gray_buffer = gray_buffer(&gray_doc.tile_arena, 2, 2, &gray_pixels);
    insert_content(&mut gray_doc, "cnt_g", gray_buffer);
    push_cel(&mut gray_doc, "lyr_1", "frm_1", "cnt_g", 1, 2, 255, 0);
    gray_doc.validate(&Policy::for_tests()).unwrap();
    let gray_render = Compositor::render(&gray_doc, &scene("frm_1")).unwrap();
    assert_eq!(gray_render.get_pixel(1, 2), Some(Rgba8::TRANSPARENT));
    assert_eq!(gray_render.get_pixel(2, 2), Some(Rgba8::new(64, 64, 64, 255)));
    assert_eq!(gray_render.get_pixel(1, 3), Some(Rgba8::new(128, 128, 128, 128)));
    assert_eq!(gray_render.get_pixel(2, 3), Some(Rgba8::TRANSPARENT));
    assert_engines_agree(&gray_doc, &scene("frm_1"));

    // Missing frame.
    let err = Compositor::render(&doc, &scene("frm_missing")).unwrap_err();
    assert_eq!(err.code, ErrorCode::FrameNotFound);
    assert_eq!(
        ReferenceCompositor::render(&doc, &scene("frm_missing"))
            .unwrap_err()
            .code,
        ErrorCode::FrameNotFound
    );
    // Missing palette for indexed.
    let mut bad_indexed = doc.clone();
    bad_indexed.sprite.palette_set.palettes.clear();
    bad_indexed.sprite.palette_set.active_palette_id = None;
    let err = Compositor::render(&bad_indexed, &scene("frm_1")).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidPalette);
    // Missing content.
    let mut missing_content = gray_doc.clone();
    missing_content.sprite.cels[0].content_id = cid("cnt_missing");
    let err = Compositor::render(&missing_content, &scene("frm_1")).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    // Region outside canvas.
    let err = Compositor::render(&doc, &scene("frm_1").with_region(Rect::new(100, 100, 2, 2))).unwrap_err();
    assert_eq!(err.code, ErrorCode::OutOfBounds);
    // Empty region.
    let err = Compositor::render(&doc, &scene("frm_1").with_region(Rect::new(0, 0, 0, 2))).unwrap_err();
    assert_eq!(err.code, ErrorCode::OutOfBounds);
}

#[test]
fn all_blend_modes_alpha_and_opacity_match_reference_formula() {
    let backdrop = Rgba8::opaque(100, 150, 200);
    let src_rgb = (200u8, 100u8, 50u8);
    for mode in BlendMode::ALL {
        for src_alpha in [0u8, 1, 127, 128, 255] {
            for cel_opacity in [0u8, 128, 255] {
                let mut doc = blank_doc(ColorMode::Rgba, 1, 1);
                let back = mk_layer("lyr_back", 0, None, LayerKind::Image);
                let mut top = mk_layer("lyr_top", 1, None, LayerKind::Image);
                top.blend_mode = mode;
                top.opacity = 255;
                doc.sprite.layers = vec![back, top];
                let bg_buf = rgba_solid(&doc.tile_arena, 1, 1, backdrop);
                let src_color = Rgba8::new(src_rgb.0, src_rgb.1, src_rgb.2, src_alpha);
                let src_buf = rgba_solid(&doc.tile_arena, 1, 1, src_color);
                insert_content(&mut doc, "cnt_back", bg_buf);
                insert_content(&mut doc, "cnt_src", src_buf);
                doc.sprite.cels = vec![
                    Cel::new(lid("lyr_back"), fid("frm_1"), cid("cnt_back"), 0, 0),
                    Cel {
                        layer_id: lid("lyr_top"),
                        frame_id: fid("frm_1"),
                        content_id: cid("cnt_src"),
                        x: 0,
                        y: 0,
                        opacity: cel_opacity,
                        z_index: 0,
                    },
                ];
                let request = scene("frm_1");
                let rendered = Compositor::render(&doc, &request).unwrap();
                let expected = composite_pixel(mode, backdrop, src_color, cel_opacity);
                assert_eq!(
                    rendered.get_pixel(0, 0),
                    Some(expected),
                    "mode={} alpha={src_alpha} cel_opacity={cel_opacity}",
                    mode.as_str()
                );
                if src_alpha == 128 && cel_opacity == 255 {
                    assert_engines_agree(&doc, &request);
                }
            }
        }
    }

    // Layer opacity multiplies cel opacity via mul8.
    let mut doc = blank_doc(ColorMode::Rgba, 1, 1);
    let back = mk_layer("lyr_back", 0, None, LayerKind::Image);
    let mut top = mk_layer("lyr_top", 1, None, LayerKind::Image);
    top.opacity = 200;
    top.blend_mode = BlendMode::Multiply;
    doc.sprite.layers = vec![back, top];
    insert_rgba_solid(&mut doc, "cnt_back", 1, 1, backdrop);
    insert_rgba_solid(&mut doc, "cnt_src", 1, 1, Rgba8::new(200, 100, 50, 180));
    doc.sprite.cels = vec![
        Cel::new(lid("lyr_back"), fid("frm_1"), cid("cnt_back"), 0, 0),
        Cel {
            layer_id: lid("lyr_top"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_src"),
            x: 0,
            y: 0,
            opacity: 128,
            z_index: 0,
        },
    ];
    let eff = pixora_core::color::mul8(128, 200);
    let rendered = Compositor::render(&doc, &scene("frm_1")).unwrap();
    assert_eq!(
        rendered.get_pixel(0, 0),
        Some(composite_pixel(
            BlendMode::Multiply,
            backdrop,
            Rgba8::new(200, 100, 50, 180),
            eff
        ))
    );
    assert_engines_agree(&doc, &scene("frm_1"));
}

#[test]
fn isolated_groups_nested_groups_and_pass_through_equivalence() {
    // Complex nested groups.
    let mut doc = blank_doc(ColorMode::Rgba, 4, 4);
    let base = mk_layer("lyr_base", 0, None, LayerKind::Image);
    let mut g1 = mk_layer("lyr_g1", 1, None, LayerKind::Group);
    g1.opacity = 180;
    g1.blend_mode = BlendMode::Screen;
    let mut child = mk_layer("lyr_child", 0, Some("lyr_g1"), LayerKind::Image);
    child.opacity = 200;
    child.blend_mode = BlendMode::Multiply;
    let mut g2 = mk_layer("lyr_g2", 1, Some("lyr_g1"), LayerKind::Group);
    g2.opacity = 128;
    g2.blend_mode = BlendMode::Multiply;
    let mut leaf = mk_layer("lyr_leaf", 0, Some("lyr_g2"), LayerKind::Image);
    leaf.blend_mode = BlendMode::Overlay;
    let mut top = mk_layer("lyr_top", 2, None, LayerKind::Image);
    top.blend_mode = BlendMode::Luminosity;
    doc.sprite.layers = vec![base, g1, child, g2, leaf, top];
    insert_rgba_solid(&mut doc, "cnt_base", 4, 4, Rgba8::opaque(0, 0, 255));
    insert_rgba_solid(&mut doc, "cnt_child", 2, 2, Rgba8::new(255, 0, 0, 255));
    insert_rgba_solid(&mut doc, "cnt_leaf", 1, 1, Rgba8::new(0, 255, 0, 255));
    insert_rgba_solid(&mut doc, "cnt_top", 1, 1, Rgba8::new(255, 255, 0, 128));
    doc.sprite.cels = vec![
        Cel::new(lid("lyr_base"), fid("frm_1"), cid("cnt_base"), 0, 0),
        Cel::new(lid("lyr_child"), fid("frm_1"), cid("cnt_child"), 0, 0),
        Cel::new(lid("lyr_leaf"), fid("frm_1"), cid("cnt_leaf"), 1, 1),
        Cel::new(lid("lyr_top"), fid("frm_1"), cid("cnt_top"), 3, 3),
    ];
    let plan = pixora_core::render::RenderPlan::build(&doc, &fid("frm_1"));
    let root_group = plan
        .items
        .iter()
        .find_map(|item| match &item.kind {
            pixora_core::render::PlanItemKind::Group(group) => Some(group),
            _ => None,
        })
        .unwrap();
    assert!(!root_group.pass_through);
    let allow = scene("frm_1").with_allow_pass_through(true);
    let isolated = scene("frm_1").with_allow_pass_through(false);
    let a = Compositor::render(&doc, &allow).unwrap();
    let i = Compositor::render(&doc, &isolated).unwrap();
    let r = ReferenceCompositor::render(&doc, &allow).unwrap();
    assert_eq!(a, i);
    assert_eq!(a, r);
    assert_eq!(a.get_pixel(0, 0), i.get_pixel(0, 0));
    assert_eq!(a.get_pixel(3, 3), i.get_pixel(3, 3));
    assert_engines_agree(&doc, &allow);
    assert_engines_agree(&doc, &isolated);

    // Pass-through eligible group: opacity 255, normal blend, normal children, no clipping.
    let mut simple = blank_doc(ColorMode::Rgba, 2, 2);
    let base = mk_layer("lyr_base", 0, None, LayerKind::Image);
    let group = mk_layer("lyr_group", 1, None, LayerKind::Group);
    let child = mk_layer("lyr_child", 0, Some("lyr_group"), LayerKind::Image);
    simple.sprite.layers = vec![base, group, child];
    insert_rgba_solid(&mut simple, "cnt_base", 2, 2, Rgba8::opaque(0, 0, 255));
    insert_rgba_solid(&mut simple, "cnt_child", 1, 1, Rgba8::new(255, 0, 0, 128));
    simple.sprite.cels = vec![
        Cel::new(lid("lyr_base"), fid("frm_1"), cid("cnt_base"), 0, 0),
        Cel::new(lid("lyr_child"), fid("frm_1"), cid("cnt_child"), 0, 0),
    ];
    let plan = pixora_core::render::RenderPlan::build(&simple, &fid("frm_1"));
    let group = plan
        .items
        .iter()
        .find_map(|item| match &item.kind {
            pixora_core::render::PlanItemKind::Group(group) => Some(group),
            _ => None,
        })
        .unwrap();
    assert!(group.pass_through);
    let allow = scene("frm_1").with_allow_pass_through(true);
    let isolated = scene("frm_1").with_allow_pass_through(false);
    let pass = Compositor::render(&simple, &allow).unwrap();
    let iso = Compositor::render(&simple, &isolated).unwrap();
    let reference = ReferenceCompositor::render(&simple, &allow).unwrap();
    assert_eq!(pass, iso);
    assert_eq!(pass, reference);

    // Group with normal opacity/blend but non-normal child must not use pass-through.
    simple.sprite.layers[2].blend_mode = BlendMode::Multiply;
    let plan = pixora_core::render::RenderPlan::build(&simple, &fid("frm_1"));
    let group = plan
        .items
        .iter()
        .find_map(|item| match &item.kind {
            pixora_core::render::PlanItemKind::Group(group) => Some(group),
            _ => None,
        })
        .unwrap();
    assert!(!group.pass_through);
    assert_engines_agree(&simple, &allow);
    assert_engines_agree(&simple, &isolated);
}

#[test]
fn clip_groups_mask_alpha_apply_base_opacity_once_and_handle_visibility() {
    let mut doc = blank_doc(ColorMode::Rgba, 4, 1);
    let mut base = mk_layer("lyr_base", 0, None, LayerKind::Image);
    base.opacity = 128;
    let clip1 = {
        let mut layer = mk_layer("lyr_clip1", 1, None, LayerKind::Image);
        layer.clipping = true;
        layer
    };
    let clip2 = {
        let mut layer = mk_layer("lyr_clip2", 2, None, LayerKind::Image);
        layer.clipping = true;
        layer.opacity = 128;
        layer
    };
    let next = mk_layer("lyr_next", 3, None, LayerKind::Image);
    doc.sprite.layers = vec![base, clip1, clip2, next];
    // Base content: alpha 255, 128, 0, 64.
    let base_pixels = [
        Rgba8::new(0, 0, 255, 255),
        Rgba8::new(0, 0, 255, 128),
        Rgba8::TRANSPARENT,
        Rgba8::new(0, 0, 255, 64),
    ];
    insert_rgba_pixels(&mut doc, "cnt_base", 4, 1, &base_pixels);
    insert_rgba_solid(&mut doc, "cnt_clip1", 4, 1, Rgba8::opaque(255, 0, 0));
    insert_rgba_solid(&mut doc, "cnt_clip2", 4, 1, Rgba8::new(0, 255, 0, 255));
    insert_rgba_solid(&mut doc, "cnt_next", 1, 1, Rgba8::opaque(255, 255, 255));
    doc.sprite.cels = vec![
        Cel::new(lid("lyr_base"), fid("frm_1"), cid("cnt_base"), 0, 0),
        Cel::new(lid("lyr_clip1"), fid("frm_1"), cid("cnt_clip1"), 0, 0),
        Cel::new(lid("lyr_clip2"), fid("frm_1"), cid("cnt_clip2"), 0, 0),
        Cel::new(lid("lyr_next"), fid("frm_1"), cid("cnt_next"), 2, 0),
    ];

    let plan = pixora_core::render::RenderPlan::build(&doc, &fid("frm_1"));
    let clip_group = plan
        .items
        .iter()
        .find_map(|item| match &item.kind {
            pixora_core::render::PlanItemKind::ClipGroup(group) => Some(group),
            _ => None,
        })
        .unwrap();
    assert_eq!(clip_group.base.layer.id, lid("lyr_base"));
    assert_eq!(clip_group.clips.len(), 2);

    let request = scene("frm_1");
    let rendered = Compositor::render(&doc, &request).unwrap();
    // Pixel 2 has alpha 0 in the base -> clipping group contributes nothing; next layer white covers it.
    assert_eq!(rendered.get_pixel(2, 0), Some(Rgba8::opaque(255, 255, 255)));
    // Pixel 0: clip1 replaces base inside group, clip2 50% green over it; then base opacity 128 once.
    let group0 = composite_pixel(
        BlendMode::Normal,
        Rgba8::opaque(255, 0, 0),
        Rgba8::opaque(0, 255, 0),
        128,
    );
    assert_eq!(
        rendered.get_pixel(0, 0),
        Some(composite_pixel(
            BlendMode::Normal,
            Rgba8::TRANSPARENT,
            group0,
            128
        ))
    );
    // Pixel 1 base alpha 128 masks clipping alpha 128 (mask applied once per clip layer).
    let group1 = composite_pixel(
        BlendMode::Normal,
        Rgba8::new(0, 0, 255, 128),
        Rgba8::opaque(255, 0, 0),
        128,
    );
    // clip2: effective opacity 128, mask 128 => mul8(128, 128) = 64.
    let group1 = composite_pixel(
        BlendMode::Normal,
        group1,
        Rgba8::opaque(0, 255, 0),
        pixora_core::color::mul8(128, 128),
    );
    assert_eq!(
        rendered.get_pixel(1, 0),
        Some(composite_pixel(
            BlendMode::Normal,
            Rgba8::TRANSPARENT,
            group1,
            128
        ))
    );
    // Pixel 3 remains partly transparent (masked by base alpha 64).
    assert!(rendered.get_pixel(3, 0).unwrap().a < 255);
    assert_engines_agree(&doc, &request);

    // Golden 1x1: base opaque opacity 128, clip opaque -> red alpha 128 (base opacity applied once).
    let mut one = blank_doc(ColorMode::Rgba, 1, 1);
    let mut base = mk_layer("lyr_base", 0, None, LayerKind::Image);
    base.opacity = 128;
    let mut clip = mk_layer("lyr_clip", 1, None, LayerKind::Image);
    clip.clipping = true;
    one.sprite.layers = vec![base, clip];
    insert_rgba_solid(&mut one, "cnt_base", 1, 1, Rgba8::opaque(0, 0, 255));
    insert_rgba_solid(&mut one, "cnt_clip", 1, 1, Rgba8::opaque(255, 0, 0));
    one.sprite.cels = vec![
        Cel::new(lid("lyr_base"), fid("frm_1"), cid("cnt_base"), 0, 0),
        Cel::new(lid("lyr_clip"), fid("frm_1"), cid("cnt_clip"), 0, 0),
    ];
    assert_eq!(
        Compositor::render(&one, &scene("frm_1")).unwrap().get_pixel(0, 0),
        Some(Rgba8::new(255, 0, 0, 128))
    );
    assert_engines_agree(&one, &scene("frm_1"));

    // Hidden base hides whole clip group (including clipping layers).
    one.sprite.layers[0].flags.visible = false;
    let hidden_base = Compositor::render(&one, &scene("frm_1")).unwrap();
    assert_eq!(hidden_base.get_pixel(0, 0), Some(Rgba8::TRANSPARENT));
    assert_engines_agree(&one, &scene("frm_1"));
    one.sprite.layers[0].flags.visible = true;
    // Hidden clipping layer is skipped, base remains.
    one.sprite.layers[1].flags.visible = false;
    let hidden_clip = Compositor::render(&one, &scene("frm_1")).unwrap();
    assert_eq!(hidden_clip.get_pixel(0, 0), Some(Rgba8::new(0, 0, 255, 128)));
    assert_engines_agree(&one, &scene("frm_1"));

    // Invalid raw clipping without base is rendered normally (clipping ignored).
    let mut invalid = blank_doc(ColorMode::Rgba, 1, 1);
    let mut orphan = mk_layer("lyr_orphan", 0, None, LayerKind::Image);
    orphan.clipping = true;
    invalid.sprite.layers = vec![orphan];
    insert_rgba_solid(&mut invalid, "cnt_o", 1, 1, Rgba8::opaque(10, 20, 30));
    invalid.sprite.cels = vec![Cel::new(lid("lyr_orphan"), fid("frm_1"), cid("cnt_o"), 0, 0)];
    assert_eq!(
        Compositor::render(&invalid, &scene("frm_1"))
            .unwrap()
            .get_pixel(0, 0),
        Some(Rgba8::opaque(10, 20, 30))
    );
    assert_engines_agree(&invalid, &scene("frm_1"));
}

#[test]
fn z_index_ordering_background_layer_reference_layers_and_linked_cels() {
    // zIndex sorting within root: effective order (base_order + zIndex, zIndex, id).
    let mut doc = blank_doc(ColorMode::Rgba, 1, 1);
    doc.sprite.layers = vec![
        mk_layer("lyr_a", 0, None, LayerKind::Image),
        mk_layer("lyr_b", 1, None, LayerKind::Image),
        mk_layer("lyr_c", 2, None, LayerKind::Image),
    ];
    insert_rgba_solid(&mut doc, "cnt_r", 1, 1, Rgba8::opaque(255, 0, 0));
    insert_rgba_solid(&mut doc, "cnt_g", 1, 1, Rgba8::opaque(0, 255, 0));
    insert_rgba_solid(&mut doc, "cnt_b", 1, 1, Rgba8::opaque(0, 0, 255));
    doc.sprite.cels = vec![
        Cel {
            layer_id: lid("lyr_a"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_r"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_b"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_g"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_c"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_b"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 0,
        },
    ];
    assert_eq!(
        Compositor::render(&doc, &scene("frm_1")).unwrap().get_pixel(0, 0),
        Some(Rgba8::opaque(0, 0, 255))
    );
    // Move red (order 0) to effective order 2 with zIndex 2: tie with c (effective 2, z 0) -> c then red.
    doc.sprite.cels[0].z_index = 2;
    let plan = pixora_core::render::RenderPlan::build(&doc, &fid("frm_1"));
    let order: Vec<&str> = plan.items.iter().map(|item| item.tie_id.as_str()).collect();
    assert_eq!(order, vec!["lyr_b", "lyr_c", "lyr_a"]);
    assert_eq!(
        Compositor::render(&doc, &scene("frm_1")).unwrap().get_pixel(0, 0),
        Some(Rgba8::opaque(255, 0, 0))
    );
    assert_engines_agree(&doc, &scene("frm_1"));
    // Clip group base zIndex moves the whole clip group.
    let mut clip_doc = blank_doc(ColorMode::Rgba, 1, 1);
    let mut base = mk_layer("lyr_base", 0, None, LayerKind::Image);
    base.opacity = 255;
    let mut clip = mk_layer("lyr_clip", 1, None, LayerKind::Image);
    clip.clipping = true;
    clip_doc.sprite.layers = vec![base, clip, mk_layer("lyr_top", 2, None, LayerKind::Image)];
    insert_rgba_solid(&mut clip_doc, "cnt_base", 1, 1, Rgba8::opaque(0, 0, 255));
    insert_rgba_solid(&mut clip_doc, "cnt_clip", 1, 1, Rgba8::opaque(255, 0, 0));
    insert_rgba_solid(&mut clip_doc, "cnt_top", 1, 1, Rgba8::opaque(0, 255, 0));
    clip_doc.sprite.cels = vec![
        Cel {
            layer_id: lid("lyr_base"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_base"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 2,
        },
        Cel {
            layer_id: lid("lyr_clip"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_clip"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 0,
        },
        Cel {
            layer_id: lid("lyr_top"),
            frame_id: fid("frm_1"),
            content_id: cid("cnt_top"),
            x: 0,
            y: 0,
            opacity: 255,
            z_index: 0,
        },
    ];
    assert_eq!(
        Compositor::render(&clip_doc, &scene("frm_1"))
            .unwrap()
            .get_pixel(0, 0),
        Some(Rgba8::opaque(255, 0, 0))
    );
    assert_engines_agree(&clip_doc, &scene("frm_1"));

    // Background layer, reference layers and background fill.
    let mut layers_doc = blank_doc(ColorMode::Rgba, 4, 4);
    let mut bg_layer = mk_layer("lyr_bg", 0, None, LayerKind::Image);
    bg_layer.flags = LayerFlags {
        visible: true,
        locked: true,
        background: true,
        continuous: false,
        collapsed: false,
    };
    layers_doc.sprite.layers = vec![
        bg_layer,
        mk_layer("lyr_ref", 1, None, LayerKind::Reference),
        mk_layer("lyr_img", 2, None, LayerKind::Image),
    ];
    let bg_pixels = [
        Rgba8::opaque(255, 0, 0),
        Rgba8::TRANSPARENT,
        Rgba8::TRANSPARENT,
        Rgba8::TRANSPARENT,
    ];
    insert_rgba_pixels(&mut layers_doc, "cnt_bgl", 2, 2, &bg_pixels);
    insert_rgba_solid(&mut layers_doc, "cnt_ref", 1, 1, Rgba8::opaque(0, 0, 255));
    insert_rgba_solid(&mut layers_doc, "cnt_img", 1, 1, Rgba8::opaque(0, 255, 0));
    layers_doc.sprite.cels = vec![
        Cel::new(lid("lyr_bg"), fid("frm_1"), cid("cnt_bgl"), 0, 0),
        Cel::new(lid("lyr_ref"), fid("frm_1"), cid("cnt_ref"), 1, 1),
        Cel::new(lid("lyr_img"), fid("frm_1"), cid("cnt_img"), 2, 2),
    ];
    let layers_doc_valid = {
        let copy = layers_doc.clone();
        copy.validate(&Policy::for_tests()).unwrap();
        copy
    };
    let default_req = scene("frm_1");
    let with_bg_layer = Compositor::render(&layers_doc_valid, &default_req).unwrap();
    assert_eq!(with_bg_layer.get_pixel(0, 0), Some(Rgba8::opaque(255, 0, 0)));
    assert_eq!(with_bg_layer.get_pixel(1, 1), Some(Rgba8::TRANSPARENT));
    assert_eq!(with_bg_layer.get_pixel(2, 2), Some(Rgba8::opaque(0, 255, 0)));
    assert_engines_agree(&layers_doc_valid, &default_req);
    let include_ref = scene("frm_1").with_reference_layers(true);
    let with_ref = Compositor::render(&layers_doc_valid, &include_ref).unwrap();
    assert_eq!(with_ref.get_pixel(1, 1), Some(Rgba8::opaque(0, 0, 255)));
    assert_engines_agree(&layers_doc_valid, &include_ref);
    let with_fill = Compositor::render(
        &layers_doc_valid,
        &scene("frm_1").with_background(RenderBackground::Color(Rgba8::opaque(5, 6, 7))),
    )
    .unwrap();
    assert_eq!(with_fill.get_pixel(3, 3), Some(Rgba8::opaque(5, 6, 7)));
    assert_eq!(with_fill.get_pixel(0, 0), Some(Rgba8::opaque(255, 0, 0)));

    // Linked cels: same content referenced by two frames with different placement.
    let mut linked = empty_doc(ColorMode::Rgba, 4, 2);
    linked.sprite.frames.push(Frame::new(fid("frm_2"), 80));
    insert_rgba_solid(&mut linked, "cnt_shared", 2, 2, Rgba8::opaque(12, 34, 56));
    push_cel(&mut linked, "lyr_1", "frm_1", "cnt_shared", 0, 0, 255, 0);
    push_cel(&mut linked, "lyr_1", "frm_2", "cnt_shared", 2, 0, 255, 0);
    let frame1 = Compositor::render(&linked, &scene("frm_1")).unwrap();
    assert_eq!(frame1.get_pixel(0, 0), Some(Rgba8::opaque(12, 34, 56)));
    assert_eq!(frame1.get_pixel(2, 0), Some(Rgba8::TRANSPARENT));
    let frame2 = Compositor::render(&linked, &scene("frm_2")).unwrap();
    assert_eq!(frame2.get_pixel(0, 0), Some(Rgba8::TRANSPARENT));
    assert_eq!(frame2.get_pixel(2, 0), Some(Rgba8::opaque(12, 34, 56)));
    assert_engines_agree(&linked, &scene("frm_1"));
    assert_engines_agree(&linked, &scene("frm_2"));
}

fn onion_doc() -> Document {
    let mut doc = blank_doc(ColorMode::Rgba, 3, 1);
    doc.sprite.layers = vec![mk_layer("lyr_1", 0, None, LayerKind::Image)];
    insert_rgba_solid(&mut doc, "cnt_1", 1, 1, Rgba8::new(200, 100, 50, 255));
    insert_rgba_solid(&mut doc, "cnt_2", 1, 1, Rgba8::new(0, 200, 0, 255));
    insert_rgba_solid(&mut doc, "cnt_3", 1, 1, Rgba8::new(100, 150, 200, 255));
    doc.sprite.cels = vec![
        Cel::new(lid("lyr_1"), fid("frm_1"), cid("cnt_1"), 0, 0),
        Cel::new(lid("lyr_1"), fid("frm_2"), cid("cnt_2"), 1, 0),
        Cel::new(lid("lyr_1"), fid("frm_3"), cid("cnt_3"), 2, 0),
    ];
    doc.sprite.frames = vec![
        Frame::new(fid("frm_1"), 100),
        Frame::new(fid("frm_2"), 100),
        Frame::new(fid("frm_3"), 100),
    ];
    doc.sprite.tags = vec![FrameTag {
        id: TagId::parse("tag_all").unwrap(),
        name: "all".into(),
        start_frame_id: fid("frm_1"),
        end_frame_id: fid("frm_3"),
        direction: TagDirection::Forward,
        repeat: 0,
        color: RgbColor::new(255, 136, 0),
        user_data: None,
    }];
    doc.validate(&Policy::for_tests()).unwrap();
    doc
}

#[test]
fn onion_skin_merge_tint_positions_loop_tag_and_limits() {
    let doc = onion_doc();
    let request = scene("frm_2");
    assert_eq!(
        Compositor::render(&doc, &request).unwrap().get_pixel(1, 0),
        Some(Rgba8::opaque(0, 200, 0))
    );

    let options = OnionSkinOptions::enabled()
        .with_frames(1, 1)
        .with_opacity(128, 0)
        .with_kind(OnionSkinType::Merge)
        .with_position(OnionSkinPosition::Behind);
    // Disable loop_tag for non-cyclic neighbors on frame 2 (it is interior anyway).
    let mut options = options;
    options.loop_tag = false;
    let req = scene("frm_2").with_onion_skin(options.clone());
    let merged = Compositor::render(&doc, &req).unwrap();
    assert_eq!(merged.get_pixel(0, 0), Some(Rgba8::new(200, 100, 50, 128)));
    assert_eq!(merged.get_pixel(1, 0), Some(Rgba8::opaque(0, 200, 0)));
    assert_eq!(merged.get_pixel(2, 0), Some(Rgba8::new(100, 150, 200, 128)));
    assert_engines_agree(&doc, &req);

    // Tint: previous red-ish, next blue-ish.
    let tinted_options = OnionSkinOptions::enabled()
        .with_frames(1, 1)
        .with_opacity(128, 0)
        .with_kind(OnionSkinType::RedBlueTint);
    let mut tinted_options = tinted_options;
    tinted_options.loop_tag = false;
    let tinted_req = scene("frm_2").with_onion_skin(tinted_options);
    let tinted = Compositor::render(&doc, &tinted_req).unwrap();
    let prev_tint = onion_tint(Rgba8::new(200, 100, 50, 255), true);
    let next_tint = onion_tint(Rgba8::new(100, 150, 200, 255), false);
    assert_eq!(
        tinted.get_pixel(0, 0),
        Some(Rgba8::new(prev_tint.r, prev_tint.g, prev_tint.b, 128))
    );
    assert_eq!(
        tinted.get_pixel(2, 0),
        Some(Rgba8::new(next_tint.r, next_tint.g, next_tint.b, 128))
    );
    assert_engines_agree(&doc, &tinted_req);

    // Loop tag: frame 1 wraps previous to frame 3; next stays frame 2.
    let mut loop_options = OnionSkinOptions::enabled().with_frames(1, 1).with_opacity(100, 0);
    loop_options.loop_tag = true;
    let loop_req = scene("frm_1").with_onion_skin(loop_options.clone());
    let looped = Compositor::render(&doc, &loop_req).unwrap();
    // At frame1 main content is opaque at x=0; ghost previous frm3 blue at x=2, ghost next frm2 green at x=1.
    assert_eq!(looped.get_pixel(0, 0), Some(Rgba8::new(200, 100, 50, 255)));
    assert_eq!(looped.get_pixel(1, 0), Some(Rgba8::new(0, 200, 0, 100)));
    assert_eq!(looped.get_pixel(2, 0), Some(Rgba8::new(100, 150, 200, 100)));
    assert_engines_agree(&doc, &loop_req);

    // In-front vs behind differs when ghosts overlap the main frame.
    let mut overlap = blank_doc(ColorMode::Rgba, 1, 1);
    overlap.sprite.layers = vec![mk_layer("lyr_1", 0, None, LayerKind::Image)];
    overlap.sprite.frames = vec![
        Frame::new(fid("frm_1"), 100),
        Frame::new(fid("frm_2"), 100),
        Frame::new(fid("frm_3"), 100),
    ];
    insert_rgba_solid(&mut overlap, "cnt_1", 1, 1, Rgba8::opaque(255, 0, 0));
    insert_rgba_solid(&mut overlap, "cnt_2", 1, 1, Rgba8::opaque(0, 255, 0));
    insert_rgba_solid(&mut overlap, "cnt_3", 1, 1, Rgba8::opaque(0, 0, 255));
    overlap.sprite.cels = vec![
        Cel::new(lid("lyr_1"), fid("frm_1"), cid("cnt_1"), 0, 0),
        Cel::new(lid("lyr_1"), fid("frm_2"), cid("cnt_2"), 0, 0),
        Cel::new(lid("lyr_1"), fid("frm_3"), cid("cnt_3"), 0, 0),
    ];
    let mut behind_opts = OnionSkinOptions::enabled().with_frames(1, 0).with_opacity(128, 0);
    behind_opts.loop_tag = false;
    let behind_req = scene("frm_2").with_onion_skin(behind_opts.clone());
    let behind = Compositor::render(&overlap, &behind_req).unwrap();
    assert_eq!(behind.get_pixel(0, 0), Some(Rgba8::opaque(0, 255, 0)));
    let mut front_opts = behind_opts;
    front_opts.position = OnionSkinPosition::InFront;
    let front_req = scene("frm_2").with_onion_skin(front_opts);
    let front = Compositor::render(&overlap, &front_req).unwrap();
    assert_eq!(
        front.get_pixel(0, 0),
        Some(composite_pixel(
            BlendMode::Normal,
            Rgba8::opaque(0, 255, 0),
            Rgba8::opaque(255, 0, 0),
            128
        ))
    );
    assert_engines_agree(&overlap, &behind_req);
    assert_engines_agree(&overlap, &front_req);

    // RenderService enforces ghost limit and does not pollute the scene cache.
    let policy = Policy::for_tests(); // max_onion_ghosts = 4
    let mut service = RenderService::new(policy);
    let snapshot = Arc::new(DocumentSnapshot::new(doc.clone()));
    let base_req = scene("frm_1").with_background(RenderBackground::Checker);
    let scene_render = service.render(&snapshot, &base_req).unwrap();
    let stats_before = service.cache_stats();
    assert!(stats_before.inserts > 0);
    let too_many = OnionSkinOptions::enabled().with_frames(3, 2);
    let err = service
        .render(&snapshot, &scene("frm_1").with_onion_skin(too_many))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
    let allowed = OnionSkinOptions::enabled().with_frames(1, 1);
    let onion_render = service
        .render(&snapshot, &scene("frm_1").with_onion_skin(allowed))
        .unwrap();
    let stats_after = service.cache_stats();
    assert_eq!(
        stats_before, stats_after,
        "onion render must not touch scene cache"
    );
    assert_eq!(scene_render, Compositor::render(&doc, &base_req).unwrap());
    assert!(onion_render.get_pixel(2, 0).unwrap().a > 0);

    // current_layer_only requires scope_layer_id.
    let mut bad = OnionSkinOptions::enabled();
    bad.current_layer_only = true;
    let err = Compositor::render(&doc, &scene("frm_2").with_onion_skin(bad)).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[derive(Clone, Debug)]
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }
    fn range(&mut self, min: u32, max_exclusive: u32) -> u32 {
        min + self.next() % (max_exclusive - min)
    }
    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[(self.next() as usize) % values.len()]
    }
    fn chance(&mut self, percent: u32) -> bool {
        self.range(0, 100) < percent
    }
}

fn random_content(doc: &mut Document, rng: &mut Lcg, id: &str, width: u32, height: u32, mode: ColorMode) {
    let area = (width * height) as usize;
    let buffer: PixelBuffer = match mode {
        ColorMode::Rgba => {
            let mut pixels = Vec::with_capacity(area);
            for _ in 0..area {
                let alpha = rng.pick(&[0u8, 1, 64, 127, 128, 200, 254, 255]);
                let color = if alpha == 0 {
                    Rgba8::TRANSPARENT
                } else {
                    Rgba8::new(rng.next() as u8, rng.next() as u8, rng.next() as u8, alpha)
                };
                pixels.push(color);
            }
            rgba_buffer(&doc.tile_arena, width, height, &pixels)
        }
        ColorMode::Indexed => {
            let indices: Vec<u8> = (0..area).map(|_| rng.pick(&[0, 0, 1, 2, 3, 4, 5])).collect();
            indexed_buffer(&doc.tile_arena, width, height, &indices, 0)
        }
        ColorMode::Grayscale => {
            let pixels: Vec<(u8, u8)> = (0..area)
                .map(|_| (rng.next() as u8, rng.pick(&[0u8, 64, 128, 255])))
                .collect();
            gray_buffer(&doc.tile_arena, width, height, &pixels)
        }
    };
    insert_content(doc, id, buffer);
}

fn random_document(seed: u64) -> Document {
    let mut rng = Lcg(seed);
    let width = rng.range(70, 131);
    let height = rng.range(66, 91);
    let mode = rng.pick(&[ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale]);
    let mut doc = blank_doc(mode, width, height);
    let blends = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Addition,
        BlendMode::Subtract,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::SoftLight,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::Divide,
    ];
    let mut layers: Vec<Layer> = Vec::new();
    let mut cels: Vec<Cel> = Vec::new();
    let mut content_counter = 0u32;
    let mut next_content = |doc: &mut Document, rng: &mut Lcg| -> ContentId {
        content_counter += 1;
        let id = format!("cnt_{content_counter}");
        let cw = rng.range(1, 14);
        let ch = rng.range(1, 12);
        random_content(doc, rng, &id, cw, ch, mode);
        cid(&id)
    };
    let mut add_cel = |doc: &mut Document, layer: &Layer, rng: &mut Lcg, content: ContentId, z: i32| {
        let cel_mp = &doc.contents.get(&content).unwrap();
        let x = rng.range(0, width + 8) as i32 - 6;
        let y = rng.range(0, height + 8) as i32 - 6;
        let _ = (cel_mp.width(), cel_mp.height());
        cels.push(Cel {
            layer_id: layer.id.clone(),
            frame_id: fid("frm_1"),
            content_id: content,
            x,
            y,
            opacity: rng.pick(&[0u8, 64, 128, 200, 255]),
            z_index: z,
        });
    };

    // Root layer 0 (may be background).
    let mut root0 = mk_layer("lyr_0", 0, None, LayerKind::Image);
    if rng.chance(20) {
        root0.flags.background = true;
        root0.flags.locked = true;
        root0.opacity = 255;
        root0.blend_mode = BlendMode::Normal;
    } else {
        root0.opacity = rng.pick(&[0u8, 64, 128, 200, 255]);
        root0.blend_mode = rng.pick(&blends);
        root0.flags.visible = rng.chance(85);
    }
    let root0_content = next_content(&mut doc, &mut rng);
    let root0_z = if root0.flags.background {
        0
    } else {
        rng.range(0, 4) as i32 - 1
    };
    add_cel(&mut doc, &root0, &mut rng, root0_content, root0_z);
    layers.push(root0);

    // Group with 1-2 children.
    let mut group = mk_layer("lyr_group", 1, None, LayerKind::Group);
    group.opacity = rng.pick(&[64u8, 128, 200, 255]);
    group.blend_mode = rng.pick(&[
        BlendMode::Normal,
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
    ]);
    group.flags.visible = rng.chance(90);
    layers.push(group);
    let child_count = rng.range(1, 3);
    for index in 0..child_count {
        let id = format!("lyr_g{index}");
        let mut child = mk_layer(&id, index, Some("lyr_group"), LayerKind::Image);
        child.opacity = rng.pick(&[64u8, 128, 200, 255]);
        child.blend_mode = rng.pick(&blends);
        child.flags.visible = rng.chance(85);
        let content = next_content(&mut doc, &mut rng);
        let z = rng.range(0, 4) as i32 - 1;
        add_cel(&mut doc, &child, &mut rng, content, z);
        layers.push(child);
    }

    // Root non-clipping base layer and optional clipping layers.
    let mut root_image = mk_layer("lyr_img", 2, None, LayerKind::Image);
    root_image.opacity = rng.pick(&[64u8, 128, 200, 255]);
    root_image.blend_mode = rng.pick(&blends);
    root_image.flags.visible = rng.chance(90);
    let content = next_content(&mut doc, &mut rng);
    let image_z = rng.range(0, 5) as i32 - 2;
    add_cel(&mut doc, &root_image, &mut rng, content, image_z);
    layers.push(root_image);

    let mut order = 3u32;
    let clip_count = rng.range(0, 3);
    for index in 0..clip_count {
        let id = format!("lyr_clip{index}");
        let mut clip = mk_layer(&id, order, None, LayerKind::Image);
        clip.clipping = true;
        clip.opacity = rng.pick(&[64u8, 128, 200, 255]);
        clip.blend_mode = rng.pick(&blends);
        clip.flags.visible = rng.chance(85);
        let content = next_content(&mut doc, &mut rng);
        add_cel(&mut doc, &clip, &mut rng, content, 0); // clipping cel zIndex must be 0
        layers.push(clip);
        order += 1;
    }

    // Optional reference layer.
    if rng.chance(50) {
        let mut reference = mk_layer("lyr_ref", order, None, LayerKind::Reference);
        reference.opacity = rng.pick(&[128u8, 255]);
        reference.blend_mode = rng.pick(&[BlendMode::Normal, BlendMode::Screen]);
        let content = next_content(&mut doc, &mut rng);
        add_cel(&mut doc, &reference, &mut rng, content, 0);
        layers.push(reference);
    }

    doc.sprite.layers = layers;
    doc.sprite.cels = cels;
    doc
}

#[test]
fn property_random_documents_compositor_matches_reference_and_cache() {
    for seed in 0..32u64 {
        let doc = random_document(0x9E37_0000 + seed);
        let mut rng = Lcg(seed.wrapping_mul(7919).wrapping_add(17));
        let background = match rng.range(0, 3) {
            0 => RenderBackground::Transparent,
            1 => RenderBackground::Checker,
            _ => RenderBackground::Color(Rgba8::new(
                rng.next() as u8,
                rng.next() as u8,
                rng.next() as u8,
                rng.pick(&[128u8, 255]),
            )),
        };
        let request = scene("frm_1")
            .with_background(background)
            .with_reference_layers(rng.chance(40))
            .with_allow_pass_through(rng.chance(50));
        let tile = Compositor::render(&doc, &request).unwrap();
        let reference = ReferenceCompositor::render(&doc, &request).unwrap();
        assert_eq!(tile, reference, "seed {seed} background {background:?}");
        let parallel = Compositor::render_parallel(&doc, &request, 4).unwrap();
        assert_eq!(tile, parallel, "seed {seed} parallel");
        let snapshot = Arc::new(DocumentSnapshot::new(doc.clone()));
        let mut service = RenderService::with_cache_bytes(Policy::for_tests(), 512 * 1024);
        let cached = service.render(&snapshot, &request).unwrap();
        assert_eq!(tile, cached, "seed {seed} cached");
        // Second render is a pure cache hit and identical.
        let cached_again = service.render(&snapshot, &request).unwrap();
        assert_eq!(tile, cached_again, "seed {seed} cached again");
        assert!(service.cache_stats().hits > 0, "seed {seed} expected cache hits");
        // Region render matches a crop of the full surface.
        let region = Rect::new(
            rng.range(0, 20) as i32,
            rng.range(0, 20) as i32,
            rng.range(5, 40),
            rng.range(5, 30),
        );
        let region_request = request.clone().with_region(region);
        let region_render = Compositor::render(&doc, &region_request).unwrap();
        let region_ref = ReferenceCompositor::render(&doc, &region_request).unwrap();
        assert_eq!(region_render, region_ref, "seed {seed} region");
        let cached_region = service.render(&snapshot, &region_request).unwrap();
        assert_eq!(region_render, cached_region, "seed {seed} cached region");
    }
}

#[test]
fn cache_hits_lru_region_and_fail_safe_invalidation() {
    // Canvas spanning 3x2 tiles; cel only touches tile (0,0).
    let mut doc = blank_doc(ColorMode::Rgba, 130, 70);
    doc.sprite.layers = vec![mk_layer("lyr_1", 0, None, LayerKind::Image)];
    let mut pixels = vec![Rgba8::TRANSPARENT; 10 * 10];
    pixels[0] = Rgba8::opaque(255, 0, 0);
    insert_rgba_pixels(&mut doc, "cnt_1", 10, 10, &pixels);
    doc.sprite.cels = vec![Cel::new(lid("lyr_1"), fid("frm_1"), cid("cnt_1"), 2, 2)];
    doc.validate(&Policy::for_tests()).unwrap();
    let arena = Arc::clone(&doc.tile_arena);
    let clock = FixedClock::new(1000);
    let policy = Policy::for_tests();
    let mut engine = HistoryEngine::with_clock(
        Arc::new(DocumentSnapshot::new(doc)),
        policy.clone(),
        Arc::new(clock),
    );
    let mut service = RenderService::new(policy);
    let request = scene("frm_1").with_background(RenderBackground::Checker);

    // Initial render: 3x2 = 6 misses/inserts.
    let first = service.render(&engine.snapshot(), &request).unwrap();
    let stats = service.cache_stats();
    assert_eq!(stats.entries, 6);
    assert_eq!(stats.misses, 6);
    assert_eq!(stats.inserts, 6);
    assert_eq!(stats.hits, 0);

    // Second identical render: 6 hits.
    let second = service.render(&engine.snapshot(), &request).unwrap();
    assert_eq!(first, second);
    let stats = service.cache_stats();
    assert_eq!(stats.hits, 6);
    assert_eq!(stats.misses, 6);
    assert_eq!(stats.entries, 6);

    // Edit pixel inside tile (0,0) without explicit invalidation: fail-safe deps invalidate only that tile.
    let ids = FixedIds::new();
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .edit_cel_pixels(&ids, &lid("lyr_1"), &fid("frm_1"), |draft| {
            draft.set_pixel(3, 3, PixelValue::Rgba(Rgba8::opaque(0, 255, 0)))
        })
        .unwrap();
    let outcome = engine
        .commit(&mut scope, CommitOptions::new("p", HistoryOrigin::ui()))
        .unwrap();
    drop(scope);
    assert_eq!(outcome.revision, 2);
    let after_edit = service.render(&engine.snapshot(), &request).unwrap();
    let fresh = Compositor::render(engine.snapshot().document(), &request).unwrap();
    assert_eq!(after_edit, fresh);
    assert_eq!(after_edit.get_pixel(5, 5), Some(Rgba8::opaque(0, 255, 0)));
    let stats = service.cache_stats();
    assert_eq!(stats.stale_invalidations, 1);
    assert_eq!(stats.hits, 6 + 5);
    assert_eq!(stats.misses, 6 + 1);
    assert_eq!(stats.entries, 6);

    // Undo and redo also produce valid cache results (fail-safe).
    engine.undo().unwrap();
    let after_undo = service.render(&engine.snapshot(), &request).unwrap();
    assert_eq!(
        after_undo,
        Compositor::render(engine.snapshot().document(), &request).unwrap()
    );
    assert_eq!(after_undo.get_pixel(2, 2), Some(Rgba8::opaque(255, 0, 0)));
    assert_eq!(after_undo.get_pixel(5, 5), Some(Rgba8::new(255, 255, 255, 255)));
    engine.redo().unwrap();
    let after_redo = service.render(&engine.snapshot(), &request).unwrap();
    assert_eq!(
        after_redo,
        Compositor::render(engine.snapshot().document(), &request).unwrap()
    );
    assert_eq!(after_redo.get_pixel(5, 5), Some(Rgba8::opaque(0, 255, 0)));

    // Explicit invalidation by dirty event removes overlapping tile(s) immediately.
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .set_layer_opacity(&lid("lyr_1"), 128)
        .unwrap();
    let outcome = engine
        .commit(&mut scope, CommitOptions::new("opacity", HistoryOrigin::ui()))
        .unwrap();
    drop(scope);
    let entries_before = service.cache().len();
    assert_eq!(entries_before, 6);
    service.invalidate_dirty(&engine.snapshot().document().id, &outcome.dirty);
    // Layer property change without a pixel region conservatively invalidates the document cache.
    assert_eq!(service.cache().len(), 0);
    let after_opacity = service.render(&engine.snapshot(), &request).unwrap();
    assert_eq!(
        after_opacity,
        Compositor::render(engine.snapshot().document(), &request).unwrap()
    );

    // Region invalidation only removes intersecting tiles (pixel dirty region).
    let mut scope = engine.begin_transaction();
    scope
        .mutator_mut()
        .unwrap()
        .edit_cel_pixels(&ids, &lid("lyr_1"), &fid("frm_1"), |draft| {
            draft.set_pixel(4, 4, PixelValue::Rgba(Rgba8::opaque(1, 2, 3)))
        })
        .unwrap();
    let outcome = engine
        .commit(&mut scope, CommitOptions::new("px", HistoryOrigin::ui()))
        .unwrap();
    drop(scope);
    // Populate cache after opacity change, then apply region invalidation on the same current snapshot.
    let _ = service.render(&engine.snapshot(), &request).unwrap();
    service.cache_mut().clear();
    let _ = service.render(&engine.snapshot(), &request).unwrap();
    // Simulate only region dirty from the last pixel commit on freshly filled cache for previous snapshot? Instead
    // use cache.invalidate_dirty directly with a single tile dirty summary.
    let mut dirty = outcome.dirty.clone();
    dirty.layer_ids.clear();
    dirty.structure_changed = false;
    dirty.palette_changed = false;
    let removed = {
        // Re-add one cache entry per tile through fresh service render then invalidate the dirty region.
        service.cache_mut().clear();
        let _ = service.render(&engine.snapshot(), &request).unwrap();
        let before = service.cache().len();
        service.invalidate_dirty(&engine.snapshot().document().id, &dirty);
        before - service.cache().len()
    };
    assert_eq!(removed, 1, "dirty pixel region intersects exactly tile (0,0)");
    // Re-render fills the invalidated tile and matches fresh output.
    let final_render = service.render(&engine.snapshot(), &request).unwrap();
    assert_eq!(
        final_render,
        Compositor::render(engine.snapshot().document(), &request).unwrap()
    );

    // LRU byte budget: 4 tiles of 16 KiB = 64 KiB, budget for 2 tiles.
    let mut lru_doc = blank_doc(ColorMode::Rgba, 128, 128);
    lru_doc.sprite.layers = vec![mk_layer("lyr_1", 0, None, LayerKind::Image)];
    insert_rgba_solid(&mut lru_doc, "cnt_1", 1, 1, Rgba8::opaque(9, 9, 9));
    lru_doc.sprite.cels = vec![Cel::new(lid("lyr_1"), fid("frm_1"), cid("cnt_1"), 0, 0)];
    let snapshot = Arc::new(DocumentSnapshot::new(lru_doc));
    let mut lru_service = RenderService::with_cache_bytes(Policy::for_tests(), 32 * 1024);
    let full = lru_service.render(&snapshot, &scene("frm_1")).unwrap();
    let stats = lru_service.cache_stats();
    assert_eq!(stats.inserts, 4);
    assert_eq!(stats.evictions, 2);
    assert_eq!(stats.entries, 2);
    assert!(stats.bytes <= 32 * 1024);
    assert_eq!(
        full,
        Compositor::render(snapshot.document(), &scene("frm_1")).unwrap()
    );
    let options = SceneTileOptions {
        background: RenderBackground::Transparent,
        include_reference_layers: false,
        allow_pass_through: true,
    };
    let _ = lru_service
        .get_scene_tile(&snapshot, &fid("frm_1"), TileKey { tx: 1, ty: 1 }, options)
        .unwrap();
    let _ = lru_service
        .get_scene_tile(&snapshot, &fid("frm_1"), TileKey { tx: 0, ty: 0 }, options)
        .unwrap();
    let _ = lru_service
        .get_scene_tile(&snapshot, &fid("frm_1"), TileKey { tx: 1, ty: 1 }, options)
        .unwrap();
    let stats = lru_service.cache_stats();
    assert!(stats.hits >= 1, "recently used tile should hit before eviction");

    drop(service);
    drop(lru_service);
    drop(engine);
    drop(snapshot);
    assert_eq!(arena.live_tiles(), 0);
}

#[test]
fn parallel_render_matches_single_thread_for_onion_and_regions() {
    let doc = random_document(0xABCD_1234);
    let request = scene("frm_1").with_background(RenderBackground::Checker);
    let sequential = Compositor::render(&doc, &request).unwrap();
    let parallel = Compositor::render_parallel(&doc, &request, 4).unwrap();
    assert_eq!(sequential, parallel);
    let region_req = request.with_region(Rect::new(3, 5, 65, 33));
    assert_eq!(
        Compositor::render(&doc, &region_req).unwrap(),
        Compositor::render_parallel(&doc, &region_req, 3).unwrap()
    );
    let onion_doc = onion_doc();
    let onion_req = scene("frm_2").with_onion_skin(OnionSkinOptions::enabled().with_frames(1, 1));
    assert_eq!(
        Compositor::render(&onion_doc, &onion_req).unwrap(),
        Compositor::render_parallel(&onion_doc, &onion_req, 2).unwrap()
    );
}

#[test]
fn surface_helpers_and_docs_consistency() {
    let surface = Surface::new(2, 2, Rgba8::opaque(1, 2, 3));
    assert_eq!(surface.width(), 2);
    assert_eq!(surface.bytes().len(), 16);
    let mut surface = surface;
    assert!(surface.set_pixel(1, 1, Rgba8::opaque(4, 5, 6)));
    assert!(!surface.set_pixel(2, 0, Rgba8::opaque(0, 0, 0)));
    assert_eq!(surface.get_pixel(1, 1), Some(Rgba8::opaque(4, 5, 6)));
    assert_eq!(surface.get_pixel(2, 0), None);
    let cropped = surface.crop(1, 1, 5, 5).unwrap();
    assert_eq!(cropped.size(), (1, 1));
    assert_eq!(
        Surface::from_bytes(1, 1, vec![1, 2, 3, 4])
            .unwrap()
            .get_pixel(0, 0),
        Some(Rgba8::new(1, 2, 3, 4))
    );
    assert!(Surface::from_bytes(1, 1, vec![1, 2, 3]).is_err());
    let _ = (
        PaletteId::parse("pal_x").unwrap(),
        PaletteEntry::new(Rgba8::BLACK),
        Palette {
            id: PaletteId::parse("pal_2").unwrap(),
            frame_id: fid("frm_1"),
            entries: vec![],
            name: None,
            source: None,
            transparent_index: None,
        },
    );
    let _ = (
        BitMask::new(1, 1),
        Selection::empty(1, 1),
        CanvasSpec::new(1, 1),
        CoreError::invalid_argument("x"),
        PaletteId::parse("pal_x").unwrap(),
    );
}
