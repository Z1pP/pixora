//! Bounded revision ledger: recent committed document snapshots plus the
//! history generation identifier (`revision_epoch`).

use std::collections::VecDeque;
use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::model::Document;
use crate::policy::AiContextPolicy;
use crate::util::HistoryEpochId;

use super::change::DirtySummary;

/// How a revision state was produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevisionKind {
    /// Initial snapshot when the history engine was created.
    Initial,
    /// Regular commit.
    Commit,
    /// Undo step.
    Undo,
    /// Redo step.
    Redo,
}

impl RevisionKind {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            RevisionKind::Initial => "initial",
            RevisionKind::Commit => "commit",
            RevisionKind::Undo => "undo",
            RevisionKind::Redo => "redo",
        }
    }
}

/// One retained committed revision state.
#[derive(Clone, Debug)]
pub struct RevisionRecord {
    /// Committed revision number.
    pub revision: u64,
    /// How the state was produced.
    pub kind: RevisionKind,
    /// History entry associated with the commit/undo/redo, if any.
    pub history_entry_id: Option<crate::util::HistoryEntryId>,
    /// Dirty summary for the change that produced the state.
    pub dirty: Option<DirtySummary>,
    /// Timestamp when the state was recorded (ms).
    pub timestamp_ms: u64,
    /// Deterministic structural memory estimate for the record.
    pub estimated_bytes: u64,
    /// Shared immutable snapshot for the revision.
    pub snapshot: Arc<DocumentSnapshot>,
}

/// Diagnostics for the revision ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerStats {
    /// Number of retained records.
    pub records: usize,
    /// Sum of structural memory estimates of retained records.
    pub estimated_bytes: u64,
    /// Oldest retained revision.
    pub oldest: Option<u64>,
    /// Current (newest) retained revision.
    pub current: Option<u64>,
    /// Maximum retained records.
    pub max_records: usize,
    /// Maximum estimated structural bytes.
    pub max_bytes: u64,
}

/// Bounded in-memory ledger of recent document revisions.
pub struct RevisionLedger {
    epoch: HistoryEpochId,
    records: VecDeque<RevisionRecord>,
    estimated_bytes: u64,
    max_records: usize,
    max_bytes: u64,
}

impl std::fmt::Debug for RevisionLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RevisionLedger")
            .field("epoch", &self.epoch)
            .field("records", &self.records.len())
            .field("estimated_bytes", &self.estimated_bytes)
            .finish()
    }
}

impl RevisionLedger {
    /// Creates an empty ledger for a history generation.
    pub fn new(epoch: HistoryEpochId, policy: &AiContextPolicy) -> Self {
        Self {
            epoch,
            records: VecDeque::new(),
            estimated_bytes: 0,
            max_records: policy.max_revision_history as usize,
            max_bytes: policy.max_revision_history_bytes,
        }
    }

    /// History generation identifier.
    pub fn epoch(&self) -> &HistoryEpochId {
        &self.epoch
    }

    /// Retained snapshot for `revision`.
    pub fn snapshot_at_revision(&self, revision: u64) -> Option<Arc<DocumentSnapshot>> {
        self.records
            .iter()
            .find(|record| record.revision == revision)
            .map(|record| Arc::clone(&record.snapshot))
    }

    /// Retained record for `revision`.
    pub fn record(&self, revision: u64) -> Option<&RevisionRecord> {
        self.records.iter().find(|record| record.revision == revision)
    }

    /// Contiguous retained revision range `(oldest, current)`.
    pub fn retained_range(&self) -> Option<(u64, u64)> {
        let oldest = self.records.front()?.revision;
        let current = self.records.back()?.revision;
        Some((oldest, current))
    }

    /// Ledger diagnostics.
    pub fn stats(&self) -> LedgerStats {
        let range = self.retained_range();
        LedgerStats {
            records: self.records.len(),
            estimated_bytes: self.estimated_bytes,
            oldest: range.map(|r| r.0),
            current: range.map(|r| r.1),
            max_records: self.max_records,
            max_bytes: self.max_bytes,
        }
    }

    /// Number of retained records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when the ledger is empty.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Estimated structural bytes of retained records.
    pub fn estimated_bytes(&self) -> u64 {
        self.estimated_bytes
    }

    /// Appends a record and evicts oldest entries over the count/byte cap.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push(
        &mut self,
        revision: u64,
        kind: RevisionKind,
        history_entry_id: Option<crate::util::HistoryEntryId>,
        dirty: Option<DirtySummary>,
        timestamp_ms: u64,
        snapshot: Arc<DocumentSnapshot>,
    ) {
        let estimated_bytes = estimate_record_bytes(&snapshot, dirty.as_ref());
        self.records.push_back(RevisionRecord {
            revision,
            kind,
            history_entry_id,
            dirty,
            timestamp_ms,
            estimated_bytes,
            snapshot,
        });
        self.estimated_bytes = self.estimated_bytes.saturating_add(estimated_bytes);
        while self.records.len() > self.max_records
            || (self.estimated_bytes > self.max_bytes && self.records.len() > 1)
        {
            let Some(evicted) = self.records.pop_front() else {
                break;
            };
            self.estimated_bytes = self.estimated_bytes.saturating_sub(evicted.estimated_bytes);
        }
    }
}

/// Deterministic structural memory estimate of a snapshot record.
///
/// Pixel tile bytes are shared through `Arc<CelContent>`/`TileArena` and are
/// intentionally not counted here; they are tracked by `TileArena::stats()`.
pub fn estimate_record_bytes(snapshot: &DocumentSnapshot, dirty: Option<&DirtySummary>) -> u64 {
    let doc = snapshot.document();
    let mut bytes = (std::mem::size_of::<RevisionRecord>()
        + std::mem::size_of::<DocumentSnapshot>()
        + std::mem::size_of::<Document>()) as u64;
    bytes = bytes.saturating_add(doc.id.as_str().len() as u64);
    bytes = bytes.saturating_add(snapshot.state_hash().len() as u64);
    bytes = bytes.saturating_add(estimate_document_structure_bytes(doc));
    bytes = bytes.saturating_add(estimate_versions_bytes(snapshot));
    if let Some(dirty) = dirty {
        bytes = bytes.saturating_add((std::mem::size_of::<DirtySummary>() + 256) as u64);
        bytes = bytes.saturating_add(dirty.layer_ids.len() as u64 * 48);
        bytes = bytes.saturating_add(dirty.frame_ids.len() as u64 * 48);
        bytes = bytes.saturating_add(dirty.region.rects().len() as u64 * 32);
    }
    bytes
}

fn estimate_document_structure_bytes(doc: &Document) -> u64 {
    let sprite = &doc.sprite;
    let mut bytes = 0u64;
    bytes =
        bytes.saturating_add(sprite.layers.len() as u64 * std::mem::size_of::<crate::model::Layer>() as u64);
    for layer in &sprite.layers {
        bytes = bytes.saturating_add(layer.name.len() as u64 + 24);
        bytes = bytes.saturating_add(json_len(layer.user_data.as_ref()));
    }
    bytes = bytes.saturating_add(sprite.frames.len() as u64 * 32);
    bytes = bytes.saturating_add(sprite.cels.len() as u64 * std::mem::size_of::<crate::model::Cel>() as u64);
    bytes =
        bytes.saturating_add(sprite.tags.len() as u64 * std::mem::size_of::<crate::model::FrameTag>() as u64);
    for tag in &sprite.tags {
        bytes = bytes.saturating_add(tag.name.len() as u64 + 24);
        bytes = bytes.saturating_add(json_len(tag.user_data.as_ref()));
    }
    bytes = bytes.saturating_add(sprite.palette_set.palettes.len() as u64 * 128);
    for palette in &sprite.palette_set.palettes {
        bytes = bytes.saturating_add(
            palette.entries.len() as u64 * std::mem::size_of::<crate::color::PaletteEntry>() as u64,
        );
        bytes = bytes.saturating_add(palette.name.as_ref().map_or(0, |s| s.len() as u64 + 24));
        bytes = bytes.saturating_add(palette.source.as_ref().map_or(0, |s| s.len() as u64 + 24));
        for entry in &palette.entries {
            bytes = bytes.saturating_add(entry.name.as_ref().map_or(0, |s| s.len() as u64 + 24));
        }
    }
    let selection_bits = u64::from(doc.selection.mask.width()) * u64::from(doc.selection.mask.height());
    bytes = bytes.saturating_add(selection_bits.div_ceil(8));
    bytes = bytes.saturating_add(json_len(doc.settings.user_data.as_ref()));
    let meta = &doc.metadata;
    for text in [
        meta.title.as_ref(),
        meta.created_at.as_ref(),
        meta.modified_at.as_ref(),
        meta.app_version.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        bytes = bytes.saturating_add(text.len() as u64 + 24);
    }
    bytes = bytes.saturating_add(json_len(meta.custom.as_ref()));
    bytes = bytes.saturating_add(json_len(meta.extensions.as_ref()));
    bytes = bytes.saturating_add(doc.contents.ids().count() as u64 * 64);
    bytes
}

fn estimate_versions_bytes(snapshot: &DocumentSnapshot) -> u64 {
    let versions = snapshot.versions();
    let mut bytes = 0u64;
    bytes = bytes.saturating_add(versions.layer_versions.len() as u64 * 64);
    bytes = bytes.saturating_add(versions.cel_versions.len() as u64 * 80);
    bytes = bytes.saturating_add(versions.palette_versions.len() as u64 * 64);
    bytes
}

fn json_len(value: Option<&crate::util::JsonValue>) -> u64 {
    value.map_or(0, |v| v.to_json_string().len() as u64 + 24)
}
