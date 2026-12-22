//! History/transactions: changes, staging overlay, undo/redo, checkpoints and memory policy.

pub mod change;
pub mod checkpoint;
pub mod engine;
pub mod ledger;
pub mod mutator;
pub mod transaction;
pub mod tree;

pub use change::{
    advance_versions, CelPlacement, Change, ChangeSet, ChangeSummary, DirtySummary, PixelContentDelta,
    RemovedCel,
};
pub use checkpoint::{Checkpoint, CheckpointReason, CheckpointStore};
pub use engine::{
    CommitOptions, CommitOutcome, HistoryEngine, HistoryMemoryPolicy, HistoryStats, SavedState,
    UndoRedoDirection, UndoRedoOutcome,
};
pub use ledger::{estimate_record_bytes, LedgerStats, RevisionKind, RevisionLedger, RevisionRecord};
pub use mutator::DocumentMutator;
pub use transaction::{TransactionScope, TransactionState};
pub use tree::{HistoryEntry, HistoryOrigin, HistoryOriginKind, HistoryTree};
