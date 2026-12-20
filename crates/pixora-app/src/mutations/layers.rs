//! Layer operations: create/delete/rename/move and property changes.

use pixora_core::color::BlendMode;
use pixora_core::history::DocumentMutator;
use pixora_core::model::{Document, Layer, LayerFlags, LayerKind};
use pixora_core::policy::ConfirmationPolicy;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, JsonValue, LayerId};

use super::{int_to_u8, layer_from_id, layer_is_locked, OpEnv};
use crate::params::{bool_or, field_error, missing, opt_i64, opt_str, parse_layer_id, req_i64, req_str};

fn sort_siblings(doc: &Document, parent: Option<&LayerId>) -> Vec<LayerId> {
    let mut siblings: Vec<&Layer> = doc
        .sprite
        .layers
        .iter()
        .filter(|layer| layer.parent_id.as_ref() == parent)
        .collect();
    siblings.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
    siblings.into_iter().map(|layer| layer.id.clone()).collect()
}

fn validate_layer_name(name: &str, max_len: u32, field: &str) -> CoreResult<()> {
    let chars = name.chars().count();
    if chars == 0 || chars > max_len as usize {
        return Err(field_error(
            field,
            format!("{field} must contain 1..={max_len} characters"),
        ));
    }
    Ok(())
}

fn needs_confirmation(policy: &pixora_core::policy::Policy, confirm: bool) -> bool {
    policy.mcp.confirmation_policy != ConfirmationPolicy::Disabled && !confirm
}

fn confirmation_error(operation: &str) -> CoreError {
    CoreError::new(
        ErrorCode::NeedsConfirmation,
        format!("Operation {operation} requires confirm=true under the current policy"),
    )
    .with_details(JsonValue::object([
        ("field", "confirm".into()),
        ("reason", "confirmation_required".into()),
    ]))
}

fn validate_clipping_order(
    doc: &Document,
    siblings: &[LayerId],
    clipping_changed: Option<&LayerId>,
) -> CoreResult<()> {
    for (index, id) in siblings.iter().enumerate() {
        let layer = doc
            .sprite
            .layer(id)
            .ok_or_else(|| CoreError::new(ErrorCode::LayerNotFound, format!("Layer {id} not found")))?;
        if !layer.clipping {
            continue;
        }
        let valid = index > 0
            && siblings[..index]
                .iter()
                .rev()
                .find_map(|sid| doc.sprite.layer(sid))
                .is_some_and(|base| {
                    !base.clipping && base.kind != LayerKind::Group && !base.flags.background
                });
        if !valid {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                format!(
                    "Clipping layer {id} requires a lower non-clipping, non-group, non-background sibling as its base"
                ),
            )
            .with_details(JsonValue::object([
                ("reason", "clipping_invariant".into()),
                ("layer_id", id.as_str().into()),
            ])));
        }
        let _ = clipping_changed;
    }
    Ok(())
}

pub(crate) fn op_create_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let index_param = opt_i64(params, "index")?;
    let after_raw = opt_str(params, "after_layer_id")?;
    if index_param.is_some() && after_raw.is_some() {
        return Err(field_error(
            "index",
            "index and after_layer_id are mutually exclusive",
        ));
    }
    let parent_id = match opt_str(params, "parent_id")? {
        Some(raw) => {
            let id = parse_layer_id(raw)?;
            let Some(parent) = doc.sprite.layer(&id) else {
                return Err(
                    CoreError::new(ErrorCode::LayerNotFound, format!("Parent layer {id} not found"))
                        .with_details(JsonValue::object([
                            ("entity", "layer".into()),
                            ("id", id.as_str().into()),
                        ])),
                );
            };
            if parent.kind != LayerKind::Group {
                return Err(
                    CoreError::new(ErrorCode::Conflict, format!("Parent layer {id} is not a group"))
                        .with_details(JsonValue::object([("reason", "parent_not_group".into())])),
                );
            }
            Some(id)
        }
        None => None,
    };
    let kind = match opt_str(params, "kind")? {
        Some(raw) => match LayerKind::parse(raw)? {
            LayerKind::Image => LayerKind::Image,
            LayerKind::Group => LayerKind::Group,
            LayerKind::Reference => LayerKind::Reference,
            LayerKind::Tilemap => {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedParameter,
                    "Tilemap layers are not supported by create_layer in v1.0",
                )
                .with_details(JsonValue::object([
                    ("field", "kind".into()),
                    ("value", "tilemap".into()),
                ])));
            }
        },
        None => LayerKind::Image,
    };
    let max_name = env.policy.limits.max_name_len;
    let name = match opt_str(params, "name")? {
        Some(name) => {
            validate_layer_name(name, max_name, "name")?;
            name.to_string()
        }
        None => format!("Layer {}", doc.sprite.layers.len() + 1),
    };
    let flags = LayerFlags {
        visible: bool_or(params, "visible", true)?,
        locked: bool_or(params, "locked", false)?,
        continuous: bool_or(params, "continuous", false)?,
        ..LayerFlags::default()
    };
    let opacity = int_to_u8(opt_i64(params, "opacity")?.unwrap_or(255), "opacity")?;
    let blend_mode = match opt_str(params, "blend_mode")? {
        Some(raw) => BlendMode::parse(raw)?,
        None => BlendMode::Normal,
    };
    let clipping = bool_or(params, "clipping", false)?;
    if flags.locked && kind == LayerKind::Group {
        // Allowed; groups may be locked.
    }
    let siblings = sort_siblings(doc, parent_id.as_ref());
    let position = if let Some(index) = opt_i64(params, "index")? {
        if index < 0 || index as usize > siblings.len() {
            return Err(field_error(
                "index",
                format!("index must be in 0..={}", siblings.len()),
            ));
        }
        index as usize
    } else if let Some(after_raw) = after_raw {
        let after_id = parse_layer_id(after_raw)?;
        let Some(anchor) = doc.sprite.layer(&after_id) else {
            return Err(CoreError::new(
                ErrorCode::LayerNotFound,
                format!("Anchor layer {after_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "layer".into()),
                ("id", after_id.as_str().into()),
            ])));
        };
        if anchor.parent_id != parent_id {
            return Err(field_error(
                "after_layer_id",
                "after_layer_id is not a sibling under the target parent",
            ));
        }
        siblings
            .iter()
            .position(|id| id == &after_id)
            .map(|pos| pos + 1)
            .unwrap_or(siblings.len())
    } else {
        siblings.len()
    };
    let new_id = env.ids.next_layer_id();
    // Validate clipping placement in the prospective sibling order.
    if clipping {
        if kind != LayerKind::Image {
            return Err(
                CoreError::new(ErrorCode::Conflict, "Only image layers can be clipping layers")
                    .with_details(JsonValue::object([("reason", "clipping_kind".into())])),
            );
        }
        let base_ok = position > 0
            && siblings
                .get(position - 1)
                .and_then(|id| doc.sprite.layer(id))
                .is_some_and(|base| {
                    !base.clipping && base.kind != LayerKind::Group && !base.flags.background
                });
        if !base_ok {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "clipping=true requires a lower non-clipping, non-group, non-background sibling",
            )
            .with_details(JsonValue::object([("reason", "clipping_invariant".into())])));
        }
    }
    let mut layer = Layer::new(new_id.clone(), kind, name, siblings.len() as u32);
    layer.parent_id = parent_id.clone();
    layer.flags = flags;
    layer.opacity = opacity;
    layer.blend_mode = blend_mode;
    layer.clipping = clipping;
    let flat_index = doc.sprite.layers.len();
    m.add_layer(layer, flat_index)?;
    if position != siblings.len() {
        m.move_layer(&new_id, parent_id.clone(), position as u32)?;
    }
    let mut data = JsonValue::object([
        ("layer_id", new_id.as_str().to_string().into()),
        ("order", position.into()),
        ("kind", kind.as_str().into()),
        ("no_change", false.into()),
    ]);
    if let Some(parent_id) = &parent_id {
        data.insert("parent_id", parent_id.as_str().to_string());
    }
    Ok(data)
}

pub(crate) fn op_delete_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    if layer.flags.background {
        return Err(CoreError::new(
            ErrorCode::BackgroundLayerProtected,
            "The background layer cannot be deleted",
        )
        .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])));
    }
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    if needs_confirmation(&env.policy, bool_or(params, "confirm", false)?) {
        return Err(confirmation_error("delete_layer"));
    }
    // Collect subtree.
    let mut subtree: Vec<LayerId> = vec![layer_id.clone()];
    let mut cursor = 0usize;
    while cursor < subtree.len() {
        let current = subtree[cursor].clone();
        for child in &doc.sprite.layers {
            if child.parent_id.as_ref() == Some(&current) && !subtree.contains(&child.id) {
                subtree.push(child.id.clone());
            }
        }
        cursor += 1;
    }
    if subtree.len() >= doc.sprite.layers.len() {
        return Err(CoreError::new(
            ErrorCode::LastLayer,
            "Cannot delete the last remaining layer",
        ));
    }
    let cels = doc
        .sprite
        .cels
        .iter()
        .filter(|cel| subtree.contains(&cel.layer_id))
        .count();
    let layers = subtree.len();
    m.remove_layer(&layer_id)?;
    Ok(JsonValue::object([
        (
            "removed",
            JsonValue::object([("layers", layers.into()), ("cels", cels.into())]),
        ),
        ("no_change", false.into()),
    ]))
}

pub(crate) fn op_rename_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    let name = req_str(params, "name")?;
    validate_layer_name(name, env.policy.limits.max_name_len, "name")?;
    let no_change = layer.name == name;
    if !no_change {
        m.rename_layer(&layer_id, name)?;
    }
    Ok(JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("name", name.to_string().into()),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_move_layer(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    if layer.flags.background {
        return Err(CoreError::new(
            ErrorCode::BackgroundLayerProtected,
            "The background layer cannot be moved",
        )
        .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])));
    }
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    let new_parent_id: Option<LayerId> = match opt_str(params, "parent_id")? {
        Some(raw) => {
            let id = parse_layer_id(raw)?;
            let Some(parent) = doc.sprite.layer(&id) else {
                return Err(
                    CoreError::new(ErrorCode::LayerNotFound, format!("Parent layer {id} not found"))
                        .with_details(JsonValue::object([
                            ("entity", "layer".into()),
                            ("id", id.as_str().into()),
                        ])),
                );
            };
            if parent.kind != LayerKind::Group {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Target parent {id} is not a group"),
                )
                .with_details(JsonValue::object([("reason", "parent_not_group".into())])));
            }
            Some(id)
        }
        None => None,
    };
    // Cycle check: new parent must not be the layer itself or its descendant.
    if let Some(parent_id) = &new_parent_id {
        let mut cursor = Some(parent_id.clone());
        let mut guard = 0usize;
        while let Some(current) = cursor {
            if current == layer_id {
                return Err(CoreError::new(
                    ErrorCode::GraphCycle,
                    "Cannot move a layer into itself or its descendant",
                )
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])));
            }
            guard += 1;
            if guard > doc.sprite.layers.len() + 1 {
                break;
            }
            cursor = doc.sprite.layer(&current).and_then(|l| l.parent_id.clone());
        }
    }
    let positional_count = usize::from(opt_i64(params, "index")?.is_some())
        + usize::from(opt_str(params, "after_layer_id")?.is_some())
        + usize::from(opt_str(params, "before_layer_id")?.is_some());
    if positional_count > 1 {
        return Err(field_error(
            "index",
            "Only one of index, after_layer_id or before_layer_id may be specified",
        ));
    }
    let siblings: Vec<LayerId> = sort_siblings(doc, new_parent_id.as_ref())
        .into_iter()
        .filter(|id| id != &layer_id)
        .collect();
    let position = if let Some(index) = opt_i64(params, "index")? {
        if index < 0 || index as usize > siblings.len() {
            return Err(field_error(
                "index",
                format!("index must be in 0..={}", siblings.len()),
            ));
        }
        index as usize
    } else if let Some(anchor_raw) = opt_str(params, "after_layer_id")? {
        let anchor = parse_layer_id(anchor_raw)?;
        if doc.sprite.layer(&anchor).is_none() {
            return Err(CoreError::new(
                ErrorCode::LayerNotFound,
                format!("Anchor layer {anchor} not found"),
            ));
        }
        let Some(pos) = siblings.iter().position(|id| id == &anchor) else {
            return Err(field_error(
                "after_layer_id",
                "Anchor layer is not a sibling under the target parent",
            ));
        };
        pos + 1
    } else if let Some(anchor_raw) = opt_str(params, "before_layer_id")? {
        let anchor = parse_layer_id(anchor_raw)?;
        if doc.sprite.layer(&anchor).is_none() {
            return Err(CoreError::new(
                ErrorCode::LayerNotFound,
                format!("Anchor layer {anchor} not found"),
            ));
        }
        let Some(pos) = siblings.iter().position(|id| id == &anchor) else {
            return Err(field_error(
                "before_layer_id",
                "Anchor layer is not a sibling under the target parent",
            ));
        };
        pos
    } else {
        siblings.len()
    };
    // The background layer (if any) must remain the bottom root layer.
    if new_parent_id.is_none() {
        let has_background = doc
            .sprite
            .layers
            .iter()
            .any(|l| l.parent_id.is_none() && l.flags.background);
        if has_background && position == 0 {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Cannot place a layer below the background layer",
            )
            .with_details(JsonValue::object([("reason", "below_background".into())])));
        }
    }
    // Simulate the resulting sibling order to validate clipping invariants.
    let mut final_siblings = siblings.clone();
    final_siblings.insert(position, layer_id.clone());
    validate_clipping_order(doc, &final_siblings, Some(&layer_id))?;
    let no_change = layer.parent_id == new_parent_id && layer.order == position as u32;
    if !no_change {
        m.move_layer(&layer_id, new_parent_id.clone(), position as u32)?;
    }
    let mut data = JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("order", position.into()),
        ("no_change", no_change.into()),
    ]);
    if let Some(parent) = &new_parent_id {
        data.insert("parent_id", parent.as_str().to_string());
    } else {
        data.insert("parent_id", JsonValue::Null);
    }
    Ok(data)
}

pub(crate) fn op_set_layer_visibility(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    let visible = match params.get("visible") {
        Some(JsonValue::Bool(value)) => *value,
        Some(_) => return Err(field_error("visible", "visible must be a boolean")),
        None => return Err(missing("visible")),
    };
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    let no_change = layer.flags.visible == visible;
    if !no_change {
        let mut flags = layer.flags;
        flags.visible = visible;
        m.set_layer_flags(&layer_id, flags)?;
    }
    Ok(JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("visible", visible.into()),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_layer_opacity(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    let opacity = int_to_u8(req_i64(params, "opacity")?, "opacity")?;
    if layer.flags.background && opacity != 255 {
        return Err(
            CoreError::new(ErrorCode::Conflict, "Background layer opacity must be 255").with_details(
                JsonValue::object([
                    ("reason", "background_layer".into()),
                    ("layer_id", layer_id.as_str().into()),
                ]),
            ),
        );
    }
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    let no_change = layer.opacity == opacity;
    if !no_change {
        m.set_layer_opacity(&layer_id, opacity)?;
    }
    Ok(JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("opacity", i64::from(opacity).into()),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_layer_blend_mode(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let _ = env;
    let doc = m.document();
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let layer = layer_from_id(doc, &layer_id)?;
    let blend_mode = BlendMode::parse(req_str(params, "blend_mode")?)?;
    if layer.flags.background && blend_mode != BlendMode::Normal {
        return Err(
            CoreError::new(ErrorCode::Conflict, "Background layer blend mode must be normal").with_details(
                JsonValue::object([
                    ("reason", "background_layer".into()),
                    ("layer_id", layer_id.as_str().into()),
                ]),
            ),
        );
    }
    if layer_is_locked(doc, &layer) {
        return Err(
            CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
        );
    }
    let no_change = layer.blend_mode == blend_mode;
    if !no_change {
        m.set_layer_blend_mode(&layer_id, blend_mode)?;
    }
    Ok(JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("blend_mode", blend_mode.as_str().into()),
        ("no_change", no_change.into()),
    ]))
}

pub(crate) fn op_set_layer_properties(
    env: &OpEnv,
    m: &mut DocumentMutator,
    params: &JsonValue,
) -> CoreResult<JsonValue> {
    let layer_id = parse_layer_id(req_str(params, "layer_id")?)?;
    let patch = crate::params::req_object(params, "patch")?;
    let Some(patch_obj) = patch.as_object() else {
        return Err(field_error("patch", "patch must be an object"));
    };
    if patch_obj.is_empty() {
        return Err(field_error("patch", "patch must contain at least one field"));
    }
    for key in patch_obj.keys() {
        if !matches!(
            key.as_str(),
            "locked" | "continuous" | "collapsed" | "clipping" | "user_data"
        ) {
            return Err(field_error("patch", format!("Unknown layer property: {key}")));
        }
    }
    let locked_patch = match patch.get("locked") {
        Some(JsonValue::Bool(b)) => Some(*b),
        Some(_) => return Err(field_error("patch.locked", "locked must be a boolean")),
        None => None,
    };
    let continuous_patch = match patch.get("continuous") {
        Some(JsonValue::Bool(b)) => Some(*b),
        Some(_) => return Err(field_error("patch.continuous", "continuous must be a boolean")),
        None => None,
    };
    let collapsed_patch = match patch.get("collapsed") {
        Some(JsonValue::Bool(b)) => Some(*b),
        Some(_) => return Err(field_error("patch.collapsed", "collapsed must be a boolean")),
        None => None,
    };
    let clipping_patch = match patch.get("clipping") {
        Some(JsonValue::Bool(b)) => Some(*b),
        Some(_) => return Err(field_error("patch.clipping", "clipping must be a boolean")),
        None => None,
    };
    let user_data_patch: Option<Option<JsonValue>> = match patch.get("user_data") {
        None => None,
        Some(JsonValue::Null) => Some(None),
        Some(value @ JsonValue::Object(_)) => {
            let len = value.to_json_string().len();
            if len > env.policy.limits.max_string_len as usize {
                return Err(CoreError::limit_exceeded(format!(
                    "user_data is too large ({len} bytes > {})",
                    env.policy.limits.max_string_len
                ))
                .with_details(JsonValue::object([
                    ("field", "patch.user_data".into()),
                    ("limit", u64::from(env.policy.limits.max_string_len).into()),
                    ("actual", (len as u64).into()),
                ])));
            }
            Some(Some(value.clone()))
        }
        Some(_) => {
            return Err(field_error(
                "patch.user_data",
                "user_data must be an object or null",
            ));
        }
    };
    let (layer, new_flags) = {
        let doc = m.document();
        let layer = layer_from_id(doc, &layer_id)?;
        if layer.flags.background {
            return Err(CoreError::new(
                ErrorCode::BackgroundLayerProtected,
                "Background layer properties cannot be modified",
            )
            .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])));
        }
        let unlocking_only = layer.flags.locked && patch_obj.len() == 1 && locked_patch == Some(false);
        if layer.flags.locked {
            if !unlocking_only {
                return Err(
                    CoreError::new(ErrorCode::LayerLocked, format!("Layer {layer_id} is locked"))
                        .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])),
                );
            }
            if !matches!(
                env.principal_kind,
                crate::types::PrincipalKind::Ui | crate::types::PrincipalKind::System
            ) {
                return Err(CoreError::new(
                    ErrorCode::PermissionDenied,
                    "Only UI/user principals may unlock layers",
                ));
            }
        } else if layer_is_locked(doc, &layer) {
            return Err(CoreError::new(
                ErrorCode::LayerLocked,
                format!("Layer {layer_id} is inside a locked group"),
            )
            .with_details(JsonValue::object([("layer_id", layer_id.as_str().into())])));
        }
        if let Some(clipping) = clipping_patch {
            if clipping != layer.clipping && clipping {
                if layer.kind == LayerKind::Group {
                    return Err(CoreError::new(
                        ErrorCode::Conflict,
                        "Group layers cannot be clipping layers",
                    )
                    .with_details(JsonValue::object([("reason", "clipping_kind".into())])));
                }
                if doc
                    .sprite
                    .cels
                    .iter()
                    .any(|cel| cel.layer_id == layer_id && cel.z_index != 0)
                {
                    return Err(CoreError::new(
                        ErrorCode::Conflict,
                        "Clipping layers require all cel z_index values to be 0",
                    )
                    .with_details(JsonValue::object([("reason", "clipping_zindex".into())])));
                }
                let siblings = sort_siblings(doc, layer.parent_id.as_ref());
                let base_ok = siblings
                    .iter()
                    .position(|id| id == &layer_id)
                    .and_then(|pos| pos.checked_sub(1))
                    .and_then(|prev| siblings.get(prev))
                    .and_then(|id| doc.sprite.layer(id))
                    .is_some_and(|base| {
                        !base.clipping && base.kind != LayerKind::Group && !base.flags.background
                    });
                if !base_ok {
                    return Err(CoreError::new(
                        ErrorCode::Conflict,
                        "clipping=true requires a lower non-clipping, non-group, non-background sibling",
                    )
                    .with_details(JsonValue::object([("reason", "clipping_invariant".into())])));
                }
            }
        }
        let mut new_flags = layer.flags;
        if let Some(value) = locked_patch {
            new_flags.locked = value;
        }
        if let Some(value) = continuous_patch {
            new_flags.continuous = value;
        }
        if let Some(value) = collapsed_patch {
            new_flags.collapsed = value;
        }
        (layer, new_flags)
    };
    let mut changed = JsonValue::empty_object();
    if new_flags != layer.flags {
        m.set_layer_flags(&layer_id, new_flags)?;
        if locked_patch.is_some() {
            changed.insert("locked", new_flags.locked);
        }
        if continuous_patch.is_some() {
            changed.insert("continuous", new_flags.continuous);
        }
        if collapsed_patch.is_some() {
            changed.insert("collapsed", new_flags.collapsed);
        }
    }
    if let Some(clipping) = clipping_patch {
        if clipping != layer.clipping {
            m.set_layer_clipping(&layer_id, clipping)?;
            changed.insert("clipping", clipping);
        }
    }
    if let Some(normalized) = user_data_patch {
        if normalized != layer.user_data {
            m.set_layer_user_data(&layer_id, normalized.clone())?;
            changed.insert("user_data", normalized.unwrap_or(JsonValue::Null));
        }
    }
    let no_change = changed.as_object().is_none_or(|obj| obj.is_empty());
    Ok(JsonValue::object([
        ("layer_id", layer_id.as_str().to_string().into()),
        ("properties", changed),
        ("no_change", no_change.into()),
    ]))
}
