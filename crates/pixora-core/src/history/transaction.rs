//! Explicit staging transaction scope (overlay + read-your-writes).

use std::sync::Arc;

use crate::document::DocumentSnapshot;
use crate::model::Document;
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use super::mutator::DocumentMutator;

/// Observable state of a [`TransactionScope`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionState {
    /// Transaction opened, no staged changes yet.
    Open,
    /// Staged changes exist in the overlay.
    Staging,
    /// A staging operation failed; commit is forbidden until rollback.
    Failed,
    /// Successfully committed (terminal).
    Committed,
    /// Rolled back / discarded (terminal).
    RolledBack,
}

/// Explicit staging transaction over one immutable base snapshot.
///
/// Mutations go through [`DocumentMutator`] and are invisible in the mainline
/// snapshot until `HistoryEngine::commit`. Read-your-writes inside the
/// transaction uses [`TransactionScope::document`].
pub struct TransactionScope {
    base_snapshot: Arc<DocumentSnapshot>,
    mutator: Option<DocumentMutator>,
    terminal: Option<TransactionState>,
}

impl std::fmt::Debug for TransactionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransactionScope")
            .field("base_revision", &self.base_snapshot.revision())
            .field("state", &self.state())
            .finish()
    }
}

impl TransactionScope {
    pub(crate) fn new(base_snapshot: Arc<DocumentSnapshot>, mutator: DocumentMutator) -> Self {
        Self {
            base_snapshot,
            mutator: Some(mutator),
            terminal: None,
        }
    }

    /// Immutable base snapshot the transaction started from.
    pub fn base_snapshot(&self) -> &Arc<DocumentSnapshot> {
        &self.base_snapshot
    }

    /// Revision of the base snapshot.
    pub fn base_revision(&self) -> u64 {
        self.base_snapshot.revision()
    }

    /// Current transactional state.
    pub fn state(&self) -> TransactionState {
        if let Some(terminal) = self.terminal {
            return terminal;
        }
        match &self.mutator {
            Some(mutator) if mutator.is_failed() => TransactionState::Failed,
            Some(mutator) if mutator.has_changes() => TransactionState::Staging,
            _ => TransactionState::Open,
        }
    }

    /// Returns `true` when a staging operation failed.
    pub fn is_failed(&self) -> bool {
        self.state() == TransactionState::Failed
    }

    /// Read-your-writes document (base + overlay). After commit/rollback returns the base snapshot.
    pub fn document(&self) -> &Document {
        match &self.mutator {
            Some(mutator) => mutator.document(),
            None => self.base_snapshot.document(),
        }
    }

    /// Discards all staged overlay changes and restores the transaction base.
    ///
    /// The transaction stays open (and can be staged again), including when
    /// the overlay was marked failed by a preview operation. Terminal scopes
    /// reject the reset with `CONFLICT`.
    pub fn reset_staged(&mut self) -> CoreResult<()> {
        if self.terminal.is_some() {
            return Err(
                CoreError::new(ErrorCode::Conflict, "Transaction is already finished").with_details(
                    JsonValue::object([("state", format!("{:?}", self.state()).into())]),
                ),
            );
        }
        let base = self.base_snapshot.document();
        let Some(mutator) = self.mutator.as_mut() else {
            return Err(CoreError::new(
                ErrorCode::InternalError,
                "Transaction overlay is missing",
            ));
        };
        mutator.reset_to_base(base);
        Ok(())
    }

    /// Staging mutator handle, if the overlay is still present.
    pub fn mutator(&self) -> Option<&DocumentMutator> {
        self.mutator.as_ref()
    }

    /// Mutable staging access. Returns `CONFLICT` after a failed operation or terminal state.
    pub fn mutator_mut(&mut self) -> CoreResult<&mut DocumentMutator> {
        if self.terminal.is_some() {
            return Err(
                CoreError::new(ErrorCode::Conflict, "Transaction is already finished").with_details(
                    JsonValue::object([("state", format!("{:?}", self.state()).into())]),
                ),
            );
        }
        match &mut self.mutator {
            Some(mutator) if !mutator.is_failed() => Ok(mutator),
            Some(_) => Err(CoreError::new(
                ErrorCode::Conflict,
                "Transaction is in Failed state; rollback is required",
            )
            .with_details(JsonValue::object([("state", "failed".into())]))),
            None => Err(CoreError::new(
                ErrorCode::InternalError,
                "Transaction overlay is missing",
            )),
        }
    }

    /// Rolls back and discards the overlay. Returns `true` if this call closed the transaction.
    pub fn rollback(&mut self) -> bool {
        if self.terminal.is_some() {
            return false;
        }
        self.mutator = None;
        self.terminal = Some(TransactionState::RolledBack);
        true
    }

    pub(crate) fn mark_failed(&mut self) {
        if let Some(mutator) = &mut self.mutator {
            mutator.mark_failed();
        }
    }

    pub(crate) fn take_mutator_for_commit(&mut self) -> CoreResult<DocumentMutator> {
        if self.terminal.is_some() {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Transaction is already finished",
            ));
        }
        let Some(mutator) = self.mutator.take() else {
            return Err(CoreError::new(
                ErrorCode::InternalError,
                "Transaction overlay is missing",
            ));
        };
        if mutator.is_failed() {
            self.mutator = Some(mutator);
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Transaction is in Failed state; rollback is required",
            )
            .with_details(JsonValue::object([("state", "failed".into())])));
        }
        Ok(mutator)
    }

    pub(crate) fn set_failed_terminal(&mut self) {
        self.mutator = None;
        self.terminal = Some(TransactionState::Failed);
    }

    pub(crate) fn mark_committed(&mut self) {
        self.mutator = None;
        self.terminal = Some(TransactionState::Committed);
    }
}
