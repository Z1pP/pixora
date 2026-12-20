//! P1-01 model invariant tests (positive and negative cases).

mod support;

use std::sync::Arc;

use pixora_core::color::{ColorMode, Palette, PaletteEntry, PixelFormat, Rgba8};
use pixora_core::geometry::{BitMask, Rect};
use pixora_core::model::{validate_document, BackgroundPreference, Layer, LayerKind, Selection};
use pixora_core::pixel::{CelContent, PixelBuffer};
use pixora_core::util::{CoreError, ErrorCode, JsonValue};
use pixora_core::Policy;
use support::*;

fn assert_error(error: &CoreError, code: ErrorCode, path: Option<&str>) {
    assert_eq!(error.code, code, "unexpected code: {error:?}");
    if let Some(expected) = path {
        assert_eq!(
            error_path(error).as_deref(),
            Some(expected),
            "unexpected path for {error:?}"
        );
    }
}

#[test]
fn valid_fixture_passes_for_every_color_mode() {
    for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
        let (doc, policy) = fixture(mode);
        doc.validate(&policy).unwrap();
        doc.sprite.validate(&doc.contents, &policy).unwrap();
        validate_document(&doc, &policy).unwrap();
        let content = doc.contents.get(&cid("cnt_1")).unwrap();
        assert_eq!(content.format(), mode.pixel_format());
        assert_eq!(doc.sprite.pixel_format(), mode.pixel_format());
        assert_eq!(doc.selection, Selection::empty(8, 6));
    }
}

#[test]
fn canvas_and_grid_limits_and_ranges() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);

    doc.sprite.canvas.width = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("canvas.width"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.canvas.height = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("canvas.height"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.canvas.width = policy.limits.max_canvas_side + 1;
    doc.sprite.canvas.height = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("canvas.width"));
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("limit")
            .and_then(JsonValue::as_i64),
        Some(i64::from(policy.limits.max_canvas_side))
    );

    let (doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_canvas_pixels = 40;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("canvas"));
    // With a sufficient test limit the same document is valid.
    policy.limits.max_canvas_pixels = 48;
    doc.validate(&policy).unwrap();

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.canvas.pixel_ratio.w = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::ValueOutOfRange, Some("canvas.pixelRatio.w"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.canvas.pixel_ratio.h = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::ValueOutOfRange, Some("canvas.pixelRatio.h"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.grid.width = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::ValueOutOfRange, Some("grid.width"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.grid.height = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::ValueOutOfRange, Some("grid.height"));
}

#[test]
fn layer_tree_structure_and_limits() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers.clear();
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers"));

    let (doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_layers = 4;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("layers"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let duplicate = doc.sprite.layers[0].id.clone();
    doc.sprite.layers[1].id = duplicate;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[1].id"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[1].parent_id = Some(lid("lyr_missing"));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LayerNotFound, Some("layers[1].parentId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[1].parent_id = Some(lid("lyr_bg"));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[1].parentId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[2].parent_id = Some(lid("lyr_group"));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::GraphCycle, Some("layers[2].parentId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[2].order = 3;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[2].order"));

    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_name_len = 10;
    doc.sprite.layers[1].name = "LongLayerName".to_string();
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("layers[1].name"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[1].user_data = Some(JsonValue::String("not-an-object".into()));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[1].userData"));
}

#[test]
fn background_layer_rules() {
    // Wrong kind.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].kind = LayerKind::Reference;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    // Not a root layer (rearrange siblings so the order check passes first).
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].parent_id = Some(lid("lyr_group"));
    doc.sprite.layers[0].order = 2;
    doc.sprite.layers[1].order = 0;
    doc.sprite.layers[2].order = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    // Not the lowest root layer.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].order = 1;
    doc.sprite.layers[1].order = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    // Must be locked, opaque, normal, not clipping.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].flags.locked = false;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].opacity = 254;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].blend_mode = pixora_core::BlendMode::Multiply;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[0].clipping = true;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[0].flags.background"),
    );

    // Only one background layer.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[1].flags.background = true;
    doc.sprite.layers[1].flags.locked = true;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some("layers[1].flags.background"),
    );
}

#[test]
fn clipping_layer_rules() {
    // Groups cannot clip.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[2].clipping = true;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[2].clipping"));

    // Lowest sibling cannot clip (no base).
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[3].order = 1;
    doc.sprite.layers[4].order = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[4].clipping"));

    // Background cannot serve as a base.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.layers[1].clipping = true;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[1].clipping"));

    // A group cannot serve as a base.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let mut extra = Layer::new(lid("lyr_extra"), LayerKind::Image, "Extra", 3);
    extra.clipping = true;
    doc.sprite.layers.push(extra);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("layers[5].clipping"));
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("baseLayerId")
            .and_then(JsonValue::as_str),
        Some("lyr_group")
    );

    // Clipping layers require zIndex 0 on their cels.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let index = cel_index(&doc, "lyr_clip", "frm_1");
    doc.sprite.cels[index].z_index = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::InvalidArgument,
        Some(&format!("cels[{index}].zIndex")),
    );

    // Multiple clipping layers may share the same valid base.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let mut second_clip = Layer::new(lid("lyr_clip2"), LayerKind::Image, "Clip 2", 2);
    second_clip.parent_id = Some(lid("lyr_group"));
    second_clip.clipping = true;
    doc.sprite.layers.push(second_clip);
    doc.validate(&policy).unwrap();
}

#[test]
fn frame_invariants() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.frames.clear();
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("frames"));

    let (doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_frames = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("frames"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.frames[1].id = fid("frm_1");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("frames[1].id"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.frames[0].duration_ms = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::ValueOutOfRange, Some("frames[0].durationMs"));
}

#[test]
fn cel_invariants() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let duplicate = doc.sprite.cels[0].clone();
    doc.sprite.cels.push(duplicate);
    let last = doc.sprite.cels.len() - 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some(&format!("cels[{last}]")));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.cels[0].layer_id = lid("lyr_missing");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LayerNotFound, Some("cels[0].layerId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.cels[0].layer_id = lid("lyr_group");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("cels[0].layerId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.cels[0].frame_id = fid("frm_missing");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::FrameNotFound, Some("cels[0].frameId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.cels[0].content_id = cid("cnt_missing");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::NotFound, Some("cels[0].contentId"));

    // A content buffer with the wrong format for the document color mode.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let raw = [1u8, 0, 0, 0];
    let bad =
        PixelBuffer::from_raw(PixelFormat::Indexed8, 2, 2, 0, &raw, Arc::clone(&doc.tile_arena)).unwrap();
    doc.contents.insert(CelContent::new(cid("cnt_bad"), bad));
    doc.sprite.cels[0].content_id = cid("cnt_bad");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::UnsupportedColorMode, Some("cels[0].contentId"));
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("expectedFormat")
            .and_then(JsonValue::as_str),
        Some("rgba8")
    );
}

#[test]
fn tag_invariants() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].name.clear();
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("tags[0].name"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].name = "a".repeat(65);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("tags[0].name"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].start_frame_id = fid("frm_missing");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::FrameNotFound, Some("tags[0].startFrameId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].end_frame_id = fid("frm_missing");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::FrameNotFound, Some("tags[0].endFrameId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].start_frame_id = fid("frm_2");
    doc.sprite.tags[0].end_frame_id = fid("frm_1");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::TagRangeInvalid, Some("tags[0].startFrameId"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let duplicate = doc.sprite.tags[0].clone();
    doc.sprite.tags.push(duplicate);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("tags[1].id"));

    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    let mut second = doc.sprite.tags[0].clone();
    second.id = tid("tag_second");
    second.name = "run".to_string();
    doc.sprite.tags.push(second);
    policy.limits.max_tags = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("tags"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.tags[0].user_data = Some(JsonValue::String("nope".into()));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("tags[0].userData"));
}

fn extra_palette(id: &str, frame: &str, transparent: Option<u8>) -> Palette {
    Palette {
        id: pid(id),
        frame_id: fid(frame),
        entries: vec![PaletteEntry::new(Rgba8::opaque(10, 20, 30))],
        name: None,
        source: None,
        transparent_index: transparent,
    }
}

#[test]
fn palette_invariants() {
    // Indexed documents require a palette covering the first frame.
    let (mut doc, policy) = fixture(ColorMode::Indexed);
    doc.sprite.palette_set.palettes.clear();
    doc.sprite.palette_set.active_palette_id = None;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    let (mut doc, policy) = fixture(ColorMode::Indexed);
    doc.sprite.palette_set.palettes[0].frame_id = fid("frm_2");
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    let (mut doc, policy) = fixture(ColorMode::Indexed);
    doc.sprite
        .palette_set
        .palettes
        .push(extra_palette("pal_2", "frm_1", Some(0)));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    let (mut doc, policy) = fixture(ColorMode::Indexed);
    doc.sprite.palette_set.palettes[0].transparent_index = None;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    let (mut doc, policy) = fixture(ColorMode::Indexed);
    doc.sprite.palette_set.palettes[0].transparent_index = Some(9);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPaletteIndex, None);

    // RGBA/Grayscale forbids transparent_index.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.palette_set.palettes[0].transparent_index = Some(0);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::UnsupportedColorMode, None);

    // RGBA may have zero palettes (no active id).
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.palette_set.palettes.clear();
    doc.sprite.palette_set.active_palette_id = None;
    doc.validate(&policy).unwrap();

    // Palettes must be sorted by frame position.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite
        .palette_set
        .palettes
        .push(extra_palette("pal_2", "frm_2", None));
    doc.sprite.palette_set.palettes.swap(0, 1);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, Some("palettes[1].frameId"));

    // Active palette must exist.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.sprite.palette_set.active_palette_id = Some(pid("pal_missing"));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    // Policy limit for reference palettes.
    let (doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_palette_entries = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidPalette, None);

    // Palette, entry and source name limits.
    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_name_len = 10;
    doc.sprite.palette_set.palettes[0].name = Some("LongPaletteName".into());
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("palettes[0].name"));

    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    for (index, layer) in doc.sprite.layers.iter_mut().enumerate() {
        layer.name = format!("L{index}");
    }
    doc.sprite.tags[0].name = "t".into();
    doc.sprite.palette_set.palettes[0].name = None;
    policy.limits.max_name_len = 4;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(
        &err,
        ErrorCode::LimitExceeded,
        Some("palettes[0].entries[1].name"),
    );

    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_string_len = 3;
    doc.sprite.palette_set.palettes[0].source = Some("pixora".into());
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("palettes[0].source"));
}

#[test]
fn selection_settings_metadata_and_revision() {
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.selection = Selection::empty(4, 4);
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("selection.mask"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    assert!(doc.selection.mask.set(2, 3, true));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("selection.bounds"));

    // A consistent non-empty selection is valid.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    let mut mask = BitMask::new(8, 6);
    mask.set(2, 3, true);
    mask.set(4, 3, true);
    doc.selection = Selection::from_mask(mask);
    assert_eq!(doc.selection.bounds, Some(Rect::new(2, 3, 3, 1)));
    doc.validate(&policy).unwrap();

    // A selection with a consistent empty bounds is valid.
    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.selection = Selection::empty(8, 6);
    doc.selection.mask_revision = 7;
    doc.validate(&policy).unwrap();

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.settings.user_data = Some(JsonValue::Int(1));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("settings.userData"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.metadata.title = Some("x".repeat(policy.limits.max_title_len as usize + 1));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("metadata.title"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.metadata.custom = Some(JsonValue::Bool(true));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("metadata.custom"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.metadata.extensions = Some(JsonValue::Array(vec![]));
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("metadata.extensions"));

    let (mut doc, mut policy) = fixture(ColorMode::Rgba);
    policy.limits.max_string_len = 5;
    doc.metadata.created_at = Some("2026-12-19T10:00:00Z".into());
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::LimitExceeded, Some("metadata.createdAt"));

    let (mut doc, policy) = fixture(ColorMode::Rgba);
    doc.revision = 0;
    let err = doc.validate(&policy).unwrap_err();
    assert_error(&err, ErrorCode::InvalidArgument, Some("revision"));

    // Background preference and color space helpers.
    assert_eq!(BackgroundPreference::default(), BackgroundPreference::Checker);
    assert_eq!(
        BackgroundPreference::parse("#ff8000ff").unwrap(),
        BackgroundPreference::Color(Rgba8::new(255, 128, 0, 255))
    );
    assert_eq!(
        BackgroundPreference::Color(Rgba8::opaque(1, 2, 3)).to_wire_string(),
        "#010203"
    );
    assert!(BackgroundPreference::parse("unknown").is_err());
}

#[test]
fn policy_argument_is_used_by_validate_document() {
    let (doc, mut policy) = fixture(ColorMode::Rgba);
    let relaxed = Policy::for_tests();
    doc.validate(&relaxed).unwrap();
    policy.limits.max_frames = 1;
    let err = doc.validate(&policy).unwrap_err();
    assert_eq!(err.code, ErrorCode::LimitExceeded);
}
