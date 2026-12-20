//! Reversible document changes, dirty summaries and `ChangeSet`.
//!
//! Each [`Change`] stores enough data to deterministically `apply` and `revert`
//! against a `Document`. Pixel edits keep immutable content references
//! (`Arc<CelContent>`) plus a `TileDeltaSet` descriptor; structural commands
//! store old/new values and exact collection positions.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::color::{BlendMode, Palette, PixelFormat};
use crate::geometry::{IntRect, Rect, Region};
use crate::model::{Cel, CelKey, Document, Frame, FrameTag, Layer, LayerFlags, LayerKind, Selection};
use crate::pixel::{CelContent, TileDeltaSet};
use crate::util::{
    ContentId, CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId, PaletteId, TagId,
};

/// Placement fields of a cel (everything except layer/frame/content references).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CelPlacement {
    /// Left placement coordinate.
    pub x: i32,
    /// Top placement coordinate.
    pub y: i32,
    /// Cel opacity.
    pub opacity: u8,
    /// Draw order offset.
    pub z_index: i32,
}

impl CelPlacement {
    /// Extracts placement from a cel.
    pub fn from_cel(cel: &Cel) -> Self {
        Self {
            x: cel.x,
            y: cel.y,
            opacity: cel.opacity,
            z_index: cel.z_index,
        }
    }

    /// Writes placement into a cel.
    pub fn write_into(self, cel: &mut Cel) {
        cel.x = self.x;
        cel.y = self.y;
        cel.opacity = self.opacity;
        cel.z_index = self.z_index;
    }
}

/// A removed cel together with the content reference needed to restore it.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedCel {
    /// Original vector position.
    pub index: usize,
    /// Removed cel.
    pub cel: Cel,
    /// Content handle held by the change so revert can re-insert it after snapshot pruning.
    pub content: Option<Arc<CelContent>>,
}

/// Pixel content replacement (`baseContentId -> newContentId`).
#[derive(Clone, Debug, PartialEq)]
pub struct PixelContentDelta {
    /// Immutable base content (kept alive by the change/history entry).
    pub base_content: Arc<CelContent>,
    /// Immutable new content (kept alive by the change/history entry).
    pub new_content: Arc<CelContent>,
    /// Tile-reference difference descriptor between base and new buffers.
    pub tile_delta: TileDeltaSet,
    /// Changed pixels in content-local coordinates.
    pub dirty_region: Region,
}

impl PixelContentDelta {
    /// Builds a pixel content delta between two immutable content versions.
    pub fn new(
        base_content: Arc<CelContent>,
        new_content: Arc<CelContent>,
        dirty_region: Region,
    ) -> CoreResult<Self> {
        let tile_delta = TileDeltaSet::between(base_content.buffer(), new_content.buffer())?;
        Ok(Self {
            base_content,
            new_content,
            tile_delta,
            dirty_region,
        })
    }

    /// Base content identifier.
    pub fn base_content_id(&self) -> &ContentId {
        self.base_content.id()
    }

    /// New content identifier.
    pub fn new_content_id(&self) -> &ContentId {
        self.new_content.id()
    }

    /// Pixel format.
    pub fn format(&self) -> PixelFormat {
        self.new_content.format()
    }

    /// Content width.
    pub fn width(&self) -> u32 {
        self.new_content.width()
    }

    /// Content height.
    pub fn height(&self) -> u32 {
        self.new_content.height()
    }

    /// Conservative memory estimate for history budgeting.
    pub fn memory_size(&self) -> u64 {
        let payload =
            self.tile_delta.deltas.len() as u64 * 32 + self.dirty_region.rects().len() as u64 * 32 + 128;
        self.base_content.buffer().stored_bytes() + self.new_content.buffer().stored_bytes() + payload
    }
}

/// One structural command.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Pixel content replacement (paired with `SetCelContent` in transactions).
    PixelContentDelta(PixelContentDelta),
    /// Inserts a layer at `index` in the flat layer vector.
    AddLayer {
        /// Vector position.
        index: usize,
        /// Layer to insert.
        layer: Layer,
    },
    /// Removes a subtree of layers and all cels owned by removed layers; sibling
    /// orders of the remaining layers are compacted to `0..n-1`.
    RemoveLayer {
        /// Removed layers with their original vector positions (ascending).
        removed_layers: Vec<(usize, Layer)>,
        /// Removed cels with content handles (ascending by original index).
        removed_cels: Vec<RemovedCel>,
        /// Remaining siblings whose order was compacted after removal:
        /// `(layer_id, old_order, new_order)`.
        reordered_siblings: Vec<(LayerId, u32, u32)>,
    },
    /// Moves a layer to a new parent/order; sibling orders are normalized to `0..n-1`.
    MoveLayer {
        /// Layer being moved.
        layer_id: LayerId,
        /// Expected parent before the move.
        old_parent_id: Option<LayerId>,
        /// Expected order before the move.
        old_order: u32,
        /// New parent (must be a group or root).
        new_parent_id: Option<LayerId>,
        /// New order among siblings after the move.
        new_order: u32,
    },
    /// Renames a layer.
    RenameLayer {
        /// Target layer.
        layer_id: LayerId,
        /// Previous name.
        old_name: String,
        /// New name.
        new_name: String,
    },
    /// Replaces all layer boolean flags.
    SetLayerFlags {
        /// Target layer.
        layer_id: LayerId,
        /// Previous flags.
        old_flags: LayerFlags,
        /// New flags.
        new_flags: LayerFlags,
    },
    /// Changes layer opacity.
    SetLayerOpacity {
        /// Target layer.
        layer_id: LayerId,
        /// Previous opacity.
        old_opacity: u8,
        /// New opacity.
        new_opacity: u8,
    },
    /// Changes layer blend mode.
    SetLayerBlendMode {
        /// Target layer.
        layer_id: LayerId,
        /// Previous blend mode.
        old_blend_mode: BlendMode,
        /// New blend mode.
        new_blend_mode: BlendMode,
    },
    /// Changes layer clipping flag.
    SetLayerClipping {
        /// Target layer.
        layer_id: LayerId,
        /// Previous clipping flag.
        old_clipping: bool,
        /// New clipping flag.
        new_clipping: bool,
    },
    /// Replaces layer user data.
    SetLayerUserData {
        /// Target layer.
        layer_id: LayerId,
        /// Previous user data.
        old_user_data: Option<JsonValue>,
        /// New user data.
        new_user_data: Option<JsonValue>,
    },
    /// Inserts a frame at `index` in playback order.
    AddFrame {
        /// Vector position.
        index: usize,
        /// Frame to insert.
        frame: Frame,
    },
    /// Removes a frame and its cels.
    RemoveFrame {
        /// Vector position.
        index: usize,
        /// Removed frame.
        frame: Frame,
        /// Removed cels with content handles (ascending by original index).
        removed_cels: Vec<RemovedCel>,
    },
    /// Reorders frames to a permutation of the same ids.
    ReorderFrames {
        /// Expected frame-id order before the command.
        old_order: Vec<FrameId>,
        /// Frame-id order after the command.
        new_order: Vec<FrameId>,
    },
    /// Changes frame duration.
    SetFrameDuration {
        /// Target frame.
        frame_id: FrameId,
        /// Previous duration in ms.
        old_duration_ms: u16,
        /// New duration in ms.
        new_duration_ms: u16,
    },
    /// Inserts a cel (optionally carrying its content reference into the store).
    AddCel {
        /// Vector position.
        index: usize,
        /// Cel to insert.
        cel: Cel,
        /// Content referenced by the cel (inserted into `Document::contents` when absent).
        content: Option<Arc<CelContent>>,
    },
    /// Removes a cel.
    RemoveCel {
        /// Vector position.
        index: usize,
        /// Removed cel.
        cel: Cel,
        /// Content handle held so revert can restore content after pruning.
        content: Option<Arc<CelContent>>,
    },
    /// Replaces the content id of an existing cel.
    SetCelContent {
        /// Target layer.
        layer_id: LayerId,
        /// Target frame.
        frame_id: FrameId,
        /// Expected previous content id.
        old_content_id: ContentId,
        /// New content id.
        new_content_id: ContentId,
        /// Optional new content reference to insert into the document store when absent.
        content: Option<Arc<CelContent>>,
        /// Optional previous content reference to re-insert on revert after pruning.
        old_content: Option<Arc<CelContent>>,
    },
    /// Replaces placement fields of an existing cel.
    SetCelPlacement {
        /// Target layer.
        layer_id: LayerId,
        /// Target frame.
        frame_id: FrameId,
        /// Previous placement.
        old_placement: CelPlacement,
        /// New placement.
        new_placement: CelPlacement,
    },
    /// Inserts a tag.
    AddTag {
        /// Vector position.
        index: usize,
        /// Tag to insert.
        tag: FrameTag,
    },
    /// Removes a tag.
    RemoveTag {
        /// Vector position.
        index: usize,
        /// Removed tag.
        tag: FrameTag,
    },
    /// Replaces a tag by id.
    UpdateTag {
        /// Target tag id.
        tag_id: TagId,
        /// Previous tag value.
        old_tag: Box<FrameTag>,
        /// New tag value.
        new_tag: Box<FrameTag>,
    },
    /// Inserts a palette into `PaletteSet::palettes`.
    AddPalette {
        /// Vector position.
        index: usize,
        /// Palette to insert.
        palette: Palette,
    },
    /// Removes a palette from `PaletteSet::palettes`.
    RemovePalette {
        /// Vector position.
        index: usize,
        /// Removed palette.
        palette: Palette,
    },
    /// Replaces a palette with the same id.
    SetPalette {
        /// Target palette id.
        palette_id: PaletteId,
        /// Previous palette value.
        old_palette: Box<Palette>,
        /// New palette value.
        new_palette: Box<Palette>,
    },
    /// Changes the optional active palette hint.
    SetActivePalette {
        /// Previous active palette id.
        old_active: Option<PaletteId>,
        /// New active palette id.
        new_active: Option<PaletteId>,
    },
    /// Replaces the document selection mask.
    SetSelection {
        /// Previous selection.
        old_selection: Box<Selection>,
        /// New selection.
        new_selection: Box<Selection>,
    },
}

fn mismatch(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::HistoryStateMismatch, message)
}

fn check_eq<T: PartialEq + std::fmt::Debug>(actual: &T, expected: &T, what: &str) -> CoreResult<()> {
    if actual != expected {
        return Err(mismatch(format!("{what} does not match the expected state"))
            .with_details(JsonValue::object([("field", what.into())])));
    }
    Ok(())
}

fn layer_index(document: &Document, layer_id: &LayerId) -> CoreResult<usize> {
    document
        .sprite
        .layers
        .iter()
        .position(|layer| &layer.id == layer_id)
        .ok_or_else(|| {
            mismatch(format!("Layer {layer_id} not found"))
                .with_details(JsonValue::object([("layerId", layer_id.as_str().into())]))
        })
}

fn frame_index(document: &Document, frame_id: &FrameId) -> CoreResult<usize> {
    document
        .sprite
        .frames
        .iter()
        .position(|frame| &frame.id == frame_id)
        .ok_or_else(|| {
            mismatch(format!("Frame {frame_id} not found"))
                .with_details(JsonValue::object([("frameId", frame_id.as_str().into())]))
        })
}

fn cel_index(document: &Document, layer_id: &LayerId, frame_id: &FrameId) -> CoreResult<usize> {
    document
        .sprite
        .cels
        .iter()
        .position(|cel| &cel.layer_id == layer_id && &cel.frame_id == frame_id)
        .ok_or_else(|| {
            mismatch(format!("Cel ({layer_id}, {frame_id}) not found")).with_details(JsonValue::object([
                ("layerId", layer_id.as_str().into()),
                ("frameId", frame_id.as_str().into()),
            ]))
        })
}

fn tag_index(document: &Document, tag_id: &TagId) -> CoreResult<usize> {
    document
        .sprite
        .tags
        .iter()
        .position(|tag| &tag.id == tag_id)
        .ok_or_else(|| {
            mismatch(format!("Tag {tag_id} not found"))
                .with_details(JsonValue::object([("tagId", tag_id.as_str().into())]))
        })
}

fn palette_index(document: &Document, palette_id: &PaletteId) -> CoreResult<usize> {
    document
        .sprite
        .palette_set
        .palettes
        .iter()
        .position(|palette| &palette.id == palette_id)
        .ok_or_else(|| {
            mismatch(format!("Palette {palette_id} not found"))
                .with_details(JsonValue::object([("paletteId", palette_id.as_str().into())]))
        })
}

fn insert_at<T>(vec: &mut Vec<T>, index: usize, value: T, what: &str) -> CoreResult<()> {
    if index > vec.len() {
        return Err(mismatch(format!(
            "Cannot insert {what} at index {index}; length is {}",
            vec.len()
        )));
    }
    vec.insert(index, value);
    Ok(())
}

fn remove_at<T: PartialEq + std::fmt::Debug>(
    vec: &mut Vec<T>,
    index: usize,
    expected: &T,
    what: &str,
) -> CoreResult<()> {
    let Some(actual) = vec.get(index) else {
        return Err(mismatch(format!(
            "Cannot remove {what} at index {index}; length is {}",
            vec.len()
        )));
    };
    check_eq(actual, expected, what)?;
    vec.remove(index);
    Ok(())
}

fn remove_many<T: Clone + PartialEq + std::fmt::Debug>(
    vec: &mut Vec<T>,
    items: &[(usize, T)],
    what: &str,
) -> CoreResult<()> {
    let mut sorted = items.to_vec();
    sorted.sort_by_key(|item| std::cmp::Reverse(item.0));
    for (index, expected) in sorted {
        let Some(actual) = vec.get(index) else {
            return Err(mismatch(format!(
                "Cannot remove {what} at index {index}; length is {}",
                vec.len()
            )));
        };
        check_eq(actual, &expected, what)?;
        vec.remove(index);
    }
    Ok(())
}

fn insert_many<T: Clone>(vec: &mut Vec<T>, items: &[(usize, T)], what: &str) -> CoreResult<()> {
    let mut sorted = items.to_vec();
    sorted.sort_by_key(|(index, _)| *index);
    for (index, value) in sorted {
        insert_at(vec, index, value, what)?;
    }
    Ok(())
}

fn remove_many_cels(vec: &mut Vec<Cel>, items: &[RemovedCel], what: &str) -> CoreResult<()> {
    let mut sorted: Vec<&RemovedCel> = items.iter().collect();
    sorted.sort_by_key(|item| std::cmp::Reverse(item.index));
    for item in sorted {
        let Some(actual) = vec.get(item.index) else {
            return Err(mismatch(format!(
                "Cannot remove {what} at index {}; length is {}",
                item.index,
                vec.len()
            )));
        };
        check_eq(actual, &item.cel, what)?;
        vec.remove(item.index);
    }
    Ok(())
}

fn insert_many_cels(document: &mut Document, items: &[RemovedCel], what: &str) -> CoreResult<()> {
    let mut sorted: Vec<&RemovedCel> = items.iter().collect();
    sorted.sort_by_key(|item| item.index);
    for item in sorted {
        if let Some(content) = &item.content {
            if !document.contents.contains(content.id()) {
                document.contents.insert_shared(Arc::clone(content));
            }
        }
        insert_at(&mut document.sprite.cels, item.index, item.cel.clone(), what)?;
    }
    Ok(())
}

fn reorder_layer_siblings(
    document: &mut Document,
    reorders: &[(LayerId, u32, u32)],
    forward: bool,
) -> CoreResult<()> {
    for (layer_id, old_order, new_order) in reorders {
        let index = layer_index(document, layer_id)?;
        let layer = &mut document.sprite.layers[index];
        let (expected, actual) = if forward {
            (*old_order, *new_order)
        } else {
            (*new_order, *old_order)
        };
        check_eq(&layer.order, &expected, "layer.order")?;
        layer.order = actual;
    }
    Ok(())
}

fn move_layer_impl(
    document: &mut Document,
    layer_id: &LayerId,
    expected_parent_id: &Option<LayerId>,
    expected_order: u32,
    new_parent_id: &Option<LayerId>,
    new_order: u32,
) -> CoreResult<()> {
    let target_index = layer_index(document, layer_id)?;
    {
        let layer = &document.sprite.layers[target_index];
        if &layer.parent_id != expected_parent_id || layer.order != expected_order {
            return Err(
                mismatch(format!("Layer {layer_id} is not at the expected parent/order")).with_details(
                    JsonValue::object([
                        ("layerId", layer_id.as_str().into()),
                        (
                            "expectedParent",
                            expected_parent_id
                                .as_ref()
                                .map_or(JsonValue::Null, |id| id.as_str().into()),
                        ),
                        ("expectedOrder", expected_order.into()),
                    ]),
                ),
            );
        }
    }
    if let Some(parent_id) = new_parent_id {
        if parent_id == layer_id {
            return Err(CoreError::new(
                ErrorCode::GraphCycle,
                "A layer cannot be moved into itself",
            ));
        }
        let parent_idx = layer_index(document, parent_id)?;
        if document.sprite.layers[parent_idx].kind != LayerKind::Group {
            return Err(mismatch(format!("New parent {parent_id} is not a group layer")));
        }
        // Walk up from the new parent and reject moving into a descendant.
        let mut cursor = Some(parent_id.clone());
        let mut guard = 0usize;
        while let Some(current) = cursor {
            if &current == layer_id {
                return Err(CoreError::new(
                    ErrorCode::GraphCycle,
                    "A layer cannot be moved into its own descendant",
                ));
            }
            guard += 1;
            if guard > document.sprite.layers.len() + 1 {
                break;
            }
            cursor = document
                .sprite
                .layers
                .iter()
                .find(|layer| layer.id == current)
                .and_then(|layer| layer.parent_id.clone());
        }
    }

    // Recompute old siblings (without target) and normalise their orders when parent changes.
    if expected_parent_id != new_parent_id {
        let mut old_siblings: Vec<usize> = document
            .sprite
            .layers
            .iter()
            .enumerate()
            .filter(|(index, layer)| *index != target_index && &layer.parent_id == expected_parent_id)
            .map(|(index, _)| index)
            .collect();
        old_siblings.sort_by(|&a, &b| {
            let la = &document.sprite.layers[a];
            let lb = &document.sprite.layers[b];
            (la.order, la.id.as_str()).cmp(&(lb.order, lb.id.as_str()))
        });
        for (order, index) in old_siblings.into_iter().enumerate() {
            document.sprite.layers[index].order = order as u32;
        }
    }

    // Build new sibling sequence (without target), insert target at new_order.
    let mut new_siblings: Vec<usize> = document
        .sprite
        .layers
        .iter()
        .enumerate()
        .filter(|(index, layer)| *index != target_index && &layer.parent_id == new_parent_id)
        .map(|(index, _)| index)
        .collect();
    new_siblings.sort_by(|&a, &b| {
        let la = &document.sprite.layers[a];
        let lb = &document.sprite.layers[b];
        (la.order, la.id.as_str()).cmp(&(lb.order, lb.id.as_str()))
    });
    if new_order as usize > new_siblings.len() {
        return Err(mismatch(format!(
            "Cannot move layer to order {new_order}; target parent has {} siblings",
            new_siblings.len()
        )));
    }
    let insert_at_pos = new_order as usize;
    for (order, index) in new_siblings.into_iter().enumerate() {
        let assigned = if order < insert_at_pos { order } else { order + 1 };
        document.sprite.layers[index].order = assigned as u32;
    }
    document.sprite.layers[target_index].parent_id = new_parent_id.clone();
    document.sprite.layers[target_index].order = new_order;
    Ok(())
}

fn reorder_frames_impl(document: &mut Document, expected: &[FrameId], target: &[FrameId]) -> CoreResult<()> {
    let current: Vec<FrameId> = document
        .sprite
        .frames
        .iter()
        .map(|frame| frame.id.clone())
        .collect();
    if current.as_slice() != expected {
        return Err(mismatch("Frame order does not match the expected state"));
    }
    if target.len() != current.len() {
        return Err(mismatch("Reordered frame list must contain the same frames"));
    }
    let mut frames = Vec::with_capacity(target.len());
    let mut used = BTreeSet::new();
    for frame_id in target {
        if !used.insert(frame_id.clone()) {
            return Err(mismatch("Reordered frame list contains duplicate ids"));
        }
        let Some(frame) = document.sprite.frames.iter().find(|frame| &frame.id == frame_id) else {
            return Err(mismatch(format!(
                "Reordered frame list references unknown frame {frame_id}"
            )));
        };
        frames.push(frame.clone());
    }
    document.sprite.frames = frames;
    Ok(())
}

impl Change {
    /// Applies this change to `document`. On error the document is unchanged:
    /// the change is applied to a working clone and committed only on success.
    pub fn apply(&self, document: &mut Document) -> CoreResult<()> {
        let mut working = document.clone();
        self.apply_in_place(&mut working)?;
        *document = working;
        Ok(())
    }

    /// Applies this change directly to `document` without an atomicity guard.
    ///
    /// Callers must pass a disposable working clone (`ChangeSet`, staging
    /// overlay, history engine). A failed in-place apply may leave a partially
    /// mutated document; the clone is discarded by the caller.
    pub(crate) fn apply_in_place(&self, document: &mut Document) -> CoreResult<()> {
        match self {
            Change::PixelContentDelta(delta) => {
                if !document.contents.contains(delta.new_content_id()) {
                    document.contents.insert_shared(Arc::clone(&delta.new_content));
                }
                Ok(())
            }
            Change::AddLayer { index, layer } => {
                if document
                    .sprite
                    .layers
                    .iter()
                    .any(|existing| existing.id == layer.id)
                {
                    return Err(mismatch(format!("Layer {} already exists", layer.id)));
                }
                insert_at(&mut document.sprite.layers, *index, layer.clone(), "layer")
            }
            Change::RemoveLayer {
                removed_layers,
                removed_cels,
                reordered_siblings,
            } => {
                remove_many_cels(&mut document.sprite.cels, removed_cels, "cel")?;
                remove_many(&mut document.sprite.layers, removed_layers, "layer")?;
                reorder_layer_siblings(document, reordered_siblings, true)
            }
            Change::MoveLayer {
                layer_id,
                old_parent_id,
                old_order,
                new_parent_id,
                new_order,
            } => move_layer_impl(
                document,
                layer_id,
                old_parent_id,
                *old_order,
                new_parent_id,
                *new_order,
            ),
            Change::RenameLayer {
                layer_id,
                old_name,
                new_name,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.name, old_name, "layer.name")?;
                layer.name = new_name.clone();
                Ok(())
            }
            Change::SetLayerFlags {
                layer_id,
                old_flags,
                new_flags,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.flags, old_flags, "layer.flags")?;
                layer.flags = *new_flags;
                Ok(())
            }
            Change::SetLayerOpacity {
                layer_id,
                old_opacity,
                new_opacity,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.opacity, old_opacity, "layer.opacity")?;
                layer.opacity = *new_opacity;
                Ok(())
            }
            Change::SetLayerBlendMode {
                layer_id,
                old_blend_mode,
                new_blend_mode,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.blend_mode, old_blend_mode, "layer.blendMode")?;
                layer.blend_mode = *new_blend_mode;
                Ok(())
            }
            Change::SetLayerClipping {
                layer_id,
                old_clipping,
                new_clipping,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.clipping, old_clipping, "layer.clipping")?;
                layer.clipping = *new_clipping;
                Ok(())
            }
            Change::SetLayerUserData {
                layer_id,
                old_user_data,
                new_user_data,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.user_data, old_user_data, "layer.userData")?;
                layer.user_data = new_user_data.clone();
                Ok(())
            }
            Change::AddFrame { index, frame } => {
                if document
                    .sprite
                    .frames
                    .iter()
                    .any(|existing| existing.id == frame.id)
                {
                    return Err(mismatch(format!("Frame {} already exists", frame.id)));
                }
                insert_at(&mut document.sprite.frames, *index, frame.clone(), "frame")
            }
            Change::RemoveFrame {
                index,
                frame,
                removed_cels,
            } => {
                remove_many_cels(&mut document.sprite.cels, removed_cels, "cel")?;
                remove_at(&mut document.sprite.frames, *index, frame, "frame")
            }
            Change::ReorderFrames { old_order, new_order } => {
                reorder_frames_impl(document, old_order, new_order)
            }
            Change::SetFrameDuration {
                frame_id,
                old_duration_ms,
                new_duration_ms,
            } => {
                let index = frame_index(document, frame_id)?;
                let frame = &mut document.sprite.frames[index];
                check_eq(&frame.duration_ms, old_duration_ms, "frame.durationMs")?;
                frame.duration_ms = *new_duration_ms;
                Ok(())
            }
            Change::AddCel { index, cel, content } => {
                if document
                    .sprite
                    .cels
                    .iter()
                    .any(|existing| existing.key() == cel.key())
                {
                    return Err(mismatch(format!(
                        "Cel ({}, {}) already exists",
                        cel.layer_id, cel.frame_id
                    )));
                }
                if let Some(content) = content {
                    if !document.contents.contains(content.id()) {
                        document.contents.insert_shared(Arc::clone(content));
                    }
                }
                insert_at(&mut document.sprite.cels, *index, cel.clone(), "cel")
            }
            Change::RemoveCel { index, cel, .. } => remove_at(&mut document.sprite.cels, *index, cel, "cel"),
            Change::SetCelContent {
                layer_id,
                frame_id,
                old_content_id,
                new_content_id,
                content,
                old_content: _,
            } => {
                let index = cel_index(document, layer_id, frame_id)?;
                let cel = &mut document.sprite.cels[index];
                check_eq(&cel.content_id, old_content_id, "cel.contentId")?;
                if let Some(content) = content {
                    if !document.contents.contains(content.id()) {
                        document.contents.insert_shared(Arc::clone(content));
                    }
                }
                cel.content_id = new_content_id.clone();
                Ok(())
            }
            Change::SetCelPlacement {
                layer_id,
                frame_id,
                old_placement,
                new_placement,
            } => {
                let index = cel_index(document, layer_id, frame_id)?;
                let cel = &mut document.sprite.cels[index];
                let current = CelPlacement::from_cel(cel);
                check_eq(&current, old_placement, "cel.placement")?;
                new_placement.write_into(cel);
                Ok(())
            }
            Change::AddTag { index, tag } => {
                if document.sprite.tags.iter().any(|existing| existing.id == tag.id) {
                    return Err(mismatch(format!("Tag {} already exists", tag.id)));
                }
                insert_at(&mut document.sprite.tags, *index, tag.clone(), "tag")
            }
            Change::RemoveTag { index, tag } => remove_at(&mut document.sprite.tags, *index, tag, "tag"),
            Change::UpdateTag {
                tag_id,
                old_tag,
                new_tag,
            } => {
                let index = tag_index(document, tag_id)?;
                check_eq(&document.sprite.tags[index], old_tag.as_ref(), "tag")?;
                if new_tag.id != *tag_id {
                    return Err(mismatch("UpdateTag cannot change the tag id"));
                }
                document.sprite.tags[index] = new_tag.as_ref().clone();
                Ok(())
            }
            Change::AddPalette { index, palette } => {
                if document
                    .sprite
                    .palette_set
                    .palettes
                    .iter()
                    .any(|existing| existing.id == palette.id)
                {
                    return Err(mismatch(format!("Palette {} already exists", palette.id)));
                }
                insert_at(
                    &mut document.sprite.palette_set.palettes,
                    *index,
                    palette.clone(),
                    "palette",
                )
            }
            Change::RemovePalette { index, palette } => remove_at(
                &mut document.sprite.palette_set.palettes,
                *index,
                palette,
                "palette",
            ),
            Change::SetPalette {
                palette_id,
                old_palette,
                new_palette,
            } => {
                let index = palette_index(document, palette_id)?;
                check_eq(
                    &document.sprite.palette_set.palettes[index],
                    old_palette.as_ref(),
                    "palette",
                )?;
                if new_palette.id != *palette_id {
                    return Err(mismatch("SetPalette cannot change the palette id"));
                }
                document.sprite.palette_set.palettes[index] = new_palette.as_ref().clone();
                Ok(())
            }
            Change::SetActivePalette {
                old_active,
                new_active,
            } => {
                check_eq(
                    &document.sprite.palette_set.active_palette_id,
                    old_active,
                    "activePaletteId",
                )?;
                document.sprite.palette_set.active_palette_id = new_active.clone();
                Ok(())
            }
            Change::SetSelection {
                old_selection,
                new_selection,
            } => {
                check_eq(&document.selection, old_selection.as_ref(), "selection")?;
                document.selection = new_selection.as_ref().clone();
                Ok(())
            }
        }
    }

    /// Reverts this change on `document`. On error the document is unchanged
    /// (the change is reverted on a working clone and committed only on success).
    pub fn revert(&self, document: &mut Document) -> CoreResult<()> {
        let mut working = document.clone();
        self.revert_in_place(&mut working)?;
        *document = working;
        Ok(())
    }

    /// Reverts this change directly to `document` without an atomicity guard.
    ///
    /// Callers must pass a disposable working clone (`ChangeSet`, history engine).
    pub(crate) fn revert_in_place(&self, document: &mut Document) -> CoreResult<()> {
        match self {
            Change::PixelContentDelta(delta) => {
                if !document.contents.contains(delta.base_content_id()) {
                    document.contents.insert_shared(Arc::clone(&delta.base_content));
                }
                Ok(())
            }
            Change::AddLayer { index, layer } => {
                remove_at(&mut document.sprite.layers, *index, layer, "layer")
            }
            Change::RemoveLayer {
                removed_layers,
                removed_cels,
                reordered_siblings,
            } => {
                reorder_layer_siblings(document, reordered_siblings, false)?;
                insert_many(&mut document.sprite.layers, removed_layers, "layer")?;
                insert_many_cels(document, removed_cels, "cel")
            }
            Change::MoveLayer {
                layer_id,
                old_parent_id,
                old_order,
                new_parent_id,
                new_order,
            } => move_layer_impl(
                document,
                layer_id,
                new_parent_id,
                *new_order,
                old_parent_id,
                *old_order,
            ),
            Change::RenameLayer {
                layer_id,
                old_name,
                new_name,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.name, new_name, "layer.name")?;
                layer.name = old_name.clone();
                Ok(())
            }
            Change::SetLayerFlags {
                layer_id,
                old_flags,
                new_flags,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.flags, new_flags, "layer.flags")?;
                layer.flags = *old_flags;
                Ok(())
            }
            Change::SetLayerOpacity {
                layer_id,
                old_opacity,
                new_opacity,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.opacity, new_opacity, "layer.opacity")?;
                layer.opacity = *old_opacity;
                Ok(())
            }
            Change::SetLayerBlendMode {
                layer_id,
                old_blend_mode,
                new_blend_mode,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.blend_mode, new_blend_mode, "layer.blendMode")?;
                layer.blend_mode = *old_blend_mode;
                Ok(())
            }
            Change::SetLayerClipping {
                layer_id,
                old_clipping,
                new_clipping,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.clipping, new_clipping, "layer.clipping")?;
                layer.clipping = *old_clipping;
                Ok(())
            }
            Change::SetLayerUserData {
                layer_id,
                old_user_data,
                new_user_data,
            } => {
                let index = layer_index(document, layer_id)?;
                let layer = &mut document.sprite.layers[index];
                check_eq(&layer.user_data, new_user_data, "layer.userData")?;
                layer.user_data = old_user_data.clone();
                Ok(())
            }
            Change::AddFrame { index, frame } => {
                remove_at(&mut document.sprite.frames, *index, frame, "frame")
            }
            Change::RemoveFrame {
                index,
                frame,
                removed_cels,
            } => {
                insert_at(&mut document.sprite.frames, *index, frame.clone(), "frame")?;
                insert_many_cels(document, removed_cels, "cel")
            }
            Change::ReorderFrames { old_order, new_order } => {
                reorder_frames_impl(document, new_order, old_order)
            }
            Change::SetFrameDuration {
                frame_id,
                old_duration_ms,
                new_duration_ms,
            } => {
                let index = frame_index(document, frame_id)?;
                let frame = &mut document.sprite.frames[index];
                check_eq(&frame.duration_ms, new_duration_ms, "frame.durationMs")?;
                frame.duration_ms = *old_duration_ms;
                Ok(())
            }
            Change::AddCel { index, cel, .. } => remove_at(&mut document.sprite.cels, *index, cel, "cel"),
            Change::RemoveCel { index, cel, content } => {
                if let Some(content) = content {
                    if !document.contents.contains(content.id()) {
                        document.contents.insert_shared(Arc::clone(content));
                    }
                }
                insert_at(&mut document.sprite.cels, *index, cel.clone(), "cel")
            }
            Change::SetCelContent {
                layer_id,
                frame_id,
                old_content_id,
                new_content_id,
                content: _,
                old_content,
            } => {
                let index = cel_index(document, layer_id, frame_id)?;
                let cel = &mut document.sprite.cels[index];
                check_eq(&cel.content_id, new_content_id, "cel.contentId")?;
                if let Some(old_content) = old_content {
                    if !document.contents.contains(old_content.id()) {
                        document.contents.insert_shared(Arc::clone(old_content));
                    }
                }
                cel.content_id = old_content_id.clone();
                Ok(())
            }
            Change::SetCelPlacement {
                layer_id,
                frame_id,
                old_placement,
                new_placement,
            } => {
                let index = cel_index(document, layer_id, frame_id)?;
                let cel = &mut document.sprite.cels[index];
                let current = CelPlacement::from_cel(cel);
                check_eq(&current, new_placement, "cel.placement")?;
                old_placement.write_into(cel);
                Ok(())
            }
            Change::AddTag { index, tag } => remove_at(&mut document.sprite.tags, *index, tag, "tag"),
            Change::RemoveTag { index, tag } => {
                insert_at(&mut document.sprite.tags, *index, tag.clone(), "tag")
            }
            Change::UpdateTag {
                tag_id,
                old_tag,
                new_tag,
            } => {
                let index = tag_index(document, tag_id)?;
                check_eq(&document.sprite.tags[index], new_tag.as_ref(), "tag")?;
                document.sprite.tags[index] = old_tag.as_ref().clone();
                Ok(())
            }
            Change::AddPalette { index, palette } => remove_at(
                &mut document.sprite.palette_set.palettes,
                *index,
                palette,
                "palette",
            ),
            Change::RemovePalette { index, palette } => insert_at(
                &mut document.sprite.palette_set.palettes,
                *index,
                palette.clone(),
                "palette",
            ),
            Change::SetPalette {
                palette_id,
                old_palette,
                new_palette,
            } => {
                let index = palette_index(document, palette_id)?;
                check_eq(
                    &document.sprite.palette_set.palettes[index],
                    new_palette.as_ref(),
                    "palette",
                )?;
                document.sprite.palette_set.palettes[index] = old_palette.as_ref().clone();
                Ok(())
            }
            Change::SetActivePalette {
                old_active,
                new_active,
            } => {
                check_eq(
                    &document.sprite.palette_set.active_palette_id,
                    new_active,
                    "activePaletteId",
                )?;
                document.sprite.palette_set.active_palette_id = old_active.clone();
                Ok(())
            }
            Change::SetSelection {
                old_selection,
                new_selection,
            } => {
                check_eq(&document.selection, new_selection.as_ref(), "selection")?;
                document.selection = old_selection.as_ref().clone();
                Ok(())
            }
        }
    }

    /// Conservative memory estimate in bytes (payload + content tiles).
    pub fn memory_size(&self) -> u64 {
        let base = std::mem::size_of::<Self>() as u64;
        match self {
            Change::PixelContentDelta(delta) => delta.memory_size(),
            Change::AddLayer { layer, .. } => {
                base + layer.name.len() as u64 + layer.user_data.as_ref().map_or(0, json_len)
            }
            Change::RemoveLayer {
                removed_layers,
                removed_cels,
                ..
            } => {
                base + removed_layers
                    .iter()
                    .map(|(_, layer)| {
                        160 + layer.name.len() as u64 + layer.user_data.as_ref().map_or(0, json_len)
                    })
                    .sum::<u64>()
                    + removed_cels
                        .iter()
                        .map(|item| {
                            80 + item
                                .content
                                .as_ref()
                                .map_or(0, |content| content.buffer().stored_bytes())
                        })
                        .sum::<u64>()
            }
            Change::MoveLayer { .. } => base + 64,
            Change::RenameLayer {
                old_name, new_name, ..
            } => base + old_name.len() as u64 + new_name.len() as u64,
            Change::SetLayerUserData {
                old_user_data,
                new_user_data,
                ..
            } => {
                base + old_user_data.as_ref().map_or(0, json_len) + new_user_data.as_ref().map_or(0, json_len)
            }
            Change::AddFrame { .. }
            | Change::SetFrameDuration { .. }
            | Change::SetCelPlacement { .. }
            | Change::SetLayerFlags { .. }
            | Change::SetLayerOpacity { .. }
            | Change::SetLayerBlendMode { .. }
            | Change::SetLayerClipping { .. }
            | Change::SetActivePalette { .. } => base + 32,
            Change::SetCelContent {
                content, old_content, ..
            } => {
                base + 48
                    + content
                        .as_ref()
                        .map_or(0, |content| content.buffer().stored_bytes())
                    + old_content
                        .as_ref()
                        .map_or(0, |content| content.buffer().stored_bytes())
            }
            Change::RemoveFrame { removed_cels, .. } => {
                base + 48
                    + removed_cels
                        .iter()
                        .map(|item| {
                            80 + item
                                .content
                                .as_ref()
                                .map_or(0, |content| content.buffer().stored_bytes())
                        })
                        .sum::<u64>()
            }
            Change::ReorderFrames { old_order, new_order } => {
                base + (old_order.len() + new_order.len()) as u64 * 48
            }
            Change::AddCel { content, .. } => {
                base + 64
                    + content
                        .as_ref()
                        .map_or(0, |content| content.buffer().stored_bytes())
            }
            Change::RemoveCel { content, .. } => {
                base + 64
                    + content
                        .as_ref()
                        .map_or(0, |content| content.buffer().stored_bytes())
            }
            Change::AddTag { tag, .. } | Change::RemoveTag { tag, .. } => {
                base + 128 + tag.name.len() as u64 + tag.user_data.as_ref().map_or(0, json_len)
            }
            Change::UpdateTag { old_tag, new_tag, .. } => {
                base + 128
                    + old_tag.name.len() as u64
                    + new_tag.name.len() as u64
                    + old_tag.user_data.as_ref().map_or(0, json_len)
                    + new_tag.user_data.as_ref().map_or(0, json_len)
            }
            Change::AddPalette { palette, .. } | Change::RemovePalette { palette, .. } => {
                base + palette_size(palette)
            }
            Change::SetPalette {
                old_palette,
                new_palette,
                ..
            } => base + palette_size(old_palette) + palette_size(new_palette),
            Change::SetSelection {
                old_selection,
                new_selection,
            } => base + (old_selection.mask.words().len() + new_selection.mask.words().len()) as u64 * 8 + 64,
        }
    }

    /// Returns `true` for `SetSelection` (ephemeral, does not affect saved state hash).
    pub fn is_selection_only(&self) -> bool {
        matches!(self, Change::SetSelection { .. })
    }
}

fn json_len(value: &JsonValue) -> u64 {
    value.to_json_string().len() as u64
}

fn palette_size(palette: &Palette) -> u64 {
    let mut size = 96 + palette.entries.len() as u64 * 40;
    if let Some(name) = &palette.name {
        size += name.len() as u64;
    }
    if let Some(source) = &palette.source {
        size += source.len() as u64;
    }
    for entry in &palette.entries {
        if let Some(name) = &entry.name {
            size += name.len() as u64;
        }
    }
    size
}

/// Regions/entities affected by a change set (used for cache invalidation and events).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirtySummary {
    /// Affected layers.
    pub layer_ids: BTreeSet<LayerId>,
    /// Affected frames.
    pub frame_ids: BTreeSet<FrameId>,
    /// Affected pixels in canvas coordinates (may be empty for structural changes).
    pub region: Region,
    /// Frames whose whole scene must be invalidated.
    pub full_frames: BTreeSet<FrameId>,
    /// Layer tree/structure changed (or changes affecting all frames).
    pub structure_changed: bool,
    /// Palette set changed.
    pub palette_changed: bool,
    /// Selection changed (does not affect render cache).
    pub selection_changed: bool,
}

impl DirtySummary {
    /// Empty dirty summary.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Returns `true` if nothing is marked dirty.
    pub fn is_empty(&self) -> bool {
        self.layer_ids.is_empty()
            && self.frame_ids.is_empty()
            && self.region.is_empty()
            && self.full_frames.is_empty()
            && !self.structure_changed
            && !self.palette_changed
            && !self.selection_changed
    }

    /// Merges another dirty summary into this one.
    pub fn merge(&mut self, other: &DirtySummary) {
        self.layer_ids.extend(other.layer_ids.iter().cloned());
        self.frame_ids.extend(other.frame_ids.iter().cloned());
        self.region = self.region.union(&other.region);
        self.full_frames.extend(other.full_frames.iter().cloned());
        self.structure_changed |= other.structure_changed;
        self.palette_changed |= other.palette_changed;
        self.selection_changed |= other.selection_changed;
    }

    /// Adds an affected frame as a full-frame invalidation.
    pub fn mark_full_frame(&mut self, frame_id: &FrameId) {
        self.frame_ids.insert(frame_id.clone());
        self.full_frames.insert(frame_id.clone());
    }

    /// Combined canvas bounding rectangle of `region`, if non-empty and representable.
    pub fn region_bounds(&self) -> Option<Rect> {
        self.region.bounds().and_then(|rect| rect.to_rect())
    }
}

/// Short human/audit summary of a change set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSummary {
    /// Tool/operation ids contributing to the change.
    pub tool_ids: Vec<String>,
    /// Approximate number of changed pixels.
    pub pixel_count: Option<u64>,
    /// Bounding box of changed pixels in canvas coordinates.
    pub bounds: Option<Rect>,
    /// Affected layers.
    pub layers: Vec<LayerId>,
    /// Affected frames.
    pub frames: Vec<FrameId>,
}

/// Ordered set of changes committed atomically.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSet {
    /// Changes in application order.
    pub changes: Vec<Change>,
    /// Dirty summary for events/cache invalidation.
    pub dirty: DirtySummary,
    /// Summary for labels/audit.
    pub summary: ChangeSummary,
    /// `false` only for selection-only change sets.
    pub affects_content: bool,
    /// `true` if any pixel content changed.
    pub contains_pixel_changes: bool,
    /// `true` if the change set contains no changes (or was explicitly neutralized).
    pub no_op: bool,
}

impl Default for ChangeSet {
    fn default() -> Self {
        Self::empty()
    }
}

impl ChangeSet {
    /// Empty no-op change set.
    pub fn empty() -> Self {
        Self {
            changes: Vec::new(),
            dirty: DirtySummary::empty(),
            summary: ChangeSummary::default(),
            affects_content: false,
            contains_pixel_changes: false,
            no_op: true,
        }
    }

    /// Builds a change set from changes and derives flags plus an approximate dirty summary.
    pub fn from_changes(changes: Vec<Change>) -> Self {
        let mut dirty = DirtySummary::empty();
        let mut summary = ChangeSummary::default();
        let mut contains_pixel = false;
        let mut has_non_selection = false;
        let mut pixel_rects: Vec<IntRect> = Vec::new();
        for change in &changes {
            match change {
                Change::PixelContentDelta(delta) => {
                    contains_pixel = true;
                    has_non_selection = true;
                    pixel_rects.extend(delta.dirty_region.rects().iter().copied());
                }
                Change::SetSelection {
                    old_selection,
                    new_selection,
                } => {
                    dirty.selection_changed = true;
                    // Selection diffs do not contribute layer/frame/pixel dirt.
                    let _ = (old_selection, new_selection);
                }
                Change::SetCelContent {
                    layer_id, frame_id, ..
                }
                | Change::SetCelPlacement {
                    layer_id, frame_id, ..
                } => {
                    has_non_selection = true;
                    dirty.layer_ids.insert(layer_id.clone());
                    dirty.frame_ids.insert(frame_id.clone());
                }
                Change::AddCel { cel, .. } | Change::RemoveCel { cel, .. } => {
                    has_non_selection = true;
                    dirty.layer_ids.insert(cel.layer_id.clone());
                    dirty.frame_ids.insert(cel.frame_id.clone());
                }
                Change::SetLayerOpacity { layer_id, .. }
                | Change::SetLayerBlendMode { layer_id, .. }
                | Change::SetLayerFlags { layer_id, .. }
                | Change::SetLayerClipping { layer_id, .. } => {
                    has_non_selection = true;
                    dirty.layer_ids.insert(layer_id.clone());
                }
                Change::SetLayerUserData { .. } | Change::RenameLayer { .. } => {
                    has_non_selection = true;
                }
                Change::AddLayer { layer, .. } => {
                    has_non_selection = true;
                    dirty.structure_changed = true;
                    dirty.layer_ids.insert(layer.id.clone());
                }
                Change::MoveLayer { .. } => {
                    has_non_selection = true;
                    dirty.structure_changed = true;
                }
                Change::RemoveLayer { removed_layers, .. } => {
                    has_non_selection = true;
                    dirty.structure_changed = true;
                    dirty
                        .layer_ids
                        .extend(removed_layers.iter().map(|(_, layer)| layer.id.clone()));
                }
                Change::AddFrame { .. }
                | Change::RemoveFrame { .. }
                | Change::ReorderFrames { .. }
                | Change::SetFrameDuration { .. } => {
                    has_non_selection = true;
                    dirty.structure_changed = true;
                }
                Change::AddTag { .. } | Change::RemoveTag { .. } | Change::UpdateTag { .. } => {
                    has_non_selection = true;
                }
                Change::AddPalette { .. }
                | Change::RemovePalette { .. }
                | Change::SetPalette { .. }
                | Change::SetActivePalette { .. } => {
                    has_non_selection = true;
                    dirty.palette_changed = true;
                }
            }
        }
        if !pixel_rects.is_empty() {
            dirty.region = Region::from_int_rects(pixel_rects);
            summary.bounds = dirty.region_bounds();
        }
        summary.layers = dirty.layer_ids.iter().cloned().collect();
        summary.frames = dirty.frame_ids.iter().cloned().collect();
        let no_op = changes.is_empty();
        Self {
            changes,
            dirty,
            summary,
            affects_content: has_non_selection,
            contains_pixel_changes: contains_pixel,
            no_op,
        }
    }

    /// Applies all changes in order. The operation is atomic with respect to
    /// `document`: work is done on a clone and committed only on success.
    pub fn apply(&self, document: &mut Document) -> CoreResult<()> {
        let mut working = document.clone();
        for change in &self.changes {
            change.apply_in_place(&mut working)?;
        }
        *document = working;
        Ok(())
    }

    /// Reverts all changes in reverse order (atomic with respect to `document`).
    pub fn revert(&self, document: &mut Document) -> CoreResult<()> {
        let mut working = document.clone();
        for change in self.changes.iter().rev() {
            change.revert_in_place(&mut working)?;
        }
        *document = working;
        Ok(())
    }

    /// Conservative memory estimate.
    pub fn memory_size(&self) -> u64 {
        self.changes.iter().map(Change::memory_size).sum()
    }

    /// Total number of pixel content deltas.
    pub fn pixel_delta_count(&self) -> usize {
        self.changes
            .iter()
            .filter(|change| matches!(change, Change::PixelContentDelta(_)))
            .count()
    }
}

/// Advances monotonic version stamps according to applied or reverted changes.
///
/// Reverts also bump the stamps: stamps never move backwards, so stale cache
/// entries can never accidentally validate again.
pub fn advance_versions(
    versions: &mut crate::document::DocumentVersions,
    changes: &[Change],
    document_after: &Document,
) {
    let mut palette_changed = false;
    for change in changes {
        match change {
            Change::PixelContentDelta(_) => {}
            Change::AddLayer { layer, .. } => {
                versions.bump_tree();
                versions.bump_layer(&layer.id);
            }
            Change::RemoveLayer {
                removed_layers,
                removed_cels,
                ..
            } => {
                versions.bump_tree();
                for (_, layer) in removed_layers {
                    versions.bump_layer(&layer.id);
                }
                for item in removed_cels {
                    versions.bump_cel(&item.cel.key());
                }
            }
            Change::MoveLayer { layer_id, .. } => {
                versions.bump_tree();
                versions.bump_layer(layer_id);
            }
            Change::RenameLayer { layer_id, .. }
            | Change::SetLayerFlags { layer_id, .. }
            | Change::SetLayerOpacity { layer_id, .. }
            | Change::SetLayerBlendMode { layer_id, .. }
            | Change::SetLayerClipping { layer_id, .. }
            | Change::SetLayerUserData { layer_id, .. } => {
                versions.bump_layer(layer_id);
            }
            Change::AddFrame { .. } | Change::SetFrameDuration { .. } => {
                versions.bump_frame_order();
            }
            Change::RemoveFrame { removed_cels, .. } => {
                versions.bump_frame_order();
                for item in removed_cels {
                    versions.bump_cel(&item.cel.key());
                }
            }
            Change::ReorderFrames { .. } => versions.bump_frame_order(),
            Change::AddCel { cel, .. } => {
                versions.bump_cel(&CelKey::new(cel.layer_id.clone(), cel.frame_id.clone()));
            }
            Change::RemoveCel { cel, .. } => {
                versions.bump_cel(&CelKey::new(cel.layer_id.clone(), cel.frame_id.clone()));
            }
            Change::SetCelContent {
                layer_id, frame_id, ..
            }
            | Change::SetCelPlacement {
                layer_id, frame_id, ..
            } => {
                versions.bump_cel(&CelKey::new(layer_id.clone(), frame_id.clone()));
            }
            // SetCelContent is also handled by the pattern above (update marker).
            // (No separate arm needed; kept single for exhaustive matching.)
            Change::AddTag { .. } | Change::RemoveTag { .. } | Change::UpdateTag { .. } => {}
            Change::AddPalette { .. }
            | Change::RemovePalette { .. }
            | Change::SetPalette { .. }
            | Change::SetActivePalette { .. } => {
                palette_changed = true;
            }
            Change::SetSelection { .. } => versions.bump_selection(),
        }
    }
    if palette_changed {
        versions.bump_all_palettes(document_after);
    }
    versions.ensure_frames(document_after);
}
