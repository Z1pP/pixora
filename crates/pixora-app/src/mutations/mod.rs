//! Pure mutation operations applied to a [`DocumentMutator`] overlay.
//!
//! Every function in this module tree receives read-your-writes access through
//! `mutator.document()` and records changes exclusively through the mutator,
//! so auto-transactions, explicit transactions, `apply_operations` and tool
//! sessions share one implementation.

pub mod animation;
pub mod draw;
pub mod import;
pub mod layers;
pub mod palette;
pub mod selection;
pub mod transform;

use pixora_core::color::Palette;
use pixora_core::geometry::BitMask;
use pixora_core::history::DocumentMutator;
use pixora_core::model::{Cel, Document, Layer, LayerKind, Selection};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId};

use crate::app::{OpEnv, PixoraApp};
use crate::params::{field_error, opt_i64, opt_str, parse_frame_id, parse_layer_id};

/// Returns `true` for operations executed through the mutation dispatcher.
pub(crate) fn is_mutation_op(op: &str) -> bool {
    matches!(
        op,
        "create_layer"
            | "delete_layer"
            | "rename_layer"
            | "move_layer"
            | "set_layer_visibility"
            | "set_layer_opacity"
            | "set_layer_blend_mode"
            | "set_layer_properties"
            | "draw_pixel"
            | "draw_pixels"
            | "draw_line"
            | "draw_rectangle"
            | "draw_ellipse"
            | "draw_polygon"
            | "draw_polyline"
            | "fill_area"
            | "erase_area"
            | "erase_stroke"
            | "move_layer_content"
            | "flip_layer"
            | "flip_frame"
            | "rotate_layer"
            | "rotate_frame"
            | "replace_color"
            | "copy_region"
            | "outline_region"
            | "transform_region"
            | "duplicate_layer"
            | "import_image"
            | "create_selection"
            | "clear_selection"
            | "invert_selection"
            | "move_selection"
            | "delete_selection_content"
            | "create_frame"
            | "duplicate_frame"
            | "delete_frame"
            | "reorder_frames"
            | "set_frame_duration"
            | "set_frame_durations"
            | "create_animation_tag"
            | "update_animation_tag"
            | "delete_animation_tag"
            | "create_palette"
            | "add_palette_color"
            | "remove_palette_color"
            | "set_palette_color"
            | "set_palette"
            | "set_palette_transparent_index"
    )
}

/// Applies one mutation operation to the staging overlay.
pub(crate) fn apply(
    env: &OpEnv,
    mutator: &mut DocumentMutator,
    op: &str,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    match op {
        "create_layer" => layers::op_create_layer(env, mutator, params),
        "delete_layer" => layers::op_delete_layer(env, mutator, params),
        "rename_layer" => layers::op_rename_layer(env, mutator, params),
        "move_layer" => layers::op_move_layer(env, mutator, params),
        "set_layer_visibility" => layers::op_set_layer_visibility(env, mutator, params),
        "set_layer_opacity" => layers::op_set_layer_opacity(env, mutator, params),
        "set_layer_blend_mode" => layers::op_set_layer_blend_mode(env, mutator, params),
        "set_layer_properties" => layers::op_set_layer_properties(env, mutator, params),
        "draw_pixel" => draw::op_draw_pixel(env, mutator, params),
        "draw_pixels" => draw::op_draw_pixels(env, mutator, params),
        "draw_line" => draw::op_draw_line(env, mutator, params),
        "draw_rectangle" => draw::op_draw_rectangle(env, mutator, params),
        "draw_ellipse" => draw::op_draw_ellipse(env, mutator, params),
        "draw_polygon" => draw::op_draw_polygon(env, mutator, params),
        "draw_polyline" => draw::op_draw_polyline(env, mutator, params),
        "fill_area" => draw::op_fill_area(env, mutator, params),
        "erase_area" => draw::op_erase_area(env, mutator, params),
        "erase_stroke" => draw::op_erase_stroke(env, mutator, params),
        "move_layer_content" => draw::op_move_layer_content(env, mutator, params),
        "flip_layer" => transform::op_flip_layer(env, mutator, params),
        "flip_frame" => transform::op_flip_frame(env, mutator, params),
        "rotate_layer" => transform::op_rotate_layer(env, mutator, params),
        "rotate_frame" => transform::op_rotate_frame(env, mutator, params),
        "replace_color" => transform::op_replace_color(env, mutator, params),
        "copy_region" => transform::op_copy_region(env, mutator, params),
        "outline_region" => transform::op_outline_region(env, mutator, params),
        "transform_region" => transform::op_transform_region(env, mutator, params),
        "duplicate_layer" => transform::op_duplicate_layer(env, mutator, params),
        "import_image" => import::op_import_image(env, mutator, params),
        "create_selection" => selection::op_create_selection(env, mutator, params),
        "clear_selection" => selection::op_clear_selection(env, mutator, params),
        "invert_selection" => selection::op_invert_selection(env, mutator, params),
        "move_selection" => selection::op_move_selection(env, mutator, params),
        "delete_selection_content" => selection::op_delete_selection_content(env, mutator, params),
        "create_frame" => animation::op_create_frame(env, mutator, params),
        "duplicate_frame" => animation::op_duplicate_frame(env, mutator, params),
        "delete_frame" => animation::op_delete_frame(env, mutator, params),
        "reorder_frames" => animation::op_reorder_frames(env, mutator, params),
        "set_frame_duration" => animation::op_set_frame_duration(env, mutator, params),
        "set_frame_durations" => animation::op_set_frame_durations(env, mutator, params),
        "create_animation_tag" => animation::op_create_animation_tag(env, mutator, params),
        "update_animation_tag" => animation::op_update_animation_tag(env, mutator, params),
        "delete_animation_tag" => animation::op_delete_animation_tag(env, mutator, params),
        "create_palette" => palette::op_create_palette(env, mutator, params),
        "add_palette_color" => palette::op_add_palette_color(env, mutator, params),
        "remove_palette_color" => palette::op_remove_palette_color(env, mutator, params),
        "set_palette_color" => palette::op_set_palette_color(env, mutator, params),
        "set_palette" => palette::op_set_palette(env, mutator, params),
        "set_palette_transparent_index" => palette::op_set_palette_transparent_index(env, mutator, params),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown mutation operation: {other}"),
        )),
    }
}

/// Read-only document operations routed outside the mutation dispatcher.
pub(crate) fn read_only_ops(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &crate::types::CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "sample_color" => draw::op_sample_color(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown read-only operation: {other}"),
        )),
    }
}

// ----------------------------------------------------------------------
// Shared resolution / inspection helpers
// ----------------------------------------------------------------------

pub(crate) fn frame_id_of(doc: &Document, raw: &str) -> CoreResult<FrameId> {
    let id = parse_frame_id(raw)?;
    if doc.sprite.frame_index(&id).is_none() {
        return Err(
            CoreError::new(ErrorCode::FrameNotFound, format!("Frame {id} not found")).with_details(
                JsonValue::object([("entity", "frame".into()), ("id", id.as_str().into())]),
            ),
        );
    }
    Ok(id)
}

pub(crate) fn frame_by_index(doc: &Document, index: i64) -> CoreResult<(FrameId, usize)> {
    if index < 0 || index as usize >= doc.sprite.frames.len() {
        return Err(CoreError::new(
            ErrorCode::FrameNotFound,
            format!("Frame index {index} is out of range"),
        )
        .with_details(JsonValue::object([("frame_index", index.into())])));
    }
    let idx = index as usize;
    Ok((doc.sprite.frames[idx].id.clone(), idx))
}

/// Resolves `frame_id` / `frame_index` fields of `obj`.
pub(crate) fn resolve_frame_in(
    doc: &Document,
    obj: &JsonValue,
    active: Option<&FrameId>,
    default_first: bool,
) -> CoreResult<Option<(FrameId, usize)>> {
    let by_id = opt_str(obj, "frame_id")?;
    let by_index = opt_i64(obj, "frame_index")?;
    if by_id.is_some() && by_index.is_some() {
        return Err(field_error(
            "frame_id",
            "frame_id and frame_index are mutually exclusive",
        ));
    }
    if let Some(raw) = by_id {
        let id = frame_id_of(doc, raw)?;
        let idx = doc.sprite.frame_index(&id).expect("validated above");
        return Ok(Some((id, idx)));
    }
    if let Some(index) = by_index {
        return frame_by_index(doc, index).map(Some);
    }
    if let Some(active) = active {
        if let Some(idx) = doc.sprite.frame_index(active) {
            return Ok(Some((active.clone(), idx)));
        }
    }
    if default_first {
        return Ok(doc.sprite.frames.first().map(|frame| (frame.id.clone(), 0)));
    }
    Ok(None)
}

/// Resolves the target frame from operation params or the editing context.
pub(crate) fn resolve_target_frame(
    doc: &Document,
    env: &OpEnv,
    params: &JsonValue,
) -> CoreResult<(FrameId, usize)> {
    resolve_frame_in(doc, params, env.context.active_frame_id.as_ref(), true)?.ok_or_else(|| {
        CoreError::new(ErrorCode::FrameNotFound, "Document has no frames")
            .with_details(JsonValue::object([("entity", "frame".into())]))
    })
}

/// Resolves the target layer from `layer_id` or the editing context.
pub(crate) fn resolve_layer_id(doc: &Document, env: &OpEnv, params: &JsonValue) -> CoreResult<LayerId> {
    if let Some(raw) = opt_str(params, "layer_id")? {
        let id = parse_layer_id(raw)?;
        if doc.sprite.layer(&id).is_none() {
            return Err(
                CoreError::new(ErrorCode::LayerNotFound, format!("Layer {id} not found")).with_details(
                    JsonValue::object([("entity", "layer".into()), ("id", id.as_str().into())]),
                ),
            );
        }
        return Ok(id);
    }
    if let Some(active) = &env.context.active_layer_id {
        if doc.sprite.layer(active).is_some() {
            return Ok(active.clone());
        }
    }
    crate::app::topmost_drawable_layer(doc).ok_or_else(|| {
        CoreError::new(ErrorCode::LayerNotFound, "Document has no drawable layers")
            .with_details(JsonValue::object([("entity", "layer".into())]))
    })
}

pub(crate) fn layer_ancestors<'a>(doc: &'a Document, layer: &'a Layer) -> Vec<&'a Layer> {
    let mut ancestors = Vec::new();
    let mut cursor = layer.parent_id.as_ref();
    let mut guard = 0usize;
    while let Some(parent_id) = cursor {
        if guard > doc.sprite.layers.len() {
            break;
        }
        guard += 1;
        let Some(parent) = doc.sprite.layer(parent_id) else {
            break;
        };
        ancestors.push(parent);
        cursor = parent.parent_id.as_ref();
    }
    ancestors
}

pub(crate) fn layer_is_hidden(doc: &Document, layer: &Layer) -> bool {
    !layer.flags.visible || layer_ancestors(doc, layer).iter().any(|l| !l.flags.visible)
}

pub(crate) fn layer_is_locked(doc: &Document, layer: &Layer) -> bool {
    layer.flags.locked || layer_ancestors(doc, layer).iter().any(|l| l.flags.locked)
}

/// Checks that a layer can be painted on (not a group, unlocked, visible).
pub(crate) fn ensure_drawable_layer(doc: &Document, layer_id: &LayerId) -> CoreResult<Layer> {
    let Some(layer) = doc.sprite.layer(layer_id) else {
        return Err(
            CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")).with_details(
                JsonValue::object([("entity", "layer".into()), ("id", layer_id.as_str().into())]),
            ),
        );
    };
    if layer.kind == LayerKind::Group {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            format!("Layer {layer_id} is a group and cannot hold pixels"),
        )
        .with_details(JsonValue::object([
            ("reason", "layer_is_group".into()),
            ("layer_id", layer_id.as_str().into()),
        ])));
    }
    if layer_is_locked(doc, layer) && !layer.flags.background {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked")).with_details(
                JsonValue::object([
                    ("layer_id", layer_id.as_str().into()),
                    ("reason", "locked".into()),
                ]),
            ),
        );
    }
    if layer_is_hidden(doc, layer) {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            format!("Layer {layer_id} is hidden; drawing on hidden layers is forbidden"),
        )
        .with_details(JsonValue::object([
            ("reason", "layer_hidden".into()),
            ("layer_id", layer_id.as_str().into()),
        ])));
    }
    Ok(layer.clone())
}

pub(crate) fn active_palette_for<'a>(doc: &'a Document, frame_id: &FrameId) -> Option<&'a Palette> {
    doc.sprite.active_palette(frame_id)
}

pub(crate) fn canvas_int_rect(doc: &Document) -> pixora_core::geometry::IntRect {
    pixora_core::geometry::IntRect {
        x0: 0,
        y0: 0,
        x1: i64::from(doc.sprite.canvas.width),
        y1: i64::from(doc.sprite.canvas.height),
    }
}

/// Allowed pixel mask: whole canvas, optionally intersected with selection.
pub(crate) fn allowed_mask(doc: &Document, clip_to_selection: bool) -> BitMask {
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let mut mask = BitMask::filled(width, height, true);
    if clip_to_selection && !doc.selection.is_empty() {
        for y in 0..height {
            for x in 0..width {
                if mask.get(x, y) && !doc.selection.mask.get(x, y) {
                    mask.set(x, y, false);
                }
            }
        }
    }
    mask
}

/// Builds a new `Selection` from a mask, bumping `mask_revision`.
pub(crate) fn next_selection(doc: &Document, mask: BitMask) -> Selection {
    let mut selection = Selection::from_mask(mask);
    selection.mask_revision = doc.selection.mask_revision.saturating_add(1);
    selection
}

/// Resolves a palette for `frame_id` (active palette) or fails for indexed.
pub(crate) fn require_palette<'a>(doc: &'a Document, frame_id: &FrameId) -> CoreResult<&'a Palette> {
    active_palette_for(doc, frame_id).ok_or_else(|| {
        CoreError::new(
            ErrorCode::InvalidPalette,
            format!("No active palette for frame {frame_id}"),
        )
        .with_details(JsonValue::object([
            ("frame_id", frame_id.as_str().into()),
            ("reason", "no_palettes".into()),
        ]))
    })
}

/// Resolves a `palette_id` or the active palette for `frame_id`.
pub(crate) fn resolve_palette<'a>(
    doc: &'a Document,
    params: &JsonValue,
    frame_id: &FrameId,
) -> CoreResult<&'a Palette> {
    if let Some(raw) = opt_str(params, "palette_id")? {
        let id = crate::params::parse_palette_id(raw)?;
        return doc.sprite.palette_set.by_id(&id).ok_or_else(|| {
            CoreError::new(ErrorCode::PaletteNotFound, format!("Palette {id} not found")).with_details(
                JsonValue::object([("entity", "palette".into()), ("id", id.as_str().into())]),
            )
        });
    }
    active_palette_for(doc, frame_id).ok_or_else(|| {
        CoreError::new(
            ErrorCode::PaletteNotFound,
            "No palette is active for the requested frame",
        )
        .with_details(JsonValue::object([("reason", "no_palettes".into())]))
    })
}

pub(crate) fn cel_json(cel: &Cel) -> JsonValue {
    JsonValue::object([
        ("layer_id", cel.layer_id.as_str().to_string().into()),
        ("frame_id", cel.frame_id.as_str().to_string().into()),
        ("content_id", cel.content_id.as_str().to_string().into()),
        ("x", cel.x.into()),
        ("y", cel.y.into()),
        ("opacity", i64::from(cel.opacity).into()),
        ("z_index", cel.z_index.into()),
    ])
}

pub(crate) fn layer_from_id(doc: &Document, id: &LayerId) -> CoreResult<Layer> {
    doc.sprite.layer(id).cloned().ok_or_else(|| {
        CoreError::new(ErrorCode::LayerNotFound, format!("Layer {id} not found")).with_details(
            JsonValue::object([("entity", "layer".into()), ("id", id.as_str().into())]),
        )
    })
}

pub(crate) fn int_to_u8(value: i64, field: &str) -> CoreResult<u8> {
    if !(0..=255).contains(&value) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("Parameter '{field}' must be in 0..=255, got {value}"),
        )
        .with_details(JsonValue::object([
            ("field", field.into()),
            ("value", value.into()),
            ("min", 0i64.into()),
            ("max", 255i64.into()),
        ])));
    }
    Ok(value as u8)
}
