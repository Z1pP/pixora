//! Render plan: layer traversal order, zIndex, clipping groups and group isolation.

use crate::color::BlendMode;
use crate::model::{Cel, Document, Layer, LayerKind};
use crate::util::{FrameId, LayerId};

/// A drawable layer resolved for one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanLayer {
    /// Layer properties.
    pub layer: Layer,
    /// Cel for the target frame, if any.
    pub cel: Option<Cel>,
    /// Traversal rank among siblings (before zIndex).
    pub base_order: u32,
}

impl PlanLayer {
    /// Effective opacity `mul8(cel.opacity, layer.opacity)`, or 0 without a cel.
    pub fn effective_opacity(&self) -> u8 {
        match &self.cel {
            Some(cel) => crate::color::mul8(cel.opacity, self.layer.opacity),
            None => 0,
        }
    }

    /// Cel zIndex (0 without a cel).
    pub fn z_index(&self) -> i32 {
        self.cel.as_ref().map_or(0, |cel| cel.z_index)
    }
}

/// Clipping group: base layer plus following clipping layers of the same parent.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanClipGroup {
    /// Base (mask) layer.
    pub base: PlanLayer,
    /// Clipping layers in sibling order.
    pub clips: Vec<PlanLayer>,
}

/// Isolated or pass-through layer group.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanGroup {
    /// Group layer properties.
    pub layer: Layer,
    /// Ordered child items.
    pub items: Vec<PlanItem>,
    /// `true` if the group may be rendered pass-through (result identical to isolated).
    pub pass_through: bool,
}

/// Kind-specific payload of a plan item.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanItemKind {
    /// A single drawable layer.
    Layer(PlanLayer),
    /// A clip group (base + clipping layers).
    ClipGroup(PlanClipGroup),
    /// A group layer.
    Group(PlanGroup),
}

/// One ordered item in a parent rendering context.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanItem {
    /// Traversal rank among siblings.
    pub base_order: u32,
    /// zIndex applied to the item (cel zIndex for layers/clip bases, 0 for groups).
    pub z_index: i32,
    /// Deterministic tie-break id.
    pub tie_id: String,
    /// Payload.
    pub kind: PlanItemKind,
}

impl PlanItem {
    fn sort_key(&self) -> (i64, i32, &str) {
        (
            i64::from(self.base_order) + i64::from(self.z_index),
            self.z_index,
            self.tie_id.as_str(),
        )
    }
}

#[derive(Clone, Debug)]
enum RawItem {
    Layer {
        layer: PlanLayer,
        clips: Vec<PlanLayer>,
    },
    Group {
        layer: Layer,
        items: Vec<PlanItem>,
        pass_through: bool,
        base_order: u32,
    },
}

/// Condensed composition plan for one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderPlan {
    /// Target frame id.
    pub frame_id: FrameId,
    /// Background layer forced to render first (root only), if any.
    pub background_layer: Option<PlanLayer>,
    /// Root context items in final z-order.
    pub items: Vec<PlanItem>,
}

fn sorted_children<'a>(document: &'a Document, parent: Option<&LayerId>) -> Vec<&'a Layer> {
    let mut children: Vec<&Layer> = document
        .sprite
        .layers
        .iter()
        .filter(|layer| layer.parent_id.as_ref() == parent)
        .collect();
    children.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
    children
}

fn frame_cel(document: &Document, layer_id: &LayerId, frame_id: &FrameId) -> Option<Cel> {
    document
        .sprite
        .cels
        .iter()
        .find(|cel| &cel.layer_id == layer_id && &cel.frame_id == frame_id)
        .cloned()
}

fn item_is_pass_through_safe(item: &PlanItem) -> bool {
    match &item.kind {
        PlanItemKind::Layer(layer) => layer.layer.blend_mode == BlendMode::Normal && !layer.layer.clipping,
        PlanItemKind::ClipGroup(_) => false,
        PlanItemKind::Group(group) => group.pass_through,
    }
}

fn build_items(
    document: &Document,
    frame_id: &FrameId,
    parent: Option<&LayerId>,
    is_root: bool,
) -> (Option<PlanLayer>, Vec<PlanItem>) {
    let children = sorted_children(document, parent);
    let background_index = if is_root {
        children
            .iter()
            .position(|layer| layer.flags.background && layer.kind != LayerKind::Group)
    } else {
        None
    };
    let background_layer = background_index.map(|index| {
        let layer = children[index].clone();
        let cel = frame_cel(document, &layer.id, frame_id);
        PlanLayer {
            layer,
            cel,
            base_order: index as u32,
        }
    });

    let mut raw: Vec<RawItem> = Vec::new();
    let mut base_pos: Option<usize> = None;
    for (child_index, child) in children.iter().enumerate() {
        if Some(child_index) == background_index {
            continue;
        }
        let base_order = child_index as u32;
        if child.kind == LayerKind::Group {
            let (_, items) = build_items(document, frame_id, Some(&child.id), false);
            let pass_through = child.opacity == 255
                && child.blend_mode == BlendMode::Normal
                && items.iter().all(item_is_pass_through_safe);
            raw.push(RawItem::Group {
                layer: (*child).clone(),
                items,
                pass_through,
                base_order,
            });
            base_pos = None;
            continue;
        }
        let cel = frame_cel(document, &child.id, frame_id);
        let plan_layer = PlanLayer {
            layer: (*child).clone(),
            cel,
            base_order,
        };
        if child.clipping {
            if let Some(pos) = base_pos {
                if let Some(RawItem::Layer { clips, .. }) = raw.get_mut(pos) {
                    clips.push(plan_layer);
                    continue;
                }
            }
            // Invalid raw clipping (no valid base): render normally, do not establish a base.
            raw.push(RawItem::Layer {
                layer: plan_layer,
                clips: Vec::new(),
            });
            base_pos = None;
            continue;
        }
        raw.push(RawItem::Layer {
            layer: plan_layer,
            clips: Vec::new(),
        });
        if !child.flags.background {
            base_pos = Some(raw.len() - 1);
        } else {
            base_pos = None;
        }
    }

    let mut items: Vec<PlanItem> = Vec::with_capacity(raw.len());
    for raw_item in raw {
        match raw_item {
            RawItem::Layer { layer, clips } => {
                let z_index = layer.z_index();
                let base_order = layer.base_order;
                let tie_id = layer.layer.id.as_str().to_string();
                if clips.is_empty() {
                    items.push(PlanItem {
                        base_order,
                        z_index,
                        tie_id,
                        kind: PlanItemKind::Layer(layer),
                    });
                } else {
                    items.push(PlanItem {
                        base_order,
                        z_index,
                        tie_id,
                        kind: PlanItemKind::ClipGroup(PlanClipGroup { base: layer, clips }),
                    });
                }
            }
            RawItem::Group {
                layer,
                items: child_items,
                pass_through,
                base_order,
            } => {
                let tie_id = layer.id.as_str().to_string();
                items.push(PlanItem {
                    base_order,
                    z_index: 0,
                    tie_id,
                    kind: PlanItemKind::Group(PlanGroup {
                        layer,
                        items: child_items,
                        pass_through,
                    }),
                });
            }
        }
    }
    items.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    (background_layer, items)
}

impl RenderPlan {
    /// Builds a render plan for `frame_id` from a document.
    pub fn build(document: &Document, frame_id: &FrameId) -> Self {
        let (background_layer, items) = build_items(document, frame_id, None, true);
        Self {
            frame_id: frame_id.clone(),
            background_layer,
            items,
        }
    }
}
