//! Checkpoints: shallow immutable snapshots used for compaction bases and recovery.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::util::{CheckpointId, HistoryEntryId};

/// Why a checkpoint was created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointReason {
    /// Periodic checkpoint (`checkpointEvery`).
    Periodic,
    /// Explicit/manual checkpoint.
    Manual,
    /// Created as a compaction base before cutting history entries.
    BeforeCompaction,
    /// Recovery snapshot.
    Recovery,
    /// Created/fixed on save.
    Save,
}

/// Shallow snapshot checkpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkpoint {
    /// Checkpoint id (`chk_<n>`).
    pub id: CheckpointId,
    /// State after this entry (`None` = initial state).
    pub entry_id: Option<HistoryEntryId>,
    /// Shared immutable snapshot (pixel buffers share tiles by CoW).
    pub snapshot: Arc<DocumentSnapshot>,
    /// State hash of `snapshot`.
    pub state_hash: String,
    /// Creation timestamp (ms).
    pub created_at_ms: u64,
    /// Creation reason.
    pub reason: CheckpointReason,
}

/// In-memory checkpoint store.
#[derive(Clone, Debug, Default)]
pub struct CheckpointStore {
    next_seq: u64,
    checkpoints: BTreeMap<CheckpointId, Checkpoint>,
}

impl CheckpointStore {
    /// Empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates and stores a checkpoint.
    pub fn create(
        &mut self,
        entry_id: Option<HistoryEntryId>,
        snapshot: Arc<DocumentSnapshot>,
        created_at_ms: u64,
        reason: CheckpointReason,
    ) -> Checkpoint {
        self.next_seq = self.next_seq.saturating_add(1);
        let id = CheckpointId::from_generated_suffix(&format!("{:06}", self.next_seq));
        let checkpoint = Checkpoint {
            id: id.clone(),
            entry_id,
            state_hash: snapshot.state_hash().to_string(),
            snapshot,
            created_at_ms,
            reason,
        };
        self.checkpoints.insert(id, checkpoint.clone());
        checkpoint
    }

    /// Number of stored checkpoints.
    pub fn len(&self) -> usize {
        self.checkpoints.len()
    }

    /// Returns `true` when no checkpoints are stored.
    pub fn is_empty(&self) -> bool {
        self.checkpoints.is_empty()
    }

    /// Checkpoint by id.
    pub fn get(&self, id: &CheckpointId) -> Option<&Checkpoint> {
        self.checkpoints.get(id)
    }

    /// Iterates checkpoints in id order.
    pub fn iter(&self) -> impl Iterator<Item = (&CheckpointId, &Checkpoint)> {
        self.checkpoints.iter()
    }

    /// Latest checkpoint for a history entry (or initial state).
    pub fn latest_for_entry(&self, entry_id: Option<&HistoryEntryId>) -> Option<&Checkpoint> {
        self.checkpoints
            .values()
            .filter(|checkpoint| checkpoint.entry_id.as_ref() == entry_id)
            .max_by_key(|checkpoint| checkpoint.id.as_str())
    }

    /// Removes all checkpoints for which `predicate` returns `true`.
    pub fn retain(&mut self, mut predicate: impl FnMut(&Checkpoint) -> bool) {
        self.checkpoints.retain(|_, checkpoint| predicate(checkpoint));
    }

    /// Clears all checkpoints.
    pub fn clear(&mut self) {
        self.checkpoints.clear();
    }
}
