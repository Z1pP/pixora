//! Layer/frame transforms, color replacement, region copy and layer duplication.
//!
//! All operations work on the staging document overlay and are available both
//! as top-level Application API calls and inside `apply_operations` plans.

use std::sync::Arc;

use pixora_core::geometry::IntRect;
use pixora_core::history::DocumentMutator;
use pixora_core::model::{Cel, Document, LayerKind};
use pixora_core::pixel::CelContent;
use pixora_core::tools::PixelRun;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId};

use super::draw::{
    apply_paint_runs, empty_pixel_for_format, finish_edit, load_target, paint_data, parse_batch_color,
    parse_paint_spec, pixel_is_empty, read_cel_pixel, resolve_color_value, CelCanvasEditor, PixelEditOutcome,
    PixelTarget,
};
use super::{
    allowed_mask, canvas_int_rect, ensure_drawable_layer, frame_by_index, frame_id_of, layer_from_id,
    resolve_layer_id, resolve_target_frame, OpEnv,
};
use crate::params::{
    as_i32, bool_or, field_error, missing, opt_i64, opt_str, parse_layer_id, parse_rect, req_i64, req_str,
};

#[derive(Clone, Copy)]
enum TransformKind {
    FlipHorizontal,
    FlipVertical,
    Rotate90,
    Rotate180,
    Rotate270,
}

/// Applies a canvas-space flip/rotation to one target cel.
fn apply_transform(
    env: &OpEnv,
    m: &mut DocumentMutator,
    target: &PixelTarget,
    kind: TransformKind,
) -> CoreResult<PixelEditOutcome> {
    if target.cel.is_none() || target.base_content.is_none() {
        return Ok(PixelEditOutcome::unchanged());
    }
    let (width, height) = {
        let doc = m.document();
        (doc.sprite.canvas.width, doc.sprite.canvas.height)
    };
    if matches!(kind, TransformKind::Rotate90 | TransformKind::Rotate270) && width != height {
        return Err(field_error(
            "angle",
            "90/270 degree layer rotation requires a square canvas",
        ));
    }
    let canvas = canvas_int_rect(m.document());
    let Some(mut editor) = CelCanvasEditor::new(m.document(), target, Some(canvas))? else {
        return Ok(PixelEditOutcome::unchanged());
    };
    let w = width as usize;
    let h = height as usize;
    let mut source = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            source.push(editor.get_base(x as i32, y as i32));
        }
    }
    let empty = empty_pixel_for_format(target.format, target.transparent_index);
    let mut destination = vec![empty; w * h];
    for y in 0..h {
        for x in 0..w {
            let value = source[y * w + x];
            let (dx, dy) = match kind {
                TransformKind::FlipHorizontal => (w - 1 - x, y),
                TransformKind::FlipVertical => (x, h - 1 - y),
                TransformKind::Rotate180 => (w - 1 - x, h - 1 - y),
                TransformKind::Rotate90 => (h - 1 - y, x),
                TransformKind::Rotate270 => (y, w - 1 - x),
            };
            destination[dy * w + dx] = value;
        }
    }
    for y in 0..h {
        for x in 0..w {
            editor.assign(x as i32, y as i32, destination[y * w + x]);
        }
    }
    finish_edit(env, m, target, editor)
}

fn transform_result(layer_id: &LayerId, frame_id: &FrameId, outcome: &PixelEditOutcome) -> JsonValue {
    JsonValue::object([
        ("changed", outcome.changed_json(layer_id, frame_id)),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ])
}

pub(crate) fn op_flip_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let axis = req_str(params, "axis")?;
    let kind = match axis {
        "horizontal" | "h" => TransformKind::FlipHorizontal,
        "vertical" | "v" => TransformKind::FlipVertical,
        other => {
            return Err(field_error(
                "axis",
                format!("Unsupported axis {other:?}; expected horizontal or vertical"),
            ))
        }
    };
    let target = super::draw::paint_target_from_params(env, m, params)?;
    let outcome = apply_transform(env, m, &target, kind)?;
    Ok(transform_result(&target.layer.id, &target.frame_id, &outcome))
}

pub(crate) fn op_rotate_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let angle = req_i64(params, "angle")?;
    let kind = match angle {
        90 => TransformKind::Rotate90,
        180 => TransformKind::Rotate180,
        270 => TransformKind::Rotate270,
        other => {
            return Err(field_error(
                "angle",
                format!("Unsupported rotation angle {other}; expected 90, 180 or 270"),
            ))
        }
    };
    let target = super::draw::paint_target_from_params(env, m, params)?;
    let outcome = apply_transform(env, m, &target, kind)?;
    Ok(transform_result(&target.layer.id, &target.frame_id, &outcome))
}

fn frame_transform(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
    kind: TransformKind,
) -> CoreResult<JsonValue> {
    let (frame_id, frame_index) = {
        let doc = m.document();
        resolve_target_frame(doc, env, params)?
    };
    let layer_ids: Vec<LayerId> = {
        let doc = m.document();
        doc.sprite
            .layers
            .iter()
            .filter(|layer| layer.kind != LayerKind::Group)
            .filter(|layer| doc.sprite.cel(&layer.id, &frame_id).is_some())
            .map(|layer| layer.id.clone())
            .collect()
    };
    let mut changes = Vec::new();
    let mut changed = false;
    for layer_id in layer_ids {
        let target = {
            let doc = m.document();
            ensure_drawable_layer(doc, &layer_id)?;
            load_target(doc, &layer_id, &frame_id, frame_index)?
        };
        let outcome = apply_transform(env, m, &target, kind)?;
        if outcome.changed {
            changed = true;
        }
        changes.push(outcome.changed_json(&layer_id, &frame_id));
    }
    Ok(JsonValue::object([
        ("frame_id", frame_id.as_str().to_string().into()),
        ("changes", JsonValue::Array(changes)),
        ("no_change", (!changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}

pub(crate) fn op_flip_frame(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let axis = req_str(params, "axis")?;
    let kind = match axis {
        "horizontal" | "h" => TransformKind::FlipHorizontal,
        "vertical" | "v" => TransformKind::FlipVertical,
        other => {
            return Err(field_error(
                "axis",
                format!("Unsupported axis {other:?}; expected horizontal or vertical"),
            ))
        }
    };
    frame_transform(env, m, params, kind)
}

pub(crate) fn op_rotate_frame(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let angle = req_i64(params, "angle")?;
    let kind = match angle {
        90 => TransformKind::Rotate90,
        180 => TransformKind::Rotate180,
        270 => TransformKind::Rotate270,
        other => {
            return Err(field_error(
                "angle",
                format!("Unsupported rotation angle {other}; expected 90, 180 or 270"),
            ))
        }
    };
    frame_transform(env, m, params, kind)
}

pub(crate) fn op_replace_color(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let from_value = params.get("from").ok_or_else(|| missing("from"))?;
    let to_value = params.get("to").ok_or_else(|| missing("to"))?;
    let from_color = parse_batch_color(from_value, "from")?;
    let to_color = parse_batch_color(to_value, "to")?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let target = super::draw::paint_target_from_params(env, m, params)?;
    let (from_pixel, to_pixel, allowed) = {
        let doc = m.document();
        let from = resolve_color_value(doc, &target.frame_id, &from_color)?;
        let to = resolve_color_value(doc, &target.frame_id, &to_color)?;
        let allowed = allowed_mask(doc, clip_selection);
        (from.value, to.value, allowed)
    };
    if from_pixel == to_pixel || target.cel.is_none() || target.base_content.is_none() {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("replaced_pixels", 0i64.into()),
        ]));
    }
    let (width, height) = {
        let doc = m.document();
        (doc.sprite.canvas.width as i64, doc.sprite.canvas.height as i64)
    };
    let canvas = canvas_int_rect(m.document());
    let Some(mut editor) = CelCanvasEditor::new(m.document(), &target, Some(canvas))? else {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&target.layer.id, &target.frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("replaced_pixels", 0i64.into()),
        ]));
    };
    let mut replaced: i64 = 0;
    for y in 0..height {
        for x in 0..width {
            if !allowed.get(x as u32, y as u32) {
                continue;
            }
            if editor.get_base(x as i32, y as i32) == from_pixel
                && editor.assign(x as i32, y as i32, to_pixel)
            {
                replaced += 1;
            }
        }
    }
    let outcome = finish_edit(env, m, &target, editor)?;
    Ok(JsonValue::object([
        (
            "changed",
            outcome.changed_json(&target.layer.id, &target.frame_id),
        ),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
        ("replaced_pixels", replaced.into()),
    ]))
}

fn resolve_dest_frame(
    doc: &Document,
    params: &JsonValue,
    default_frame: &FrameId,
    default_index: usize,
) -> CoreResult<(FrameId, usize)> {
    let by_id = opt_str(params, "dest_frame_id")?;
    let by_index = opt_i64(params, "dest_frame_index")?;
    if by_id.is_some() && by_index.is_some() {
        return Err(field_error(
            "dest_frame_id",
            "dest_frame_id and dest_frame_index are mutually exclusive",
        ));
    }
    if let Some(raw) = by_id {
        let id = frame_id_of(doc, raw)?;
        let index = doc.sprite.frame_index(&id).expect("validated frame id");
        return Ok((id, index));
    }
    if let Some(index) = by_index {
        return frame_by_index(doc, index);
    }
    Ok((default_frame.clone(), default_index))
}

pub(crate) fn op_copy_region(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let rect_json = params.get("rect").ok_or_else(|| missing("rect"))?;
    let rect = parse_rect(rect_json, "rect")?;
    let dest_x = as_i32(req_i64(params, "dest_x")?, "dest_x")?;
    let dest_y = as_i32(req_i64(params, "dest_y")?, "dest_y")?;
    let flip_h = bool_or(params, "flip_horizontal", false)?;
    let flip_v = bool_or(params, "flip_vertical", false)?;
    let include_transparent = bool_or(params, "include_transparent", false)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let doc = m.document();
    let source_layer_id = resolve_layer_id(doc, env, params)?;
    let source_layer = layer_from_id(doc, &source_layer_id)?;
    if source_layer.kind == LayerKind::Group {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            format!("Layer {source_layer_id} is a group and cannot be copied"),
        )
        .with_details(JsonValue::object([("reason", "layer_is_group".into())])));
    }
    let (source_frame_id, source_frame_index) = resolve_target_frame(doc, env, params)?;
    let dest_layer_id = match opt_str(params, "dest_layer_id")? {
        Some(raw) => parse_layer_id(raw)?,
        None => source_layer_id.clone(),
    };
    ensure_drawable_layer(doc, &dest_layer_id)?;
    let (dest_frame_id, dest_frame_index) =
        resolve_dest_frame(doc, params, &source_frame_id, source_frame_index)?;
    let source_target = load_target(doc, &source_layer_id, &source_frame_id, source_frame_index)?;
    let dest_target = load_target(doc, &dest_layer_id, &dest_frame_id, dest_frame_index)?;
    if dest_target.background {
        return Err(CoreError::new(
            ErrorCode::Conflict,
            "copy_region cannot overwrite the background layer",
        )
        .with_details(JsonValue::object([("reason", "background_layer".into())])));
    }
    let canvas = canvas_int_rect(doc);
    let clip_rect = IntRect::new(
        i64::from(rect.x),
        i64::from(rect.y),
        i64::from(rect.x) + i64::from(rect.width),
        i64::from(rect.y) + i64::from(rect.height),
    )
    .and_then(|r| r.intersection(&canvas));
    let Some(clip_rect) = clip_rect else {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&dest_layer_id, &dest_frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("pixels_copied", 0i64.into()),
        ]));
    };
    let allowed = allowed_mask(doc, clip_selection);
    let width = i64::from(doc.sprite.canvas.width);
    let height = i64::from(doc.sprite.canvas.height);
    let clip_w = clip_rect.x1 - clip_rect.x0;
    let clip_h = clip_rect.y1 - clip_rect.y0;
    let format = source_target.format;
    let transparent_index = source_target.transparent_index;
    let mut writes: Vec<(i32, i32, pixora_core::color::PixelValue)> = Vec::new();
    for sy in clip_rect.y0..clip_rect.y1 {
        for sx in clip_rect.x0..clip_rect.x1 {
            let value = read_cel_pixel(doc, &source_layer_id, &source_frame_id, sx, sy)?;
            if !include_transparent && pixel_is_empty(format, value, transparent_index) {
                continue;
            }
            let col = sx - clip_rect.x0;
            let row = sy - clip_rect.y0;
            let mapped_x = if flip_h { clip_w - 1 - col } else { col };
            let mapped_y = if flip_v { clip_h - 1 - row } else { row };
            let dx = i64::from(dest_x) + mapped_x;
            let dy = i64::from(dest_y) + mapped_y;
            if dx < 0 || dy < 0 || dx >= width || dy >= height {
                continue;
            }
            if !allowed.get(dx as u32, dy as u32) {
                continue;
            }
            writes.push((dx as i32, dy as i32, value));
        }
    }
    if writes.is_empty() {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&dest_layer_id, &dest_frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("pixels_copied", 0i64.into()),
        ]));
    }
    let mut bounds: Option<IntRect> = None;
    for (x, y, _) in &writes {
        let cell = IntRect {
            x0: i64::from(*x),
            y0: i64::from(*y),
            x1: i64::from(*x) + 1,
            y1: i64::from(*y) + 1,
        };
        bounds = Some(match bounds.take() {
            Some(existing) => existing.union(&cell),
            None => cell,
        });
    }
    let Some(mut editor) = CelCanvasEditor::new(m.document(), &dest_target, bounds)? else {
        return Ok(JsonValue::object([
            (
                "changed",
                PixelEditOutcome::unchanged().changed_json(&dest_layer_id, &dest_frame_id),
            ),
            ("no_change", true.into()),
            ("warnings", JsonValue::Array(Vec::new())),
            ("pixels_copied", 0i64.into()),
        ]));
    };
    for (x, y, value) in &writes {
        editor.assign(*x, *y, *value);
    }
    let outcome = finish_edit(env, m, &dest_target, editor)?;
    Ok(JsonValue::object([
        ("changed", outcome.changed_json(&dest_layer_id, &dest_frame_id)),
        ("no_change", (!outcome.changed).into()),
        ("warnings", JsonValue::Array(Vec::new())),
        ("pixels_copied", (writes.len() as i64).into()),
    ]))
}

/// Builds horizontal runs for an exact outer outline around all non-empty
/// pixels of the target cel. Existing pixels are never included.
fn outline_ring_runs(
    doc: &Document,
    target: &PixelTarget,
    thickness: i64,
    connectivity: i64,
) -> Vec<PixelRun> {
    let width = doc.sprite.canvas.width as usize;
    let height = doc.sprite.canvas.height as usize;
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let empty = empty_pixel_for_format(target.format, target.transparent_index);
    let mut occupied = vec![false; width * height];
    if let (Some(cel), Some(content)) = (&target.cel, &target.base_content) {
        let buffer = content.buffer();
        for ly in 0..content.height() {
            let y = i64::from(cel.y) + i64::from(ly);
            if y < 0 || y >= height as i64 {
                continue;
            }
            for lx in 0..content.width() {
                let x = i64::from(cel.x) + i64::from(lx);
                if x < 0 || x >= width as i64 {
                    continue;
                }
                let value = buffer.get_pixel(lx, ly).unwrap_or(empty);
                if !pixel_is_empty(target.format, value, target.transparent_index) {
                    occupied[y as usize * width + x as usize] = true;
                }
            }
        }
    }
    if !occupied.iter().any(|&value| value) {
        return Vec::new();
    }
    let neighbors: &[(isize, isize)] = if connectivity == 8 {
        &[
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ]
    } else {
        &[(0, -1), (-1, 0), (1, 0), (0, 1)]
    };
    let mut expanded = occupied.clone();
    for _ in 0..thickness {
        let mut next = expanded.clone();
        for y in 0..height {
            for x in 0..width {
                if expanded[y * width + x] {
                    continue;
                }
                let mut near = false;
                for (dx, dy) in neighbors {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0
                        && ny >= 0
                        && nx < width as isize
                        && ny < height as isize
                        && expanded[ny as usize * width + nx as usize]
                    {
                        near = true;
                        break;
                    }
                }
                if near {
                    next[y * width + x] = true;
                }
            }
        }
        if next == expanded {
            break;
        }
        expanded = next;
    }
    let mut runs = Vec::new();
    for y in 0..height {
        let mut start: Option<usize> = None;
        for x in 0..=width {
            let set = x < width && expanded[y * width + x] && !occupied[y * width + x];
            match (set, start) {
                (true, None) => start = Some(x),
                (false, Some(run_start)) => {
                    if let Some(run) = PixelRun::new(y as i32, run_start as i32, x as i32) {
                        runs.push(run);
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    runs
}

pub(crate) fn op_outline_region(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let target = super::draw::paint_target_from_params(env, m, params)?;
    let thickness = opt_i64(params, "thickness")?.unwrap_or(1);
    if !(1..=8).contains(&thickness) {
        return Err(field_error("thickness", "thickness must be in 1..=8"));
    }
    let connectivity = opt_i64(params, "connectivity")?.unwrap_or(4);
    if connectivity != 4 && connectivity != 8 {
        return Err(field_error("connectivity", "connectivity must be 4 or 8"));
    }
    let clip_selection = bool_or(params, "clip_to_selection", true)?;
    let spec = parse_paint_spec(env, m, &target, params)?;
    let runs = outline_ring_runs(m.document(), &target, thickness, connectivity);
    let allowed = allowed_mask(m.document(), clip_selection);
    let (outcome, warnings) = apply_paint_runs(env, m, &target, &runs, &allowed, &spec)?;
    Ok(paint_data(&target, &outcome, Some(&spec), warnings))
}

fn transform_region_result(
    dest_layer_id: &LayerId,
    dest_frame_id: &FrameId,
    dest_outcome: &PixelEditOutcome,
    source_change: Option<(&LayerId, &FrameId, &PixelEditOutcome)>,
    pixels_transformed: usize,
) -> JsonValue {
    let source_changed =
        source_change.map(|(layer_id, frame_id, outcome)| outcome.changed_json(layer_id, frame_id));
    let source_changed_any = source_change.is_some_and(|(_, _, outcome)| outcome.changed);
    JsonValue::object([
        ("changed", dest_outcome.changed_json(dest_layer_id, dest_frame_id)),
        ("source_changed", source_changed.unwrap_or(JsonValue::Null)),
        ("no_change", (!dest_outcome.changed && !source_changed_any).into()),
        ("pixels_transformed", (pixels_transformed as i64).into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ])
}

pub(crate) fn op_transform_region(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let rect_json = params.get("rect").ok_or_else(|| missing("rect"))?;
    let rect = parse_rect(rect_json, "rect")?;
    let dx = as_i32(opt_i64(params, "dx")?.unwrap_or(0), "dx")?;
    let dy = as_i32(opt_i64(params, "dy")?.unwrap_or(0), "dy")?;
    let angle = opt_i64(params, "angle")?.unwrap_or(0);
    if !matches!(angle, 0 | 90 | 180 | 270) {
        return Err(field_error("angle", "angle must be 0, 90, 180 or 270"));
    }
    let flip_h = bool_or(params, "flip_horizontal", false)?;
    let flip_v = bool_or(params, "flip_vertical", false)?;
    let erase_source = bool_or(params, "erase_source", false)?;
    let clip_selection = bool_or(params, "clip_to_selection", true)?;

    let (source_layer_id, source_frame_id, source_frame_index) = {
        let doc = m.document();
        let layer_id = resolve_layer_id(doc, env, params)?;
        let layer = layer_from_id(doc, &layer_id)?;
        if layer.kind == LayerKind::Group {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                format!("Layer {layer_id} is a group and cannot be transformed"),
            )
            .with_details(JsonValue::object([("reason", "layer_is_group".into())])));
        }
        let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
        (layer_id, frame_id, frame_index)
    };
    let (dest_layer_id, dest_frame_id, dest_frame_index) = {
        let doc = m.document();
        let dest_layer_id = match opt_str(params, "dest_layer_id")? {
            Some(raw) => parse_layer_id(raw)?,
            None => source_layer_id.clone(),
        };
        ensure_drawable_layer(doc, &dest_layer_id)?;
        let (dest_frame_id, dest_frame_index) =
            resolve_dest_frame(doc, params, &source_frame_id, source_frame_index)?;
        (dest_layer_id, dest_frame_id, dest_frame_index)
    };
    let (clip_rect, canvas, allowed, source_format, transparent_index, empty) = {
        let doc = m.document();
        let canvas = canvas_int_rect(doc);
        let clip_rect = IntRect::new(
            i64::from(rect.x),
            i64::from(rect.y),
            i64::from(rect.x) + i64::from(rect.width),
            i64::from(rect.y) + i64::from(rect.height),
        )
        .and_then(|r| r.intersection(&canvas));
        let source_target = load_target(doc, &source_layer_id, &source_frame_id, source_frame_index)?;
        let dest_target = load_target(doc, &dest_layer_id, &dest_frame_id, dest_frame_index)?;
        if dest_target.background {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "transform_region cannot overwrite the background layer",
            )
            .with_details(JsonValue::object([("reason", "background_layer".into())])));
        }
        if erase_source && source_target.background {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "transform_region cannot erase pixels from the background layer",
            )
            .with_details(JsonValue::object([("reason", "background_layer".into())])));
        }
        (
            clip_rect,
            canvas,
            allowed_mask(doc, clip_selection),
            source_target.format,
            source_target.transparent_index,
            empty_pixel_for_format(source_target.format, source_target.transparent_index),
        )
    };
    let Some(clip_rect) = clip_rect else {
        return Ok(transform_region_result(
            &dest_layer_id,
            &dest_frame_id,
            &PixelEditOutcome::unchanged(),
            None,
            0,
        ));
    };
    let sw = (clip_rect.x1 - clip_rect.x0) as usize;
    let sh = (clip_rect.y1 - clip_rect.y0) as usize;
    let mut source = Vec::with_capacity(sw * sh);
    {
        let doc = m.document();
        for sy in clip_rect.y0..clip_rect.y1 {
            for sx in clip_rect.x0..clip_rect.x1 {
                source.push(read_cel_pixel(doc, &source_layer_id, &source_frame_id, sx, sy)?);
            }
        }
    }
    let (out_w, out_h) = if angle == 90 || angle == 270 {
        (sh, sw)
    } else {
        (sw, sh)
    };
    let mut grid = vec![empty; out_w * out_h];
    for sy in 0..sh {
        for sx in 0..sw {
            let value = source[sy * sw + sx];
            let (mut tx, mut ty) = match angle {
                0 => (sx as i64, sy as i64),
                90 => (sh as i64 - 1 - sy as i64, sx as i64),
                180 => (sw as i64 - 1 - sx as i64, sh as i64 - 1 - sy as i64),
                270 => (sy as i64, sw as i64 - 1 - sx as i64),
                _ => unreachable!("validated angle"),
            };
            if flip_h {
                tx = out_w as i64 - 1 - tx;
            }
            if flip_v {
                ty = out_h as i64 - 1 - ty;
            }
            grid[ty as usize * out_w + tx as usize] = value;
        }
    }
    let base_x = clip_rect.x0 + (sw as i64 - out_w as i64).div_euclid(2) + i64::from(dx);
    let base_y = clip_rect.y0 + (sh as i64 - out_h as i64).div_euclid(2) + i64::from(dy);
    let mut writes: Vec<(i32, i32, pixora_core::color::PixelValue)> = Vec::new();
    for gy in 0..out_h {
        for gx in 0..out_w {
            let value = grid[gy * out_w + gx];
            if pixel_is_empty(source_format, value, transparent_index) {
                continue;
            }
            let x = base_x + gx as i64;
            let y = base_y + gy as i64;
            if x < canvas.x0 || y < canvas.y0 || x >= canvas.x1 || y >= canvas.y1 {
                continue;
            }
            if !allowed.get(x as u32, y as u32) {
                continue;
            }
            writes.push((x as i32, y as i32, value));
        }
    }
    let pixels_transformed = writes.len();
    let same_target = source_layer_id == dest_layer_id && source_frame_id == dest_frame_id;
    let mut dest_outcome = PixelEditOutcome::unchanged();
    let mut source_outcome = PixelEditOutcome::unchanged();
    if same_target {
        let mut op_bounds: Option<IntRect> = if erase_source { Some(clip_rect) } else { None };
        for (x, y, _) in &writes {
            let cell = IntRect {
                x0: i64::from(*x),
                y0: i64::from(*y),
                x1: i64::from(*x) + 1,
                y1: i64::from(*y) + 1,
            };
            op_bounds = Some(match op_bounds.take() {
                Some(existing) => existing.union(&cell),
                None => cell,
            });
        }
        if let Some(op_bounds) = op_bounds {
            let (target, editor) = {
                let doc = m.document();
                let target = load_target(doc, &dest_layer_id, &dest_frame_id, dest_frame_index)?;
                let editor = CelCanvasEditor::new(doc, &target, Some(op_bounds))?;
                (target, editor)
            };
            if let Some(mut editor) = editor {
                if erase_source {
                    for y in clip_rect.y0..clip_rect.y1 {
                        for x in clip_rect.x0..clip_rect.x1 {
                            if allowed.get(x as u32, y as u32) {
                                editor.assign(x as i32, y as i32, empty);
                            }
                        }
                    }
                }
                for (x, y, value) in &writes {
                    editor.assign(*x, *y, *value);
                }
                dest_outcome = finish_edit(env, m, &target, editor)?;
            }
        }
    } else {
        if erase_source {
            let (source_target, editor) = {
                let doc = m.document();
                let target = load_target(doc, &source_layer_id, &source_frame_id, source_frame_index)?;
                let editor = CelCanvasEditor::new(doc, &target, Some(clip_rect))?;
                (target, editor)
            };
            if let Some(mut editor) = editor {
                for y in clip_rect.y0..clip_rect.y1 {
                    for x in clip_rect.x0..clip_rect.x1 {
                        if allowed.get(x as u32, y as u32) {
                            editor.assign(x as i32, y as i32, empty);
                        }
                    }
                }
                source_outcome = finish_edit(env, m, &source_target, editor)?;
            }
        }
        if !writes.is_empty() {
            let mut write_bounds: Option<IntRect> = None;
            for (x, y, _) in &writes {
                let cell = IntRect {
                    x0: i64::from(*x),
                    y0: i64::from(*y),
                    x1: i64::from(*x) + 1,
                    y1: i64::from(*y) + 1,
                };
                write_bounds = Some(match write_bounds.take() {
                    Some(existing) => existing.union(&cell),
                    None => cell,
                });
            }
            if let Some(write_bounds) = write_bounds {
                let (dest_target, editor) = {
                    let doc = m.document();
                    let target = load_target(doc, &dest_layer_id, &dest_frame_id, dest_frame_index)?;
                    let editor = CelCanvasEditor::new(doc, &target, Some(write_bounds))?;
                    (target, editor)
                };
                if let Some(mut editor) = editor {
                    for (x, y, value) in &writes {
                        editor.assign(*x, *y, *value);
                    }
                    dest_outcome = finish_edit(env, m, &dest_target, editor)?;
                }
            }
        }
    }
    let source_change = if !same_target && erase_source {
        Some((&source_layer_id, &source_frame_id, &source_outcome))
    } else {
        None
    };
    Ok(transform_region_result(
        &dest_layer_id,
        &dest_frame_id,
        &dest_outcome,
        source_change,
        pixels_transformed,
    ))
}

pub(crate) fn op_duplicate_layer(
    env: &OpEnv,
    mutator: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let doc = mutator.document();
    let layer = layer_from_id(doc, &layer_id)?;
    if layer.kind == LayerKind::Group {
        return Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            "duplicate_layer does not duplicate group layers",
        )
        .with_details(JsonValue::object([("reason", "group_not_supported".into())])));
    }
    if layer.flags.background {
        return Err(
            CoreError::new(ErrorCode::Conflict, "The background layer cannot be duplicated")
                .with_details(JsonValue::object([("reason", "background_layer".into())])),
        );
    }
    let max_name = env.policy.limits.max_name_len as usize;
    let new_name = match opt_str(params, "name")? {
        Some(name) => {
            let chars = name.chars().count();
            if chars == 0 || chars > max_name {
                return Err(field_error(
                    "name",
                    format!("name must contain 1..={max_name} characters"),
                ));
            }
            name.to_string()
        }
        None => {
            let base = format!("{} copy", layer.name);
            base.chars().take(max_name).collect::<String>()
        }
    };
    let new_id = env.ids.next_layer_id();
    let siblings_count = doc
        .sprite
        .layers
        .iter()
        .filter(|item| item.parent_id == layer.parent_id)
        .count();
    let new_order = layer.order.saturating_add(1);
    let flat_index = doc.sprite.layers.len();
    let mut new_layer = layer.clone();
    new_layer.id = new_id.clone();
    new_layer.name = new_name.clone();
    new_layer.order = siblings_count as u32;
    let cels: Vec<(Cel, Option<Arc<CelContent>>)> = doc
        .sprite
        .cels
        .iter()
        .filter(|cel| cel.layer_id == layer_id)
        .map(|cel| {
            let mut cloned = cel.clone();
            cloned.layer_id = new_id.clone();
            let content = doc.contents.get_shared(&cel.content_id);
            (cloned, content)
        })
        .collect();
    let parent_id = layer.parent_id.clone();
    mutator.add_layer(new_layer, flat_index)?;
    let cel_count = cels.len() as i64;
    for (cel, content) in cels {
        mutator.add_cel(cel, content)?;
    }
    mutator.move_layer(&new_id, parent_id, new_order)?;
    Ok(JsonValue::object([
        ("source_layer_id", layer_id.as_str().to_string().into()),
        ("layer_id", new_id.as_str().to_string().into()),
        ("name", new_name.into()),
        ("order", new_order.into()),
        ("cel_count", cel_count.into()),
        ("no_change", false.into()),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}
