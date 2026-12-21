//! Staging document mutator with collapsing overlay and high-level mutation services.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::color::{BlendMode, Palette};
use crate::document::prune_unreferenced_contents;
use crate::geometry::Region;
use crate::model::{Cel, CelKey, Document, Frame, FrameTag, Layer, LayerFlags, LayerKind, Selection};
use crate::pixel::{CelContent, PixelDraft};
use crate::ports::IdGenerator;
use crate::util::{
    ContentId, CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId, PaletteId, TagId,
};

use super::change::{
    CelPlacement, Change, ChangeSet, ChangeSummary, DirtySummary, PixelContentDelta, RemovedCel,
};

#[derive(Clone, Debug)]
enum LogEntry {
    Change(Change),
    PixelSession(CelKey),
}

#[derive(Clone, Debug)]
struct PixelSession {
    base_content: Arc<CelContent>,
    current_content: Arc<CelContent>,
    dirty_local: Region,
    staged_bytes: u64,
}

/// Mutable staging overlay over a base snapshot.
///
/// All methods mutate only this working document and record reversible changes.
/// Reads through [`DocumentMutator::document`] observe staged changes
/// (read-your-writes). Any error marks the mutator as failed; subsequent
/// mutations are rejected until rollback/discard.
pub struct DocumentMutator {
    working: Document,
    log: Vec<LogEntry>,
    sessions: BTreeMap<CelKey, PixelSession>,
    dirty: DirtySummary,
    summary: ChangeSummary,
    command_count: u32,
    staging_bytes: u64,
    max_staging_bytes: u64,
    max_staging_commands: u32,
    failed: bool,
}

impl std::fmt::Debug for DocumentMutator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentMutator")
            .field("revision", &self.working.revision)
            .field("log_entries", &self.log.len())
            .field("pixel_sessions", &self.sessions.len())
            .field("command_count", &self.command_count)
            .field("staging_bytes", &self.staging_bytes)
            .field("failed", &self.failed)
            .finish()
    }
}

fn layer_index(document: &Document, layer_id: &LayerId) -> CoreResult<usize> {
    document
        .sprite
        .layers
        .iter()
        .position(|layer| &layer.id == layer_id)
        .ok_or_else(|| CoreError::new(ErrorCode::LayerNotFound, format!("Layer {layer_id} not found")))
}

fn frame_index(document: &Document, frame_id: &FrameId) -> CoreResult<usize> {
    document
        .sprite
        .frames
        .iter()
        .position(|frame| &frame.id == frame_id)
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, format!("Frame {frame_id} not found")))
}

fn cel_index(document: &Document, layer_id: &LayerId, frame_id: &FrameId) -> CoreResult<usize> {
    document
        .sprite
        .cels
        .iter()
        .position(|cel| &cel.layer_id == layer_id && &cel.frame_id == frame_id)
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::NotFound,
                format!("Cel ({layer_id}, {frame_id}) not found"),
            )
        })
}

fn tag_index(document: &Document, tag_id: &TagId) -> CoreResult<usize> {
    document
        .sprite
        .tags
        .iter()
        .position(|tag| &tag.id == tag_id)
        .ok_or_else(|| CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found")))
}

fn palette_index(document: &Document, palette_id: &PaletteId) -> CoreResult<usize> {
    document
        .sprite
        .palette_set
        .palettes
        .iter()
        .position(|palette| &palette.id == palette_id)
        .ok_or_else(|| {
            CoreError::new(
                ErrorCode::PaletteNotFound,
                format!("Palette {palette_id} not found"),
            )
        })
}

fn content_referenced(document: &Document, content_id: &ContentId) -> bool {
    document
        .sprite
        .cels
        .iter()
        .any(|cel| &cel.content_id == content_id)
}

/// Tries to merge `incoming` into `existing`. Returns `Some(remove)` when the
/// two commands target the same property, where `remove` means the merged
/// command is a no-op and the existing entry should be dropped from the log.
pub(crate) fn merge_change(existing: &mut Change, incoming: &Change) -> Option<bool> {
    match (existing, incoming) {
        (
            Change::RenameLayer {
                layer_id: a,
                old_name,
                new_name,
            },
            Change::RenameLayer {
                layer_id: b,
                new_name: incoming_new,
                ..
            },
        ) if a == b => {
            *new_name = incoming_new.clone();
            Some(old_name == new_name)
        }
        (
            Change::SetLayerFlags {
                layer_id: a,
                old_flags,
                new_flags,
            },
            Change::SetLayerFlags {
                layer_id: b,
                new_flags: incoming_new,
                ..
            },
        ) if a == b => {
            *new_flags = *incoming_new;
            Some(old_flags == new_flags)
        }
        (
            Change::SetLayerOpacity {
                layer_id: a,
                old_opacity,
                new_opacity,
            },
            Change::SetLayerOpacity {
                layer_id: b,
                new_opacity: incoming_new,
                ..
            },
        ) if a == b => {
            *new_opacity = *incoming_new;
            Some(old_opacity == new_opacity)
        }
        (
            Change::SetLayerBlendMode {
                layer_id: a,
                old_blend_mode,
                new_blend_mode,
            },
            Change::SetLayerBlendMode {
                layer_id: b,
                new_blend_mode: incoming_new,
                ..
            },
        ) if a == b => {
            *new_blend_mode = *incoming_new;
            Some(old_blend_mode == new_blend_mode)
        }
        (
            Change::SetLayerClipping {
                layer_id: a,
                old_clipping,
                new_clipping,
            },
            Change::SetLayerClipping {
                layer_id: b,
                new_clipping: incoming_new,
                ..
            },
        ) if a == b => {
            *new_clipping = *incoming_new;
            Some(old_clipping == new_clipping)
        }
        (
            Change::SetLayerUserData {
                layer_id: a,
                old_user_data,
                new_user_data,
            },
            Change::SetLayerUserData {
                layer_id: b,
                new_user_data: incoming_new,
                ..
            },
        ) if a == b => {
            *new_user_data = incoming_new.clone();
            Some(old_user_data == new_user_data)
        }
        (
            Change::SetFrameDuration {
                frame_id: a,
                old_duration_ms,
                new_duration_ms,
            },
            Change::SetFrameDuration {
                frame_id: b,
                new_duration_ms: incoming_new,
                ..
            },
        ) if a == b => {
            *new_duration_ms = *incoming_new;
            Some(old_duration_ms == new_duration_ms)
        }
        (
            Change::SetCelPlacement {
                layer_id: la,
                frame_id: fa,
                old_placement,
                new_placement,
            },
            Change::SetCelPlacement {
                layer_id: lb,
                frame_id: fb,
                new_placement: incoming_new,
                ..
            },
        ) if la == lb && fa == fb => {
            *new_placement = *incoming_new;
            Some(old_placement == new_placement)
        }
        (
            Change::UpdateTag {
                tag_id: a,
                old_tag,
                new_tag,
            },
            Change::UpdateTag {
                tag_id: b,
                new_tag: incoming_new,
                ..
            },
        ) if a == b => {
            *new_tag = incoming_new.clone();
            Some(old_tag == new_tag)
        }
        (
            Change::SetPalette {
                palette_id: a,
                old_palette,
                new_palette,
            },
            Change::SetPalette {
                palette_id: b,
                new_palette: incoming_new,
                ..
            },
        ) if a == b => {
            *new_palette = incoming_new.clone();
            Some(old_palette == new_palette)
        }
        (
            Change::SetActivePalette {
                old_active,
                new_active,
            },
            Change::SetActivePalette {
                new_active: incoming_new,
                ..
            },
        ) => {
            *new_active = incoming_new.clone();
            Some(old_active == new_active)
        }
        (
            Change::SetSelection {
                old_selection,
                new_selection,
            },
            Change::SetSelection {
                new_selection: incoming_new,
                ..
            },
        ) => {
            *new_selection = incoming_new.clone();
            Some(old_selection == new_selection)
        }
        _ => None,
    }
}

impl DocumentMutator {
    /// Creates a staging mutator over a working clone of `base_document`.
    pub fn new(base_document: &Document, max_staging_bytes: u64, max_staging_commands: u32) -> Self {
        Self {
            working: base_document.clone(),
            log: Vec::new(),
            sessions: BTreeMap::new(),
            dirty: DirtySummary::empty(),
            summary: ChangeSummary::default(),
            command_count: 0,
            staging_bytes: 0,
            max_staging_bytes,
            max_staging_commands,
            failed: false,
        }
    }

    /// Discards the staged overlay and restores the working document to
    /// `base_document`, clearing logs, budgets, failure state and summaries.
    ///
    /// Used by interactive live previews that re-derive the current gesture
    /// over the transaction base on every pointer update.
    pub fn reset_to_base(&mut self, base_document: &Document) {
        self.working = base_document.clone();
        self.log.clear();
        self.sessions.clear();
        self.dirty = DirtySummary::empty();
        self.summary = ChangeSummary::default();
        self.command_count = 0;
        self.staging_bytes = 0;
        self.failed = false;
    }

    /// Read-your-writes view of the staged document.
    pub fn document(&self) -> &Document {
        &self.working
    }

    /// Returns `true` if a previous operation failed; no further mutations are allowed.
    pub fn is_failed(&self) -> bool {
        self.failed
    }

    /// Marks the overlay as failed (e.g. validation error on commit / caller abort).
    pub fn mark_failed(&mut self) {
        self.failed = true;
    }

    /// Number of recorded staging operations (including collapsed pixel edits).
    pub fn command_count(&self) -> u32 {
        self.command_count
    }

    /// Estimated staging payload bytes.
    pub fn staging_bytes(&self) -> u64 {
        self.staging_bytes
    }

    /// Returns `true` if any staged mutation has been recorded.
    pub fn has_changes(&self) -> bool {
        !self.log.is_empty()
    }

    /// Current staged dirty summary.
    pub fn dirty_summary(&self) -> &DirtySummary {
        &self.dirty
    }

    fn run_operation<T>(&mut self, operation: impl FnOnce(&mut Self) -> CoreResult<T>) -> CoreResult<T> {
        if self.failed {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Staging transaction is failed; rollback is required",
            )
            .with_details(JsonValue::object([("state", "failed".into())])));
        }
        match operation(self) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.failed = true;
                Err(error)
            }
        }
    }

    fn check_budget(&self, additional_bytes: u64, additional_commands: u32) -> CoreResult<()> {
        if self.command_count.saturating_add(additional_commands) > self.max_staging_commands {
            return Err(CoreError::limit_exceeded(format!(
                "Staging command budget exceeded ({} + {additional_commands} > {})",
                self.command_count, self.max_staging_commands
            ))
            .with_details(JsonValue::object([
                ("limit", self.max_staging_commands.into()),
                (
                    "actual",
                    self.command_count.saturating_add(additional_commands).into(),
                ),
                ("kind", "staging_commands".into()),
            ])));
        }
        let next_bytes = self.staging_bytes.saturating_add(additional_bytes);
        if next_bytes > self.max_staging_bytes {
            return Err(CoreError::limit_exceeded(format!(
                "Staging byte budget exceeded ({next_bytes} > {})",
                self.max_staging_bytes
            ))
            .with_details(JsonValue::object([
                ("limit", self.max_staging_bytes.into()),
                ("actual", next_bytes.into()),
                ("kind", "staging_bytes".into()),
            ])));
        }
        Ok(())
    }

    fn push_log_change(&mut self, change: Change) {
        let mut merger: Option<(usize, bool)> = None;
        for (index, entry) in self.log.iter_mut().enumerate().rev() {
            if let LogEntry::Change(existing) = entry {
                if let Some(remove) = merge_change(existing, &change) {
                    merger = Some((index, remove));
                    break;
                }
            }
        }
        if let Some((index, remove)) = merger {
            if remove {
                self.log.remove(index);
            }
            return;
        }
        self.log.push(LogEntry::Change(change));
    }

    fn record_change(&mut self, change: Change) -> CoreResult<()> {
        let cost = change.memory_size();
        self.check_budget(cost, 1)?;
        let mut next_working = self.working.clone();
        change.apply_in_place(&mut next_working)?;
        let single = ChangeSet::from_changes(vec![change.clone()]);
        self.working = next_working;
        self.command_count = self.command_count.saturating_add(1);
        self.staging_bytes = self.staging_bytes.saturating_add(cost);
        self.dirty.merge(&single.dirty);
        self.push_log_change(change);
        Ok(())
    }

    /// Adds a layer at `index` in the flat layer vector.
    pub fn add_layer(&mut self, layer: Layer, index: usize) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working
                .sprite
                .layers
                .iter()
                .any(|existing| existing.id == layer.id)
            {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Layer {} already exists", layer.id),
                ));
            }
            m.record_change(Change::AddLayer { index, layer })
        })
    }

    /// Removes a layer and its whole descendant subtree plus owned cels.
    pub fn remove_layer(&mut self, layer_id: &LayerId) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let root_index = layer_index(&m.working, &layer_id)?;
            let mut subtree: Vec<LayerId> = vec![layer_id.clone()];
            let mut cursor = 0usize;
            while cursor < subtree.len() {
                let current = subtree[cursor].clone();
                for layer in &m.working.sprite.layers {
                    if layer.parent_id.as_ref() == Some(&current) && !subtree.contains(&layer.id) {
                        subtree.push(layer.id.clone());
                    }
                }
                cursor += 1;
            }
            let removed_layers: Vec<(usize, Layer)> = m
                .working
                .sprite
                .layers
                .iter()
                .enumerate()
                .filter(|(_, layer)| subtree.contains(&layer.id))
                .map(|(index, layer)| (index, layer.clone()))
                .collect();
            let removed_cels: Vec<RemovedCel> = m
                .working
                .sprite
                .cels
                .iter()
                .enumerate()
                .filter(|(_, cel)| subtree.contains(&cel.layer_id))
                .map(|(index, cel)| RemovedCel {
                    index,
                    cel: cel.clone(),
                    content: m.working.contents.get_shared(&cel.content_id),
                })
                .collect();
            if !removed_layers.iter().any(|(index, _)| *index == root_index) {
                return Err(CoreError::new(ErrorCode::LayerNotFound, "Layer disappeared"));
            }
            // Compact the remaining siblings of every parent that lost a child,
            // so sibling orders stay contiguous `0..n-1` after the removal.
            let mut groups: BTreeMap<Option<LayerId>, Vec<(u32, LayerId)>> = BTreeMap::new();
            for layer in &m.working.sprite.layers {
                if subtree.contains(&layer.id) {
                    continue;
                }
                groups
                    .entry(layer.parent_id.clone())
                    .or_default()
                    .push((layer.order, layer.id.clone()));
            }
            let mut reordered_siblings: Vec<(LayerId, u32, u32)> = Vec::new();
            for (parent_id, mut children) in groups {
                let lost_direct_child = m
                    .working
                    .sprite
                    .layers
                    .iter()
                    .any(|layer| subtree.contains(&layer.id) && layer.parent_id == parent_id);
                if !lost_direct_child {
                    continue;
                }
                children.sort_by(|a, b| (a.0, a.1.as_str()).cmp(&(b.0, b.1.as_str())));
                for (new_order, (old_order, layer_id)) in children.into_iter().enumerate() {
                    let new_order = new_order as u32;
                    if old_order != new_order {
                        reordered_siblings.push((layer_id, old_order, new_order));
                    }
                }
            }
            m.record_change(Change::RemoveLayer {
                removed_layers,
                removed_cels,
                reordered_siblings,
            })
        })
    }

    /// Moves a layer to a new parent/order.
    pub fn move_layer(
        &mut self,
        layer_id: &LayerId,
        new_parent_id: Option<LayerId>,
        new_order: u32,
    ) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let layer = &m.working.sprite.layers[index];
            let old_parent_id = layer.parent_id.clone();
            let old_order = layer.order;
            if old_parent_id == new_parent_id && old_order == new_order {
                return Ok(());
            }
            m.record_change(Change::MoveLayer {
                layer_id,
                old_parent_id,
                old_order,
                new_parent_id,
                new_order,
            })
        })
    }

    /// Renames a layer.
    pub fn rename_layer(&mut self, layer_id: &LayerId, new_name: impl Into<String>) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        let new_name = new_name.into();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let old_name = m.working.sprite.layers[index].name.clone();
            if old_name == new_name {
                return Ok(());
            }
            m.record_change(Change::RenameLayer {
                layer_id,
                old_name,
                new_name,
            })
        })
    }

    /// Replaces all layer flags.
    pub fn set_layer_flags(&mut self, layer_id: &LayerId, flags: LayerFlags) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let old_flags = m.working.sprite.layers[index].flags;
            if old_flags == flags {
                return Ok(());
            }
            m.record_change(Change::SetLayerFlags {
                layer_id,
                old_flags,
                new_flags: flags,
            })
        })
    }

    /// Changes layer opacity (`0..=255` is enforced by the type).
    pub fn set_layer_opacity(&mut self, layer_id: &LayerId, opacity: u8) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let old_opacity = m.working.sprite.layers[index].opacity;
            if old_opacity == opacity {
                return Ok(());
            }
            m.record_change(Change::SetLayerOpacity {
                layer_id,
                old_opacity,
                new_opacity: opacity,
            })
        })
    }

    /// Changes layer blend mode.
    pub fn set_layer_blend_mode(&mut self, layer_id: &LayerId, blend_mode: BlendMode) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let old_blend_mode = m.working.sprite.layers[index].blend_mode;
            if old_blend_mode == blend_mode {
                return Ok(());
            }
            m.record_change(Change::SetLayerBlendMode {
                layer_id,
                old_blend_mode,
                new_blend_mode: blend_mode,
            })
        })
    }

    /// Changes layer clipping flag.
    pub fn set_layer_clipping(&mut self, layer_id: &LayerId, clipping: bool) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            let index = layer_index(&m.working, &layer_id)?;
            let old_clipping = m.working.sprite.layers[index].clipping;
            if old_clipping == clipping {
                return Ok(());
            }
            m.record_change(Change::SetLayerClipping {
                layer_id,
                old_clipping,
                new_clipping: clipping,
            })
        })
    }

    /// Replaces layer user data (must be a JSON object or `None`).
    pub fn set_layer_user_data(
        &mut self,
        layer_id: &LayerId,
        user_data: Option<JsonValue>,
    ) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        self.run_operation(|m| {
            if let Some(value) = &user_data {
                if !matches!(value, JsonValue::Object(_)) {
                    return Err(CoreError::invalid_argument(
                        "Layer userData must be a JSON object or null",
                    ));
                }
            }
            let index = layer_index(&m.working, &layer_id)?;
            let old_user_data = m.working.sprite.layers[index].user_data.clone();
            if old_user_data == user_data {
                return Ok(());
            }
            m.record_change(Change::SetLayerUserData {
                layer_id,
                old_user_data,
                new_user_data: user_data,
            })
        })
    }

    /// Inserts a frame at `index`.
    pub fn add_frame(&mut self, frame: Frame, index: usize) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working
                .sprite
                .frames
                .iter()
                .any(|existing| existing.id == frame.id)
            {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Frame {} already exists", frame.id),
                ));
            }
            if frame.duration_ms == 0 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "Frame durationMs must be in 1..=65535",
                ));
            }
            m.record_change(Change::AddFrame { index, frame })
        })
    }

    /// Removes a frame, its cels, and adjusts/removes tags that referenced it.
    pub fn remove_frame(&mut self, frame_id: &FrameId) -> CoreResult<()> {
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = frame_index(&m.working, &frame_id)?;
            let frame = m.working.sprite.frames[index].clone();
            let removed_cels: Vec<RemovedCel> = m
                .working
                .sprite
                .cels
                .iter()
                .enumerate()
                .filter(|(_, cel)| cel.frame_id == frame_id)
                .map(|(cel_index, cel)| RemovedCel {
                    index: cel_index,
                    cel: cel.clone(),
                    content: m.working.contents.get_shared(&cel.content_id),
                })
                .collect();
            let frame_order: Vec<FrameId> = m
                .working
                .sprite
                .frames
                .iter()
                .map(|frame| frame.id.clone())
                .collect();
            let mut tag_plan: Vec<(TagId, Option<FrameTag>)> = Vec::new();
            for tag in &m.working.sprite.tags {
                let Some(start) = frame_order.iter().position(|id| id == &tag.start_frame_id) else {
                    continue;
                };
                let Some(end) = frame_order.iter().position(|id| id == &tag.end_frame_id) else {
                    continue;
                };
                if index < start || index > end {
                    continue;
                }
                let remaining: Vec<FrameId> = frame_order[start..=end]
                    .iter()
                    .filter(|id| *id != &frame_id)
                    .cloned()
                    .collect();
                if remaining.is_empty() {
                    tag_plan.push((tag.id.clone(), None));
                } else {
                    let new_start = remaining[0].clone();
                    let new_end = remaining[remaining.len() - 1].clone();
                    if new_start != tag.start_frame_id || new_end != tag.end_frame_id {
                        let mut updated = tag.clone();
                        updated.start_frame_id = new_start;
                        updated.end_frame_id = new_end;
                        tag_plan.push((tag.id.clone(), Some(updated)));
                    }
                }
            }
            m.record_change(Change::RemoveFrame {
                index,
                frame,
                removed_cels,
            })?;
            for (tag_id, replacement) in tag_plan {
                let tag_pos = tag_index(&m.working, &tag_id)?;
                let old_tag = m.working.sprite.tags[tag_pos].clone();
                match replacement {
                    Some(new_tag) => m.record_change(Change::UpdateTag {
                        tag_id,
                        old_tag: Box::new(old_tag),
                        new_tag: Box::new(new_tag),
                    })?,
                    None => m.record_change(Change::RemoveTag {
                        index: tag_pos,
                        tag: old_tag,
                    })?,
                }
            }
            Ok(())
        })
    }

    /// Reorders frames (must be a permutation of existing frame ids).
    pub fn reorder_frames(&mut self, new_order: Vec<FrameId>) -> CoreResult<()> {
        self.run_operation(|m| {
            let old_order: Vec<FrameId> = m
                .working
                .sprite
                .frames
                .iter()
                .map(|frame| frame.id.clone())
                .collect();
            if old_order == new_order {
                return Ok(());
            }
            m.record_change(Change::ReorderFrames { old_order, new_order })
        })
    }

    /// Sets a frame duration (`1..=65535`).
    pub fn set_frame_duration(&mut self, frame_id: &FrameId, duration_ms: u16) -> CoreResult<()> {
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            if duration_ms == 0 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "Frame durationMs must be in 1..=65535",
                ));
            }
            let index = frame_index(&m.working, &frame_id)?;
            let old_duration_ms = m.working.sprite.frames[index].duration_ms;
            if old_duration_ms == duration_ms {
                return Ok(());
            }
            m.record_change(Change::SetFrameDuration {
                frame_id,
                old_duration_ms,
                new_duration_ms: duration_ms,
            })
        })
    }

    /// Appends a cel at the end of the cel vector.
    pub fn add_cel(&mut self, cel: Cel, content: Option<Arc<CelContent>>) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working
                .sprite
                .cels
                .iter()
                .any(|existing| existing.key() == cel.key())
            {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Cel ({}, {}) already exists", cel.layer_id, cel.frame_id),
                ));
            }
            let layer_pos = layer_index(&m.working, &cel.layer_id)?;
            if m.working.sprite.layers[layer_pos].kind == LayerKind::Group {
                return Err(CoreError::invalid_argument(
                    "Cels cannot be attached to group layers",
                ));
            }
            frame_index(&m.working, &cel.frame_id)?;
            if let Some(content) = &content {
                if content.format() != m.working.sprite.color_mode.pixel_format() {
                    return Err(CoreError::new(
                        ErrorCode::UnsupportedColorMode,
                        "Cel content format does not match document color mode",
                    ));
                }
            }
            let index = m.working.sprite.cels.len();
            m.record_change(Change::AddCel { index, cel, content })
        })
    }

    /// Removes a cel.
    pub fn remove_cel(&mut self, layer_id: &LayerId, frame_id: &FrameId) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = cel_index(&m.working, &layer_id, &frame_id)?;
            let cel = m.working.sprite.cels[index].clone();
            let content = m.working.contents.get_shared(&cel.content_id);
            m.record_change(Change::RemoveCel { index, cel, content })
        })
    }

    /// Switches a cel to an existing/other immutable content version.
    pub fn set_cel_content(
        &mut self,
        layer_id: &LayerId,
        frame_id: &FrameId,
        new_content: Arc<CelContent>,
    ) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = cel_index(&m.working, &layer_id, &frame_id)?;
            let key = CelKey::new(layer_id.clone(), frame_id.clone());
            let new_id = new_content.id().clone();
            if let Some(session) = m.sessions.get(&key) {
                if session.current_content.id() == &new_id {
                    return Ok(());
                }
            }
            // If a pixel session is open, discard it: the final content is replaced structurally.
            let mut effective_old = m.working.sprite.cels[index].content_id.clone();
            let mut old_content = m.working.contents.get_shared(&effective_old);
            if let Some(session) = m.sessions.remove(&key) {
                let base_id = session.base_content.id().clone();
                old_content = Some(Arc::clone(&session.base_content));
                m.log
                    .retain(|entry| !matches!(entry, LogEntry::PixelSession(k) if k == &key));
                m.working.sprite.cels[index].content_id = base_id.clone();
                let intermediate_id = session.current_content.id().clone();
                if intermediate_id != base_id && !content_referenced(&m.working, &intermediate_id) {
                    m.working.contents.remove(&intermediate_id);
                }
                m.staging_bytes = m.staging_bytes.saturating_sub(session.staged_bytes);
                effective_old = base_id;
            }
            if effective_old == new_id {
                return Ok(());
            }
            m.record_change(Change::SetCelContent {
                layer_id,
                frame_id,
                old_content_id: effective_old,
                new_content_id: new_id,
                content: Some(new_content),
                old_content,
            })
        })
    }

    /// Replaces a cel's content and records a `PixelContentDelta` (base -> new)
    /// followed by `SetCelContent`, so history entries carry the pixel delta
    /// descriptor (tile delta set + dirty region) next to the content link.
    ///
    /// Unlike [`DocumentMutator::set_cel_content`], the previous content is kept
    /// in the delta's `base_content` reference (needed for revert after pruning).
    pub fn set_cel_content_with_delta(
        &mut self,
        layer_id: &LayerId,
        frame_id: &FrameId,
        new_content: Arc<CelContent>,
    ) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = cel_index(&m.working, &layer_id, &frame_id)?;
            let key = CelKey::new(layer_id.clone(), frame_id.clone());
            let old_id = m.working.sprite.cels[index].content_id.clone();
            if old_id == *new_content.id() {
                return Ok(());
            }
            let current_content = m.working.contents.get_shared(&old_id).ok_or_else(|| {
                CoreError::new(
                    ErrorCode::CorruptState,
                    format!("Cel content {old_id} is missing from the store"),
                )
            })?;
            let region = Region::from_int_rect(crate::geometry::IntRect {
                x0: 0,
                y0: 0,
                x1: i64::from(new_content.width()),
                y1: i64::from(new_content.height()),
            });
            let cost = new_content.buffer().stored_bytes() + 128;
            let existing_cost = m.sessions.get(&key).map(|session| session.staged_bytes);
            let additional = existing_cost.map_or(cost, |old| cost.saturating_sub(old));
            m.check_budget(additional, 1)?;
            let cel_x = i64::from(m.working.sprite.cels[index].x);
            let cel_y = i64::from(m.working.sprite.cels[index].y);
            let translated = region.translate(cel_x, cel_y);
            let new_id = new_content.id().clone();
            let base_content = if let Some(session) = m.sessions.get(&key) {
                Arc::clone(&session.base_content)
            } else {
                Arc::clone(&current_content)
            };
            let mut next_working = m.working.clone();
            next_working.sprite.cels[index].content_id = new_id.clone();
            next_working.contents.insert_shared(Arc::clone(&new_content));
            if old_id != *base_content.id() && !content_referenced(&next_working, &old_id) {
                next_working.contents.remove(&old_id);
            }
            if let Some(session) = m.sessions.get_mut(&key) {
                let old_cost = session.staged_bytes;
                session.current_content = Arc::clone(&new_content);
                session.dirty_local = session.dirty_local.union(&region);
                session.staged_bytes = cost;
                if cost >= old_cost {
                    m.staging_bytes = m.staging_bytes.saturating_add(cost - old_cost);
                } else {
                    m.staging_bytes = m.staging_bytes.saturating_sub(old_cost - cost);
                }
            } else {
                m.log.push(LogEntry::PixelSession(key.clone()));
                m.sessions.insert(
                    key,
                    PixelSession {
                        base_content: base_content.clone(),
                        current_content: Arc::clone(&new_content),
                        dirty_local: region.clone(),
                        staged_bytes: cost,
                    },
                );
                m.staging_bytes = m.staging_bytes.saturating_add(cost);
            }
            m.working = next_working;
            m.command_count = m.command_count.saturating_add(1);
            m.dirty.layer_ids.insert(layer_id);
            m.dirty.frame_ids.insert(frame_id);
            if let Some(translated_region) = translated {
                m.dirty.region = m.dirty.region.union(&translated_region);
            }
            let area = region.area() as u64;
            m.summary.pixel_count = Some(m.summary.pixel_count.unwrap_or(0).saturating_add(area));
            m.summary.bounds = m.dirty.region_bounds();
            Ok(())
        })
    }

    /// Applies a pixel edit to a cel using `PixelDraft` (CoW).
    ///
    /// Returns `true` if pixels changed, `false` for a no-op draft. Repeated
    /// edits of the same cel in one mutator collapse into a single
    /// `PixelContentDelta(base -> final)` plus `SetCelContent` at finalize time.
    pub fn edit_cel_pixels(
        &mut self,
        ids: &dyn IdGenerator,
        layer_id: &LayerId,
        frame_id: &FrameId,
        edit: impl FnOnce(&mut PixelDraft<'_>) -> CoreResult<()>,
    ) -> CoreResult<bool> {
        let layer_id = layer_id.clone();
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = cel_index(&m.working, &layer_id, &frame_id)?;
            let cel_snapshot = m.working.sprite.cels[index].clone();
            let current_content = m
                .working
                .contents
                .get(&cel_snapshot.content_id)
                .cloned()
                .ok_or_else(|| {
                    CoreError::new(
                        ErrorCode::CorruptState,
                        format!(
                            "Cel content {} is missing from the store",
                            cel_snapshot.content_id
                        ),
                    )
                })?;
            let mut draft = PixelDraft::new(current_content.buffer());
            edit(&mut draft)?;
            let result = draft.finish(true);
            if result.no_op {
                return Ok(false);
            }
            let new_id = ids.next_content_id();
            if m.working.contents.contains(&new_id) {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Generated content id {new_id} already exists"),
                ));
            }
            let new_content = Arc::new(CelContent::new(new_id.clone(), result.buffer));
            let cost = new_content.buffer().stored_bytes() + 128;
            let key = CelKey::new(layer_id.clone(), frame_id.clone());
            let existing_cost = m.sessions.get(&key).map(|session| session.staged_bytes);
            let additional = existing_cost.map_or(cost, |old| cost.saturating_sub(old));
            m.check_budget(additional, 1)?;
            let translated = result
                .dirty
                .translate(i64::from(cel_snapshot.x), i64::from(cel_snapshot.y));
            let mut next_working = m.working.clone();
            let previous_current_id = if let Some(session) = m.sessions.get(&key) {
                session.current_content.id().clone()
            } else {
                current_content.id().clone()
            };
            {
                let cel = &mut next_working.sprite.cels[index];
                cel.content_id = new_id.clone();
            }
            next_working.contents.insert_shared(Arc::clone(&new_content));
            if previous_current_id != *current_content.id()
                && !content_referenced(&next_working, &previous_current_id)
            {
                next_working.contents.remove(&previous_current_id);
            }
            if let Some(session) = m.sessions.get_mut(&key) {
                let old_cost = session.staged_bytes;
                session.current_content = Arc::clone(&new_content);
                session.dirty_local = session.dirty_local.union(&result.dirty);
                session.staged_bytes = cost;
                if cost >= old_cost {
                    m.staging_bytes = m.staging_bytes.saturating_add(cost - old_cost);
                } else {
                    m.staging_bytes = m.staging_bytes.saturating_sub(old_cost - cost);
                }
            } else {
                m.log.push(LogEntry::PixelSession(key.clone()));
                m.sessions.insert(
                    key,
                    PixelSession {
                        base_content: current_content,
                        current_content: Arc::clone(&new_content),
                        dirty_local: result.dirty.clone(),
                        staged_bytes: cost,
                    },
                );
                m.staging_bytes = m.staging_bytes.saturating_add(cost);
            }
            m.working = next_working;
            m.command_count = m.command_count.saturating_add(1);
            m.dirty.layer_ids.insert(layer_id);
            m.dirty.frame_ids.insert(frame_id);
            if let Some(region) = translated {
                m.dirty.region = m.dirty.region.union(&region);
            }
            let area = result.dirty.area() as u64;
            m.summary.pixel_count = Some(m.summary.pixel_count.unwrap_or(0).saturating_add(area));
            m.summary.bounds = m.dirty.region_bounds();
            Ok(true)
        })
    }

    /// Replaces cel placement fields.
    pub fn set_cel_placement(
        &mut self,
        layer_id: &LayerId,
        frame_id: &FrameId,
        placement: CelPlacement,
    ) -> CoreResult<()> {
        let layer_id = layer_id.clone();
        let frame_id = frame_id.clone();
        self.run_operation(|m| {
            let index = cel_index(&m.working, &layer_id, &frame_id)?;
            let old_placement = CelPlacement::from_cel(&m.working.sprite.cels[index]);
            if old_placement == placement {
                return Ok(());
            }
            m.record_change(Change::SetCelPlacement {
                layer_id,
                frame_id,
                old_placement,
                new_placement: placement,
            })
        })
    }

    /// Inserts a frame tag at `index`.
    pub fn add_tag(&mut self, tag: FrameTag, index: usize) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working.sprite.tags.iter().any(|existing| existing.id == tag.id) {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Tag {} already exists", tag.id),
                ));
            }
            m.record_change(Change::AddTag { index, tag })
        })
    }

    /// Removes a tag.
    pub fn remove_tag(&mut self, tag_id: &TagId) -> CoreResult<()> {
        let tag_id = tag_id.clone();
        self.run_operation(|m| {
            let index = tag_index(&m.working, &tag_id)?;
            let tag = m.working.sprite.tags[index].clone();
            m.record_change(Change::RemoveTag { index, tag })
        })
    }

    /// Replaces a tag with the same id.
    pub fn update_tag(&mut self, new_tag: FrameTag) -> CoreResult<()> {
        self.run_operation(|m| {
            let index = tag_index(&m.working, &new_tag.id)?;
            let old_tag = m.working.sprite.tags[index].clone();
            if old_tag == new_tag {
                return Ok(());
            }
            let tag_id = old_tag.id.clone();
            m.record_change(Change::UpdateTag {
                tag_id,
                old_tag: Box::new(old_tag),
                new_tag: Box::new(new_tag),
            })
        })
    }

    /// Inserts a palette at `index`.
    pub fn add_palette(&mut self, palette: Palette, index: usize) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working
                .sprite
                .palette_set
                .palettes
                .iter()
                .any(|existing| existing.id == palette.id)
            {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Palette {} already exists", palette.id),
                ));
            }
            m.record_change(Change::AddPalette { index, palette })
        })
    }

    /// Removes a palette by id.
    pub fn remove_palette(&mut self, palette_id: &PaletteId) -> CoreResult<()> {
        let palette_id = palette_id.clone();
        self.run_operation(|m| {
            let index = palette_index(&m.working, &palette_id)?;
            let palette = m.working.sprite.palette_set.palettes[index].clone();
            m.record_change(Change::RemovePalette { index, palette })
        })
    }

    /// Replaces a palette with the same id.
    pub fn set_palette(&mut self, new_palette: Palette) -> CoreResult<()> {
        self.run_operation(|m| {
            let index = palette_index(&m.working, &new_palette.id)?;
            let old_palette = m.working.sprite.palette_set.palettes[index].clone();
            if old_palette == new_palette {
                return Ok(());
            }
            let palette_id = old_palette.id.clone();
            m.record_change(Change::SetPalette {
                palette_id,
                old_palette: Box::new(old_palette),
                new_palette: Box::new(new_palette),
            })
        })
    }

    /// Changes the optional active palette hint.
    pub fn set_active_palette(&mut self, active: Option<PaletteId>) -> CoreResult<()> {
        self.run_operation(|m| {
            let old_active = m.working.sprite.palette_set.active_palette_id.clone();
            if old_active == active {
                return Ok(());
            }
            m.record_change(Change::SetActivePalette {
                old_active,
                new_active: active,
            })
        })
    }

    /// Replaces the selection mask.
    pub fn set_selection(&mut self, selection: Selection) -> CoreResult<()> {
        self.run_operation(|m| {
            if m.working.selection == selection {
                return Ok(());
            }
            let old_selection = Box::new(m.working.selection.clone());
            let new_selection = Box::new(selection);
            m.record_change(Change::SetSelection {
                old_selection,
                new_selection,
            })
        })
    }

    /// Consumes the mutator and returns the final staged document plus the
    /// collapsed change log. Unreferenced contents are pruned from the document.
    pub fn finish(mut self) -> CoreResult<(Document, ChangeSet)> {
        let mut changes = Vec::new();
        let log = std::mem::take(&mut self.log);
        for entry in log {
            match entry {
                LogEntry::Change(change) => changes.push(change),
                LogEntry::PixelSession(key) => {
                    if let Some(session) = self.sessions.get(&key) {
                        let delta = PixelContentDelta::new(
                            Arc::clone(&session.base_content),
                            Arc::clone(&session.current_content),
                            session.dirty_local.clone(),
                        )?;
                        let base_id = session.base_content.id().clone();
                        let new_id = session.current_content.id().clone();
                        changes.push(Change::PixelContentDelta(delta));
                        if base_id != new_id {
                            changes.push(Change::SetCelContent {
                                layer_id: key.layer_id.clone(),
                                frame_id: key.frame_id.clone(),
                                old_content_id: base_id,
                                new_content_id: new_id,
                                content: None,
                                old_content: None,
                            });
                        }
                    }
                }
            }
        }
        prune_unreferenced_contents(&mut self.working);
        let mut changeset = ChangeSet::from_changes(changes);
        changeset.dirty = std::mem::take(&mut self.dirty);
        changeset.summary = std::mem::take(&mut self.summary);
        if changeset.summary.layers.is_empty() {
            changeset.summary.layers = changeset.dirty.layer_ids.iter().cloned().collect();
        }
        if changeset.summary.frames.is_empty() {
            changeset.summary.frames = changeset.dirty.frame_ids.iter().cloned().collect();
        }
        if changeset.summary.bounds.is_none() {
            changeset.summary.bounds = changeset.dirty.region_bounds();
        }
        if changeset.no_op {
            changeset.dirty = DirtySummary::empty();
            changeset.summary = ChangeSummary::default();
            changeset.affects_content = false;
            changeset.contains_pixel_changes = false;
        }
        Ok((self.working, changeset))
    }
}
