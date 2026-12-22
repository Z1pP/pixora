//! Structural context delta (`get_document_changes`) with revision/epoch checks.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pixora_core::document::DocumentSnapshot;
use pixora_core::model::{Cel, Document, FrameTag, Layer, Palette, Selection};
use pixora_core::policy::Policy;
use pixora_core::util::{CoreError, CoreResult, ErrorCode, HistoryEpochId, JsonValue};

use crate::app::PixoraApp;
use crate::context::facts::safe_origin_json;
use crate::context::{
    format_rgb_hex_opaque, format_rgba8_hex, revision_conflict_error, CapturedDocument, ContextSection,
    AI_CONTEXT_VERSION,
};
use crate::params::{bool_or, field_error, missing, opt_i64, req_str};
use crate::types::CallOptions;

/// Captured safe subset of a history entry for delta responses.
#[derive(Clone, Debug)]
pub struct DeltaHistoryEntry {
    pub entry_id: String,
    pub label: String,
    pub revision_after: u64,
    pub origin: JsonValue,
}

/// Phase A captured delta request.
pub struct PreparedChanges {
    pub document: CapturedDocument,
    pub current_epoch: HistoryEpochId,
    pub since_revision: u64,
    pub since_epoch: HistoryEpochId,
    pub since_state_hash: String,
    pub since_snapshot: Option<Arc<DocumentSnapshot>>,
    pub oldest_available_revision: Option<u64>,
    pub history_entries: Vec<DeltaHistoryEntry>,
    pub max_changes: u32,
    pub event_seq: u64,
    pub policy: Arc<Policy>,
}

fn parse_epoch(raw: &str, field: &str) -> CoreResult<HistoryEpochId> {
    HistoryEpochId::parse(raw).map_err(|e| field_error(field, format!("Invalid revision_epoch: {e}")))
}

fn parse_state_hash(raw: &str) -> CoreResult<String> {
    let valid = raw.len() == 16
        && raw
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    if !valid {
        return Err(field_error(
            "since_state_hash",
            "since_state_hash must be 16 lowercase hex characters",
        ));
    }
    Ok(raw.to_string())
}

/// Phase A: validates delta parameters and captures target/source snapshots.
pub(crate) fn prepare_changes(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<PreparedChanges> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let since_raw = opt_i64(params, "since_revision")?.ok_or_else(|| missing("since_revision"))?;
    if since_raw < 0 {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "since_revision must be a non-negative integer",
        )
        .with_details(JsonValue::object([
            ("field", "since_revision".into()),
            ("value", since_raw.into()),
        ])));
    }
    let since_revision = since_raw as u64;
    let since_epoch = parse_epoch(req_str(params, "revision_epoch")?, "revision_epoch")?;
    let since_state_hash = parse_state_hash(req_str(params, "since_state_hash")?)?;
    let include_history = bool_or(params, "include_history", true)?;
    let policy = Arc::clone(&app.policy);
    let max_changes = match opt_i64(params, "max_changes")? {
        None => policy.ai_context.default_delta_max_changes,
        Some(v) if v >= 1 && v <= i64::from(policy.ai_context.max_delta_max_changes) => v as u32,
        Some(v) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!(
                    "max_changes must be in 1..={}, got {v}",
                    policy.ai_context.max_delta_max_changes
                ),
            )
            .with_details(JsonValue::object([
                ("field", "max_changes".into()),
                ("value", v.into()),
                ("max", i64::from(policy.ai_context.max_delta_max_changes).into()),
            ])));
        }
    };
    let tx_id = app.combine_tx_id(params, options)?;
    let document = crate::context::capture_document(app, &doc_id, tx_id.as_ref(), &options.principal, false)?;
    let entry = app.doc(&doc_id)?;
    let current_epoch = entry.engine.revision_epoch().clone();
    let since_snapshot = entry.engine.snapshot_at_revision(since_revision);
    let oldest_available_revision = entry.engine.retained_revision_range().map(|range| range.0);
    let target_revision = document.revision();
    let mut history_entries = Vec::new();
    if include_history {
        for hist_entry in entry.engine.history().entries().values() {
            if hist_entry.revision_after > since_revision && hist_entry.revision_after <= target_revision {
                history_entries.push(DeltaHistoryEntry {
                    entry_id: hist_entry.id.as_str().to_string(),
                    label: hist_entry.label.clone(),
                    revision_after: hist_entry.revision_after,
                    origin: safe_origin_json(&hist_entry.origin),
                });
            }
        }
        history_entries.sort_by(|a, b| {
            b.revision_after
                .cmp(&a.revision_after)
                .then_with(|| a.entry_id.cmp(&b.entry_id))
        });
    }
    let event_seq = app.events.last_seq();
    Ok(PreparedChanges {
        document,
        current_epoch,
        since_revision,
        since_epoch,
        since_state_hash,
        since_snapshot,
        oldest_available_revision,
        history_entries,
        max_changes,
        event_seq,
        policy,
    })
}

fn field_change(from: JsonValue, to: JsonValue) -> JsonValue {
    JsonValue::object([("from", from), ("to", to)])
}

fn rect_json(rect: pixora_core::geometry::Rect) -> JsonValue {
    JsonValue::object([
        ("x", rect.x.into()),
        ("y", rect.y.into()),
        ("width", rect.width.into()),
        ("height", rect.height.into()),
    ])
}

fn bounds_json(selection: &Selection) -> JsonValue {
    selection.bounds.map_or(JsonValue::Null, rect_json)
}

fn all_section_names() -> JsonValue {
    JsonValue::array(
        ContextSection::ALL
            .iter()
            .map(|s| JsonValue::String(s.as_str().to_string())),
    )
}

fn zero_counts() -> JsonValue {
    let zero = || JsonValue::object([("added", 0.into()), ("removed", 0.into()), ("modified", 0.into())]);
    JsonValue::object([
        ("layers", zero()),
        ("frames", zero()),
        ("tags", zero()),
        ("palettes", zero()),
        ("cels", zero()),
        ("history_entries", 0.into()),
    ])
}

fn zero_truncated() -> JsonValue {
    JsonValue::object([
        ("layers", false.into()),
        ("frames", false.into()),
        ("tags", false.into()),
        ("palettes", false.into()),
        ("cels", false.into()),
        ("history_entries", false.into()),
    ])
}

fn zero_omitted() -> JsonValue {
    let zero = || JsonValue::object([("added", 0.into()), ("removed", 0.into()), ("modified", 0.into())]);
    JsonValue::object([
        ("layers", zero()),
        ("frames", zero()),
        ("tags", zero()),
        ("palettes", zero()),
        ("cels", zero()),
        ("history_entries", 0.into()),
    ])
}

#[derive(Default)]
struct Tri {
    added: Vec<(String, JsonValue)>,
    removed: Vec<(String, JsonValue)>,
    modified: Vec<(String, JsonValue)>,
}

impl Tri {
    fn sort(&mut self) {
        self.added.sort_by(|a, b| a.0.cmp(&b.0));
        self.removed.sort_by(|a, b| a.0.cmp(&b.0));
        self.modified.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn total(&self) -> usize {
        self.added.len() + self.removed.len() + self.modified.len()
    }

    fn empty_json() -> JsonValue {
        JsonValue::object([
            ("added", JsonValue::Array(Vec::new())),
            ("removed", JsonValue::Array(Vec::new())),
            ("modified", JsonValue::Array(Vec::new())),
        ])
    }
}

fn layer_summary(layer: &Layer) -> JsonValue {
    JsonValue::object([
        ("layer_id", layer.id.as_str().to_string().into()),
        ("name", layer.name.clone().into()),
        ("kind", layer.kind.as_str().into()),
    ])
}

fn layer_fields(a: &Layer, b: &Layer) -> JsonValue {
    let mut fields = JsonValue::empty_object();
    if a.name != b.name {
        fields.insert("name", field_change(a.name.clone().into(), b.name.clone().into()));
    }
    if a.parent_id != b.parent_id {
        fields.insert(
            "parent_id",
            field_change(
                a.parent_id
                    .as_ref()
                    .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
                b.parent_id
                    .as_ref()
                    .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
            ),
        );
    }
    if a.order != b.order {
        fields.insert("order", field_change(a.order.into(), b.order.into()));
    }
    if a.flags.visible != b.flags.visible {
        fields.insert(
            "visible",
            field_change(a.flags.visible.into(), b.flags.visible.into()),
        );
    }
    if a.flags.locked != b.flags.locked {
        fields.insert(
            "locked",
            field_change(a.flags.locked.into(), b.flags.locked.into()),
        );
    }
    if a.flags.background != b.flags.background {
        fields.insert(
            "background",
            field_change(a.flags.background.into(), b.flags.background.into()),
        );
    }
    if a.flags.continuous != b.flags.continuous {
        fields.insert(
            "continuous",
            field_change(a.flags.continuous.into(), b.flags.continuous.into()),
        );
    }
    if a.flags.collapsed != b.flags.collapsed {
        fields.insert(
            "collapsed",
            field_change(a.flags.collapsed.into(), b.flags.collapsed.into()),
        );
    }
    if a.opacity != b.opacity {
        fields.insert(
            "opacity",
            field_change(i64::from(a.opacity).into(), i64::from(b.opacity).into()),
        );
    }
    if a.blend_mode != b.blend_mode {
        fields.insert(
            "blend_mode",
            field_change(a.blend_mode.as_str().into(), b.blend_mode.as_str().into()),
        );
    }
    if a.clipping != b.clipping {
        fields.insert("clipping", field_change(a.clipping.into(), b.clipping.into()));
    }
    fields
}

fn diff_layers(a: &Document, b: &Document) -> Tri {
    let mut tri = Tri::default();
    let a_map: BTreeMap<&str, &Layer> = a.sprite.layers.iter().map(|l| (l.id.as_str(), l)).collect();
    let b_map: BTreeMap<&str, &Layer> = b.sprite.layers.iter().map(|l| (l.id.as_str(), l)).collect();
    for (id, layer) in &b_map {
        match a_map.get(id) {
            None => tri.added.push(((*id).to_string(), layer_summary(layer))),
            Some(old) => {
                let fields = layer_fields(old, layer);
                if fields.as_object().is_some_and(|o| !o.is_empty()) {
                    tri.modified.push((
                        (*id).to_string(),
                        JsonValue::object([("layer_id", id.to_string().into()), ("fields", fields)]),
                    ));
                }
            }
        }
    }
    for (id, layer) in &a_map {
        if !b_map.contains_key(id) {
            tri.removed.push(((*id).to_string(), layer_summary(layer)));
        }
    }
    tri.sort();
    tri
}

fn diff_frames(a: &Document, b: &Document) -> Tri {
    let mut tri = Tri::default();
    let a_pos: BTreeMap<&str, usize> = a
        .sprite
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let b_pos: BTreeMap<&str, usize> = b
        .sprite
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    for frame in &b.sprite.frames {
        let id = frame.id.as_str();
        match a_pos.get(id) {
            None => tri.added.push((
                id.to_string(),
                JsonValue::object([
                    ("frame_id", id.into()),
                    ("index", b_pos[id].into()),
                    ("duration_ms", i64::from(frame.duration_ms).into()),
                ]),
            )),
            Some(old_index) => {
                let mut fields = JsonValue::empty_object();
                let old_duration = a.sprite.frames[*old_index].duration_ms;
                if old_duration != frame.duration_ms {
                    fields.insert(
                        "duration_ms",
                        field_change(
                            i64::from(old_duration).into(),
                            i64::from(frame.duration_ms).into(),
                        ),
                    );
                }
                if *old_index != b_pos[id] {
                    fields.insert("index", field_change((*old_index).into(), b_pos[id].into()));
                }
                if fields.as_object().is_some_and(|o| !o.is_empty()) {
                    tri.modified.push((
                        id.to_string(),
                        JsonValue::object([("frame_id", id.into()), ("fields", fields)]),
                    ));
                }
            }
        }
    }
    for (idx, frame) in a.sprite.frames.iter().enumerate() {
        if !b_pos.contains_key(frame.id.as_str()) {
            tri.removed.push((
                frame.id.as_str().to_string(),
                JsonValue::object([
                    ("frame_id", frame.id.as_str().into()),
                    ("index", idx.into()),
                    ("duration_ms", i64::from(frame.duration_ms).into()),
                ]),
            ));
        }
    }
    tri.sort();
    tri
}

fn tag_summary(tag: &FrameTag) -> JsonValue {
    JsonValue::object([
        ("tag_id", tag.id.as_str().to_string().into()),
        ("name", tag.name.clone().into()),
        ("start_frame_id", tag.start_frame_id.as_str().to_string().into()),
        ("end_frame_id", tag.end_frame_id.as_str().to_string().into()),
        ("direction", tag.direction.as_str().into()),
        ("repeat", i64::from(tag.repeat).into()),
        ("color", format_rgb_hex_opaque(tag.color).into()),
    ])
}

fn tag_fields(a: &FrameTag, b: &FrameTag) -> JsonValue {
    let mut fields = JsonValue::empty_object();
    if a.name != b.name {
        fields.insert("name", field_change(a.name.clone().into(), b.name.clone().into()));
    }
    if a.start_frame_id != b.start_frame_id {
        fields.insert(
            "start_frame_id",
            field_change(
                a.start_frame_id.as_str().to_string().into(),
                b.start_frame_id.as_str().to_string().into(),
            ),
        );
    }
    if a.end_frame_id != b.end_frame_id {
        fields.insert(
            "end_frame_id",
            field_change(
                a.end_frame_id.as_str().to_string().into(),
                b.end_frame_id.as_str().to_string().into(),
            ),
        );
    }
    if a.direction != b.direction {
        fields.insert(
            "direction",
            field_change(a.direction.as_str().into(), b.direction.as_str().into()),
        );
    }
    if a.repeat != b.repeat {
        fields.insert(
            "repeat",
            field_change(i64::from(a.repeat).into(), i64::from(b.repeat).into()),
        );
    }
    if a.color != b.color {
        fields.insert(
            "color",
            field_change(
                format_rgb_hex_opaque(a.color).into(),
                format_rgb_hex_opaque(b.color).into(),
            ),
        );
    }
    fields
}

fn diff_tags(a: &Document, b: &Document) -> Tri {
    let mut tri = Tri::default();
    let a_map: BTreeMap<&str, &FrameTag> = a.sprite.tags.iter().map(|t| (t.id.as_str(), t)).collect();
    let b_map: BTreeMap<&str, &FrameTag> = b.sprite.tags.iter().map(|t| (t.id.as_str(), t)).collect();
    for (id, tag) in &b_map {
        match a_map.get(id) {
            None => tri.added.push(((*id).to_string(), tag_summary(tag))),
            Some(old) => {
                let fields = tag_fields(old, tag);
                if fields.as_object().is_some_and(|o| !o.is_empty()) {
                    tri.modified.push((
                        (*id).to_string(),
                        JsonValue::object([("tag_id", (*id).to_string().into()), ("fields", fields)]),
                    ));
                }
            }
        }
    }
    for (id, tag) in &a_map {
        if !b_map.contains_key(id) {
            tri.removed.push(((*id).to_string(), tag_summary(tag)));
        }
    }
    tri.sort();
    tri
}

fn palette_summary(palette: &Palette) -> JsonValue {
    let mut obj = JsonValue::object([
        ("palette_id", palette.id.as_str().to_string().into()),
        ("frame_id", palette.frame_id.as_str().to_string().into()),
        ("entry_count", palette.entries.len().into()),
    ]);
    if let Some(name) = &palette.name {
        obj.insert("name", name.clone());
    }
    obj
}

fn diff_palettes(a: &Document, b: &Document, max_entry_changes: usize) -> (Tri, Option<JsonValue>) {
    let mut tri = Tri::default();
    let a_map: BTreeMap<&str, &Palette> = a
        .sprite
        .palette_set
        .palettes
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    let b_map: BTreeMap<&str, &Palette> = b
        .sprite
        .palette_set
        .palettes
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect();
    for (id, palette) in &b_map {
        match a_map.get(id) {
            None => tri.added.push(((*id).to_string(), palette_summary(palette))),
            Some(old) => {
                let mut fields = JsonValue::empty_object();
                if old.name != palette.name {
                    fields.insert(
                        "name",
                        field_change(
                            old.name.clone().map_or(JsonValue::Null, Into::into),
                            palette.name.clone().map_or(JsonValue::Null, Into::into),
                        ),
                    );
                }
                if old.frame_id != palette.frame_id {
                    fields.insert(
                        "frame_id",
                        field_change(
                            old.frame_id.as_str().to_string().into(),
                            palette.frame_id.as_str().to_string().into(),
                        ),
                    );
                }
                if old.transparent_index != palette.transparent_index {
                    fields.insert(
                        "transparent_index",
                        field_change(
                            old.transparent_index
                                .map_or(JsonValue::Null, |v| i64::from(v).into()),
                            palette
                                .transparent_index
                                .map_or(JsonValue::Null, |v| i64::from(v).into()),
                        ),
                    );
                }
                let max_len = old.entries.len().max(palette.entries.len());
                let mut entry_changes = Vec::new();
                for index in 0..max_len {
                    let old_entry = old.entries.get(index);
                    let new_entry = palette.entries.get(index);
                    let changed = match (old_entry, new_entry) {
                        (None, None) => false,
                        (Some(o), Some(n)) => o.color != n.color || o.name != n.name,
                        _ => true,
                    };
                    if changed {
                        entry_changes.push(JsonValue::object([
                            ("index", index.into()),
                            (
                                "from",
                                old_entry.map_or(JsonValue::Null, |e| format_rgba8_hex(e.color).into()),
                            ),
                            (
                                "to",
                                new_entry.map_or(JsonValue::Null, |e| format_rgba8_hex(e.color).into()),
                            ),
                        ]));
                    }
                }
                let entries_changed_total = entry_changes.len();
                if !fields.as_object().is_some_and(|o| o.is_empty()) || entries_changed_total > 0 {
                    let truncated_entries = entries_changed_total > max_entry_changes;
                    if truncated_entries {
                        entry_changes.truncate(max_entry_changes);
                    }
                    let obj = JsonValue::object([
                        ("palette_id", (*id).to_string().into()),
                        ("fields", fields),
                        ("entries_changed", JsonValue::Array(entry_changes)),
                        ("entries_changed_total", entries_changed_total.into()),
                        ("entries_truncated", truncated_entries.into()),
                    ]);
                    tri.modified.push(((*id).to_string(), obj));
                }
            }
        }
    }
    for (id, palette) in &a_map {
        if !b_map.contains_key(id) {
            tri.removed.push(((*id).to_string(), palette_summary(palette)));
        }
    }
    tri.sort();
    let active_change = if a.sprite.palette_set.active_palette_id != b.sprite.palette_set.active_palette_id {
        Some(field_change(
            a.sprite
                .palette_set
                .active_palette_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
            b.sprite
                .palette_set
                .active_palette_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ))
    } else {
        None
    };
    (tri, active_change)
}

fn cel_key(cel: &Cel) -> String {
    format!("{}:{}", cel.layer_id.as_str(), cel.frame_id.as_str())
}

fn cel_summary(cel: &Cel) -> JsonValue {
    JsonValue::object([
        ("layer_id", cel.layer_id.as_str().to_string().into()),
        ("frame_id", cel.frame_id.as_str().to_string().into()),
        ("x", cel.x.into()),
        ("y", cel.y.into()),
        ("opacity", i64::from(cel.opacity).into()),
        ("z_index", cel.z_index.into()),
    ])
}

fn diff_cels(a: &Document, b: &Document) -> (Tri, JsonValue) {
    let mut tri = Tri::default();
    let a_map: BTreeMap<String, &Cel> = a.sprite.cels.iter().map(|c| (cel_key(c), c)).collect();
    let b_map: BTreeMap<String, &Cel> = b.sprite.cels.iter().map(|c| (cel_key(c), c)).collect();
    let mut affected_layers: BTreeSet<String> = BTreeSet::new();
    let mut affected_frames: BTreeSet<String> = BTreeSet::new();
    for (key, cel) in &b_map {
        match a_map.get(key) {
            None => {
                tri.added.push((key.clone(), cel_summary(cel)));
                affected_layers.insert(cel.layer_id.as_str().to_string());
                affected_frames.insert(cel.frame_id.as_str().to_string());
            }
            Some(old) => {
                let content_changed = old.content_id != cel.content_id;
                let placement_changed = old.x != cel.x
                    || old.y != cel.y
                    || old.opacity != cel.opacity
                    || old.z_index != cel.z_index;
                if content_changed || placement_changed {
                    tri.modified.push((
                        key.clone(),
                        JsonValue::object([
                            ("layer_id", cel.layer_id.as_str().to_string().into()),
                            ("frame_id", cel.frame_id.as_str().to_string().into()),
                            ("content_changed", content_changed.into()),
                            ("placement_changed", placement_changed.into()),
                        ]),
                    ));
                    affected_layers.insert(cel.layer_id.as_str().to_string());
                    affected_frames.insert(cel.frame_id.as_str().to_string());
                }
            }
        }
    }
    for (key, cel) in &a_map {
        if !b_map.contains_key(key) {
            tri.removed.push((key.clone(), cel_summary(cel)));
            affected_layers.insert(cel.layer_id.as_str().to_string());
            affected_frames.insert(cel.frame_id.as_str().to_string());
        }
    }
    tri.sort();
    let pixel_changes = JsonValue::object([
        (
            "changed",
            JsonValue::Bool(!affected_layers.is_empty() || !affected_frames.is_empty() || tri.total() > 0),
        ),
        (
            "layer_ids",
            JsonValue::array(affected_layers.into_iter().map(Into::into)),
        ),
        (
            "frame_ids",
            JsonValue::array(affected_frames.into_iter().map(Into::into)),
        ),
    ]);
    (tri, pixel_changes)
}

fn diff_document_fields(a: &Document, b: &Document) -> JsonValue {
    let mut fields = JsonValue::empty_object();
    if a.metadata.title != b.metadata.title {
        fields.insert(
            "title",
            field_change(
                a.metadata.title.clone().map_or(JsonValue::Null, Into::into),
                b.metadata.title.clone().map_or(JsonValue::Null, Into::into),
            ),
        );
    }
    if a.settings.snap_to_grid != b.settings.snap_to_grid {
        fields.insert(
            "snap_to_grid",
            field_change(a.settings.snap_to_grid.into(), b.settings.snap_to_grid.into()),
        );
    }
    if a.settings.background_preference != b.settings.background_preference {
        fields.insert(
            "background_preference",
            field_change(
                a.settings.background_preference.to_wire_string().into(),
                b.settings.background_preference.to_wire_string().into(),
            ),
        );
    }
    fields
}

fn diff_canvas(a: &Document, b: &Document) -> JsonValue {
    let mut obj = JsonValue::object([("changed", false.into())]);
    if a.sprite.canvas.width != b.sprite.canvas.width {
        obj.insert(
            "width",
            field_change(
                i64::from(a.sprite.canvas.width).into(),
                i64::from(b.sprite.canvas.width).into(),
            ),
        );
        obj.insert("changed", JsonValue::from(true));
    }
    if a.sprite.canvas.height != b.sprite.canvas.height {
        obj.insert(
            "height",
            field_change(
                i64::from(a.sprite.canvas.height).into(),
                i64::from(b.sprite.canvas.height).into(),
            ),
        );
        obj.insert("changed", JsonValue::from(true));
    }
    if a.sprite.canvas.pixel_ratio != b.sprite.canvas.pixel_ratio {
        let ratio = |r: pixora_core::model::PixelRatio| {
            JsonValue::object([("w", i64::from(r.w).into()), ("h", i64::from(r.h).into())])
        };
        obj.insert(
            "pixel_ratio",
            field_change(
                ratio(a.sprite.canvas.pixel_ratio),
                ratio(b.sprite.canvas.pixel_ratio),
            ),
        );
        obj.insert("changed", JsonValue::from(true));
    }
    obj
}

fn selection_changed(a: &Selection, b: &Selection) -> bool {
    a.mask != b.mask || a.bounds != b.bounds
}

fn tri_to_json(tri: &mut Tri, remaining: &mut usize) -> (JsonValue, [usize; 3], [usize; 3]) {
    let totals = [tri.added.len(), tri.removed.len(), tri.modified.len()];
    let mut kept = [0usize; 3];
    for (idx, list) in [&mut tri.added, &mut tri.removed, &mut tri.modified]
        .into_iter()
        .enumerate()
    {
        let take = list.len().min(*remaining);
        *remaining -= take;
        list.truncate(take);
        kept[idx] = take;
    }
    let omitted = [totals[0] - kept[0], totals[1] - kept[1], totals[2] - kept[2]];
    let json = JsonValue::object([
        (
            "added",
            JsonValue::array(tri.added.iter().map(|(_, v)| v.clone())),
        ),
        (
            "removed",
            JsonValue::array(tri.removed.iter().map(|(_, v)| v.clone())),
        ),
        (
            "modified",
            JsonValue::array(tri.modified.iter().map(|(_, v)| v.clone())),
        ),
    ]);
    (json, totals, omitted)
}

fn counts_entry(totals: [usize; 3]) -> JsonValue {
    JsonValue::object([
        ("added", totals[0].into()),
        ("removed", totals[1].into()),
        ("modified", totals[2].into()),
    ])
}

fn omitted_entry(omitted: [usize; 3]) -> JsonValue {
    JsonValue::object([
        ("added", omitted[0].into()),
        ("removed", omitted[1].into()),
        ("modified", omitted[2].into()),
    ])
}

fn empty_base_fields(capture: &PreparedChanges, target_hash: &str, target_revision: u64) -> JsonValue {
    let oldest = capture.oldest_available_revision.unwrap_or(0);
    JsonValue::object([
        ("context_version", AI_CONTEXT_VERSION.into()),
        (
            "document_id",
            capture.document.document_id.as_str().to_string().into(),
        ),
        (
            "revision_epoch",
            capture.current_epoch.as_str().to_string().into(),
        ),
        ("from_revision", capture.since_revision.into()),
        ("to_revision", target_revision.into()),
        ("from_state_hash", capture.since_state_hash.clone().into()),
        ("to_state_hash", target_hash.to_string().into()),
        ("revision", target_revision.into()),
        ("state_hash", target_hash.to_string().into()),
        ("staged", capture.document.is_staged().into()),
        (
            "base_revision",
            capture
                .document
                .base_revision()
                .map_or(JsonValue::Null, |r| r.into()),
        ),
        ("resync_required", false.into()),
        ("resync_reason", JsonValue::Null),
        ("no_change", false.into()),
        ("oldest_available_revision", oldest.into()),
        ("event_seq", capture.event_seq.into()),
        ("changes", JsonValue::Null),
        ("history_entries", JsonValue::Array(Vec::new())),
        ("counts", zero_counts()),
        ("truncated", zero_truncated()),
        ("omitted", zero_omitted()),
        (
            "change_budget",
            JsonValue::object([
                ("max_changes", capture.max_changes.into()),
                ("returned_changes", 0.into()),
                ("total_changes", 0.into()),
            ]),
        ),
        (
            "invalidation",
            JsonValue::object([("sections", JsonValue::Array(Vec::new())), ("full", false.into())]),
        ),
        ("warnings", JsonValue::Array(Vec::new())),
    ])
}

fn resync_response(
    capture: &PreparedChanges,
    target_hash: &str,
    target_revision: u64,
    reason: &str,
) -> JsonValue {
    let mut data = empty_base_fields(capture, target_hash, target_revision);
    data.insert("resync_required", JsonValue::from(true));
    data.insert("resync_reason", JsonValue::from(reason));
    data.insert("changes", JsonValue::Null);
    data.insert(
        "invalidation",
        JsonValue::object([("sections", all_section_names()), ("full", true.into())]),
    );
    data
}

/// Compact structural impact summary between two documents (used by the
/// Stage 5 operation planner). Keeps aggregate counts and changed sections
/// without exposing dry-run generated IDs.
pub(crate) fn summarize_difference(a: &Document, b: &Document, max_entry_changes: usize) -> JsonValue {
    let layers = diff_layers(a, b);
    let frames = diff_frames(a, b);
    let tags = diff_tags(a, b);
    let (palettes, active_palette_change) = diff_palettes(a, b, max_entry_changes);
    let (cels, pixel_changes) = diff_cels(a, b);
    let document_fields = diff_document_fields(a, b);
    let canvas = diff_canvas(a, b);
    let document_changed = document_fields.as_object().is_some_and(|o| !o.is_empty());
    let canvas_changed = canvas
        .get("changed")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let selection_changed = selection_changed(&a.selection, &b.selection);
    let changed = document_changed
        || canvas_changed
        || selection_changed
        || layers.total() > 0
        || frames.total() > 0
        || tags.total() > 0
        || palettes.total() > 0
        || active_palette_change.is_some()
        || cels.total() > 0;
    let mut sections: BTreeSet<ContextSection> = BTreeSet::new();
    if document_changed || canvas_changed {
        sections.insert(ContextSection::Document);
    }
    if canvas_changed || frames.total() > 0 || tags.total() > 0 {
        sections.insert(ContextSection::Animation);
    }
    if layers.total() > 0 || canvas_changed {
        sections.insert(ContextSection::Layers);
    }
    if frames.total() > 0 || canvas_changed {
        sections.insert(ContextSection::Frames);
    }
    if tags.total() > 0 || frames.total() > 0 {
        sections.insert(ContextSection::Tags);
    }
    if palettes.total() > 0 || active_palette_change.is_some() || canvas_changed {
        sections.insert(ContextSection::Palette);
    }
    if selection_changed {
        sections.insert(ContextSection::Selection);
    }
    if cels.total() > 0 || layers.total() > 0 || frames.total() > 0 || canvas_changed {
        sections.insert(ContextSection::Cels);
    }
    if changed {
        sections.insert(ContextSection::Analysis);
    }
    let pixel_changed = pixel_changes
        .get("changed")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let layer_count = pixel_changes
        .get("layer_ids")
        .and_then(JsonValue::as_array)
        .map_or(0, |items| items.len());
    let frame_count = pixel_changes
        .get("frame_ids")
        .and_then(JsonValue::as_array)
        .map_or(0, |items| items.len());
    let tri_counts =
        |tri: &Tri| -> JsonValue { counts_entry([tri.added.len(), tri.removed.len(), tri.modified.len()]) };
    JsonValue::object([
        ("changed", changed.into()),
        ("document_changed", document_changed.into()),
        ("canvas_changed", canvas_changed.into()),
        ("selection_changed", selection_changed.into()),
        (
            "changed_sections",
            JsonValue::array(sections.iter().map(|s| JsonValue::String(s.as_str().to_string()))),
        ),
        (
            "counts",
            JsonValue::object([
                ("layers", tri_counts(&layers)),
                ("frames", tri_counts(&frames)),
                ("tags", tri_counts(&tags)),
                ("palettes", tri_counts(&palettes)),
                ("cels", tri_counts(&cels)),
            ]),
        ),
        (
            "pixel_changes",
            JsonValue::object([
                ("changed", pixel_changed.into()),
                ("layer_count", layer_count.into()),
                ("frame_count", frame_count.into()),
            ]),
        ),
    ])
}

/// Phase B: evaluates epoch/window/hash checks and builds the structural delta.
pub(crate) fn build_changes(capture: &PreparedChanges) -> CoreResult<JsonValue> {
    let target_revision = capture.document.revision();
    let target_hash = capture.document.state_hash();
    // 2. Epoch mismatch -> resync (successful response).
    if capture.since_epoch != capture.current_epoch {
        return Ok(resync_response(
            capture,
            &target_hash,
            target_revision,
            "revision_epoch_mismatch",
        ));
    }
    // 3. Source revision ahead of target -> conflict error.
    if capture.since_revision > target_revision {
        return Err(revision_conflict_error(
            format!(
                "since_revision {} is ahead of target revision {target_revision}",
                capture.since_revision
            ),
            JsonValue::object([
                ("reason", "revision_ahead".into()),
                ("since_revision", capture.since_revision.into()),
                ("current_revision", target_revision.into()),
                (
                    "document_id",
                    capture.document.document_id.as_str().to_string().into(),
                ),
            ]),
        )
        .retryable(true));
    }
    // 4. Revision not retained (0 or evicted) -> resync.
    let Some(since_snapshot) = capture.since_snapshot.as_ref() else {
        return Ok(resync_response(
            capture,
            &target_hash,
            target_revision,
            "revision_evicted",
        ));
    };
    // 5. State hash mismatch -> resync (checked before no_change).
    if since_snapshot.state_hash() != capture.since_state_hash {
        return Ok(resync_response(
            capture,
            &target_hash,
            target_revision,
            "state_hash_mismatch",
        ));
    }
    // 6. No change.
    if capture.since_revision == target_revision && target_hash == capture.since_state_hash {
        let mut data = empty_base_fields(capture, &target_hash, target_revision);
        data.insert("no_change", JsonValue::from(true));
        let changes = JsonValue::object([
            ("document", JsonValue::empty_object()),
            ("canvas", JsonValue::object([("changed", false.into())])),
            (
                "selection",
                JsonValue::object([
                    ("changed", false.into()),
                    ("from", JsonValue::Null),
                    ("to", JsonValue::Null),
                ]),
            ),
            ("layers", Tri::empty_json()),
            ("frames", Tri::empty_json()),
            ("tags", Tri::empty_json()),
            ("palettes", Tri::empty_json()),
            ("cels", Tri::empty_json()),
            (
                "pixel_changes",
                JsonValue::object([
                    ("changed", false.into()),
                    ("layer_ids", JsonValue::Array(Vec::new())),
                    ("frame_ids", JsonValue::Array(Vec::new())),
                ]),
            ),
        ]);
        data.insert("changes", changes);
        return Ok(data);
    }
    let source = since_snapshot.document();
    let target = capture.document.document();
    let document_fields = diff_document_fields(source, target);
    let canvas = diff_canvas(source, target);
    let selection_different = selection_changed(&source.selection, &target.selection);
    let selection = JsonValue::object([
        ("changed", selection_different.into()),
        ("from", bounds_json(&source.selection)),
        ("to", bounds_json(&target.selection)),
    ]);
    let mut layers = diff_layers(source, target);
    let mut frames = diff_frames(source, target);
    let mut tags = diff_tags(source, target);
    let (mut palettes, active_palette_change) = diff_palettes(
        source,
        target,
        capture.policy.ai_context.max_palette_entry_changes as usize,
    );
    let (mut cels, pixel_changes) = diff_cels(source, target);
    let mut invalidation_sections: BTreeSet<ContextSection> = BTreeSet::new();
    let document_changed = document_fields.as_object().is_some_and(|o| !o.is_empty());
    let canvas_changed = canvas
        .get("changed")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    if document_changed {
        invalidation_sections.insert(ContextSection::Document);
        invalidation_sections.insert(ContextSection::Analysis);
    }
    if canvas_changed {
        for section in [
            ContextSection::Document,
            ContextSection::Animation,
            ContextSection::Layers,
            ContextSection::Frames,
            ContextSection::Palette,
            ContextSection::Analysis,
        ] {
            invalidation_sections.insert(section);
        }
    }
    if layers.total() > 0 {
        invalidation_sections.insert(ContextSection::Layers);
        invalidation_sections.insert(ContextSection::Cels);
        invalidation_sections.insert(ContextSection::Analysis);
    }
    if frames.total() > 0 {
        for section in [
            ContextSection::Frames,
            ContextSection::Animation,
            ContextSection::Tags,
            ContextSection::Cels,
            ContextSection::Analysis,
        ] {
            invalidation_sections.insert(section);
        }
    }
    if tags.total() > 0 {
        invalidation_sections.insert(ContextSection::Tags);
        invalidation_sections.insert(ContextSection::Animation);
    }
    if palettes.total() > 0 || active_palette_change.is_some() {
        invalidation_sections.insert(ContextSection::Palette);
        invalidation_sections.insert(ContextSection::Analysis);
    }
    if selection_different {
        invalidation_sections.insert(ContextSection::Selection);
        invalidation_sections.insert(ContextSection::History);
    }
    if cels.total() > 0 {
        invalidation_sections.insert(ContextSection::Cels);
        invalidation_sections.insert(ContextSection::Analysis);
    }
    if !capture.history_entries.is_empty() {
        invalidation_sections.insert(ContextSection::History);
    }
    // Global max_changes quota: layers -> frames -> palettes -> tags -> cels -> history.
    let mut remaining = capture.max_changes as usize;
    let (layers_json, layers_totals, layers_omitted) = tri_to_json(&mut layers, &mut remaining);
    let (frames_json, frames_totals, frames_omitted) = tri_to_json(&mut frames, &mut remaining);
    let (palettes_json, palettes_totals, palettes_omitted) = tri_to_json(&mut palettes, &mut remaining);
    let (tags_json, tags_totals, tags_omitted) = tri_to_json(&mut tags, &mut remaining);
    let (cels_json, cels_totals, cels_omitted) = tri_to_json(&mut cels, &mut remaining);
    let history_total = capture.history_entries.len();
    let history_take = history_total.min(remaining);
    let history_omitted = history_total - history_take;
    let returned_history: Vec<JsonValue> = capture
        .history_entries
        .iter()
        .take(history_take)
        .map(|entry| {
            JsonValue::object([
                ("entry_id", entry.entry_id.clone().into()),
                ("label", entry.label.clone().into()),
                ("revision_after", entry.revision_after.into()),
                ("origin", entry.origin.clone()),
            ])
        })
        .collect();
    let mut palettes_obj = palettes_json;
    if let Some(active) = active_palette_change {
        palettes_obj.insert("active_palette_id", active);
    }
    let changes = JsonValue::object([
        ("document", document_fields),
        ("canvas", canvas),
        ("selection", selection),
        ("layers", layers_json),
        ("frames", frames_json),
        ("tags", tags_json),
        ("palettes", palettes_obj),
        ("cels", cels_json),
        ("pixel_changes", pixel_changes),
    ]);
    let totals_sum = layers_totals.iter().sum::<usize>()
        + frames_totals.iter().sum::<usize>()
        + tags_totals.iter().sum::<usize>()
        + palettes_totals.iter().sum::<usize>()
        + cels_totals.iter().sum::<usize>()
        + history_total;
    let returned_sum = (layers_totals.iter().sum::<usize>() - layers_omitted.iter().sum::<usize>())
        + (frames_totals.iter().sum::<usize>() - frames_omitted.iter().sum::<usize>())
        + (tags_totals.iter().sum::<usize>() - tags_omitted.iter().sum::<usize>())
        + (palettes_totals.iter().sum::<usize>() - palettes_omitted.iter().sum::<usize>())
        + (cels_totals.iter().sum::<usize>() - cels_omitted.iter().sum::<usize>())
        + history_take;
    let mut data = empty_base_fields(capture, &target_hash, target_revision);
    data.insert("changes", changes);
    data.insert("history_entries", JsonValue::Array(returned_history));
    data.insert(
        "counts",
        JsonValue::object([
            ("layers", counts_entry(layers_totals)),
            ("frames", counts_entry(frames_totals)),
            ("tags", counts_entry(tags_totals)),
            ("palettes", counts_entry(palettes_totals)),
            ("cels", counts_entry(cels_totals)),
            ("history_entries", history_total.into()),
        ]),
    );
    data.insert(
        "truncated",
        JsonValue::object([
            ("layers", (layers_omitted.iter().sum::<usize>() > 0).into()),
            ("frames", (frames_omitted.iter().sum::<usize>() > 0).into()),
            ("tags", (tags_omitted.iter().sum::<usize>() > 0).into()),
            ("palettes", (palettes_omitted.iter().sum::<usize>() > 0).into()),
            ("cels", (cels_omitted.iter().sum::<usize>() > 0).into()),
            ("history_entries", (history_omitted > 0).into()),
        ]),
    );
    data.insert(
        "omitted",
        JsonValue::object([
            ("layers", omitted_entry(layers_omitted)),
            ("frames", omitted_entry(frames_omitted)),
            ("tags", omitted_entry(tags_omitted)),
            ("palettes", omitted_entry(palettes_omitted)),
            ("cels", omitted_entry(cels_omitted)),
            ("history_entries", history_omitted.into()),
        ]),
    );
    data.insert(
        "change_budget",
        JsonValue::object([
            ("max_changes", capture.max_changes.into()),
            ("returned_changes", returned_sum.into()),
            ("total_changes", totals_sum.into()),
        ]),
    );
    data.insert(
        "invalidation",
        JsonValue::object([
            (
                "sections",
                JsonValue::array(
                    invalidation_sections
                        .iter()
                        .map(|s| JsonValue::String(s.as_str().to_string())),
                ),
            ),
            ("full", false.into()),
        ]),
    );
    Ok(data)
}
