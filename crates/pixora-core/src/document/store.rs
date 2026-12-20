//! Mutable holder of the current committed [`DocumentSnapshot`].

use std::sync::Arc;

use crate::model::Document;

use super::snapshot::DocumentSnapshot;

/// Stores the current committed snapshot of one document.
///
/// Readers clone the `Arc<DocumentSnapshot>` and never block on writers. The
/// store itself is updated only by history commit / undo / redo operations.
#[derive(Clone, Debug)]
pub struct DocumentStore {
    current: Arc<DocumentSnapshot>,
}

impl DocumentStore {
    /// Creates a store from an existing document snapshot.
    pub fn from_snapshot(snapshot: Arc<DocumentSnapshot>) -> Self {
        Self { current: snapshot }
    }

    /// Creates a store by taking a snapshot of `document`.
    pub fn from_document(document: Document) -> Self {
        Self {
            current: Arc::new(DocumentSnapshot::new(document)),
        }
    }

    /// Shared current snapshot.
    pub fn snapshot(&self) -> Arc<DocumentSnapshot> {
        Arc::clone(&self.current)
    }

    /// Borrowed current document.
    pub fn document(&self) -> &Document {
        self.current.document()
    }

    /// Current snapshot revision.
    pub fn revision(&self) -> u64 {
        self.current.revision()
    }

    /// Replaces the current snapshot (history engine / internal use).
    pub fn replace(&mut self, snapshot: Arc<DocumentSnapshot>) {
        self.current = snapshot;
    }
}
