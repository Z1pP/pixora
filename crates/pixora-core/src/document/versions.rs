//! Monotonic version stamps used for render-cache invalidation (fail-safe deps).

use std::collections::BTreeMap;

use crate::model::{CelKey, Document};
use crate::util::{FrameId, LayerId};

/// Version stamps for a committed document snapshot.
///
/// Every stamp is monotonically non-decreasing for a document lifetime. Cache
/// entries store copies of the stamps they depended on; a mismatch invalidates
/// the entry even if explicit region invalidation was missed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentVersions {
    /// Layer tree structure: add/remove/move layers, parent/order/kind/background/clipping changes.
    pub tree_version: u64,
    /// Frame list order/composition and durations (onion/tags depend on it).
    pub frame_order_version: u64,
    /// Selection mask revision changes (does not affect scene cache).
    pub selection_version: u64,
    /// Per-layer property versions (visibility, opacity, blend, clipping, name/flags).
    pub layer_versions: BTreeMap<LayerId, u64>,
    /// Per-cel versions (content id and placement).
    pub cel_versions: BTreeMap<CelKey, u64>,
    /// Per-frame palette versions.
    pub palette_versions: BTreeMap<FrameId, u64>,
}

impl DocumentVersions {
    /// Creates initial versions (all zero) for the layers, cels and frames of `document`.
    pub fn for_document(document: &Document) -> Self {
        let mut versions = Self::default();
        for layer in &document.sprite.layers {
            versions.layer_versions.insert(layer.id.clone(), 0);
        }
        for cel in &document.sprite.cels {
            versions.cel_versions.insert(cel.key(), 0);
        }
        for frame in &document.sprite.frames {
            versions.palette_versions.insert(frame.id.clone(), 0);
        }
        versions
    }

    /// Current version of a layer (0 if unknown).
    pub fn layer_version(&self, layer_id: &LayerId) -> u64 {
        self.layer_versions.get(layer_id).copied().unwrap_or(0)
    }

    /// Current version of a cel (0 if unknown).
    pub fn cel_version(&self, key: &CelKey) -> u64 {
        self.cel_versions.get(key).copied().unwrap_or(0)
    }

    /// Current palette version for a frame (0 if unknown).
    pub fn palette_version(&self, frame_id: &FrameId) -> u64 {
        self.palette_versions.get(frame_id).copied().unwrap_or(0)
    }

    /// Bumps `tree_version`.
    pub fn bump_tree(&mut self) {
        self.tree_version = self.tree_version.saturating_add(1);
    }

    /// Bumps `frame_order_version`.
    pub fn bump_frame_order(&mut self) {
        self.frame_order_version = self.frame_order_version.saturating_add(1);
    }

    /// Bumps `selection_version`.
    pub fn bump_selection(&mut self) {
        self.selection_version = self.selection_version.saturating_add(1);
    }

    /// Bumps one layer version.
    pub fn bump_layer(&mut self, layer_id: &LayerId) {
        let version = self.layer_versions.entry(layer_id.clone()).or_insert(0);
        *version = version.saturating_add(1);
    }

    /// Bumps every layer version.
    pub fn bump_all_layers(&mut self) {
        for version in self.layer_versions.values_mut() {
            *version = version.saturating_add(1);
        }
    }

    /// Bumps one cel version.
    pub fn bump_cel(&mut self, key: &CelKey) {
        let version = self.cel_versions.entry(key.clone()).or_insert(0);
        *version = version.saturating_add(1);
    }

    /// Bumps palette version for one frame.
    pub fn bump_palette(&mut self, frame_id: &FrameId) {
        let version = self.palette_versions.entry(frame_id.clone()).or_insert(0);
        *version = version.saturating_add(1);
    }

    /// Bumps palette versions for all frames of `document` (and any previously known frames).
    pub fn bump_all_palettes(&mut self, document: &Document) {
        for version in self.palette_versions.values_mut() {
            *version = version.saturating_add(1);
        }
        for frame in &document.sprite.frames {
            let version = self.palette_versions.entry(frame.id.clone()).or_insert(0);
            *version = version.saturating_add(1);
        }
    }

    /// Ensures a palette-version slot exists for every frame in `document` (e.g. after AddFrame).
    pub fn ensure_frames(&mut self, document: &Document) {
        for frame in &document.sprite.frames {
            self.palette_versions.entry(frame.id.clone()).or_insert(1);
        }
        for layer in &document.sprite.layers {
            self.layer_versions.entry(layer.id.clone()).or_insert(1);
        }
        for cel in &document.sprite.cels {
            self.cel_versions.entry(cel.key()).or_insert(1);
        }
    }
}
