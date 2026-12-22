//! Context snapshot facts capture (Phase A) and JSON/budget construction (Phase B).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pixora_core::history::{HistoryEntry, HistoryOrigin};
use pixora_core::model::Document;
use pixora_core::policy::Policy;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue};

use crate::app::{ordered_layers_bottom_up, PixoraApp};
use crate::context::{
    estimate_tokens, format_rgb_hex_opaque, format_rgba8_hex, parse_detail, parse_sections,
    parse_token_budget, CapturedDocument, ContextDetail, ContextSection, AI_CONTEXT_VERSION,
    TOKEN_ESTIMATOR_ID,
};
use crate::params::parse_frame_id;
use crate::types::CallOptions;

/// Captured lease facts (safe subset).
#[derive(Clone, Debug)]
pub struct LeaseCapture {
    pub holder_kind: String,
    pub label: String,
    pub expires_at_ms: u64,
    pub is_mine: bool,
    pub transaction_id: Option<String>,
}

/// Captured editing context facts.
#[derive(Clone, Debug)]
pub struct EditingContextCapture {
    pub context_id: String,
    pub foreground: JsonValue,
    pub background: JsonValue,
    pub active_layer_id: Option<String>,
    pub active_frame_id: Option<String>,
    pub active_frame_index: Option<u64>,
    pub active_tool: Option<ActiveToolCapture>,
}

/// Active API tool session facts.
#[derive(Clone, Debug)]
pub struct ActiveToolCapture {
    pub session_id: String,
    pub tool_id: String,
    pub transaction_id: Option<String>,
}

/// Captured saved/history state.
#[derive(Clone, Debug)]
pub struct HistoryStateCapture {
    pub current_entry_id: Option<String>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub redo_entry_id: Option<String>,
    pub undo_depth: usize,
    pub is_modified: bool,
    pub saved_entry_id: Option<String>,
    pub saved_lost: bool,
    pub history_truncated: bool,
}

/// Captured safe subset of a history entry.
#[derive(Clone, Debug)]
pub struct HistoryEntryCapture {
    pub entry_id: String,
    pub label: String,
    pub revision_after: u64,
    pub created_at_ms: u64,
    pub affects_content: bool,
    pub contains_pixel_changes: bool,
    pub change_count: usize,
    pub bounds: Option<JsonValue>,
    pub origin: JsonValue,
}

impl HistoryEntryCapture {
    pub(crate) fn from_entry(entry: &HistoryEntry) -> Self {
        Self {
            entry_id: entry.id.as_str().to_string(),
            label: entry.label.clone(),
            revision_after: entry.revision_after,
            created_at_ms: entry.created_at_ms,
            affects_content: entry.affects_content,
            contains_pixel_changes: entry.contains_pixel_changes,
            change_count: entry.changes.len(),
            bounds: entry.summary.bounds.map(|rect| {
                JsonValue::object([
                    ("x", rect.x.into()),
                    ("y", rect.y.into()),
                    ("width", rect.width.into()),
                    ("height", rect.height.into()),
                ])
            }),
            origin: safe_origin_json(&entry.origin),
        }
    }
}

pub(crate) fn safe_origin_json(origin: &HistoryOrigin) -> JsonValue {
    let mut obj = JsonValue::object([("kind", origin.kind.as_str().into())]);
    if let Some(agent) = &origin.agent {
        obj.insert("agent", agent.clone());
    }
    if let Some(task_id) = &origin.task_id {
        obj.insert("task_id", task_id.clone());
    }
    obj
}

/// Phase A captured context snapshot.
pub struct PreparedContext {
    pub document: CapturedDocument,
    pub sections: Option<Vec<ContextSection>>,
    pub detail: ContextDetail,
    pub token_budget: u32,
    pub context_seq: u64,
    pub event_seq: u64,
    pub generated_at_ms: u64,
    pub revision_window: Option<(u64, u64)>,
    pub created_at_ms: u64,
    pub modified_at_ms: u64,
    pub saved_revision: Option<u64>,
    pub lease: Option<LeaseCapture>,
    pub editing_context: EditingContextCapture,
    pub history_state: HistoryStateCapture,
    pub history_entries: Vec<HistoryEntryCapture>,
    pub policy: Arc<Policy>,
}

/// Phase A: validates parameters and captures an immutable context snapshot.
pub(crate) fn prepare_context(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<PreparedContext> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let sections = parse_sections(params)?;
    let detail = parse_detail(params)?;
    let token_budget = parse_token_budget(params, &app.policy)?;
    let requested_context = crate::context::resolve_context_id(app, params, options)?;
    let editing = app.context_for(&options.principal, &doc_id, requested_context.as_ref())?;
    let tx_id = app.combine_tx_id(params, options)?;
    let document = crate::context::capture_document(app, &doc_id, tx_id.as_ref(), &options.principal, false)?;

    let entry = app.doc(&doc_id)?;
    let doc = document.document();
    let active_frame_index = editing
        .active_frame_id
        .as_ref()
        .and_then(|frame_id| doc.sprite.frame_index(frame_id))
        .map(|idx| idx as u64);
    let active_tool = app
        .tool_sessions
        .iter()
        .rev()
        .find(|(_, s)| s.principal_id == options.principal.id && s.document_id == doc_id)
        .map(|(session_id, runtime)| ActiveToolCapture {
            session_id: session_id.as_str().to_string(),
            tool_id: runtime.tool_id.clone(),
            transaction_id: runtime.tx_id.as_ref().map(|id| id.as_str().to_string()),
        });
    let history_state = HistoryStateCapture {
        current_entry_id: entry
            .engine
            .history()
            .current_entry_id()
            .map(|id| id.as_str().to_string()),
        can_undo: entry.engine.can_undo(),
        can_redo: entry.engine.can_redo(),
        redo_entry_id: entry
            .engine
            .history()
            .redo_target()
            .map(|id| id.as_str().to_string()),
        undo_depth: entry.engine.history().current_depth(),
        is_modified: entry.engine.is_modified(),
        saved_entry_id: entry
            .engine
            .saved_state()
            .entry_id
            .as_ref()
            .map(|id| id.as_str().to_string()),
        saved_lost: entry.engine.saved_state().lost,
        history_truncated: entry.engine.stats().truncated,
    };
    // Walk the current history chain (newest -> oldest) up to the policy cap.
    let max_entries = app.policy.ai_context.max_history_entries as usize;
    let mut history_entries = Vec::new();
    let mut cursor = entry.engine.history().current_entry_id().cloned();
    let mut guard = 0usize;
    while let Some(entry_id) = cursor {
        guard += 1;
        if guard > entry.engine.history().len() + 1 || history_entries.len() >= max_entries {
            break;
        }
        let Some(hist_entry) = entry.engine.history().entry(&entry_id) else {
            break;
        };
        history_entries.push(HistoryEntryCapture::from_entry(hist_entry));
        cursor = hist_entry.parent_id.clone();
    }
    let lease = entry.active.as_ref().map(|active| {
        let is_mine = active.principal_id == options.principal.id;
        LeaseCapture {
            holder_kind: active.holder_kind.as_str().to_string(),
            label: active.label.clone(),
            expires_at_ms: active.expires_at_ms,
            is_mine,
            transaction_id: if is_mine {
                Some(active.id.as_str().to_string())
            } else {
                None
            },
        }
    });
    let editing_context = EditingContextCapture {
        context_id: editing.id.as_str().to_string(),
        foreground: crate::context::context_color_json(&editing.foreground),
        background: crate::context::context_color_json(&editing.background),
        active_layer_id: editing.active_layer_id.as_ref().map(|id| id.as_str().to_string()),
        active_frame_id: editing.active_frame_id.as_ref().map(|id| id.as_str().to_string()),
        active_frame_index,
        active_tool,
    };
    Ok(PreparedContext {
        document,
        sections,
        detail,
        token_budget,
        context_seq: app.context_seq(),
        event_seq: app.events.last_seq(),
        generated_at_ms: app.now_ms(),
        revision_window: entry.engine.retained_revision_range(),
        created_at_ms: entry.created_at_ms,
        modified_at_ms: entry.modified_at_ms,
        saved_revision: entry.saved_revision,
        lease,
        editing_context,
        history_state,
        history_entries,
        policy: Arc::clone(&app.policy),
    })
}

#[derive(Clone)]
struct SectionsState {
    included: BTreeSet<ContextSection>,
    analysis: bool,
    cels: bool,
    history_limit: usize,
    palette_limit: usize,
    frames_limit: usize,
    tags_limit: usize,
    layers_limit: usize,
    cels_limit: usize,
    reduced: BTreeSet<&'static str>,
}

struct BuiltData {
    data: JsonValue,
    omitted_sections: Vec<String>,
    reductions: Vec<JsonValue>,
}

fn rect_json(rect: pixora_core::geometry::Rect) -> JsonValue {
    JsonValue::object([
        ("x", rect.x.into()),
        ("y", rect.y.into()),
        ("width", rect.width.into()),
        ("height", rect.height.into()),
    ])
}

fn layer_depth_map(doc: &Document) -> BTreeMap<String, u64> {
    let mut depths = BTreeMap::new();
    let layers = &doc.sprite.layers;
    for layer in layers {
        let mut depth = 0u64;
        let mut parent = layer.parent_id.as_ref();
        let mut guard = 0usize;
        while let Some(parent_id) = parent {
            guard += 1;
            if guard > layers.len() + 1 {
                break;
            }
            depth += 1;
            parent = layers
                .iter()
                .find(|l| &l.id == parent_id)
                .and_then(|l| l.parent_id.as_ref());
        }
        depths.insert(layer.id.as_str().to_string(), depth);
    }
    depths
}

fn frame_tag_ids(doc: &Document, frame_index: usize) -> Vec<String> {
    doc.sprite
        .tags
        .iter()
        .filter(|tag| {
            let start = doc.sprite.frame_index(&tag.start_frame_id);
            let end = doc.sprite.frame_index(&tag.end_frame_id);
            matches!((start, end), (Some(s), Some(e)) if s <= frame_index && frame_index <= e)
        })
        .map(|tag| tag.id.as_str().to_string())
        .collect()
}

fn build_layer_json(
    doc: &Document,
    layer: &pixora_core::model::Layer,
    depth: u64,
    detail: ContextDetail,
) -> JsonValue {
    let mut obj = JsonValue::object([
        ("id", layer.id.as_str().to_string().into()),
        ("name", layer.name.clone().into()),
        ("kind", layer.kind.as_str().into()),
        (
            "parent_id",
            layer
                .parent_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("order", layer.order.into()),
        ("visible", layer.flags.visible.into()),
        ("locked", layer.flags.locked.into()),
    ]);
    if detail == ContextDetail::Summary {
        return obj;
    }
    obj.insert("depth", JsonValue::from(depth));
    obj.insert("background", JsonValue::from(layer.flags.background));
    obj.insert("continuous", JsonValue::from(layer.flags.continuous));
    obj.insert("opacity", JsonValue::from(i64::from(layer.opacity)));
    obj.insert("blend_mode", JsonValue::from(layer.blend_mode.as_str()));
    obj.insert("clipping", JsonValue::from(layer.clipping));
    obj.insert(
        "cel_count",
        JsonValue::from(
            doc.sprite
                .cels
                .iter()
                .filter(|cel| cel.layer_id == layer.id)
                .count(),
        ),
    );
    obj.insert(
        "has_children",
        JsonValue::Bool(
            doc.sprite
                .layers
                .iter()
                .any(|child| child.parent_id.as_ref() == Some(&layer.id)),
        ),
    );
    obj
}

fn build_frame_json(doc: &Document, index: usize, detail: ContextDetail) -> JsonValue {
    let frame = &doc.sprite.frames[index];
    let mut obj = JsonValue::object([
        ("frame_id", frame.id.as_str().to_string().into()),
        ("index", index.into()),
        ("duration_ms", i64::from(frame.duration_ms).into()),
    ]);
    if detail == ContextDetail::Summary {
        return obj;
    }
    let start_ms: u64 = doc
        .sprite
        .frames
        .iter()
        .take(index)
        .map(|f| u64::from(f.duration_ms))
        .sum();
    obj.insert("start_ms", JsonValue::from(start_ms));
    obj.insert(
        "tag_ids",
        JsonValue::array(frame_tag_ids(doc, index).into_iter().map(Into::into)),
    );
    obj.insert(
        "cel_count",
        JsonValue::from(
            doc.sprite
                .cels
                .iter()
                .filter(|cel| cel.frame_id == frame.id)
                .count(),
        ),
    );
    obj
}

fn tag_facts_json(doc: &Document, tag: &pixora_core::model::FrameTag, detail: ContextDetail) -> JsonValue {
    let start_index = doc.sprite.frame_index(&tag.start_frame_id);
    let end_index = doc.sprite.frame_index(&tag.end_frame_id);
    let indices = crate::mutations::animation::tag_frame_indices(doc, tag);
    let duration: u64 = indices
        .iter()
        .map(|idx| u64::from(doc.sprite.frames[*idx].duration_ms))
        .sum();
    if detail == ContextDetail::Summary {
        return JsonValue::object([
            ("tag_id", tag.id.as_str().to_string().into()),
            ("name", tag.name.clone().into()),
            ("start_index", start_index.map_or(JsonValue::Null, |i| i.into())),
            ("end_index", end_index.map_or(JsonValue::Null, |i| i.into())),
        ]);
    }
    JsonValue::object([
        ("tag_id", tag.id.as_str().to_string().into()),
        ("name", tag.name.clone().into()),
        ("start_index", start_index.map_or(JsonValue::Null, |i| i.into())),
        ("end_index", end_index.map_or(JsonValue::Null, |i| i.into())),
        ("frame_count", indices.len().into()),
        ("duration_ms", duration.into()),
        ("direction", tag.direction.as_str().into()),
        ("repeat", i64::from(tag.repeat).into()),
        ("color", format_rgb_hex_opaque(tag.color).into()),
    ])
}

fn build_palette_json(doc: &Document, active_frame: Option<&FrameId>, limit: usize) -> JsonValue {
    let active_palette = active_frame.and_then(|frame| doc.sprite.active_palette(frame));
    let active_id = active_palette.map(|p| &p.id);
    let palettes: Vec<JsonValue> = doc
        .sprite
        .palette_set
        .palettes
        .iter()
        .map(|palette| {
            let mut obj = JsonValue::object([
                ("palette_id", palette.id.as_str().to_string().into()),
                ("frame_id", palette.frame_id.as_str().to_string().into()),
                (
                    "frame_index",
                    doc.sprite
                        .frame_index(&palette.frame_id)
                        .map_or(JsonValue::Null, |i| i.into()),
                ),
                ("entry_count", palette.entries.len().into()),
                ("active", active_id.is_some_and(|id| id == &palette.id).into()),
            ]);
            if let Some(name) = &palette.name {
                obj.insert("name", name.clone());
            }
            if let Some(ti) = palette.transparent_index {
                obj.insert("transparent_index", i64::from(ti));
            }
            obj
        })
        .collect();
    let active = active_palette.map(|palette| {
        let shown = palette.entries.len().min(limit);
        let entries: Vec<JsonValue> = palette
            .entries
            .iter()
            .take(shown)
            .enumerate()
            .map(|(index, entry)| {
                let mut obj = JsonValue::object([
                    ("index", index.into()),
                    ("hex", format_rgba8_hex(entry.color).into()),
                ]);
                if let Some(name) = &entry.name {
                    obj.insert("name", name.clone());
                }
                obj
            })
            .collect();
        let mut obj = JsonValue::object([
            ("palette_id", palette.id.as_str().to_string().into()),
            ("frame_id", palette.frame_id.as_str().to_string().into()),
            (
                "frame_index",
                doc.sprite
                    .frame_index(&palette.frame_id)
                    .map_or(JsonValue::Null, |i| i.into()),
            ),
            ("entry_count", palette.entries.len().into()),
            ("entries", JsonValue::Array(entries)),
        ]);
        if let Some(ti) = palette.transparent_index {
            obj.insert("transparent_index", i64::from(ti));
        }
        obj
    });
    JsonValue::object([
        ("palettes", JsonValue::Array(palettes)),
        ("active", active.unwrap_or(JsonValue::Null)),
    ])
}

fn build_history_json(capture: &PreparedContext, limit: usize, detail: ContextDetail) -> JsonValue {
    let entries: Vec<JsonValue> = capture
        .history_entries
        .iter()
        .take(limit)
        .map(|entry| {
            let mut obj = JsonValue::object([
                ("entry_id", entry.entry_id.clone().into()),
                ("label", entry.label.clone().into()),
                ("revision_after", entry.revision_after.into()),
                ("origin", entry.origin.clone()),
            ]);
            if detail != ContextDetail::Summary {
                obj.insert("created_at_ms", JsonValue::from(entry.created_at_ms));
                obj.insert("affects_content", JsonValue::from(entry.affects_content));
                obj.insert(
                    "contains_pixel_changes",
                    JsonValue::from(entry.contains_pixel_changes),
                );
                obj.insert("change_count", JsonValue::from(entry.change_count));
                if let Some(bounds) = &entry.bounds {
                    obj.insert("bounds", bounds.clone());
                }
            }
            obj
        })
        .collect();
    let state = &capture.history_state;
    let mut history = JsonValue::object([
        (
            "current_entry_id",
            state.current_entry_id.clone().map_or(JsonValue::Null, Into::into),
        ),
        ("can_undo", state.can_undo.into()),
        ("can_redo", state.can_redo.into()),
        (
            "redo_entry_id",
            state.redo_entry_id.clone().map_or(JsonValue::Null, Into::into),
        ),
        ("undo_depth", state.undo_depth.into()),
        ("is_modified", state.is_modified.into()),
        (
            "saved_entry_id",
            state.saved_entry_id.clone().map_or(JsonValue::Null, Into::into),
        ),
        ("saved_lost", state.saved_lost.into()),
        ("history_truncated", state.history_truncated.into()),
        ("entries", JsonValue::Array(entries)),
    ]);
    if state.is_modified != capture.history_state.is_modified {
        history.insert("is_modified", JsonValue::from(state.is_modified));
    }
    history
}

fn build_analysis_json(doc: &Document, revision: u64, epoch: &str, state_hash: &str) -> JsonValue {
    let ordered = ordered_layers_bottom_up(doc);
    let empty_layers: Vec<String> = ordered
        .iter()
        .filter(|layer| {
            layer.kind != pixora_core::model::LayerKind::Group
                && !doc.sprite.cels.iter().any(|cel| cel.layer_id == layer.id)
        })
        .map(|layer| layer.id.as_str().to_string())
        .collect();
    let hidden = doc.sprite.layers.iter().filter(|l| !l.flags.visible).count();
    let locked = doc.sprite.layers.iter().filter(|l| l.flags.locked).count();
    let depths = layer_depth_map(doc);
    let max_depth = depths.values().copied().max().unwrap_or(0);
    let group_count = doc
        .sprite
        .layers
        .iter()
        .filter(|l| l.kind == pixora_core::model::LayerKind::Group)
        .count();
    let frames_with_cels = doc
        .sprite
        .frames
        .iter()
        .filter(|frame| doc.sprite.cels.iter().any(|cel| cel.frame_id == frame.id))
        .count();
    let durations: Vec<u64> = doc
        .sprite
        .frames
        .iter()
        .map(|f| u64::from(f.duration_ms))
        .collect();
    let min_ms = durations.iter().copied().min().unwrap_or(0);
    let max_ms = durations.iter().copied().max().unwrap_or(0);
    let total_ms: u64 = durations.iter().sum();
    let active_entries = doc
        .sprite
        .frames
        .first()
        .and_then(|frame| doc.sprite.active_palette(&frame.id))
        .map_or(0, |palette| palette.entries.len());
    let items = vec![
        JsonValue::object([
            ("rule", "empty_layers".into()),
            (
                "data",
                JsonValue::object([
                    ("count", empty_layers.len().into()),
                    (
                        "layer_ids",
                        JsonValue::array(empty_layers.into_iter().map(Into::into)),
                    ),
                ]),
            ),
        ]),
        JsonValue::object([
            ("rule", "hidden_locked_counts".into()),
            (
                "data",
                JsonValue::object([("hidden", hidden.into()), ("locked", locked.into())]),
            ),
        ]),
        JsonValue::object([
            ("rule", "layer_hierarchy".into()),
            (
                "data",
                JsonValue::object([
                    ("max_depth", max_depth.into()),
                    ("group_count", group_count.into()),
                ]),
            ),
        ]),
        JsonValue::object([
            ("rule", "cel_coverage".into()),
            (
                "data",
                JsonValue::object([
                    ("frames_with_cels", frames_with_cels.into()),
                    ("total_frames", doc.sprite.frames.len().into()),
                    ("cels", doc.sprite.cels.len().into()),
                ]),
            ),
        ]),
        JsonValue::object([
            ("rule", "frame_duration_stats".into()),
            (
                "data",
                JsonValue::object([
                    ("min_ms", min_ms.into()),
                    ("max_ms", max_ms.into()),
                    ("total_ms", total_ms.into()),
                ]),
            ),
        ]),
        JsonValue::object([
            ("rule", "palette_summary".into()),
            (
                "data",
                JsonValue::object([
                    ("palette_count", doc.sprite.palette_set.palettes.len().into()),
                    ("active_entry_count", active_entries.into()),
                ]),
            ),
        ]),
    ];
    JsonValue::object([
        ("kind", "derived".into()),
        ("advisory", true.into()),
        ("rule_version", "1".into()),
        ("basis_revision", revision.into()),
        ("basis_revision_epoch", epoch.into()),
        ("basis_state_hash", state_hash.into()),
        ("items", JsonValue::Array(items)),
    ])
}

fn build_data(capture: &PreparedContext, epoch: &str, state_hash: &str, state: &SectionsState) -> BuiltData {
    let document = &capture.document;
    let doc = document.document();
    let revision = document.revision();
    let mut data = JsonValue::object([
        ("context_version", AI_CONTEXT_VERSION.into()),
        ("warnings", JsonValue::Array(Vec::new())),
        (
            "document_id",
            capture.document.document_id.as_str().to_string().into(),
        ),
        ("revision", revision.into()),
        ("revision_epoch", epoch.into()),
        ("state_hash", state_hash.into()),
        ("context_seq", capture.context_seq.into()),
        ("staged", document.is_staged().into()),
        (
            "base_revision",
            document.base_revision().map_or(JsonValue::Null, |r| r.into()),
        ),
        ("generated_at_ms", capture.generated_at_ms.into()),
        ("event_seq", capture.event_seq.into()),
        (
            "revision_window",
            match capture.revision_window {
                Some((oldest, current)) => {
                    JsonValue::object([("oldest_retained", oldest.into()), ("current", current.into())])
                }
                None => {
                    JsonValue::object([("oldest_retained", JsonValue::Null), ("current", JsonValue::Null)])
                }
            },
        ),
    ]);
    let mut truncated = JsonValue::empty_object();
    let mut omitted = JsonValue::empty_object();
    let mut reductions = Vec::new();
    let mut omitted_sections = Vec::new();

    if state.included.contains(&ContextSection::Document) {
        let obj = JsonValue::object([
            ("title", doc.metadata.title.clone().unwrap_or_default().into()),
            ("width", i64::from(doc.sprite.canvas.width).into()),
            ("height", i64::from(doc.sprite.canvas.height).into()),
            (
                "pixel_ratio",
                JsonValue::object([
                    ("w", i64::from(doc.sprite.canvas.pixel_ratio.w).into()),
                    ("h", i64::from(doc.sprite.canvas.pixel_ratio.h).into()),
                ]),
            ),
            ("color_mode", doc.sprite.color_mode.as_str().into()),
            ("color_space", doc.sprite.color_space.as_str().into()),
            ("layer_count", doc.sprite.layers.len().into()),
            ("frame_count", doc.sprite.frames.len().into()),
            ("tag_count", doc.sprite.tags.len().into()),
            ("palette_count", doc.sprite.palette_set.palettes.len().into()),
            ("cel_count", doc.sprite.cels.len().into()),
            ("is_modified", capture.history_state.is_modified.into()),
            (
                "saved_revision",
                capture.saved_revision.map_or(JsonValue::Null, Into::into),
            ),
            ("created_at_ms", capture.created_at_ms.into()),
            ("modified_at_ms", capture.modified_at_ms.into()),
        ]);
        data.insert("document", obj);
    }
    if state.included.contains(&ContextSection::Animation) {
        let total_duration: u64 = doc.sprite.frames.iter().map(|f| u64::from(f.duration_ms)).sum();
        let frame_count = doc.sprite.frames.len();
        let fps_estimate = if total_duration > 0 {
            ((frame_count as f64) * 1000.0 / (total_duration as f64) * 100.0).round() / 100.0
        } else {
            0.0
        };
        data.insert(
            "animation",
            JsonValue::object([
                ("frame_count", frame_count.into()),
                ("total_duration_ms", total_duration.into()),
                ("fps_estimate", JsonValue::Float(fps_estimate)),
            ]),
        );
    }
    if state.included.contains(&ContextSection::Layers) {
        let depths = layer_depth_map(doc);
        let ordered = ordered_layers_bottom_up(doc);
        let total = ordered.len();
        let keep = total.min(state.layers_limit);
        let layers: Vec<JsonValue> = ordered
            .iter()
            .take(keep)
            .map(|layer| {
                let depth = depths.get(layer.id.as_str()).copied().unwrap_or(0);
                build_layer_json(doc, layer, depth, capture.detail)
            })
            .collect();
        if keep < total {
            truncated.insert("layers", JsonValue::from(true));
            omitted.insert("layers", JsonValue::from(total - keep));
            if state.reduced.contains("layers") {
                reductions.push(JsonValue::object([
                    ("section", "layers".into()),
                    ("reason", "budget".into()),
                    ("original", total.into()),
                    ("kept", keep.into()),
                ]));
            }
        }
        data.insert("layers", JsonValue::Array(layers));
    }
    if state.included.contains(&ContextSection::Frames) {
        let total = doc.sprite.frames.len();
        let keep = total.min(state.frames_limit);
        let frames: Vec<JsonValue> = (0..keep)
            .map(|index| build_frame_json(doc, index, capture.detail))
            .collect();
        if keep < total {
            truncated.insert("frames", JsonValue::from(true));
            omitted.insert("frames", JsonValue::from(total - keep));
            if state.reduced.contains("frames") {
                reductions.push(JsonValue::object([
                    ("section", "frames".into()),
                    ("reason", "budget".into()),
                    ("original", total.into()),
                    ("kept", keep.into()),
                ]));
            }
        }
        data.insert("frames", JsonValue::Array(frames));
    }
    if state.included.contains(&ContextSection::Tags) {
        let total = doc.sprite.tags.len();
        let keep = total.min(state.tags_limit);
        let tags: Vec<JsonValue> = doc
            .sprite
            .tags
            .iter()
            .take(keep)
            .map(|tag| tag_facts_json(doc, tag, capture.detail))
            .collect();
        if keep < total {
            truncated.insert("tags", JsonValue::from(true));
            omitted.insert("tags", JsonValue::from(total - keep));
            if state.reduced.contains("tags") {
                reductions.push(JsonValue::object([
                    ("section", "tags".into()),
                    ("reason", "budget".into()),
                    ("original", total.into()),
                    ("kept", keep.into()),
                ]));
            }
        }
        data.insert("tags", JsonValue::Array(tags));
    }
    if state.included.contains(&ContextSection::Palette) {
        let active_frame = capture
            .editing_context
            .active_frame_id
            .as_deref()
            .and_then(|raw| parse_frame_id(raw).ok())
            .filter(|id| doc.sprite.frame_index(id).is_some())
            .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()));
        let palette_limit = match capture.detail {
            ContextDetail::Summary => 0,
            ContextDetail::Standard => 32usize.min(state.palette_limit),
            ContextDetail::Full => state.palette_limit,
        };
        let palette = build_palette_json(doc, active_frame.as_ref(), palette_limit);
        let total_entries = active_frame
            .as_ref()
            .and_then(|frame| doc.sprite.active_palette(frame))
            .map_or(0, |p| p.entries.len());
        if palette_limit < total_entries && (palette_limit > 0 || state.reduced.contains("palette_entries")) {
            truncated.insert("palette_entries", JsonValue::from(true));
            omitted.insert("palette_entries", JsonValue::from(total_entries - palette_limit));
            if state.reduced.contains("palette_entries") {
                reductions.push(JsonValue::object([
                    ("section", "palette".into()),
                    ("field", "active.entries".into()),
                    ("reason", "budget".into()),
                    ("original", total_entries.into()),
                    ("kept", palette_limit.into()),
                ]));
            }
        }
        data.insert("palette", palette);
    }
    if state.included.contains(&ContextSection::Selection) {
        match doc.selection.bounds {
            Some(bounds) if !doc.selection.is_empty() => {
                data.insert("selection", JsonValue::object([("bounds", rect_json(bounds))]));
            }
            _ => {
                data.insert("selection", JsonValue::Null);
            }
        }
    }
    if state.included.contains(&ContextSection::History) {
        let total_available = capture.history_entries.len();
        let history_cap = match capture.detail {
            ContextDetail::Summary => 0,
            ContextDetail::Standard => 5usize.min(state.history_limit),
            ContextDetail::Full => state.history_limit,
        };
        let keep = total_available.min(history_cap);
        let history = build_history_json(capture, keep, capture.detail);
        if keep < total_available && (history_cap > 0 || state.reduced.contains("history")) {
            truncated.insert("history", JsonValue::from(true));
            omitted.insert("history", JsonValue::from(total_available - keep));
            if state.reduced.contains("history") {
                reductions.push(JsonValue::object([
                    ("section", "history".into()),
                    ("field", "entries".into()),
                    ("reason", "budget".into()),
                    ("original", total_available.into()),
                    ("kept", keep.into()),
                ]));
            }
        }
        data.insert("history", history);
    }
    if state.included.contains(&ContextSection::Lease) {
        if let Some(lease) = &capture.lease {
            let mut obj = JsonValue::object([
                ("holder_kind", lease.holder_kind.clone().into()),
                ("label", lease.label.clone().into()),
                ("expires_at_ms", lease.expires_at_ms.into()),
                ("is_mine", lease.is_mine.into()),
            ]);
            if let Some(tx_id) = &lease.transaction_id {
                obj.insert("transaction_id", tx_id.clone());
            }
            data.insert("lease", obj);
        } else {
            data.insert("lease", JsonValue::Null);
        }
        if let Some(staged) = &document.staged {
            data.insert(
                "staged_metadata",
                JsonValue::object([
                    (
                        "transaction_id",
                        staged.meta.transaction_id.as_str().to_string().into(),
                    ),
                    ("base_revision", staged.meta.base_revision.into()),
                    ("operation_count", i64::from(staged.meta.operation_count).into()),
                    ("staging_bytes", staged.meta.staging_bytes.into()),
                    ("has_changes", staged.meta.has_changes.into()),
                ]),
            );
        }
    }
    if state.included.contains(&ContextSection::EditingContext) {
        let ctx = &capture.editing_context;
        let mut obj = JsonValue::object([
            ("context_id", ctx.context_id.clone().into()),
            ("foreground", ctx.foreground.clone()),
            ("background", ctx.background.clone()),
        ]);
        if let Some(id) = &ctx.active_layer_id {
            obj.insert("active_layer_id", id.clone());
        }
        if let Some(id) = &ctx.active_frame_id {
            obj.insert("active_frame_id", id.clone());
        }
        if let Some(index) = ctx.active_frame_index {
            obj.insert("active_frame_index", JsonValue::from(index));
        }
        obj.insert(
            "active_tool",
            ctx.active_tool.as_ref().map_or(JsonValue::Null, |tool| {
                let mut t = JsonValue::object([
                    ("session_id", tool.session_id.clone().into()),
                    ("tool_id", tool.tool_id.clone().into()),
                ]);
                if let Some(tx_id) = &tool.transaction_id {
                    t.insert("transaction_id", tx_id.clone());
                }
                t
            }),
        );
        data.insert("editing_context", obj);
    }
    if state.included.contains(&ContextSection::Cels) && state.cels {
        let ordered = ordered_layers_bottom_up(doc);
        let layer_rank: BTreeMap<&str, usize> = ordered
            .iter()
            .enumerate()
            .map(|(index, layer)| (layer.id.as_str(), index))
            .collect();
        let mut cels: Vec<&pixora_core::model::Cel> = doc.sprite.cels.iter().collect();
        cels.sort_by(|a, b| {
            let fa = doc.sprite.frame_index(&a.frame_id).unwrap_or(usize::MAX);
            let fb = doc.sprite.frame_index(&b.frame_id).unwrap_or(usize::MAX);
            let la = layer_rank.get(a.layer_id.as_str()).copied().unwrap_or(usize::MAX);
            let lb = layer_rank.get(b.layer_id.as_str()).copied().unwrap_or(usize::MAX);
            (fa, la, a.layer_id.as_str(), a.frame_id.as_str()).cmp(&(
                fb,
                lb,
                b.layer_id.as_str(),
                b.frame_id.as_str(),
            ))
        });
        let total = cels.len();
        let keep = total.min(state.cels_limit);
        let items: Vec<JsonValue> = cels
            .iter()
            .take(keep)
            .map(|cel| {
                JsonValue::object([
                    ("layer_id", cel.layer_id.as_str().to_string().into()),
                    ("frame_id", cel.frame_id.as_str().to_string().into()),
                    ("content_id", cel.content_id.as_str().to_string().into()),
                    ("x", cel.x.into()),
                    ("y", cel.y.into()),
                    ("opacity", i64::from(cel.opacity).into()),
                    ("z_index", cel.z_index.into()),
                ])
            })
            .collect();
        if keep < total {
            truncated.insert("cels", JsonValue::from(true));
            omitted.insert("cels", JsonValue::from(total - keep));
            if state.reduced.contains("cels") {
                reductions.push(JsonValue::object([
                    ("section", "cels".into()),
                    ("reason", "budget".into()),
                    ("original", total.into()),
                    ("kept", keep.into()),
                ]));
            }
        }
        data.insert("cels", JsonValue::Array(items));
    } else if state.included.contains(&ContextSection::Cels) {
        omitted_sections.push("cels".to_string());
        if state.reduced.contains("cels") {
            let total = doc.sprite.cels.len();
            reductions.push(JsonValue::object([
                ("section", "cels".into()),
                ("reason", "budget".into()),
                ("original", total.into()),
                ("kept", 0.into()),
            ]));
        }
    }
    if state.included.contains(&ContextSection::Analysis) && state.analysis {
        data.insert("analysis", build_analysis_json(doc, revision, epoch, state_hash));
    } else if state.included.contains(&ContextSection::Analysis) && state.reduced.contains("analysis") {
        omitted_sections.push("analysis".to_string());
        reductions.push(JsonValue::object([
            ("section", "analysis".into()),
            ("reason", "budget".into()),
            ("original", 1.into()),
            ("kept", 0.into()),
        ]));
    }
    data.insert("truncated", truncated);
    data.insert("omitted", omitted);
    BuiltData {
        data,
        omitted_sections,
        reductions,
    }
}

/// Phase B: builds the context snapshot, applies token budget and returns data.
pub(crate) fn build_context(capture: &PreparedContext) -> CoreResult<JsonValue> {
    let state_hash = capture.document.state_hash();
    let epoch = capture.document.revision_epoch.as_str().to_string();
    let policy = &capture.policy.ai_context;
    let mut requested_sections = match &capture.sections {
        Some(sections) => sections.clone(),
        None => capture.detail.default_sections(),
    };
    requested_sections.sort();
    let included: BTreeSet<ContextSection> = requested_sections.iter().copied().collect();
    let history_limit = match capture.detail {
        ContextDetail::Summary => 0,
        ContextDetail::Standard => 5.min(policy.max_history_entries as usize),
        ContextDetail::Full => policy.max_history_entries as usize,
    };
    let palette_limit = match capture.detail {
        ContextDetail::Summary => 0,
        ContextDetail::Standard => 32.min(policy.max_palette_entries as usize),
        ContextDetail::Full => policy.max_palette_entries as usize,
    };
    let mut state = SectionsState {
        included: included.clone(),
        analysis: included.contains(&ContextSection::Analysis),
        cels: included.contains(&ContextSection::Cels),
        history_limit,
        palette_limit,
        frames_limit: usize::MAX,
        tags_limit: usize::MAX,
        layers_limit: usize::MAX,
        cels_limit: usize::MAX,
        reduced: BTreeSet::new(),
    };
    let requested_tokens = capture.token_budget;
    let mut built = build_data(capture, &epoch, &state_hash, &state);
    let mut estimated = estimate_tokens(&built.data);
    // Deterministic degradation order.
    while estimated > requested_tokens {
        let step: Option<(&'static str, usize, usize)> =
            if state.analysis && state.included.contains(&ContextSection::Analysis) {
                state.analysis = false;
                Some(("analysis", 1, 0))
            } else if state.cels && state.included.contains(&ContextSection::Cels) {
                let total = capture.document.document().sprite.cels.len();
                state.cels = false;
                state.cels_limit = 0;
                Some(("cels", total, 0))
            } else if state.included.contains(&ContextSection::History) && state.history_limit > 0 {
                let total = capture.history_entries.len();
                state.history_limit = 0;
                Some(("history", total, 0))
            } else if state.included.contains(&ContextSection::Palette) && state.palette_limit > 0 {
                let doc = capture.document.document();
                let total = doc
                    .sprite
                    .palette_set
                    .palettes
                    .first()
                    .map_or(0, |p| p.entries.len());
                state.palette_limit = 0;
                Some(("palette_entries", total, 0))
            } else if state.included.contains(&ContextSection::Frames) && state.frames_limit > 0 {
                let total = capture.document.document().sprite.frames.len();
                state.frames_limit = 0;
                Some(("frames", total, 0))
            } else if state.included.contains(&ContextSection::Tags) && state.tags_limit > 0 {
                let total = capture.document.document().sprite.tags.len();
                state.tags_limit = 0;
                Some(("tags", total, 0))
            } else if state.included.contains(&ContextSection::Layers) && state.layers_limit > 0 {
                let total = capture.document.document().sprite.layers.len();
                state.layers_limit = 0;
                Some(("layers", total, 0))
            } else {
                None
            };
        let Some((key, _, _)) = step else {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                "token_budget is too small for the minimum context skeleton",
            )
            .with_details(JsonValue::object([
                ("field", "token_budget".into()),
                ("minimum_required_tokens", estimated.into()),
                ("requested_tokens", requested_tokens.into()),
            ])));
        };
        state.reduced.insert(key);
        built = build_data(capture, &epoch, &state_hash, &state);
        estimated = estimate_tokens(&built.data);
    }
    // Remove sections fully omitted by budget.
    if !state.included.contains(&ContextSection::Analysis) || !state.analysis {
        if let Some(obj) = built.data.as_object_mut() {
            obj.remove("analysis");
        }
    }
    if let Some(obj) = built.data.as_object_mut() {
        obj.remove("budget");
    }
    // Recompute after removals to keep the estimate consistent with the payload.
    let estimated = estimate_tokens(&built.data);
    let mut reductions = built.reductions;
    if state.reduced.contains("analysis")
        && !reductions
            .iter()
            .any(|r| r.get("section").and_then(JsonValue::as_str) == Some("analysis"))
    {
        reductions.insert(
            0,
            JsonValue::object([
                ("section", "analysis".into()),
                ("reason", "budget".into()),
                ("original", 1.into()),
                ("kept", 0.into()),
            ]),
        );
    }
    // Sections actually present.
    let mut present_sections = Vec::new();
    for section in ContextSection::ALL {
        let key = section.as_str();
        if built.data.get(key).is_some() {
            present_sections.push(key.to_string());
        }
    }
    let mut omitted_sections = built.omitted_sections;
    for section in &requested_sections {
        let key = section.as_str();
        if !present_sections.iter().any(|s| s == key) && !omitted_sections.iter().any(|s| s == key) {
            omitted_sections.push(key.to_string());
        }
    }
    omitted_sections.sort();
    let detail = capture.detail.as_str();
    let sections_requested_json = capture.sections.as_ref().map_or(JsonValue::Null, |sections| {
        JsonValue::array(sections.iter().map(|s| JsonValue::String(s.as_str().to_string())))
    });
    let budget = JsonValue::object([
        ("requested_tokens", requested_tokens.into()),
        ("estimated_tokens", estimated.into()),
        ("estimator", TOKEN_ESTIMATOR_ID.into()),
        ("detail", detail.into()),
        ("sections_requested", sections_requested_json),
        (
            "sections_included",
            JsonValue::array(present_sections.into_iter().map(Into::into)),
        ),
        (
            "omitted_sections",
            JsonValue::array(omitted_sections.into_iter().map(Into::into)),
        ),
        ("reductions", JsonValue::Array(reductions)),
        ("truncated", (!state.reduced.is_empty()).into()),
    ]);
    if let Some(obj) = built.data.as_object_mut() {
        obj.insert("budget".to_string(), budget);
    }
    if estimated > requested_tokens {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            "token_budget is too small for the minimum context skeleton",
        )
        .with_details(JsonValue::object([
            ("field", "token_budget".into()),
            ("minimum_required_tokens", estimated.into()),
            ("requested_tokens", requested_tokens.into()),
        ])));
    }
    Ok(built.data)
}
