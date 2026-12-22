//! History engine: commit/rollback, undo/redo, branching, coalescing,
//! checkpoints, saved state and memory-budget compaction.

use std::sync::Arc;

use crate::document::{compute_state_hash, prune_unreferenced_contents, DocumentSnapshot, DocumentStore};
use crate::model::Document;
use crate::policy::Policy;
use crate::ports::{Clock, IdGenerator, SystemClock, SystemIdGenerator};
use crate::util::{CoreError, CoreResult, ErrorCode, HistoryEntryId, HistoryEpochId, JsonValue};

use super::change::{advance_versions, Change, ChangeSet, DirtySummary};
use super::checkpoint::{Checkpoint, CheckpointReason, CheckpointStore};
use super::ledger::{LedgerStats, RevisionKind, RevisionLedger};
use super::mutator::{merge_change, DocumentMutator};
use super::transaction::{TransactionScope, TransactionState};
use super::tree::{HistoryEntry, HistoryOrigin, HistoryTree};

/// Memory/coalescing policy derived from `Policy::history`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMemoryPolicy {
    /// Maximum number of entries kept in the tree.
    pub max_entries: usize,
    /// Soft memory budget; triggers eviction/compaction.
    pub soft_bytes: u64,
    /// Hard memory budget; triggers forced compaction.
    pub hard_bytes: u64,
    /// Periodic checkpoint interval in entries (0 disables periodic checkpoints).
    pub checkpoint_every: u32,
    /// Retain the path to the saved node when possible.
    pub retain_saved_path: bool,
    /// Maximum entries in inactive branches.
    pub max_branch_entries: usize,
    /// Default coalescing window for UI series.
    pub coalesce_window_ms: u64,
    /// Maximum total duration of one coalesced series.
    pub max_coalesce_duration_ms: u64,
}

impl HistoryMemoryPolicy {
    /// Builds a memory policy from the global [`Policy`].
    pub fn from_policy(policy: &Policy) -> Self {
        Self {
            max_entries: policy.history.max_entries as usize,
            soft_bytes: policy.history.soft_bytes,
            hard_bytes: policy.history.hard_bytes,
            checkpoint_every: policy.history.checkpoint_every,
            retain_saved_path: policy.history.retain_saved_path,
            max_branch_entries: policy.history.max_branch_entries as usize,
            coalesce_window_ms: policy.history.coalesce_window_ms,
            max_coalesce_duration_ms: policy.history.max_coalesce_duration_ms,
        }
    }
}

/// Options for a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitOptions {
    /// Human-readable label stored in the history entry.
    pub label: String,
    /// Origin metadata.
    pub origin: HistoryOrigin,
    /// Optional coalescing key for UI property series.
    pub coalesce_key: Option<String>,
    /// Optional coalescing window override (defaults to `Policy::history.coalesce_window_ms`).
    pub coalesce_window_ms: Option<u64>,
    /// Optional optimistic-concurrency check (`REVISION_CONFLICT` when stale).
    pub expected_revision: Option<u64>,
}

impl Default for CommitOptions {
    fn default() -> Self {
        Self {
            label: String::new(),
            origin: HistoryOrigin::system(),
            coalesce_key: None,
            coalesce_window_ms: None,
            expected_revision: None,
        }
    }
}

impl CommitOptions {
    /// Creates options with a label and origin.
    pub fn new(label: impl Into<String>, origin: HistoryOrigin) -> Self {
        Self {
            label: label.into(),
            origin,
            ..Self::default()
        }
    }

    /// Sets the coalescing key.
    pub fn with_coalesce_key(mut self, key: impl Into<String>) -> Self {
        self.coalesce_key = Some(key.into());
        self
    }

    /// Sets the expected base revision check.
    pub fn with_expected_revision(mut self, revision: u64) -> Self {
        self.expected_revision = Some(revision);
        self
    }
}

/// Result of a successful commit attempt.
#[derive(Clone, Debug, PartialEq)]
pub struct CommitOutcome {
    /// Whether the transaction reached the committed terminal state.
    pub committed: bool,
    /// `true` when no effective changes were committed (revision unchanged, no entry).
    pub no_change: bool,
    /// Current document revision after the call.
    pub revision: u64,
    /// Created (or coalesced) history entry, if any.
    pub entry_id: Option<HistoryEntryId>,
    /// Dirty summary for cache invalidation/events.
    pub dirty: DirtySummary,
    /// Memory estimate of the created/extended entry (0 for no-op).
    pub memory_bytes: u64,
}

/// Direction of an undo/redo operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoRedoDirection {
    /// Undo.
    Undo,
    /// Redo.
    Redo,
}

/// Result of a successful undo/redo operation.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoRedoOutcome {
    /// Direction.
    pub direction: UndoRedoDirection,
    /// Entry that was undone/redone.
    pub entry_id: HistoryEntryId,
    /// Revision after the operation (`previous + 1`).
    pub revision: u64,
    /// Dirty summary of the affected entry/changes.
    pub dirty: DirtySummary,
}

/// Saved-state marker used for `isModified`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedState {
    /// History entry corresponding to the last save (`None` = initial state).
    pub entry_id: Option<HistoryEntryId>,
    /// State hash at the last save.
    pub state_hash: Option<String>,
    /// `true` if the saved node was evicted/compacted and only hash comparison remains.
    pub lost: bool,
}

/// Diagnostics summary over the history tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryStats {
    /// Number of entries currently stored.
    pub entries: usize,
    /// Number of leaf branches.
    pub branches: usize,
    /// Number of entries on the active path (undo depth).
    pub current_depth: usize,
    /// Sum of entry memory estimates.
    pub memory_bytes: u64,
    /// Number of stored checkpoints.
    pub checkpoints: usize,
    /// Oldest `revision_after` among stored entries.
    pub oldest_revision: Option<u64>,
    /// `true` if any entry was evicted/compacted (history truncated).
    pub truncated: bool,
}

/// Core history engine for one document.
pub struct HistoryEngine {
    store: DocumentStore,
    tree: HistoryTree,
    checkpoints: CheckpointStore,
    policy: Policy,
    memory_policy: HistoryMemoryPolicy,
    clock: Arc<dyn Clock>,
    saved_state: SavedState,
    next_entry_seq: u64,
    truncated: bool,
    revision_ledger: RevisionLedger,
}

impl std::fmt::Debug for HistoryEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryEngine")
            .field("revision", &self.store.revision())
            .field("entries", &self.tree.len())
            .field("current_entry", &self.tree.current_entry_id())
            .field("checkpoints", &self.checkpoints.len())
            .field("saved_state", &self.saved_state)
            .finish()
    }
}

impl HistoryEngine {
    /// Creates an engine starting from a prebuilt snapshot using the system clock.
    pub fn new(snapshot: Arc<DocumentSnapshot>, policy: Policy) -> Self {
        Self::with_clock(snapshot, policy, Arc::new(SystemClock::new()))
    }

    /// Creates an engine from a document.
    pub fn from_document(document: Document, policy: Policy) -> Self {
        Self::new(Arc::new(DocumentSnapshot::new(document)), policy)
    }

    /// Creates an engine with an explicit clock (tests use a deterministic clock).
    pub fn with_clock(snapshot: Arc<DocumentSnapshot>, policy: Policy, clock: Arc<dyn Clock>) -> Self {
        let epoch = SystemIdGenerator::new().next_history_epoch_id();
        Self::with_clock_and_epoch(snapshot, policy, clock, epoch)
    }

    /// Creates an engine with an explicit clock and revision epoch.
    pub fn with_clock_and_epoch(
        snapshot: Arc<DocumentSnapshot>,
        policy: Policy,
        clock: Arc<dyn Clock>,
        epoch: HistoryEpochId,
    ) -> Self {
        let memory_policy = HistoryMemoryPolicy::from_policy(&policy);
        let saved_state = SavedState {
            entry_id: None,
            state_hash: Some(snapshot.state_hash().to_string()),
            lost: false,
        };
        let mut revision_ledger = RevisionLedger::new(epoch, &policy.ai_context);
        let now_ms = clock.now_unix_ms();
        revision_ledger.push(
            snapshot.revision(),
            RevisionKind::Initial,
            None,
            None,
            now_ms,
            Arc::clone(&snapshot),
        );
        Self {
            store: DocumentStore::from_snapshot(snapshot),
            tree: HistoryTree::new(),
            checkpoints: CheckpointStore::new(),
            policy,
            memory_policy,
            clock,
            saved_state,
            next_entry_seq: 0,
            truncated: false,
            revision_ledger,
        }
    }

    /// History generation identifier for the revision ledger.
    pub fn revision_epoch(&self) -> &HistoryEpochId {
        self.revision_ledger.epoch()
    }

    /// Bounded revision ledger.
    pub fn revision_ledger(&self) -> &RevisionLedger {
        &self.revision_ledger
    }

    /// Retained committed snapshot for `revision`.
    pub fn snapshot_at_revision(&self, revision: u64) -> Option<Arc<DocumentSnapshot>> {
        self.revision_ledger.snapshot_at_revision(revision)
    }

    /// Contiguous retained revision range `(oldest, current)`.
    pub fn retained_revision_range(&self) -> Option<(u64, u64)> {
        self.revision_ledger.retained_range()
    }

    /// Revision ledger diagnostics.
    pub fn ledger_stats(&self) -> LedgerStats {
        self.revision_ledger.stats()
    }

    /// Current committed snapshot.
    pub fn snapshot(&self) -> Arc<DocumentSnapshot> {
        self.store.snapshot()
    }

    /// Underlying document store.
    pub fn store(&self) -> &DocumentStore {
        &self.store
    }

    /// History tree.
    pub fn history(&self) -> &HistoryTree {
        &self.tree
    }

    /// Checkpoint store.
    pub fn checkpoints(&self) -> &CheckpointStore {
        &self.checkpoints
    }

    /// Policy snapshot used by this engine.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Effective history memory policy.
    pub fn memory_policy(&self) -> &HistoryMemoryPolicy {
        &self.memory_policy
    }

    /// Saved-state marker.
    pub fn saved_state(&self) -> &SavedState {
        &self.saved_state
    }

    /// Returns `true` if the current persistent state differs from the last saved state.
    ///
    /// Selection-only changes do not affect the persistent state hash and therefore
    /// never mark the document modified.
    pub fn is_modified(&self) -> bool {
        match &self.saved_state.state_hash {
            Some(saved_hash) => self.store.snapshot().state_hash() != saved_hash,
            None => true,
        }
    }

    /// Marks the current state as saved (pins the current entry when it exists).
    pub fn mark_saved(&mut self) {
        self.clear_saved_pin();
        let snapshot = self.store.snapshot();
        let current_id = self.tree.current_entry_id().cloned();
        self.saved_state = SavedState {
            entry_id: current_id.clone(),
            state_hash: Some(snapshot.state_hash().to_string()),
            lost: false,
        };
        if let Some(entry_id) = current_id {
            if let Some(entry) = self.tree.entry_mut(&entry_id) {
                entry.pinned_saved = true;
            }
        }
    }

    /// Marks the document as having no saved baseline (e.g. a crash-recovery
    /// journal snapshot restored into a fresh live document).
    pub fn mark_unsaved(&mut self) {
        self.clear_saved_pin();
        self.saved_state = SavedState {
            entry_id: None,
            state_hash: None,
            lost: true,
        };
    }

    /// Removes the saved pin from entries (e.g. after a new save moved elsewhere).
    fn clear_saved_pin(&mut self) {
        let ids: Vec<HistoryEntryId> = self
            .tree
            .entries()
            .iter()
            .filter(|(_, entry)| entry.pinned_saved)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(entry) = self.tree.entry_mut(&id) {
                entry.pinned_saved = false;
            }
        }
    }

    /// Total memory estimate of stored history entries.
    pub fn memory_bytes(&self) -> u64 {
        self.tree.entries().values().map(|entry| entry.memory_bytes).sum()
    }

    /// Starts an explicit staging transaction over the current snapshot.
    pub fn begin_transaction(&self) -> TransactionScope {
        let base = self.store.snapshot();
        let mutator = DocumentMutator::new(
            base.document(),
            self.policy.transactions.max_staging_bytes,
            self.policy.transactions.max_staging_commands,
        );
        TransactionScope::new(base, mutator)
    }

    /// Rolls back a transaction scope. Returns `true` if it transitioned to `RolledBack`.
    pub fn rollback(&self, scope: &mut TransactionScope) -> bool {
        scope.rollback()
    }

    fn revision_conflict(current: u64, expected: u64) -> CoreError {
        CoreError::new(
            ErrorCode::RevisionConflict,
            format!("Document revision is {current}, expected {expected}"),
        )
        .retryable(true)
        .with_details(JsonValue::object([
            ("currentRevision", current.into()),
            ("expectedRevision", expected.into()),
        ]))
    }

    fn coalesce_target(
        &self,
        changeset: &ChangeSet,
        options: &CommitOptions,
        now_ms: u64,
    ) -> Option<HistoryEntryId> {
        if changeset.contains_pixel_changes {
            return None;
        }
        let key = options.coalesce_key.as_ref()?;
        let current_id = self.tree.current_entry_id()?;
        if !self.tree.children_of(Some(current_id)).is_empty() {
            return None;
        }
        let entry = self.tree.entry(current_id)?;
        if entry.coalesce_key.as_ref() != Some(key) {
            return None;
        }
        if !entry.origin.coalesces_with(&options.origin) {
            return None;
        }
        if entry.pinned_saved || self.saved_state.entry_id.as_ref() == Some(current_id) {
            return None;
        }
        if self.checkpoints.latest_for_entry(Some(current_id)).is_some() {
            return None;
        }
        if entry
            .changes
            .iter()
            .any(|change| matches!(change, Change::PixelContentDelta(_)))
        {
            return None;
        }
        let window = options
            .coalesce_window_ms
            .unwrap_or(self.memory_policy.coalesce_window_ms);
        if now_ms.saturating_sub(entry.updated_at_ms) > window {
            return None;
        }
        if now_ms.saturating_sub(entry.created_at_ms) > self.memory_policy.max_coalesce_duration_ms {
            return None;
        }
        Some(current_id.clone())
    }

    /// Commits a transaction scope atomically.
    ///
    /// On validation/observable errors the mainline revision/snapshot/history are
    /// unchanged and the scope is marked `Failed` (requiring rollback) or, for a
    /// stale base revision, also marked failed. On success the scope becomes
    /// `Committed` and its overlay is released.
    pub fn commit(
        &mut self,
        scope: &mut TransactionScope,
        options: CommitOptions,
    ) -> CoreResult<CommitOutcome> {
        let current_snapshot = self.store.snapshot();
        let current_revision = current_snapshot.revision();
        if let Some(expected) = options.expected_revision {
            if expected != current_revision {
                return Err(Self::revision_conflict(current_revision, expected));
            }
        }
        if scope.base_revision() != current_revision
            || scope.base_snapshot().document().id != current_snapshot.document().id
        {
            scope.mark_failed();
            return Err(Self::revision_conflict(current_revision, scope.base_revision()));
        }
        match scope.state() {
            TransactionState::Open | TransactionState::Staging => {}
            TransactionState::Failed => {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "Transaction is in Failed state; rollback is required",
                )
                .with_details(JsonValue::object([("state", "failed".into())])));
            }
            other => {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    format!("Transaction is already finished ({other:?})"),
                ));
            }
        }

        // Validate staged invariants while the overlay is still intact so errors keep it for diagnostics/rollback.
        let validation_error = match scope.mutator() {
            Some(mutator) => mutator.document().validate(&self.policy).err(),
            None => Some(CoreError::new(
                ErrorCode::InternalError,
                "Transaction overlay is missing",
            )),
        };
        if let Some(error) = validation_error {
            scope.mark_failed();
            return Err(error);
        }

        let mutator = scope.take_mutator_for_commit()?;
        let (working, changeset) = match mutator.finish() {
            Ok(value) => value,
            Err(error) => {
                scope.set_failed_terminal();
                return Err(error);
            }
        };

        if changeset.no_op {
            scope.mark_committed();
            return Ok(CommitOutcome {
                committed: true,
                no_change: true,
                revision: current_revision,
                entry_id: None,
                dirty: DirtySummary::empty(),
                memory_bytes: 0,
            });
        }

        let mut final_doc = current_snapshot.document().clone();
        if let Err(error) = changeset.apply(&mut final_doc) {
            scope.set_failed_terminal();
            return Err(error);
        }
        prune_unreferenced_contents(&mut final_doc);
        if final_doc != working {
            scope.set_failed_terminal();
            return Err(CoreError::new(
                ErrorCode::InternalError,
                "Staged document does not match its change log",
            ));
        }
        let new_revision = current_revision.saturating_add(1);
        final_doc.revision = new_revision;
        let now_ms = self.clock.now_unix_ms();
        let document_id = final_doc.id.clone();

        let mut versions = current_snapshot.versions().clone();
        advance_versions(&mut versions, &changeset.changes, &final_doc);
        let state_hash = compute_state_hash(&final_doc);
        let new_snapshot = Arc::new(DocumentSnapshot::from_parts(final_doc, versions, state_hash));

        let coalesce_target = self.coalesce_target(&changeset, &options, now_ms);
        let dirty = changeset.dirty.clone();
        let entry_id;
        let memory_bytes;
        let mut new_entry_created = false;

        if let Some(target_id) = coalesce_target {
            let merged_changes = merge_change_lists(
                self.tree
                    .entry(&target_id)
                    .map(|entry| entry.changes.clone())
                    .unwrap_or_default(),
                changeset.changes.clone(),
            );
            let entry = self
                .tree
                .entry_mut(&target_id)
                .ok_or_else(|| CoreError::new(ErrorCode::InternalError, "Coalesce target missing"))?;
            entry.changes = merged_changes;
            entry.revision_after = new_revision;
            entry.updated_at_ms = now_ms;
            entry.memory_bytes = entry
                .changes
                .iter()
                .map(Change::memory_size)
                .sum::<u64>()
                .saturating_add(128);
            entry.dirty.merge(&changeset.dirty);
            entry.affects_content |= changeset.affects_content;
            entry.contains_pixel_changes |= changeset.contains_pixel_changes;
            entry
                .summary
                .tool_ids
                .extend(changeset.summary.tool_ids.iter().cloned());
            if entry.summary.tool_ids.len() > 64 {
                entry.summary.tool_ids.truncate(64);
            }
            if changeset.summary.layers.len() <= 128 {
                for layer in &changeset.summary.layers {
                    if !entry.summary.layers.contains(layer) {
                        entry.summary.layers.push(layer.clone());
                    }
                }
            }
            if changeset.summary.frames.len() <= 128 {
                for frame in &changeset.summary.frames {
                    if !entry.summary.frames.contains(frame) {
                        entry.summary.frames.push(frame.clone());
                    }
                }
            }
            memory_bytes = entry.memory_bytes;
            entry_id = Some(target_id);
        } else {
            self.next_entry_seq = self.next_entry_seq.saturating_add(1);
            let id = HistoryEntryId::from_generated_suffix(&format!("{:06}", self.next_entry_seq));
            let memory = changeset.memory_size().saturating_add(128);
            let entry = HistoryEntry {
                id: id.clone(),
                parent_id: self.tree.current_entry_id().cloned(),
                document_id,
                revision_after: new_revision,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                label: options.label,
                origin: options.origin,
                changes: changeset.changes.clone(),
                dirty: changeset.dirty.clone(),
                affects_content: changeset.affects_content,
                contains_pixel_changes: changeset.contains_pixel_changes,
                memory_bytes: memory,
                coalesce_key: options.coalesce_key,
                pinned_saved: false,
                summary: changeset.summary.clone(),
            };
            if let Err(error) = self.tree.insert(entry) {
                scope.set_failed_terminal();
                return Err(error);
            }
            memory_bytes = memory;
            entry_id = Some(id);
            new_entry_created = true;
        }

        self.store.replace(Arc::clone(&new_snapshot));
        self.revision_ledger.push(
            new_revision,
            RevisionKind::Commit,
            entry_id.clone(),
            Some(changeset.dirty.clone()),
            now_ms,
            Arc::clone(&new_snapshot),
        );
        scope.mark_committed();

        if new_entry_created {
            if let Some(id) = &entry_id {
                let every = self.memory_policy.checkpoint_every;
                if every > 0
                    && self.tree.len().is_multiple_of(every as usize)
                    && self.checkpoints.latest_for_entry(Some(id)).is_none()
                {
                    self.checkpoints.create(
                        Some(id.clone()),
                        Arc::clone(&new_snapshot),
                        now_ms,
                        CheckpointReason::Periodic,
                    );
                }
            }
        }
        self.enforce_history_budget(now_ms)?;

        Ok(CommitOutcome {
            committed: true,
            no_change: false,
            revision: new_revision,
            entry_id,
            dirty,
            memory_bytes,
        })
    }

    fn apply_redo_entry(&mut self, entry_id: &HistoryEntryId) -> CoreResult<UndoRedoOutcome> {
        let current_snapshot = self.store.snapshot();
        let entry = self
            .tree
            .entry(entry_id)
            .cloned()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidArgument, "Unknown history entry"))?;
        let mut new_doc = current_snapshot.document().clone();
        for change in &entry.changes {
            change.apply_in_place(&mut new_doc)?;
        }
        prune_unreferenced_contents(&mut new_doc);
        let new_revision = current_snapshot.revision().saturating_add(1);
        new_doc.revision = new_revision;
        let mut versions = current_snapshot.versions().clone();
        advance_versions(&mut versions, &entry.changes, &new_doc);
        let state_hash = compute_state_hash(&new_doc);
        let snapshot = Arc::new(DocumentSnapshot::from_parts(new_doc, versions, state_hash));
        self.store.replace(Arc::clone(&snapshot));
        self.revision_ledger.push(
            new_revision,
            RevisionKind::Redo,
            Some(entry.id.clone()),
            Some(entry.dirty.clone()),
            self.clock.now_unix_ms(),
            snapshot,
        );
        self.tree.set_current(Some(entry.id.clone()));
        self.tree.prefer(entry.parent_id.clone(), entry.id.clone());
        Ok(UndoRedoOutcome {
            direction: UndoRedoDirection::Redo,
            entry_id: entry.id,
            revision: new_revision,
            dirty: entry.dirty,
        })
    }

    /// Undoes the current history entry. Increases revision by 1 without creating a new entry.
    pub fn undo(&mut self) -> CoreResult<UndoRedoOutcome> {
        let current_snapshot = self.store.snapshot();
        let entry_id = self
            .tree
            .current_entry_id()
            .cloned()
            .ok_or_else(|| CoreError::new(ErrorCode::NothingToUndo, "Nothing to undo"))?;
        let entry = self
            .tree
            .entry(&entry_id)
            .cloned()
            .ok_or_else(|| CoreError::new(ErrorCode::HistoryStateMismatch, "Current entry missing"))?;
        let mut new_doc = current_snapshot.document().clone();
        for change in entry.changes.iter().rev() {
            change.revert_in_place(&mut new_doc)?;
        }
        prune_unreferenced_contents(&mut new_doc);
        let new_revision = current_snapshot.revision().saturating_add(1);
        new_doc.revision = new_revision;
        let mut versions = current_snapshot.versions().clone();
        advance_versions(&mut versions, &entry.changes, &new_doc);
        let state_hash = compute_state_hash(&new_doc);
        let snapshot = Arc::new(DocumentSnapshot::from_parts(new_doc, versions, state_hash));
        self.store.replace(Arc::clone(&snapshot));
        self.revision_ledger.push(
            new_revision,
            RevisionKind::Undo,
            Some(entry.id.clone()),
            Some(entry.dirty.clone()),
            self.clock.now_unix_ms(),
            snapshot,
        );
        self.tree.set_current(entry.parent_id.clone());
        Ok(UndoRedoOutcome {
            direction: UndoRedoDirection::Undo,
            entry_id: entry.id,
            revision: new_revision,
            dirty: entry.dirty,
        })
    }

    /// Redoes the preferred (or latest) child of the current state.
    pub fn redo(&mut self) -> CoreResult<UndoRedoOutcome> {
        let target = self
            .tree
            .redo_target()
            .cloned()
            .ok_or_else(|| CoreError::new(ErrorCode::NothingToRedo, "Nothing to redo"))?;
        self.apply_redo_entry(&target)
    }

    /// Redoes a specific direct child of the current state (explicit branch choice).
    pub fn redo_to(&mut self, entry_id: &HistoryEntryId) -> CoreResult<UndoRedoOutcome> {
        let entry = self.tree.entry(entry_id).ok_or_else(|| {
            CoreError::new(ErrorCode::InvalidArgument, "Unknown history entry")
                .with_details(JsonValue::object([("entryId", entry_id.as_str().into())]))
        })?;
        if entry.parent_id != self.tree.current_entry_id().cloned() {
            return Err(CoreError::new(
                ErrorCode::InvalidArgument,
                "Entry is not a direct child of the current history state",
            )
            .with_details(JsonValue::object([("entryId", entry_id.as_str().into())])));
        }
        self.apply_redo_entry(entry_id)
    }

    /// Creates a manual checkpoint of the current state.
    pub fn create_checkpoint(&mut self) -> Checkpoint {
        let now_ms = self.clock.now_unix_ms();
        let snapshot = self.store.snapshot();
        let entry_id = self.tree.current_entry_id().cloned();
        self.checkpoints
            .create(entry_id, snapshot, now_ms, CheckpointReason::Manual)
    }

    /// `true` when undo is possible.
    pub fn can_undo(&self) -> bool {
        self.tree.current_entry_id().is_some()
    }

    /// `true` when redo is possible.
    pub fn can_redo(&self) -> bool {
        self.tree.redo_target().is_some()
    }

    /// History diagnostics.
    pub fn stats(&self) -> HistoryStats {
        HistoryStats {
            entries: self.tree.len(),
            branches: self.tree.branch_leaf_count(),
            current_depth: self.tree.current_depth(),
            memory_bytes: self.memory_bytes(),
            checkpoints: self.checkpoints.len(),
            oldest_revision: self
                .tree
                .entries()
                .values()
                .map(|entry| entry.revision_after)
                .min(),
            truncated: self.truncated,
        }
    }

    fn total_memory(&self) -> u64 {
        self.memory_bytes()
    }

    fn is_protected_from_eviction(&self, id: &HistoryEntryId) -> bool {
        if self.tree.is_on_current_path(id) {
            return true;
        }
        if self.memory_policy.retain_saved_path && self.saved_state.entry_id.as_ref() == Some(id) {
            return true;
        }
        self.tree.entry(id).is_some_and(|entry| entry.pinned_saved)
    }

    fn inactive_entry_count(&self) -> usize {
        self.tree
            .entries()
            .keys()
            .filter(|id| !self.tree.is_on_current_path(id))
            .count()
    }

    fn needs_trim(&self) -> bool {
        let total_bytes = self.total_memory();
        self.tree.len() > self.memory_policy.max_entries
            || total_bytes > self.memory_policy.soft_bytes
            || total_bytes > self.memory_policy.hard_bytes
            || self.inactive_entry_count() > self.memory_policy.max_branch_entries
    }

    /// Reconstructs the document state after the root path entry by reverting the
    /// changes of all later entries on the current path.
    fn reconstruct_state_after_root(&self, path: &[HistoryEntryId]) -> CoreResult<Document> {
        let current = self.store.snapshot();
        let mut doc = current.document().clone();
        for index in (1..path.len()).rev() {
            let entry = self.tree.entry(&path[index]).ok_or_else(|| {
                CoreError::new(ErrorCode::HistoryStateMismatch, "History path entry missing")
            })?;
            for change in entry.changes.iter().rev() {
                change.revert_in_place(&mut doc)?;
            }
        }
        prune_unreferenced_contents(&mut doc);
        let root_entry = self
            .tree
            .entry(&path[0])
            .ok_or_else(|| CoreError::new(ErrorCode::HistoryStateMismatch, "History root entry missing"))?;
        doc.revision = root_entry.revision_after;
        Ok(doc)
    }

    fn enforce_history_budget(&mut self, now_ms: u64) -> CoreResult<()> {
        // 1. Evict inactive branch leaves (oldest first), never current path/saved/pinned.
        loop {
            if !self.needs_trim() {
                return Ok(());
            }
            let candidate = self
                .tree
                .entries()
                .iter()
                .filter(|(id, _)| {
                    !self.is_protected_from_eviction(id) && self.tree.children_of(Some(id)).is_empty()
                })
                .min_by_key(|(id, entry)| (entry.revision_after, entry.created_at_ms, (*id).clone()))
                .map(|(id, _)| id.clone());
            let Some(candidate) = candidate else {
                break;
            };
            if self.tree.remove_leaf(&candidate).is_none() {
                break;
            }
            self.truncated = true;
        }

        // 2. Compact the active line from the root while over budget.
        loop {
            if !self.needs_trim() {
                break;
            }
            let path = self.tree.current_path();
            if path.len() <= 1 {
                break;
            }
            let root_id = path[0].clone();
            if self.memory_policy.retain_saved_path && self.saved_state.entry_id.as_ref() == Some(&root_id) {
                break;
            }
            let doc_after = self.reconstruct_state_after_root(&path)?;
            self.checkpoints.create(
                Some(root_id.clone()),
                Arc::new(DocumentSnapshot::new(doc_after)),
                now_ms,
                CheckpointReason::BeforeCompaction,
            );
            if self.tree.remove_root_cut(&root_id).is_none() {
                break;
            }
            if self.saved_state.entry_id.as_ref() == Some(&root_id) || self.saved_state.entry_id.is_none() {
                self.saved_state.lost = true;
            }
            self.truncated = true;
        }
        Ok(())
    }
}

/// Merges new changes into an existing entry's changes for coalescing.
fn merge_change_lists(mut existing: Vec<Change>, incoming: Vec<Change>) -> Vec<Change> {
    for change in incoming {
        let mut merger: Option<(usize, bool)> = None;
        for (index, entry) in existing.iter_mut().enumerate().rev() {
            if let Some(remove) = merge_change(entry, &change) {
                merger = Some((index, remove));
                break;
            }
        }
        if let Some((index, remove)) = merger {
            if remove {
                existing.remove(index);
            }
        } else {
            existing.push(change);
        }
    }
    existing
}
