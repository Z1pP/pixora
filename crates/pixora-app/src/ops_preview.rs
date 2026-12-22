//! Shared preview helpers: background/onion argument parsing and artifact storage.
//! Rendering/PNG encoding lives in `crate::preview` (Phase B); artifact/event
//! finalization lives in Phase C (`two_phase.rs`).

use pixora_core::color::Rgba8;
use pixora_core::model::Document;
use pixora_core::policy::Policy;
use pixora_core::render::{OnionSkinOptions, OnionSkinPosition, OnionSkinType, RenderBackground};
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, JsonValue};

use crate::app::PixoraApp;
use crate::params::{bool_or, field_error, opt_i64, opt_str, parse_tag_id};
use crate::types::Artifact;

pub(crate) fn parse_background(params: &JsonValue) -> CoreResult<RenderBackground> {
    let Some(value) = params.get("background").filter(|v| !v.is_null()) else {
        return Ok(RenderBackground::Transparent);
    };
    if let Some(text) = value.as_str() {
        return match text {
            "transparent" => Ok(RenderBackground::Transparent),
            "checker" => Ok(RenderBackground::Checker),
            other if other.starts_with('#') => {
                let rgba = Rgba8::parse_hex(other).map_err(|mut e| {
                    if let Some(JsonValue::Object(map)) = &mut e.details {
                        map.insert("field".to_string(), "background".into());
                    }
                    e
                })?;
                Ok(RenderBackground::Color(rgba))
            }
            other => Err(field_error(
                "background",
                format!("Unsupported background value: {other:?}"),
            )),
        };
    }
    Err(field_error(
        "background",
        "background must be transparent, checker or a hex color",
    ))
}

/// Parses onion-skin options against policy and the target document.
pub(crate) fn parse_onion_value(
    policy: &Policy,
    doc: &Document,
    raw: Option<&JsonValue>,
    target: &str,
) -> CoreResult<Option<OnionSkinOptions>> {
    let Some(value) = raw.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if value.as_object().is_none() {
        return Err(field_error("onion_skin", "onion_skin must be an object"));
    }
    let enabled = bool_or(value, "enabled", true)?;
    if target == "spritesheet" && enabled {
        return Err(field_error(
            "onion_skin",
            "onion_skin is not supported for target=spritesheet",
        ));
    }
    let kind = match opt_str(value, "type")?.unwrap_or("merge") {
        "merge" => OnionSkinType::Merge,
        "red_blue_tint" => OnionSkinType::RedBlueTint,
        other => {
            return Err(field_error(
                "onion_skin.type",
                format!("Unsupported onion skin type: {other:?}"),
            ));
        }
    };
    let position = match opt_str(value, "position")?.unwrap_or("behind") {
        "behind" => OnionSkinPosition::Behind,
        "in_front" => OnionSkinPosition::InFront,
        other => {
            return Err(field_error(
                "onion_skin.position",
                format!("Unsupported onion skin position: {other:?}"),
            ));
        }
    };
    let prev_frames = opt_i64(value, "prev_frames")?.unwrap_or(1);
    let next_frames = opt_i64(value, "next_frames")?.unwrap_or(1);
    if !(0..=8).contains(&prev_frames) || !(0..=8).contains(&next_frames) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "prev_frames/next_frames must be in 0..=8",
        ));
    }
    let opacity_base = opt_i64(value, "opacity_base")?.unwrap_or(68);
    let opacity_step = opt_i64(value, "opacity_step")?.unwrap_or(28);
    if !(0..=255).contains(&opacity_base) || !(0..=255).contains(&opacity_step) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "opacity_base/opacity_step must be in 0..=255",
        ));
    }
    let loop_tag = bool_or(value, "loop_tag", true)?;
    let current_layer_only = bool_or(value, "current_layer_only", false)?;
    let scope_tag_id = match opt_str(value, "tag_id")? {
        Some(raw) => {
            let id = parse_tag_id(raw)?;
            if !doc.sprite.tags.iter().any(|tag| tag.id == id) {
                return Err(CoreError::new(
                    ErrorCode::TagNotFound,
                    format!("Tag {id} not found"),
                ));
            }
            Some(id)
        }
        None => None,
    };
    if current_layer_only && target != "layer" {
        return Err(field_error(
            "onion_skin.current_layer_only",
            "current_layer_only requires target=layer (scope layer is the previewed layer)",
        ));
    }
    if !enabled {
        return Ok(None);
    }
    let total = prev_frames as u32 + next_frames as u32;
    if total > policy.preview.max_onion_ghosts {
        return Err(CoreError::limit_exceeded(format!(
            "Onion skin requested {total} ghost frames, limit is {}",
            policy.preview.max_onion_ghosts
        ))
        .with_details(JsonValue::object([
            ("limit", u64::from(policy.preview.max_onion_ghosts).into()),
            ("actual", u64::from(total).into()),
        ])));
    }
    Ok(Some(OnionSkinOptions {
        enabled: true,
        kind,
        position,
        prev_frames: prev_frames as u8,
        next_frames: next_frames as u8,
        opacity_base: opacity_base as u8,
        opacity_step: opacity_step as u8,
        loop_tag,
        current_layer_only,
        scope_tag_id,
        scope_layer_id: None,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn store_artifact(
    app: &mut PixoraApp,
    principal_id: &str,
    document_id: Option<DocumentId>,
    label: Option<String>,
    media_type: &str,
    bytes: Vec<u8>,
    width: Option<u32>,
    height: Option<u32>,
) -> CoreResult<Artifact> {
    let now = app.now_ms();
    let total: u64 = app
        .artifacts
        .values()
        .filter(|a| a.expires_at_ms > now)
        .map(|a| a.bytes.len() as u64)
        .sum();
    let new_total = total.saturating_add(bytes.len() as u64);
    if new_total > app.policy.artifacts.max_total_bytes {
        return Err(CoreError::limit_exceeded(format!(
            "Artifact Store byte limit {} exceeded ({new_total} bytes)",
            app.policy.artifacts.max_total_bytes
        ))
        .with_details(JsonValue::object([
            ("limit", app.policy.artifacts.max_total_bytes.into()),
            ("actual", new_total.into()),
        ])));
    }
    let artifact = Artifact {
        id: app.ids.next_artifact_id(),
        owner_id: principal_id.to_string(),
        document_id: document_id.clone(),
        label,
        media_type: media_type.to_string(),
        bytes,
        width,
        height,
        created_at_ms: now,
        expires_at_ms: now + app.policy.artifacts.ttl_ms,
    };
    app.artifacts.insert(artifact.id.clone(), artifact.clone());
    Ok(artifact)
}
