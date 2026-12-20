//! Document and sprite invariant validators (P1-01).
//!
//! All validators are pure functions. They return structured [`CoreError`]s
//! with a JSON `path` in `details` and specific `ErrorCode`s where the catalog
//! has a dedicated code (`LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `GRAPH_CYCLE`,
//! `TAG_RANGE_INVALID`, palette/color codes, `LIMIT_EXCEEDED`, ...).

use std::collections::{BTreeMap, BTreeSet};

use crate::color::{validate_palette_set, PixelFormat};
use crate::pixel::ContentStore;
use crate::policy::Policy;
use crate::util::{ContentId, CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId};

use super::types::{Document, DocumentMetadata, DocumentSettings, GridSpec, Layer, Selection, Sprite};

/// Maximum tag name length in characters (ADR-0004 / `03_DOCUMENT_MODEL.md`).
pub const TAG_NAME_MAX_LEN: u32 = 64;

/// Content descriptor needed by sprite validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContentInfo {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
}

pub(crate) type ContentLookup<'a> = dyn Fn(&ContentId) -> Option<ContentInfo> + 'a;

fn make_error(
    code: ErrorCode,
    message: impl Into<String>,
    path: &str,
    extras: impl IntoIterator<Item = (&'static str, JsonValue)>,
) -> CoreError {
    let mut obj = JsonValue::object([("path", path.to_string().into())]);
    for (key, value) in extras {
        obj.insert(key, value);
    }
    CoreError::new(code, message).with_details(obj)
}

fn invalid(path: &str, message: impl Into<String>) -> CoreError {
    CoreError::invalid_argument(message).with_details(JsonValue::object([("path", path.to_string().into())]))
}

fn value_out_of_range(path: &str, message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::ValueOutOfRange, message)
        .with_details(JsonValue::object([("path", path.to_string().into())]))
}

fn limit_error(path: &str, limit: u64, actual: u64, message: impl Into<String>) -> CoreError {
    make_error(
        ErrorCode::LimitExceeded,
        message,
        path,
        [("limit", limit.into()), ("actual", actual.into())],
    )
}

fn check_optional_object(path: &str, value: &Option<JsonValue>) -> CoreResult<()> {
    if let Some(value) = value {
        if !matches!(value, JsonValue::Object(_)) {
            return Err(invalid(path, format!("{path} must be a JSON object")));
        }
    }
    Ok(())
}

fn check_name_len(path: &str, value: &str, max_len: u32, what: &str, allow_empty: bool) -> CoreResult<()> {
    let count = value.chars().count() as u64;
    if !allow_empty && count == 0 {
        return Err(invalid(path, format!("{what} must not be empty")));
    }
    if count > u64::from(max_len) {
        return Err(limit_error(
            path,
            u64::from(max_len),
            count,
            format!("{what} exceeds the maximum length of {max_len} characters"),
        ));
    }
    Ok(())
}

/// Validates canvas dimensions and pixel ratio against policy limits.
fn validate_canvas(canvas: &super::types::CanvasSpec, policy: &Policy) -> CoreResult<()> {
    if canvas.width == 0 {
        return Err(invalid("canvas.width", "Canvas width must be positive"));
    }
    if canvas.height == 0 {
        return Err(invalid("canvas.height", "Canvas height must be positive"));
    }
    if canvas.width > policy.limits.max_canvas_side {
        return Err(limit_error(
            "canvas.width",
            u64::from(policy.limits.max_canvas_side),
            u64::from(canvas.width),
            format!(
                "Canvas width {} exceeds max_canvas_side {}",
                canvas.width, policy.limits.max_canvas_side
            ),
        ));
    }
    if canvas.height > policy.limits.max_canvas_side {
        return Err(limit_error(
            "canvas.height",
            u64::from(policy.limits.max_canvas_side),
            u64::from(canvas.height),
            format!(
                "Canvas height {} exceeds max_canvas_side {}",
                canvas.height, policy.limits.max_canvas_side
            ),
        ));
    }
    let pixels = canvas.pixel_count();
    if pixels > policy.limits.max_canvas_pixels {
        return Err(limit_error(
            "canvas",
            policy.limits.max_canvas_pixels,
            pixels,
            format!(
                "Canvas area {pixels} exceeds max_canvas_pixels {}",
                policy.limits.max_canvas_pixels
            ),
        ));
    }
    if canvas.pixel_ratio.w == 0 {
        return Err(value_out_of_range(
            "canvas.pixelRatio.w",
            "Pixel ratio width must be positive",
        ));
    }
    if canvas.pixel_ratio.h == 0 {
        return Err(value_out_of_range(
            "canvas.pixelRatio.h",
            "Pixel ratio height must be positive",
        ));
    }
    Ok(())
}

fn validate_grid(grid: &GridSpec) -> CoreResult<()> {
    if grid.width == 0 {
        return Err(value_out_of_range("grid.width", "Grid width must be positive"));
    }
    if grid.height == 0 {
        return Err(value_out_of_range("grid.height", "Grid height must be positive"));
    }
    Ok(())
}

fn validate_layers(sprite: &Sprite, policy: &Policy) -> CoreResult<()> {
    let layers = &sprite.layers;
    if layers.is_empty() {
        return Err(invalid("layers", "A sprite must contain at least one layer"));
    }
    if layers.len() > policy.limits.max_layers as usize {
        return Err(limit_error(
            "layers",
            u64::from(policy.limits.max_layers),
            layers.len() as u64,
            format!(
                "Layer count {} exceeds max_layers {}",
                layers.len(),
                policy.limits.max_layers
            ),
        ));
    }

    let max_name_len = policy.limits.max_name_len;
    let mut index_by_id: BTreeMap<&LayerId, usize> = BTreeMap::new();
    for (index, layer) in layers.iter().enumerate() {
        if index_by_id.insert(&layer.id, index).is_some() {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!("Duplicate layer id {}", layer.id),
                &format!("layers[{index}].id"),
                [("layerId", layer.id.as_str().into())],
            ));
        }
        let path = format!("layers[{index}].name");
        check_name_len(&path, &layer.name, max_name_len, "Layer name", true)?;
        check_optional_object(&format!("layers[{index}].userData"), &layer.user_data)?;
    }

    // Parent existence and kind.
    for (index, layer) in layers.iter().enumerate() {
        if let Some(parent_id) = &layer.parent_id {
            let Some(&parent_index) = index_by_id.get(parent_id) else {
                return Err(make_error(
                    ErrorCode::LayerNotFound,
                    format!("Layer {} references missing parent {}", layer.id, parent_id),
                    &format!("layers[{index}].parentId"),
                    [
                        ("layerId", layer.id.as_str().into()),
                        ("parentId", parent_id.as_str().into()),
                    ],
                ));
            };
            if layers[parent_index].kind != super::types::LayerKind::Group {
                return Err(make_error(
                    ErrorCode::InvalidArgument,
                    format!("Parent {} of layer {} is not a group", parent_id, layer.id),
                    &format!("layers[{index}].parentId"),
                    [
                        ("layerId", layer.id.as_str().into()),
                        ("parentId", parent_id.as_str().into()),
                    ],
                ));
            }
        }
    }

    // Cycle detection: walk parent chains.
    for start in 0..layers.len() {
        let mut visited: BTreeSet<usize> = BTreeSet::new();
        let mut current = Some(start);
        while let Some(index) = current {
            if !visited.insert(index) {
                return Err(make_error(
                    ErrorCode::GraphCycle,
                    format!("Layer tree contains a cycle involving layer {}", layers[start].id),
                    &format!("layers[{start}].parentId"),
                    [("layerId", layers[start].id.as_str().into())],
                ));
            }
            current = layers[index]
                .parent_id
                .as_ref()
                .and_then(|parent_id| index_by_id.get(parent_id).copied());
        }
    }

    // Sibling orders must be exactly 0..n-1 per parent.
    let mut children: BTreeMap<Option<&LayerId>, Vec<usize>> = BTreeMap::new();
    for (index, layer) in layers.iter().enumerate() {
        children.entry(layer.parent_id.as_ref()).or_default().push(index);
    }
    for (parent_id, mut child_indices) in children {
        child_indices.sort_by_key(|&index| (layers[index].order, index));
        let count = child_indices.len();
        for (expected, &index) in child_indices.iter().enumerate() {
            let actual = layers[index].order;
            if actual != expected as u32 {
                return Err(make_error(
                    ErrorCode::InvalidArgument,
                    format!(
                        "Sibling layer orders must be contiguous 0..{}, found order {actual} at layer {}",
                        count - 1,
                        layers[index].id
                    ),
                    &format!("layers[{index}].order"),
                    [
                        ("layerId", layers[index].id.as_str().into()),
                        (
                            "parentId",
                            parent_id.map_or(JsonValue::Null, |id| id.as_str().into()),
                        ),
                        ("expected", (expected as u32).into()),
                        ("actual", actual.into()),
                    ],
                ));
            }
        }
    }

    // Background rules.
    let mut background_count = 0usize;
    for (index, layer) in layers.iter().enumerate() {
        if !layer.flags.background {
            continue;
        }
        background_count += 1;
        let path = format!("layers[{index}].flags.background");
        let fail = |message: &str, field: &str| -> CoreError {
            make_error(
                ErrorCode::InvalidArgument,
                message,
                &path,
                [("layerId", layer.id.as_str().into()), ("field", field.into())],
            )
        };
        if background_count > 1 {
            return Err(fail(
                "Only one background layer is allowed per document",
                "flags.background",
            ));
        }
        if layer.kind != super::types::LayerKind::Image {
            return Err(fail("Background layer must be an image layer", "kind"));
        }
        if layer.parent_id.is_some() {
            return Err(fail("Background layer must be a root layer", "parentId"));
        }
        if layer.order != 0 {
            return Err(fail(
                "Background layer must be the lowest root layer (order 0)",
                "order",
            ));
        }
        if !layer.flags.locked {
            return Err(fail("Background layer must be locked", "flags.locked"));
        }
        if layer.opacity != 255 {
            return Err(fail("Background layer opacity must be 255", "opacity"));
        }
        if layer.blend_mode != crate::color::BlendMode::Normal {
            return Err(fail("Background layer blend mode must be normal", "blendMode"));
        }
        if layer.clipping {
            return Err(fail("Background layer cannot be a clipping layer", "clipping"));
        }
    }

    // Clipping rules.
    for (index, layer) in layers.iter().enumerate() {
        if !layer.clipping {
            continue;
        }
        let path = format!("layers[{index}].clipping");
        if layer.kind == super::types::LayerKind::Group {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                "Group layers cannot be clipping layers",
                &path,
                [("layerId", layer.id.as_str().into())],
            ));
        }
        if layer.flags.background {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                "Background layer cannot be a clipping layer",
                &path,
                [("layerId", layer.id.as_str().into())],
            ));
        }
        let base = layers
            .iter()
            .filter(|other| {
                other.parent_id == layer.parent_id && other.order < layer.order && !other.clipping
            })
            .max_by_key(|other| other.order);
        let Some(base) = base else {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!(
                    "Clipping layer {} requires a lower non-clipping sibling as its base",
                    layer.id
                ),
                &path,
                [("layerId", layer.id.as_str().into())],
            ));
        };
        if base.kind == super::types::LayerKind::Group || base.flags.background {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!(
                    "Base layer {} of clipping layer {} must be a non-group, non-background layer",
                    base.id, layer.id
                ),
                &path,
                [
                    ("layerId", layer.id.as_str().into()),
                    ("baseLayerId", base.id.as_str().into()),
                ],
            ));
        }
    }

    Ok(())
}

fn validate_frames(sprite: &Sprite, policy: &Policy) -> CoreResult<BTreeMap<FrameId, usize>> {
    let frames = &sprite.frames;
    if frames.is_empty() {
        return Err(invalid("frames", "A sprite must contain at least one frame"));
    }
    if frames.len() > policy.limits.max_frames as usize {
        return Err(limit_error(
            "frames",
            u64::from(policy.limits.max_frames),
            frames.len() as u64,
            format!(
                "Frame count {} exceeds max_frames {}",
                frames.len(),
                policy.limits.max_frames
            ),
        ));
    }
    let mut positions: BTreeMap<FrameId, usize> = BTreeMap::new();
    for (index, frame) in frames.iter().enumerate() {
        if positions.insert(frame.id.clone(), index).is_some() {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!("Duplicate frame id {}", frame.id),
                &format!("frames[{index}].id"),
                [("frameId", frame.id.as_str().into())],
            ));
        }
        if frame.duration_ms == 0 {
            return Err(make_error(
                ErrorCode::ValueOutOfRange,
                "Frame durationMs must be in 1..=65535",
                &format!("frames[{index}].durationMs"),
                [("frameId", frame.id.as_str().into())],
            ));
        }
    }
    Ok(positions)
}

fn validate_cels(
    sprite: &Sprite,
    lookup: &ContentLookup<'_>,
    layers_by_id: &BTreeMap<&LayerId, &Layer>,
    frame_positions: &BTreeMap<FrameId, usize>,
) -> CoreResult<()> {
    let required_format = sprite.color_mode.pixel_format();
    let mut seen: BTreeSet<(&LayerId, &FrameId)> = BTreeSet::new();
    for (index, cel) in sprite.cels.iter().enumerate() {
        if !seen.insert((&cel.layer_id, &cel.frame_id)) {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!(
                    "Duplicate cel for layer {} and frame {}",
                    cel.layer_id, cel.frame_id
                ),
                &format!("cels[{index}]"),
                [
                    ("layerId", cel.layer_id.as_str().into()),
                    ("frameId", cel.frame_id.as_str().into()),
                ],
            ));
        }
        let Some(layer) = layers_by_id.get(&cel.layer_id) else {
            return Err(make_error(
                ErrorCode::LayerNotFound,
                format!("Cel references missing layer {}", cel.layer_id),
                &format!("cels[{index}].layerId"),
                [("layerId", cel.layer_id.as_str().into())],
            ));
        };
        if layer.kind == super::types::LayerKind::Group {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!("Cel cannot reference group layer {}", cel.layer_id),
                &format!("cels[{index}].layerId"),
                [("layerId", cel.layer_id.as_str().into())],
            ));
        }
        if !frame_positions.contains_key(&cel.frame_id) {
            return Err(make_error(
                ErrorCode::FrameNotFound,
                format!("Cel references missing frame {}", cel.frame_id),
                &format!("cels[{index}].frameId"),
                [("frameId", cel.frame_id.as_str().into())],
            ));
        }
        let Some(info) = lookup(&cel.content_id) else {
            return Err(make_error(
                ErrorCode::NotFound,
                format!("Cel references missing content {}", cel.content_id),
                &format!("cels[{index}].contentId"),
                [("contentId", cel.content_id.as_str().into())],
            ));
        };
        if info.format != required_format {
            return Err(make_error(
                ErrorCode::UnsupportedColorMode,
                format!(
                    "Cel content {} has format {}, but color mode {} requires {}",
                    cel.content_id,
                    info.format.as_str(),
                    sprite.color_mode.as_str(),
                    required_format.as_str()
                ),
                &format!("cels[{index}].contentId"),
                [
                    ("contentId", cel.content_id.as_str().into()),
                    ("expectedFormat", required_format.as_str().into()),
                    ("actualFormat", info.format.as_str().into()),
                ],
            ));
        }
        if layer.clipping && cel.z_index != 0 {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!(
                    "Clipping layer {} requires cel zIndex 0 (found {})",
                    layer.id, cel.z_index
                ),
                &format!("cels[{index}].zIndex"),
                [
                    ("layerId", layer.id.as_str().into()),
                    ("frameId", cel.frame_id.as_str().into()),
                    ("zIndex", cel.z_index.into()),
                ],
            ));
        }
    }
    Ok(())
}

fn validate_tags(
    sprite: &Sprite,
    frame_positions: &BTreeMap<FrameId, usize>,
    policy: &Policy,
) -> CoreResult<()> {
    let tags = &sprite.tags;
    if tags.len() > policy.limits.max_tags as usize {
        return Err(limit_error(
            "tags",
            u64::from(policy.limits.max_tags),
            tags.len() as u64,
            format!(
                "Tag count {} exceeds max_tags {}",
                tags.len(),
                policy.limits.max_tags
            ),
        ));
    }
    let max_tag_name = TAG_NAME_MAX_LEN.min(policy.limits.max_name_len);
    let mut seen_ids: BTreeSet<&str> = BTreeSet::new();
    for (index, tag) in tags.iter().enumerate() {
        if !seen_ids.insert(tag.id.as_str()) {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                format!("Duplicate tag id {}", tag.id),
                &format!("tags[{index}].id"),
                [("tagId", tag.id.as_str().into())],
            ));
        }
        let path = format!("tags[{index}].name");
        check_name_len(&path, &tag.name, max_tag_name, "Tag name", false)?;
        let Some(&start) = frame_positions.get(&tag.start_frame_id) else {
            return Err(make_error(
                ErrorCode::FrameNotFound,
                format!(
                    "Tag {} references missing start frame {}",
                    tag.id, tag.start_frame_id
                ),
                &format!("tags[{index}].startFrameId"),
                [("tagId", tag.id.as_str().into())],
            ));
        };
        let Some(&end) = frame_positions.get(&tag.end_frame_id) else {
            return Err(make_error(
                ErrorCode::FrameNotFound,
                format!("Tag {} references missing end frame {}", tag.id, tag.end_frame_id),
                &format!("tags[{index}].endFrameId"),
                [("tagId", tag.id.as_str().into())],
            ));
        };
        if start > end {
            return Err(make_error(
                ErrorCode::TagRangeInvalid,
                format!(
                    "Tag {} start frame index {start} is after end frame index {end}",
                    tag.id
                ),
                &format!("tags[{index}].startFrameId"),
                [
                    ("tagId", tag.id.as_str().into()),
                    ("startIndex", (start as u64).into()),
                    ("endIndex", (end as u64).into()),
                ],
            ));
        }
        check_optional_object(&format!("tags[{index}].userData"), &tag.user_data)?;
    }
    Ok(())
}

fn validate_palettes(
    sprite: &Sprite,
    frame_positions: &BTreeMap<FrameId, usize>,
    policy: &Policy,
) -> CoreResult<()> {
    let frame_ids: Vec<FrameId> = sprite.frames.iter().map(|frame| frame.id.clone()).collect();
    validate_palette_set(
        &sprite.palette_set,
        &frame_ids,
        sprite.color_mode,
        policy.limits.max_palette_entries,
    )?;
    let mut previous_position: Option<usize> = None;
    for (index, palette) in sprite.palette_set.palettes.iter().enumerate() {
        let Some(&position) = frame_positions.get(&palette.frame_id) else {
            // Already reported by validate_palette_set; keep validation defensive.
            return Err(make_error(
                ErrorCode::InvalidPalette,
                format!(
                    "Palette {} references unknown frame {}",
                    palette.id, palette.frame_id
                ),
                &format!("palettes[{index}].frameId"),
                [("paletteId", palette.id.as_str().into())],
            ));
        };
        if let Some(previous) = previous_position {
            if position <= previous {
                return Err(make_error(
                    ErrorCode::InvalidPalette,
                    "Palettes must be ordered by frame position",
                    &format!("palettes[{index}].frameId"),
                    [
                        ("paletteId", palette.id.as_str().into()),
                        ("frameId", palette.frame_id.as_str().into()),
                    ],
                ));
            }
        }
        previous_position = Some(position);
        if let Some(name) = &palette.name {
            check_name_len(
                &format!("palettes[{index}].name"),
                name,
                policy.limits.max_name_len,
                "Palette name",
                true,
            )?;
        }
        if let Some(source) = &palette.source {
            check_name_len(
                &format!("palettes[{index}].source"),
                source,
                policy.limits.max_string_len,
                "Palette source",
                true,
            )?;
        }
        for (entry_index, entry) in palette.entries.iter().enumerate() {
            if let Some(name) = &entry.name {
                check_name_len(
                    &format!("palettes[{index}].entries[{entry_index}].name"),
                    name,
                    policy.limits.max_name_len,
                    "Palette entry name",
                    true,
                )?;
            }
        }
    }
    Ok(())
}

/// Validates a sprite using a content descriptor lookup (shared by documents and IR parsing).
pub(crate) fn validate_sprite_with(
    sprite: &Sprite,
    lookup: &ContentLookup<'_>,
    policy: &Policy,
) -> CoreResult<()> {
    validate_canvas(&sprite.canvas, policy)?;
    validate_grid(&sprite.grid)?;
    validate_layers(sprite, policy)?;
    let frame_positions = validate_frames(sprite, policy)?;
    let layers_by_id: BTreeMap<&LayerId, &Layer> =
        sprite.layers.iter().map(|layer| (&layer.id, layer)).collect();
    validate_cels(sprite, lookup, &layers_by_id, &frame_positions)?;
    validate_tags(sprite, &frame_positions, policy)?;
    validate_palettes(sprite, &frame_positions, policy)?;
    Ok(())
}

/// Validates a sprite against its content store and policy.
pub fn validate_sprite(sprite: &Sprite, contents: &ContentStore, policy: &Policy) -> CoreResult<()> {
    let lookup = |id: &ContentId| -> Option<ContentInfo> {
        contents.get(id).map(|content| ContentInfo {
            format: content.format(),
            width: content.width(),
            height: content.height(),
        })
    };
    validate_sprite_with(sprite, &lookup, policy)
}

fn validate_selection(selection: &Selection, width: u32, height: u32) -> CoreResult<()> {
    if selection.mask.width() != width || selection.mask.height() != height {
        return Err(make_error(
            ErrorCode::InvalidArgument,
            format!(
                "Selection mask dimensions {}x{} do not match canvas {}x{}",
                selection.mask.width(),
                selection.mask.height(),
                width,
                height
            ),
            "selection.mask",
            [
                ("expectedWidth", width.into()),
                ("expectedHeight", height.into()),
                ("actualWidth", selection.mask.width().into()),
                ("actualHeight", selection.mask.height().into()),
            ],
        ));
    }
    let computed = selection.mask.bounds();
    if selection.bounds != computed {
        return Err(invalid(
            "selection.bounds",
            "Selection bounds do not match the mask bounding box",
        ));
    }
    Ok(())
}

pub(crate) fn validate_settings(settings: &DocumentSettings) -> CoreResult<()> {
    check_optional_object("settings.userData", &settings.user_data)
}

pub(crate) fn validate_metadata(metadata: &DocumentMetadata, policy: &Policy) -> CoreResult<()> {
    if let Some(title) = &metadata.title {
        check_name_len(
            "metadata.title",
            title,
            policy.limits.max_title_len,
            "Document title",
            true,
        )?;
    }
    for (path, value) in [
        ("metadata.createdAt", &metadata.created_at),
        ("metadata.modifiedAt", &metadata.modified_at),
        ("metadata.appVersion", &metadata.app_version),
    ] {
        if let Some(value) = value {
            check_name_len(path, value, policy.limits.max_string_len, "Metadata string", true)?;
        }
    }
    check_optional_object("metadata.custom", &metadata.custom)?;
    check_optional_object("metadata.extensions", &metadata.extensions)?;
    Ok(())
}

/// Validates all document invariants against `policy`.
pub fn validate_document(document: &Document, policy: &Policy) -> CoreResult<()> {
    if document.revision == 0 {
        return Err(invalid("revision", "Document revision must be at least 1"));
    }
    for content in document.contents.iter().map(|(_, content)| content) {
        content.validate()?;
    }
    let lookup = |id: &ContentId| -> Option<ContentInfo> {
        document.contents.get(id).map(|content| ContentInfo {
            format: content.format(),
            width: content.width(),
            height: content.height(),
        })
    };
    validate_sprite_with(&document.sprite, &lookup, policy)?;
    validate_selection(
        &document.selection,
        document.sprite.canvas.width,
        document.sprite.canvas.height,
    )?;
    validate_settings(&document.settings)?;
    validate_metadata(&document.metadata, policy)?;
    Ok(())
}
