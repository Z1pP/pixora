//! Selection operations: create/clear/invert, move selected pixels and
//! delete selected content.

use pixora_core::color::{PixelValue, Rgba8};
use pixora_core::geometry::{BitMask, IntRect, Rect};
use pixora_core::history::DocumentMutator;
use pixora_core::model::{Document, Selection};
use pixora_core::render::{Compositor, RenderRequest};
use pixora_core::tools::{
    ellipse_runs, flood_fill_mask, polygon_runs, rect_runs, rgba_within_tolerance, values_within_tolerance,
    PixelRun,
};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, ToJson};

use super::draw::{
    context_background_pixel, empty_pixel_for_format, finish_edit, pixel_is_empty, read_cel_pixel,
    CelCanvasEditor, PixelEditOutcome, PixelTarget,
};
use super::{
    canvas_int_rect, ensure_drawable_layer, int_to_u8, layer_from_id, next_selection, resolve_layer_id,
    resolve_target_frame, OpEnv,
};
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_str, parse_point, parse_rect, req_i64, req_str,
};

fn mask_bbox(mask: &BitMask) -> Option<IntRect> {
    let mut bounds: Option<IntRect> = None;
    for y in 0..mask.height() {
        for x in 0..mask.width() {
            if !mask.get(x, y) {
                continue;
            }
            let cell = IntRect {
                x0: i64::from(x),
                y0: i64::from(y),
                x1: i64::from(x) + 1,
                y1: i64::from(y) + 1,
            };
            bounds = Some(match bounds {
                Some(b) => b.union(&cell),
                None => cell,
            });
        }
    }
    bounds
}

pub(crate) fn selection_json(selection: &Selection) -> JsonValue {
    JsonValue::object([
        ("non_empty", (!selection.is_empty()).into()),
        (
            "bounds",
            selection.bounds.map_or(JsonValue::Null, |r| r.to_json()),
        ),
        ("mask_revision", selection.mask_revision.into()),
    ])
}

fn mask_xor_region(a: &BitMask, b: &BitMask) -> Option<Rect> {
    let mut bounds: Option<IntRect> = None;
    for y in 0..a.height() {
        for x in 0..a.width() {
            if a.get(x, y) == b.get(x, y) {
                continue;
            }
            let cell = IntRect {
                x0: i64::from(x),
                y0: i64::from(y),
                x1: i64::from(x) + 1,
                y1: i64::from(y) + 1,
            };
            bounds = Some(match bounds {
                Some(cur) => cur.union(&cell),
                None => cell,
            });
        }
    }
    bounds.and_then(|b| b.to_rect())
}

fn combine_masks(current: &BitMask, shape: &BitMask, operation: &str) -> BitMask {
    let width = current.width();
    let height = current.height();
    let mut out = BitMask::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let c = current.get(x, y);
            let s = shape.get(x, y);
            let value = match operation {
                "replace" => s,
                "add" => c || s,
                "subtract" => c && !s,
                "intersect" => c && s,
                _ => s,
            };
            if value {
                out.set(x, y, true);
            }
        }
    }
    out
}

fn runs_to_mask(runs: &[PixelRun], width: u32, height: u32) -> BitMask {
    let mut mask = BitMask::new(width, height);
    for run in runs {
        for x in run.x0..run.x1 {
            if run.y >= 0 && x >= 0 {
                mask.set(x as u32, run.y as u32, true);
            }
        }
    }
    mask
}

fn build_color_range_mask(
    env: &OpEnv,
    doc: &Document,
    shape: &JsonValue,
    params: &JsonValue,
) -> CoreResult<BitMask> {
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let x = req_i64(shape, "x")?;
    let y = req_i64(shape, "y")?;
    if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            format!("Color range start ({x}, {y}) is outside the canvas"),
        )
        .with_details(JsonValue::object([("x", x.into()), ("y", y.into())])));
    }
    let tolerance = int_to_u8(opt_i64(shape, "tolerance")?.unwrap_or(0), "tolerance")?;
    let contiguous = bool_or(shape, "contiguous", true)?;
    let connectivity = opt_i64(shape, "connectivity")?.unwrap_or(4);
    if connectivity != 4 && connectivity != 8 {
        return Err(field_error("connectivity", "connectivity must be 4 or 8"));
    }
    let source = opt_str(shape, "source")?.unwrap_or("active_layer");
    let allowed = BitMask::filled(width, height, true);
    let start = (x as u32, y as u32);
    let mask = match source {
        "active_layer" => {
            let layer_id = resolve_layer_id(doc, env, params)?;
            let layer = layer_from_id(doc, &layer_id)?;
            if layer.kind == pixora_core::model::LayerKind::Group {
                return Err(
                    CoreError::new(ErrorCode::Conflict, format!("Layer {layer_id} is a group"))
                        .with_details(JsonValue::object([("reason", "layer_is_group".into())])),
                );
            }
            let (_frame_id, _) = resolve_target_frame(doc, env, params)?;
            let frame_id = _frame_id;
            let format = doc.sprite.pixel_format();
            let start_value = read_cel_pixel(doc, &layer_id, &frame_id, x, y)?;
            let matches = |px: u32, py: u32| -> bool {
                let value = read_cel_pixel(doc, &layer_id, &frame_id, i64::from(px), i64::from(py))
                    .unwrap_or(start_value);
                values_within_tolerance(format, start_value, value, tolerance)
            };
            flood_fill_mask(
                width,
                height,
                start,
                &allowed,
                contiguous,
                connectivity as u8,
                &matches,
            )
        }
        "visible_composite" => {
            let (frame_id, _) = resolve_target_frame(doc, env, params)?;
            let surface = Compositor::render(doc, &RenderRequest::scene(frame_id))?;
            let start_rgba = surface.get_pixel(start.0, start.1).unwrap_or(Rgba8::TRANSPARENT);
            let matches = |px: u32, py: u32| -> bool {
                let rgba = surface.get_pixel(px, py).unwrap_or(Rgba8::TRANSPARENT);
                rgba_within_tolerance(start_rgba, rgba, tolerance)
            };
            flood_fill_mask(
                width,
                height,
                start,
                &allowed,
                contiguous,
                connectivity as u8,
                &matches,
            )
        }
        other => {
            return Err(field_error(
                "source",
                format!("Unsupported color_range source: {other:?}"),
            ));
        }
    };
    Ok(mask)
}

pub(crate) fn op_create_selection(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    if let Some(value) = params.get("anti_alias") {
        if value.as_bool() == Some(true) {
            return Err(CoreError::new(
                ErrorCode::UnsupportedParameter,
                "anti_alias is not supported for pixel-art selections",
            )
            .with_details(JsonValue::object([("field", "anti_alias".into())])));
        }
    }
    if let Some(value) = params.get("feather") {
        let zero = matches!(value, JsonValue::Null | JsonValue::Int(0))
            || matches!(value, JsonValue::Float(f) if *f == 0.0);
        if !zero {
            return Err(CoreError::new(
                ErrorCode::UnsupportedParameter,
                "feather is not supported in v1.0",
            )
            .with_details(JsonValue::object([("field", "feather".into())])));
        }
    }
    let shape_json = params
        .get("shape")
        .filter(|v| v.as_object().is_some())
        .ok_or_else(|| missing("shape"))?;
    let shape_type = req_str(shape_json, "type")?;
    let operation = opt_str(params, "operation")?.unwrap_or("replace");
    if !matches!(operation, "replace" | "add" | "subtract" | "intersect") {
        return Err(field_error(
            "operation",
            format!("Unsupported selection operation: {operation:?}"),
        ));
    }
    let doc = m.document();
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let canvas = canvas_int_rect(doc);
    let shape_mask: BitMask = match shape_type {
        "rectangle" | "ellipse" => {
            let rect = parse_rect(shape_json, "shape")?;
            let runs = if shape_type == "rectangle" {
                rect_runs(rect, true, 1, &canvas)
            } else {
                ellipse_runs(rect, true, 1, &canvas)
            };
            runs_to_mask(&runs, width, height)
        }
        "polygon" => {
            let Some(points_json) = shape_json.get("points") else {
                return Err(missing("shape.points"));
            };
            let Some(items) = points_json.as_array() else {
                return Err(field_error("shape.points", "points must be an array"));
            };
            if items.len() < 3 {
                return Err(field_error("shape.points", "polygon requires at least 3 points"));
            }
            let max = env.policy.limits.max_polygon_points as usize;
            if items.len() > max {
                return Err(CoreError::limit_exceeded(format!(
                    "Polygon has {} points, limit is {max}",
                    items.len()
                )));
            }
            let mut points = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                points.push(parse_point(item, &format!("shape.points[{index}]"))?);
            }
            let runs = polygon_runs(&points, true, true, 1, &canvas);
            runs_to_mask(&runs, width, height)
        }
        "all" => BitMask::filled(width, height, true),
        "color_range" => build_color_range_mask(env, doc, shape_json, params)?,
        other => {
            return Err(field_error(
                "shape.type",
                format!("Unsupported selection shape type: {other:?}"),
            ));
        }
    };
    let current_mask = doc.selection.mask.clone();
    let combined = combine_masks(&current_mask, &shape_mask, operation);
    let changed_region = mask_xor_region(&current_mask, &combined);
    let no_change = changed_region.is_none();
    let summary_selection = if no_change {
        doc.selection.clone()
    } else {
        let new_selection = next_selection(doc, combined);
        let summary = selection_json(&new_selection);
        m.set_selection(new_selection)?;
        return Ok(JsonValue::object([
            ("selection", summary),
            (
                "changed_region",
                changed_region.map_or(JsonValue::Null, |r| r.to_json()),
            ),
            ("no_change", false.into()),
        ]));
    };
    Ok(JsonValue::object([
        ("selection", selection_json(&summary_selection)),
        ("changed_region", JsonValue::Null),
        ("no_change", true.into()),
    ]))
}

pub(crate) fn op_clear_selection(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = (env, params);
    let doc = m.document();
    if doc.selection.is_empty() {
        return Ok(JsonValue::object([
            ("selection", selection_json(&doc.selection)),
            ("no_change", true.into()),
        ]));
    }
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let new_selection = next_selection(doc, BitMask::new(width, height));
    let summary = selection_json(&new_selection);
    m.set_selection(new_selection)?;
    Ok(JsonValue::object([
        ("selection", summary),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_invert_selection(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = (env, params);
    let doc = m.document();
    let mut inverted = doc.selection.mask.clone();
    inverted.invert();
    if inverted == doc.selection.mask {
        return Ok(JsonValue::object([
            ("selection", selection_json(&doc.selection)),
            ("no_change", true.into()),
        ]));
    }
    let new_selection = next_selection(doc, inverted);
    let summary = selection_json(&new_selection);
    m.set_selection(new_selection)?;
    Ok(JsonValue::object([
        ("selection", summary),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_move_selection(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let dx_i64 = req_i64(params, "dx")?;
    let dy_i64 = req_i64(params, "dy")?;
    if dx_i64.abs() > 1_000_000 || dy_i64.abs() > 1_000_000 {
        return Err(CoreError::limit_exceeded("Selection move offset is too large"));
    }
    let dx = dx_i64 as i32;
    let dy = dy_i64 as i32;
    let doc = m.document();
    if doc.selection.is_empty() {
        return Err(CoreError::new(
            ErrorCode::NoSelection,
            "move_selection requires a non-empty selection",
        ));
    }
    let layer_id = resolve_layer_id(doc, env, params)?;
    let layer = ensure_drawable_layer(doc, &layer_id)?;
    if layer.flags.background {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            "Moving selected pixels on the background layer is forbidden",
        )
        .with_details(JsonValue::object([("reason", "background_layer".into())])));
    }
    let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
    let target = load_target_for_selection(doc, &layer_id, &frame_id, frame_index)?;
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let canvas = canvas_int_rect(doc);
    // Shift the selection mask.
    let mut new_mask = BitMask::new(width, height);
    for y in 0..height {
        for x in 0..width {
            if !doc.selection.mask.get(x, y) {
                continue;
            }
            let nx = i64::from(x) + i64::from(dx);
            let ny = i64::from(y) + i64::from(dy);
            if nx >= 0 && ny >= 0 && nx < i64::from(width) && ny < i64::from(height) {
                new_mask.set(nx as u32, ny as u32, true);
            }
        }
    }
    let mask_changed = new_mask != doc.selection.mask;
    // Move pixels in the target cel (snapshot selected pixels, clear, paste).
    let op_bounds = match (mask_bbox(&doc.selection.mask), mask_bbox(&new_mask)) {
        (Some(a), Some(b)) => Some(a.union(&b).intersection(&canvas)),
        (Some(a), None) => Some(a.intersection(&canvas)),
        (None, Some(b)) => Some(b.intersection(&canvas)),
        (None, None) => None,
    };
    let pixel_outcome: PixelEditOutcome = if target.cel.is_some() {
        let outcome = (|| -> CoreResult<Option<PixelEditOutcome>> {
            let doc = m.document();
            let Some(mut editor) = CelCanvasEditor::new(doc, &target, op_bounds.flatten())? else {
                return Ok(None);
            };
            let format = target.format;
            let transparent_index = target.transparent_index;
            let empty = empty_pixel_for_format(format, transparent_index);
            let mut snapshot: Vec<(i32, i32, PixelValue)> = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    if !doc.selection.mask.get(x, y) {
                        continue;
                    }
                    snapshot.push((x as i32, y as i32, editor.get_base(x as i32, y as i32)));
                }
            }
            // Clear the source selection area.
            for &(x, y, _) in &snapshot {
                editor.assign(x, y, empty);
            }
            // Paste non-empty selected pixels shifted by (dx, dy).
            for &(x, y, value) in &snapshot {
                if pixel_is_empty(format, value, transparent_index) {
                    continue;
                }
                let nx = i64::from(x) + i64::from(dx);
                let ny = i64::from(y) + i64::from(dy);
                if nx >= 0 && ny >= 0 && nx < i64::from(width) && ny < i64::from(height) {
                    editor.assign(nx as i32, ny as i32, value);
                }
            }
            finish_edit(env, m, &target, editor).map(Some)
        })()?;
        outcome.unwrap_or_else(PixelEditOutcome::unchanged)
    } else {
        PixelEditOutcome::unchanged()
    };
    // Update the selection mask when it moved.
    let resulting_selection = if mask_changed {
        let new_selection = next_selection(m.document(), new_mask);
        let summary = selection_json(&new_selection);
        m.set_selection(new_selection)?;
        summary
    } else {
        selection_json(&m.document().selection)
    };
    let no_change = !pixel_outcome.changed && !mask_changed;
    Ok(JsonValue::object([
        (
            "changed",
            pixel_outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("selection", resulting_selection),
        ("no_change", no_change.into()),
    ]))
}

fn load_target_for_selection(
    doc: &Document,
    layer_id: &pixora_core::util::LayerId,
    frame_id: &FrameId,
    frame_index: usize,
) -> CoreResult<PixelTarget> {
    let layer = layer_from_id(doc, layer_id)?;
    let cel = doc.sprite.cel(layer_id, frame_id).cloned();
    let base_content = match &cel {
        Some(cel) => Some(doc.contents.get(&cel.content_id).cloned().ok_or_else(|| {
            CoreError::new(
                ErrorCode::NotFound,
                format!("Cel content {} is missing", cel.content_id),
            )
        })?),
        None => None,
    };
    let palette = doc.sprite.active_palette(frame_id).cloned();
    let transparent_index = palette.as_ref().and_then(|p| p.transparent_index).unwrap_or(0);
    Ok(PixelTarget {
        background: layer.flags.background,
        layer,
        frame_id: frame_id.clone(),
        frame_index,
        cel,
        base_content,
        format: doc.sprite.pixel_format(),
        palette,
        transparent_index,
    })
}

pub(crate) fn op_delete_selection_content(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    if doc.selection.is_empty() {
        return Err(CoreError::new(
            ErrorCode::NoSelection,
            "delete_selection_content requires a non-empty selection",
        ));
    }
    let layer_id = resolve_layer_id(doc, env, params)?;
    let layer = ensure_drawable_layer(doc, &layer_id)?;
    let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
    let target = load_target_for_selection(doc, &layer_id, &frame_id, frame_index)?;
    let width = doc.sprite.canvas.width;
    let height = doc.sprite.canvas.height;
    let canvas = canvas_int_rect(doc);
    let sel_bounds = mask_bbox(&doc.selection.mask).and_then(|b| b.intersection(&canvas));
    if target.cel.is_none() || sel_bounds.is_none() {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
        ]));
    }
    let bg_value = if layer.flags.background {
        Some(context_background_pixel(&target, env)?)
    } else {
        None
    };
    let outcome = {
        let doc = m.document();
        let Some(mut editor) = CelCanvasEditor::new(doc, &target, sel_bounds)? else {
            return Ok(JsonValue::object([
                (
                    "changed",
                    PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
                ),
                ("no_change", true.into()),
            ]));
        };
        let empty = empty_pixel_for_format(target.format, target.transparent_index);
        let mask = doc.selection.mask.clone();
        for y in 0..height {
            for x in 0..width {
                if !mask.get(x, y) {
                    continue;
                }
                let replacement = bg_value.unwrap_or(empty);
                let current = editor.get(x as i32, y as i32);
                if current != replacement {
                    editor.assign(x as i32, y as i32, replacement);
                }
            }
        }
        finish_edit(env, m, &target, editor)?
    };
    Ok(JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
    ]))
}
