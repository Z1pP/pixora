//! Animation operations: frames (create/duplicate/delete/reorder/durations)
//! and tags.

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::history::DocumentMutator;
use pixora_core::model::{Cel, Document, Frame, FrameTag, RgbColor, TagDirection};
use pixora_core::pixel::CelContent;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue};

use super::{frame_by_index, frame_id_of, resolve_frame_in, resolve_target_frame, OpEnv};
use crate::params::{bool_or, field_error, opt_i64, opt_object, opt_str, req_i64, req_object, req_str};

pub(crate) fn tag_frame_indices(doc: &Document, tag: &FrameTag) -> Vec<usize> {
    let Some(start) = doc.sprite.frame_index(&tag.start_frame_id) else {
        return Vec::new();
    };
    let Some(end) = doc.sprite.frame_index(&tag.end_frame_id) else {
        return Vec::new();
    };
    if start > end {
        return Vec::new();
    }
    let forward: Vec<usize> = (start..=end).collect();
    match tag.direction {
        TagDirection::Forward => forward,
        TagDirection::Reverse => forward.into_iter().rev().collect(),
        TagDirection::PingPong => {
            let len = forward.len();
            if len <= 1 {
                return forward;
            }
            let mut out = forward;
            out.extend((start + 1..end).rev());
            out
        }
        TagDirection::PingPongReverse => {
            let len = forward.len();
            if len <= 1 {
                return forward;
            }
            let mut out: Vec<usize> = (start..=end).rev().collect();
            out.extend(start + 1..end);
            out
        }
    }
}

pub(crate) fn tag_json(doc: &Document, tag: &FrameTag) -> JsonValue {
    let mut obj = JsonValue::object([
        ("tag_id", tag.id.as_str().to_string().into()),
        ("name", tag.name.clone().into()),
        ("start_frame_id", tag.start_frame_id.as_str().to_string().into()),
        ("end_frame_id", tag.end_frame_id.as_str().to_string().into()),
        ("direction", tag.direction.as_str().into()),
        ("repeat", i64::from(tag.repeat).into()),
        ("color", tag.color.to_hex().into()),
    ]);
    if let Some(index) = doc.sprite.frame_index(&tag.start_frame_id) {
        obj.insert("start_frame_index", index);
    }
    if let Some(index) = doc.sprite.frame_index(&tag.end_frame_id) {
        obj.insert("end_frame_index", index);
    }
    if let Some(user_data) = &tag.user_data {
        obj.insert("user_data", user_data.clone());
    }
    obj
}

fn validate_duration(value: i64) -> CoreResult<u16> {
    if !(1..=65535).contains(&value) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("duration_ms must be in 1..=65535, got {value}"),
        )
        .with_details(JsonValue::object([
            ("field", "duration_ms".into()),
            ("value", value.into()),
            ("min", 1i64.into()),
            ("max", 65535i64.into()),
        ])));
    }
    Ok(value as u16)
}

fn validate_tag_name(name: &str, env: &OpEnv) -> CoreResult<()> {
    let max = env.policy.limits.max_name_len.min(64) as usize;
    let chars = name.chars().count();
    if chars == 0 || chars > max {
        return Err(field_error(
            "name",
            format!("Tag name must contain 1..={max} characters"),
        ));
    }
    Ok(())
}

fn total_duration_ms(doc: &Document) -> u64 {
    doc.sprite.frames.iter().map(|f| u64::from(f.duration_ms)).sum()
}

fn copy_cel_content(env: &OpEnv, doc: &Document, cel: &Cel) -> CoreResult<Arc<CelContent>> {
    let content = doc.contents.get(&cel.content_id).ok_or_else(|| {
        CoreError::new(
            ErrorCode::NotFound,
            format!("Cel content {} is missing", cel.content_id),
        )
    })?;
    Ok(Arc::new(CelContent::new(
        env.ids.next_content_id(),
        content.buffer().clone(),
    )))
}

fn inserted_order(frames: &[FrameId], new_id: &FrameId, at: usize) -> Vec<FrameId> {
    let mut order = frames.to_vec();
    order.insert(at, new_id.clone());
    order
}

pub(crate) fn op_create_frame(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let (at_index, duration, prepared, new_frame_id) = {
        let doc = m.document();
        if doc.sprite.frames.len() + 1 > env.policy.limits.max_frames as usize {
            return Err(CoreError::limit_exceeded(format!(
                "Frame limit {} reached",
                env.policy.limits.max_frames
            )));
        }
        let at_index = match opt_i64(params, "at_index")? {
            Some(idx) => {
                if idx < 0 || idx as usize > doc.sprite.frames.len() {
                    return Err(field_error(
                        "at_index",
                        format!("at_index must be in 0..={}", doc.sprite.frames.len()),
                    ));
                }
                idx as usize
            }
            None => doc.sprite.frames.len(),
        };
        let source = match opt_object(params, "source")? {
            Some(src) => {
                let (source_id, source_index) =
                    resolve_frame_in(doc, src, None, false)?.ok_or_else(|| {
                        field_error(
                            "source",
                            "source requires frame_id or frame_index of the source frame",
                        )
                    })?;
                let mode = opt_str(src, "mode")?.unwrap_or("copy");
                if !matches!(mode, "copy" | "link") {
                    return Err(field_error(
                        "source.mode",
                        format!("Unsupported copy mode: {mode:?}"),
                    ));
                }
                Some((source_id, source_index, mode == "link"))
            }
            None => None,
        };
        let duration = match opt_i64(params, "duration_ms")? {
            Some(value) => validate_duration(value)?,
            None => source
                .as_ref()
                .map(|(_, idx, _)| doc.sprite.frames[*idx].duration_ms)
                .unwrap_or(100),
        };
        let new_frame_id = env.ids.next_frame_id();
        let mut prepared: Vec<(Cel, Option<Arc<CelContent>>)> = Vec::new();
        if let Some((source_id, _, link)) = &source {
            let source_cels: Vec<Cel> = doc
                .sprite
                .cels
                .iter()
                .filter(|cel| &cel.frame_id == source_id)
                .cloned()
                .collect();
            for cel in source_cels {
                let mut new_cel = cel.clone();
                new_cel.frame_id = new_frame_id.clone();
                let content = if *link {
                    None
                } else {
                    let copied = copy_cel_content(env, doc, &cel)?;
                    new_cel.content_id = copied.id().clone();
                    Some(copied)
                };
                prepared.push((new_cel, content));
            }
        }
        (at_index, duration, prepared, new_frame_id)
    };
    m.add_frame(Frame::new(new_frame_id.clone(), duration), at_index)?;
    let cels_created = prepared.len();
    for (cel, content) in prepared {
        m.add_cel(cel, content)?;
    }
    Ok(JsonValue::object([
        ("frame_id", new_frame_id.as_str().to_string().into()),
        ("index", at_index.into()),
        ("duration_ms", i64::from(duration).into()),
        ("inserted_at", at_index.into()),
        ("cels_created", cels_created.into()),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_duplicate_frame(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let (insert_at, duration, new_frame_id, prepared, linked_cels, copied_cels, tag_updates) = {
        let doc = m.document();
        if doc.sprite.frames.len() + 1 > env.policy.limits.max_frames as usize {
            return Err(CoreError::limit_exceeded(format!(
                "Frame limit {} reached",
                env.policy.limits.max_frames
            )));
        }
        let (source_id, source_index) = match opt_object(params, "source_frame")? {
            Some(src) => resolve_frame_in(doc, src, env.context.active_frame_id.as_ref(), true)?
                .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "No source frame"))?,
            None => resolve_target_frame(doc, env, &JsonValue::empty_object())?,
        };
        let insert_at = match opt_i64(params, "insert_at")? {
            Some(idx) => {
                if idx < 0 || idx as usize > doc.sprite.frames.len() {
                    return Err(field_error(
                        "insert_at",
                        format!("insert_at must be in 0..={}", doc.sprite.frames.len()),
                    ));
                }
                idx as usize
            }
            None => source_index + 1,
        };
        let mode = opt_str(params, "mode")?.unwrap_or("auto");
        if !matches!(mode, "auto" | "copy" | "link") {
            return Err(field_error(
                "mode",
                format!("Unsupported duplicate mode: {mode:?}"),
            ));
        }
        let include_in_tags = bool_or(params, "include_in_tags", false)?;
        let duration = match opt_i64(params, "duration_ms")? {
            Some(value) => validate_duration(value)?,
            None => doc.sprite.frames[source_index].duration_ms,
        };
        let old_frame_order: Vec<FrameId> = doc.sprite.frames.iter().map(|f| f.id.clone()).collect();
        let source_cels: Vec<Cel> = doc
            .sprite
            .cels
            .iter()
            .filter(|cel| cel.frame_id == source_id)
            .cloned()
            .collect();
        let new_frame_id = env.ids.next_frame_id();
        let mut prepared: Vec<(Cel, Option<Arc<CelContent>>)> = Vec::new();
        let mut linked_cels = 0usize;
        let mut copied_cels = 0usize;
        for cel in source_cels {
            let link = match mode {
                "link" => true,
                "copy" => false,
                _ => doc
                    .sprite
                    .layer(&cel.layer_id)
                    .is_some_and(|layer| layer.flags.continuous),
            };
            let mut new_cel = cel.clone();
            new_cel.frame_id = new_frame_id.clone();
            if link {
                linked_cels += 1;
                prepared.push((new_cel, None));
            } else {
                copied_cels += 1;
                let content = copy_cel_content(env, doc, &cel)?;
                new_cel.content_id = content.id().clone();
                prepared.push((new_cel, Some(content)));
            }
        }
        let mut tag_updates: Vec<FrameTag> = Vec::new();
        if include_in_tags {
            let new_order = inserted_order(&old_frame_order, &new_frame_id, insert_at);
            for tag in doc.sprite.tags.iter().cloned() {
                let Some(start) = doc.sprite.frame_index(&tag.start_frame_id) else {
                    continue;
                };
                let Some(end) = doc.sprite.frame_index(&tag.end_frame_id) else {
                    continue;
                };
                if start > end || source_index < start || source_index > end {
                    continue;
                }
                let shifted_start = if insert_at <= start { start + 1 } else { start };
                let shifted_end = if insert_at <= end { end + 1 } else { end };
                let new_start = shifted_start.min(insert_at);
                let new_end = shifted_end.max(insert_at);
                let start_id = new_order[new_start].clone();
                let end_id = new_order[new_end].clone();
                if start_id != tag.start_frame_id || end_id != tag.end_frame_id {
                    let mut updated = tag.clone();
                    updated.start_frame_id = start_id;
                    updated.end_frame_id = end_id;
                    tag_updates.push(updated);
                }
            }
        }
        (
            insert_at,
            duration,
            new_frame_id,
            prepared,
            linked_cels,
            copied_cels,
            tag_updates,
        )
    };
    m.add_frame(Frame::new(new_frame_id.clone(), duration), insert_at)?;
    for (cel, content) in prepared {
        m.add_cel(cel, content)?;
    }
    for tag in tag_updates {
        m.update_tag(tag)?;
    }
    Ok(JsonValue::object([
        ("frame_id", new_frame_id.as_str().to_string().into()),
        ("index", insert_at.into()),
        ("duration_ms", i64::from(duration).into()),
        ("cels_created", (linked_cels + copied_cels).into()),
        ("linked_cels", linked_cels.into()),
        ("copied_cels", copied_cels.into()),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_delete_frame(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let (frame_id, frame_index, frame_count) = {
        let doc = m.document();
        let (frame_id, frame_index) = resolve_target_frame(doc, env, params)?;
        (frame_id, frame_index, doc.sprite.frames.len())
    };
    let confirm = bool_or(params, "confirm", false)?;
    if env.policy.mcp.confirmation_policy != pixora_core::policy::ConfirmationPolicy::Disabled && !confirm {
        return Err(CoreError::new(
            ErrorCode::NeedsConfirmation,
            "delete_frame requires confirm=true under the current policy",
        )
        .with_details(JsonValue::object([
            ("field", "confirm".into()),
            ("reason", "confirmation_required".into()),
        ])));
    }
    if frame_count == 1 {
        return Err(CoreError::new(
            ErrorCode::LastFrame,
            "Cannot delete the last remaining frame",
        ));
    }
    let (cels_removed, old_tags, palette_updates) = {
        let doc = m.document();
        let cels_removed = doc
            .sprite
            .cels
            .iter()
            .filter(|cel| cel.frame_id == frame_id)
            .count();
        let old_tags = doc.sprite.tags.clone();
        let occupied: Vec<FrameId> = doc
            .sprite
            .palette_set
            .palettes
            .iter()
            .filter(|p| p.frame_id != frame_id)
            .map(|p| p.frame_id.clone())
            .collect();
        let mut candidates: Vec<(usize, usize)> = (0..frame_count)
            .filter(|idx| *idx != frame_index)
            .map(|idx| {
                let distance = if idx > frame_index {
                    idx - frame_index
                } else {
                    frame_index - idx + frame_count
                };
                (distance, idx)
            })
            .collect();
        candidates.sort_by_key(|(distance, _)| *distance);
        let target_idx = candidates
            .iter()
            .find(|(_, idx)| !occupied.contains(&doc.sprite.frames[*idx].id))
            .or_else(|| candidates.first())
            .map(|(_, idx)| *idx);
        let palette_updates: Vec<pixora_core::color::Palette> = match target_idx {
            Some(idx) => {
                let target_frame = doc.sprite.frames[idx].id.clone();
                doc.sprite
                    .palette_set
                    .palettes
                    .iter()
                    .filter(|palette| palette.frame_id == frame_id)
                    .cloned()
                    .map(|mut palette| {
                        palette.frame_id = target_frame.clone();
                        palette
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        (cels_removed, old_tags, palette_updates)
    };
    for palette in palette_updates {
        m.set_palette(palette)?;
    }
    m.remove_frame(&frame_id)?;
    let new_tags = &m.document().sprite.tags;
    let tags_removed = old_tags.len().saturating_sub(new_tags.len());
    let tags_updated = old_tags
        .iter()
        .filter(|old| {
            new_tags
                .iter()
                .find(|new| new.id == old.id)
                .is_some_and(|new| new != *old)
        })
        .count();
    let mut warnings = Vec::new();
    for old in &old_tags {
        if !new_tags.iter().any(|new| new.id == old.id) {
            warnings.push(crate::params::warning_json(
                "TAG_REMOVED",
                "Animation tag was removed because all of its frames were deleted",
                Some(JsonValue::object([
                    ("tag_id", old.id.as_str().to_string().into()),
                    ("name", old.name.clone().into()),
                ])),
            ));
        }
    }
    Ok(JsonValue::object([
        ("deleted_frame_id", frame_id.as_str().to_string().into()),
        ("cels_removed", cels_removed.into()),
        ("tags_updated", tags_updated.into()),
        ("tags_removed", tags_removed.into()),
        ("warnings", JsonValue::Array(warnings)),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_reorder_frames(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let doc = m.document();
    let frame_count = doc.sprite.frames.len();
    let by_id = opt_str(params, "frame_id")?;
    let from_index_param = opt_i64(params, "from_index")?;
    if by_id.is_some() && from_index_param.is_some() {
        return Err(field_error(
            "frame_id",
            "frame_id and from_index are mutually exclusive",
        ));
    }
    let from_index = match (by_id, from_index_param) {
        (Some(raw), None) => {
            let id = frame_id_of(doc, raw)?;
            doc.sprite.frame_index(&id).expect("validated")
        }
        (None, Some(idx)) => {
            if idx < 0 || idx as usize >= frame_count {
                return Err(field_error(
                    "from_index",
                    format!("from_index must be in 0..{frame_count}"),
                ));
            }
            idx as usize
        }
        _ => return Err(field_error("frame_id", "Provide frame_id or from_index")),
    };
    let to_index = req_i64(params, "to_index")?;
    if to_index < 0 || to_index as usize >= frame_count {
        return Err(field_error(
            "to_index",
            format!("to_index must be in 0..{frame_count}"),
        ));
    }
    let to_index = to_index as usize;
    let frame_id = doc.sprite.frames[from_index].id.clone();
    if from_index == to_index {
        return Ok(JsonValue::object([
            ("frame_id", frame_id.as_str().to_string().into()),
            ("from_index", from_index.into()),
            ("to_index", to_index.into()),
            ("no_change", true.into()),
        ]));
    }
    let normalize_tags = bool_or(params, "normalize_tags", false)?;
    let old_order: Vec<FrameId> = doc.sprite.frames.iter().map(|f| f.id.clone()).collect();
    let mut new_order = old_order.clone();
    let moved = new_order.remove(from_index);
    new_order.insert(to_index, moved);
    let mut tag_updates = Vec::new();
    for tag in &doc.sprite.tags {
        let old_start = old_order.iter().position(|id| id == &tag.start_frame_id);
        let old_end = old_order.iter().position(|id| id == &tag.end_frame_id);
        let (Some(_), Some(_)) = (old_start, old_end) else {
            continue;
        };
        let new_start = new_order
            .iter()
            .position(|id| id == &tag.start_frame_id)
            .unwrap_or(0);
        let new_end = new_order
            .iter()
            .position(|id| id == &tag.end_frame_id)
            .unwrap_or(0);
        if new_start <= new_end {
            continue;
        }
        if !normalize_tags {
            return Err(CoreError::new(
                ErrorCode::TagRangeInvalid,
                format!("Reordering breaks the frame range of tag {}", tag.id),
            )
            .with_details(JsonValue::object([("tag_id", tag.id.as_str().into())])));
        }
        let mut updated = tag.clone();
        std::mem::swap(&mut updated.start_frame_id, &mut updated.end_frame_id);
        tag_updates.push(updated);
    }
    m.reorder_frames(new_order)?;
    for tag in tag_updates {
        m.update_tag(tag)?;
    }
    Ok(JsonValue::object([
        ("frame_id", frame_id.as_str().to_string().into()),
        ("from_index", from_index.into()),
        ("to_index", to_index.into()),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_set_frame_duration(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let duration = validate_duration(req_i64(params, "duration_ms")?)?;
    let (frame_id, frame_index) = {
        let doc = m.document();
        resolve_target_frame(doc, env, params)?
    };
    let doc = m.document();
    let old_duration = doc.sprite.frames[frame_index].duration_ms;
    let no_change = old_duration == duration;
    if !no_change {
        m.set_frame_duration(&frame_id, duration)?;
    }
    let doc = m.document();
    let frame_count = doc.sprite.frames.len();
    let total = total_duration_ms(doc);
    Ok(JsonValue::object([
        ("frame_id", frame_id.as_str().to_string().into()),
        ("duration_ms", i64::from(duration).into()),
        (
            "animation",
            JsonValue::object([
                ("frame_count", frame_count.into()),
                ("total_duration_ms", total.into()),
            ]),
        ),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_frame_durations(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let has_all = params.get("all").is_some_and(|v| !v.is_null());
    let has_range = params.get("range").is_some_and(|v| !v.is_null());
    let has_items = params.get("items").is_some_and(|v| !v.is_null());
    let variants = usize::from(has_all) + usize::from(has_range) + usize::from(has_items);
    if variants != 1 {
        return Err(field_error("items", "Provide exactly one of all, range or items"));
    }
    let doc = m.document();
    let frame_count = doc.sprite.frames.len();
    let mut plan: BTreeMap<usize, u16> = BTreeMap::new();
    if has_all {
        let duration = validate_duration(req_i64(params, "all")?)?;
        for idx in 0..frame_count {
            plan.insert(idx, duration);
        }
    } else if has_range {
        let range = req_object(params, "range")?;
        let from = req_i64(range, "from_index")?;
        let to = req_i64(range, "to_index")?;
        let duration = validate_duration(req_i64(range, "duration_ms")?)?;
        if from < 0 || to < from || to as usize >= frame_count {
            return Err(field_error(
                "range",
                format!("Range must satisfy 0 <= from_index <= to_index < {frame_count}"),
            ));
        }
        for idx in from as usize..=to as usize {
            plan.insert(idx, duration);
        }
    } else {
        let items = match params.get("items") {
            Some(JsonValue::Array(items)) if !items.is_empty() => items,
            Some(JsonValue::Array(_)) => {
                return Err(field_error("items", "items must not be empty"));
            }
            _ => return Err(field_error("items", "items must be an array")),
        };
        for (position, item) in items.iter().enumerate() {
            let resolved = resolve_frame_in(doc, item, None, false)?.ok_or_else(|| {
                field_error(
                    "items",
                    format!("items[{position}] requires frame_id or frame_index"),
                )
            })?;
            let duration = validate_duration(req_i64(item, "duration_ms")?)?;
            plan.insert(resolved.1, duration);
        }
    }
    let mut updated = 0usize;
    for (idx, duration) in &plan {
        let current = m.document().sprite.frames[*idx].duration_ms;
        if current != *duration {
            let frame_id = m.document().sprite.frames[*idx].id.clone();
            m.set_frame_duration(&frame_id, *duration)?;
            updated += 1;
        }
    }
    let _ = env;
    let doc = m.document();
    let total = total_duration_ms(doc);
    Ok(JsonValue::object([
        ("updated", updated.into()),
        ("total_duration_ms", total.into()),
        ("no_change", (updated == 0).into()),
    ]))
}

fn resolve_boundary(
    doc: &Document,
    env: &OpEnv,
    params: &JsonValue,
    id_key: &str,
    index_key: &str,
    default_index: usize,
) -> CoreResult<(FrameId, usize)> {
    let by_id = opt_str(params, id_key)?;
    let by_index = opt_i64(params, index_key)?;
    if by_id.is_some() && by_index.is_some() {
        return Err(field_error(
            id_key,
            format!("{id_key} and {index_key} are mutually exclusive"),
        ));
    }
    if let Some(raw) = by_id {
        let id = frame_id_of(doc, raw)?;
        let idx = doc.sprite.frame_index(&id).expect("validated");
        return Ok((id, idx));
    }
    if let Some(index) = by_index {
        return frame_by_index(doc, index);
    }
    let _ = env;
    frame_by_index(doc, default_index as i64)
}

pub(crate) fn op_create_animation_tag(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let name = req_str(params, "name")?;
    validate_tag_name(name, env)?;
    if doc.sprite.tags.len() + 1 > env.policy.limits.max_tags as usize {
        return Err(CoreError::limit_exceeded(format!(
            "Tag limit {} reached",
            env.policy.limits.max_tags
        )));
    }
    let (_, active_index) = resolve_target_frame(doc, env, &JsonValue::empty_object())?;
    let (start_id, start_index) = resolve_boundary(
        doc,
        env,
        params,
        "start_frame_id",
        "start_frame_index",
        active_index,
    )?;
    let (end_id, end_index) =
        resolve_boundary(doc, env, params, "end_frame_id", "end_frame_index", active_index)?;
    if start_index > end_index {
        return Err(CoreError::new(
            ErrorCode::TagRangeInvalid,
            "Tag start frame must not be after its end frame",
        )
        .with_details(JsonValue::object([
            ("start_frame_index", start_index.into()),
            ("end_frame_index", end_index.into()),
        ])));
    }
    let direction = match opt_str(params, "direction")? {
        Some(raw) => TagDirection::parse(raw)?,
        None => TagDirection::Forward,
    };
    let repeat = opt_i64(params, "repeat")?.unwrap_or(0);
    if !(0..=65535).contains(&repeat) {
        return Err(
            CoreError::new(ErrorCode::ValueOutOfRange, "repeat must be in 0..=65535")
                .with_details(JsonValue::object([("field", "repeat".into())])),
        );
    }
    let color = match opt_str(params, "color")? {
        Some(raw) => RgbColor::parse(raw)?,
        None => RgbColor::new(0xCC, 0xCC, 0xCC),
    };
    let tag_id = env.ids.next_tag_id();
    let tag = FrameTag {
        id: tag_id.clone(),
        name: name.to_string(),
        start_frame_id: start_id,
        end_frame_id: end_id,
        direction,
        repeat: repeat as u16,
        color,
        user_data: None,
    };
    m.add_tag(tag.clone(), doc.sprite.tags.len())?;
    let tag_value = tag_json(m.document(), &tag);
    Ok(JsonValue::object([
        ("tag_id", tag_id.as_str().to_string().into()),
        ("tag", tag_value),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_update_animation_tag(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let tag_id_raw = req_str(params, "tag_id")?;
    let tag_id = crate::params::parse_tag_id(tag_id_raw)?;
    let patch = req_object(params, "patch")?;
    let Some(patch_obj) = patch.as_object() else {
        return Err(field_error("patch", "patch must be an object"));
    };
    if patch_obj.is_empty() {
        return Err(field_error("patch", "patch must contain at least one field"));
    }
    for key in patch_obj.keys() {
        if !matches!(
            key.as_str(),
            "name"
                | "start_frame_id"
                | "start_frame_index"
                | "end_frame_id"
                | "end_frame_index"
                | "direction"
                | "repeat"
                | "color"
                | "user_data"
        ) {
            return Err(field_error("patch", format!("Unknown tag property: {key}")));
        }
    }
    let doc = m.document();
    let old = doc
        .sprite
        .tags
        .iter()
        .find(|tag| tag.id == tag_id)
        .cloned()
        .ok_or_else(|| {
            CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found")).with_details(
                JsonValue::object([("entity", "tag".into()), ("id", tag_id.as_str().into())]),
            )
        })?;
    let mut updated = old.clone();
    if let Some(name) = opt_str(patch, "name")? {
        validate_tag_name(name, env)?;
        updated.name = name.to_string();
    }
    if patch.get("start_frame_id").is_some_and(|v| !v.is_null())
        || patch.get("start_frame_index").is_some_and(|v| !v.is_null())
    {
        let by_id = opt_str(patch, "start_frame_id")?;
        let by_index = opt_i64(patch, "start_frame_index")?;
        if by_id.is_some() && by_index.is_some() {
            return Err(field_error(
                "patch.start_frame_id",
                "start_frame_id and start_frame_index are mutually exclusive",
            ));
        }
        let (id, _) = match (by_id, by_index) {
            (Some(raw), None) => {
                let id = frame_id_of(doc, raw)?;
                (id.clone(), doc.sprite.frame_index(&id).unwrap_or(0))
            }
            (None, Some(index)) => frame_by_index(doc, index)?,
            _ => unreachable!(),
        };
        updated.start_frame_id = id;
    }
    if patch.get("end_frame_id").is_some_and(|v| !v.is_null())
        || patch.get("end_frame_index").is_some_and(|v| !v.is_null())
    {
        let by_id = opt_str(patch, "end_frame_id")?;
        let by_index = opt_i64(patch, "end_frame_index")?;
        if by_id.is_some() && by_index.is_some() {
            return Err(field_error(
                "patch.end_frame_id",
                "end_frame_id and end_frame_index are mutually exclusive",
            ));
        }
        let id = match (by_id, by_index) {
            (Some(raw), None) => frame_id_of(doc, raw)?,
            (None, Some(index)) => frame_by_index(doc, index)?.0,
            _ => unreachable!(),
        };
        updated.end_frame_id = id;
    }
    if let Some(direction) = opt_str(patch, "direction")? {
        updated.direction = TagDirection::parse(direction)?;
    }
    if let Some(repeat) = opt_i64(patch, "repeat")? {
        if !(0..=65535).contains(&repeat) {
            return Err(
                CoreError::new(ErrorCode::ValueOutOfRange, "repeat must be in 0..=65535")
                    .with_details(JsonValue::object([("field", "patch.repeat".into())])),
            );
        }
        updated.repeat = repeat as u16;
    }
    if let Some(color) = opt_str(patch, "color")? {
        updated.color = RgbColor::parse(color)?;
    }
    if let Some(user_data) = patch.get("user_data") {
        match user_data {
            JsonValue::Null => updated.user_data = None,
            JsonValue::Object(_) => {
                let len = user_data.to_json_string().len();
                if len > env.policy.limits.max_string_len as usize {
                    return Err(CoreError::limit_exceeded("tag user_data is too large"));
                }
                updated.user_data = Some(user_data.clone());
            }
            _ => {
                return Err(field_error(
                    "patch.user_data",
                    "user_data must be an object or null",
                ));
            }
        }
    }
    let start_index = doc.sprite.frame_index(&updated.start_frame_id).unwrap_or(0);
    let end_index = doc.sprite.frame_index(&updated.end_frame_id).unwrap_or(0);
    if start_index > end_index {
        return Err(CoreError::new(
            ErrorCode::TagRangeInvalid,
            "Tag start frame must not be after its end frame",
        ));
    }
    if updated == old {
        let tag_value = tag_json(doc, &old);
        return Ok(JsonValue::object([
            ("tag", tag_value),
            ("no_change", true.into()),
        ]));
    }
    m.update_tag(updated.clone())?;
    let tag_value = tag_json(m.document(), &updated);
    Ok(JsonValue::object([
        ("tag", tag_value),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_delete_animation_tag(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let tag_id = crate::params::parse_tag_id(req_str(params, "tag_id")?)?;
    let doc = m.document();
    if !doc.sprite.tags.iter().any(|tag| tag.id == tag_id) {
        return Err(
            CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found")).with_details(
                JsonValue::object([("entity", "tag".into()), ("id", tag_id.as_str().into())]),
            ),
        );
    }
    m.remove_tag(&tag_id)?;
    Ok(JsonValue::object([
        ("tag_id", tag_id.as_str().to_string().into()),
        ("deleted", true.into()),
        ("no_change", false.into()),
    ]))
}
