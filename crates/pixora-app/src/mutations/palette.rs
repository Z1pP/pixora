//! Palette operations: create palettes, add/remove/set entries, replace and
//! change the transparent index.

use pixora_core::color::{validate_palette, ColorMode, Palette, PaletteEntry, Rgba8};
use pixora_core::history::DocumentMutator;
use pixora_core::model::Document;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue};

use super::{int_to_u8, resolve_frame_in, resolve_palette, OpEnv};
use crate::params::{bool_or, field_error, missing, opt_i64, opt_str, parse_color, req_i64};

fn resolve_palette_frame(doc: &Document, env: &OpEnv, params: &JsonValue) -> CoreResult<(FrameId, usize)> {
    resolve_frame_in(doc, params, env.context.active_frame_id.as_ref(), true)?.ok_or_else(|| {
        CoreError::new(ErrorCode::FrameNotFound, "Document has no frames")
            .with_details(JsonValue::object([("entity", "frame".into())]))
    })
}

fn palette_entry_color(value: &JsonValue, field: &str) -> CoreResult<Rgba8> {
    if let Some(hex) = value.as_str() {
        return Rgba8::parse_hex(hex).map_err(|e| {
            let mut error = e;
            if let Some(JsonValue::Object(map)) = &mut error.details {
                map.insert("field".into(), JsonValue::String(field.into()));
            }
            error
        });
    }
    let owned;
    let value = if value.as_object().is_some_and(|obj| obj.contains_key("name")) {
        let mut filtered = value.clone();
        if let Some(obj) = filtered.as_object_mut() {
            obj.remove("name");
        }
        owned = filtered;
        &owned
    } else {
        value
    };
    let color = parse_color(value, field)?;
    if color.palette_index.is_some() && color.rgba.is_none() {
        return Err(field_error(
            field,
            "Palette entries require an RGBA/hex color, not a palette_index",
        ));
    }
    color.rgba.ok_or_else(|| {
        CoreError::new(
            ErrorCode::InvalidColor,
            format!("{field} must contain hex or rgba components"),
        )
    })
}

fn parse_entries(
    env: &OpEnv,
    color_mode: ColorMode,
    entries_json: &JsonValue,
) -> CoreResult<Vec<PaletteEntry>> {
    let Some(items) = entries_json.as_array() else {
        return Err(field_error(
            "entries",
            "entries must be an array of ColorValue objects",
        ));
    };
    let max_entries = env.policy.limits.max_palette_entries as usize;
    let indexed_limit = if color_mode == ColorMode::Indexed {
        256
    } else {
        max_entries
    };
    if items.is_empty() {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Palette must contain at least one entry",
        ));
    }
    if items.len() > indexed_limit {
        // For indexed palettes exceeding 256 the palette validator reports INVALID_PALETTE;
        // for reference palettes exceeding the policy limit it is LIMIT_EXCEEDED.
        if color_mode == ColorMode::Indexed {
            return Err(CoreError::new(
                ErrorCode::InvalidPalette,
                format!(
                    "Indexed palette cannot contain more than 256 entries (got {})",
                    items.len()
                ),
            ));
        }
        return Err(CoreError::limit_exceeded(format!(
            "Palette contains {} entries, limit is {max_entries}",
            items.len()
        ))
        .with_details(JsonValue::object([
            ("field", "entries".into()),
            ("limit", (max_entries as u64).into()),
            ("actual", (items.len() as u64).into()),
        ])));
    }
    let mut entries = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let color = palette_entry_color(item, &format!("entries[{index}]"))?;
        let name = item.get("name").and_then(JsonValue::as_str).map(str::to_string);
        entries.push(PaletteEntry { color, name });
    }
    Ok(entries)
}

fn entry_json(entry: &PaletteEntry) -> JsonValue {
    let mut obj = JsonValue::object([(
        "color",
        JsonValue::object([
            ("hex", entry.color.to_hex().into()),
            ("rgba", entry.color.to_json_components()),
        ]),
    )]);
    if let Some(name) = &entry.name {
        obj.insert("name", name.clone());
    }
    obj
}

fn validate_name(env: &OpEnv, name: &str, field: &str) -> CoreResult<()> {
    let max = env.policy.limits.max_name_len.min(64) as usize;
    let chars = name.chars().count();
    if chars == 0 || chars > max {
        return Err(field_error(
            field,
            format!("{field} must contain 1..={max} characters"),
        ));
    }
    Ok(())
}

pub(crate) fn op_create_palette(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let color_mode = doc.sprite.color_mode;
    let entries_json = params.get("entries").ok_or_else(|| missing("entries"))?;
    let entries = parse_entries(env, color_mode, entries_json)?;
    let name = match opt_str(params, "name")? {
        Some(name) => {
            validate_name(env, name, "name")?;
            Some(name.to_string())
        }
        None => None,
    };
    let (frame_id, frame_index) = resolve_palette_frame(doc, env, params)?;
    let transparent_param = opt_i64(params, "transparent_index")?;
    let transparent_index = match color_mode {
        ColorMode::Indexed => {
            let idx = transparent_param.unwrap_or(0);
            if idx < 0 || idx as usize >= entries.len() {
                return Err(CoreError::new(
                    ErrorCode::InvalidPalette,
                    format!(
                        "transparent_index {idx} is out of range for {} entries",
                        entries.len()
                    ),
                ));
            }
            Some(idx as u8)
        }
        _ => {
            if transparent_param.is_some() {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    "transparent_index is only valid for indexed documents",
                )
                .with_details(JsonValue::object([("field", "transparent_index".into())])));
            }
            None
        }
    };
    if doc
        .sprite
        .palette_set
        .palettes
        .iter()
        .any(|palette| palette.frame_id == frame_id)
    {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            format!("A palette already exists for frame {frame_id}"),
        )
        .with_details(JsonValue::object([("frame_id", frame_id.as_str().into())])));
    }
    let palette_id = env.ids.next_palette_id();
    let mut palette = Palette::new(palette_id.clone(), frame_id.clone(), entries, transparent_index);
    palette.name = name;
    validate_palette(&palette, color_mode, env.policy.limits.max_palette_entries)?;
    let entry_count = palette.entries.len();
    let target_frame_index = doc.sprite.frame_index(&frame_id).unwrap_or(usize::MAX);
    let insert_index = doc
        .sprite
        .palette_set
        .palettes
        .iter()
        .filter(|existing| {
            doc.sprite.frame_index(&existing.frame_id).unwrap_or(usize::MAX) < target_frame_index
        })
        .count();
    m.add_palette(palette.clone(), insert_index)?;
    let activate = bool_or(params, "activate", false)?;
    if activate {
        m.set_active_palette(Some(palette_id.clone()))?;
    }
    let active = activate
        || m.document()
            .sprite
            .palette_set
            .active_palette_id
            .as_ref()
            .is_some_and(|id| id == &palette_id);
    let mut data = JsonValue::object([
        ("palette_id", palette_id.as_str().to_string().into()),
        ("frame_id", frame_id.as_str().to_string().into()),
        ("frame_index", frame_index.into()),
        ("entry_count", entry_count.into()),
        ("active", active.into()),
        ("no_change", false.into()),
    ]);
    if let Some(index) = transparent_index {
        data.insert("transparent_index", i64::from(index));
    }
    Ok(data)
}

fn palette_for_mutation<'a>(
    doc: &'a Document,
    env: &OpEnv,
    params: &JsonValue,
    frame_id: &FrameId,
) -> CoreResult<&'a Palette> {
    let _ = env;
    resolve_palette(doc, params, frame_id)
}

pub(crate) fn op_add_palette_color(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let (frame_id, _) = resolve_palette_frame(doc, env, params)?;
    let palette = palette_for_mutation(doc, env, params, &frame_id)?.clone();
    let position = opt_i64(params, "index")?.unwrap_or(palette.entries.len() as i64);
    if position < 0 || position as usize > palette.entries.len() {
        return Err(field_error(
            "index",
            format!("index must be in 0..={}", palette.entries.len()),
        ));
    }
    let index = position as usize;
    if doc.sprite.color_mode == ColorMode::Indexed && index != palette.entries.len() {
        return Err(CoreError::new(
            ErrorCode::PaletteIndexRemapRequired,
            "Indexed palettes only allow appending at index == entry_count",
        )
        .with_details(JsonValue::object([("palette_id", palette.id.as_str().into())])));
    }
    let color_json = params.get("color").ok_or_else(|| missing("color"))?;
    if color_json.get("palette_index").is_some() {
        return Err(field_error(
            "color",
            "palette_index is not allowed when adding a palette color",
        ));
    }
    let color = palette_entry_color(color_json, "color")?;
    let name = match opt_str(params, "name")? {
        Some(name) => {
            validate_name(env, name, "name")?;
            Some(name.to_string())
        }
        None => None,
    };
    let max_entries = env.policy.limits.max_palette_entries as usize;
    if doc.sprite.color_mode == ColorMode::Indexed && palette.entries.len() >= 256 {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Indexed palette cannot exceed 256 entries",
        ));
    }
    if palette.entries.len() + 1 > max_entries {
        return Err(CoreError::limit_exceeded(format!(
            "Palette entry limit {max_entries} reached"
        )));
    }
    let mut updated = palette.clone();
    updated.entries.insert(index, PaletteEntry { color, name });
    validate_palette(
        &updated,
        doc.sprite.color_mode,
        env.policy.limits.max_palette_entries,
    )?;
    let entry_count = updated.entries.len();
    m.set_palette(updated)?;
    Ok(JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("index", index.into()),
        ("entry_count", entry_count.into()),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_remove_palette_color(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let (frame_id, _) = resolve_palette_frame(doc, env, params)?;
    let palette = palette_for_mutation(doc, env, params, &frame_id)?.clone();
    let index_value = req_i64(params, "index")?;
    if index_value < 0 || index_value as usize >= palette.entries.len() {
        return Err(CoreError::new(
            ErrorCode::InvalidPaletteIndex,
            format!(
                "index {index_value} is out of range for {} entries",
                palette.entries.len()
            ),
        ));
    }
    let index = index_value as usize;
    if palette.entries.len() <= 1 {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Cannot remove the last palette entry",
        ));
    }
    if doc.sprite.color_mode == ColorMode::Indexed {
        if index != palette.entries.len() - 1 {
            return Err(CoreError::new(
                ErrorCode::PaletteIndexRemapRequired,
                "Indexed palettes only allow removing the last entry",
            )
            .with_details(JsonValue::object([("palette_id", palette.id.as_str().into())])));
        }
        if palette.transparent_index == Some(index as u8) {
            return Err(CoreError::new(
                ErrorCode::InvalidPalette,
                "Cannot remove the transparent index entry",
            ));
        }
    }
    let mut updated = palette.clone();
    updated.entries.remove(index);
    validate_palette(
        &updated,
        doc.sprite.color_mode,
        env.policy.limits.max_palette_entries,
    )?;
    let entry_count = updated.entries.len();
    m.set_palette(updated)?;
    Ok(JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("index", index.into()),
        ("entry_count", entry_count.into()),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_set_palette_color(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let (frame_id, _) = resolve_palette_frame(doc, env, params)?;
    let palette = palette_for_mutation(doc, env, params, &frame_id)?.clone();
    let index_value = req_i64(params, "index")?;
    if index_value < 0 || index_value as usize >= palette.entries.len() {
        return Err(CoreError::new(
            ErrorCode::InvalidPaletteIndex,
            format!(
                "index {index_value} is out of range for {} entries",
                palette.entries.len()
            ),
        ));
    }
    let index = index_value as usize;
    let has_color = params.get("color").is_some_and(|v| !v.is_null());
    let has_name = params.contains_key("name");
    if !has_color && !has_name {
        return Err(field_error(
            "color",
            "Provide color and/or name to update a palette entry",
        ));
    }
    let mut entry = palette.entries[index].clone();
    if has_color {
        let color_json = params.get("color").expect("checked");
        if color_json.get("palette_index").is_some() {
            return Err(field_error(
                "color",
                "palette_index is not allowed when updating a palette color",
            ));
        }
        entry.color = palette_entry_color(color_json, "color")?;
    }
    if has_name {
        match params.get("name") {
            Some(JsonValue::Null) => entry.name = None,
            Some(JsonValue::String(name)) => {
                validate_name(env, name, "name")?;
                entry.name = Some(name.clone());
            }
            _ => return Err(field_error("name", "name must be a string or null")),
        }
    }
    let no_change = entry == palette.entries[index];
    if !no_change {
        let mut updated = palette.clone();
        updated.entries[index] = entry.clone();
        validate_palette(
            &updated,
            doc.sprite.color_mode,
            env.policy.limits.max_palette_entries,
        )?;
        m.set_palette(updated)?;
    }
    Ok(JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("index", index.into()),
        ("entry", entry_json(&entry)),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_palette(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let color_mode = doc.sprite.color_mode;
    let (frame_id, _) = resolve_palette_frame(doc, env, params)?;
    let palette = palette_for_mutation(doc, env, params, &frame_id)?.clone();
    let entries_json = params.get("entries").ok_or_else(|| missing("entries"))?;
    let entries = parse_entries(env, color_mode, entries_json)?;
    if color_mode == ColorMode::Indexed && entries.len() != palette.entries.len() {
        return Err(CoreError::new(
            ErrorCode::PaletteIndexRemapRequired,
            "Replacing an indexed palette cannot change its entry count",
        )
        .with_details(JsonValue::object([("palette_id", palette.id.as_str().into())])));
    }
    let transparent_param = opt_i64(params, "transparent_index")?;
    let transparent_index = match color_mode {
        ColorMode::Indexed => {
            let existing = palette.transparent_index.unwrap_or(0);
            let candidate = transparent_param.unwrap_or(i64::from(existing));
            if candidate < 0 || candidate as usize >= entries.len() {
                return Err(CoreError::new(
                    ErrorCode::InvalidPaletteIndex,
                    format!("transparent_index {candidate} is out of range"),
                ));
            }
            Some(candidate as u8)
        }
        _ => {
            if transparent_param.is_some() {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    "transparent_index is only valid for indexed documents",
                )
                .with_details(JsonValue::object([("field", "transparent_index".into())])));
            }
            None
        }
    };
    let mut updated = palette.clone();
    updated.entries = entries;
    updated.transparent_index = transparent_index;
    if let Some(name) = opt_str(params, "name")? {
        validate_name(env, name, "name")?;
        updated.name = Some(name.to_string());
    }
    validate_palette(&updated, color_mode, env.policy.limits.max_palette_entries)?;
    let entry_count = updated.entries.len();
    let no_change = updated == palette;
    if !no_change {
        m.set_palette(updated)?;
    }
    Ok(JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("entry_count", entry_count.into()),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_palette_transparent_index(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    if doc.sprite.color_mode != ColorMode::Indexed {
        return Err(CoreError::new(
            ErrorCode::UnsupportedColorMode,
            "transparent_index is only valid for indexed documents",
        ));
    }
    let (frame_id, _) = resolve_palette_frame(doc, env, params)?;
    let palette = palette_for_mutation(doc, env, params, &frame_id)?.clone();
    let new_index = int_to_u8(req_i64(params, "transparent_index")?, "transparent_index")?;
    if usize::from(new_index) >= palette.entries.len() {
        return Err(CoreError::new(
            ErrorCode::InvalidPaletteIndex,
            format!(
                "transparent_index {new_index} is out of range for {} entries",
                palette.entries.len()
            ),
        ));
    }
    let no_change = palette.transparent_index == Some(new_index);
    if !no_change {
        let mut updated = palette.clone();
        updated.transparent_index = Some(new_index);
        m.set_palette(updated)?;
    }
    Ok(JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("transparent_index", i64::from(new_index).into()),
        ("no_change", no_change.into()),
    ]))
}
