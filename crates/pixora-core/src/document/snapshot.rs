//! Immutable document snapshots, deterministic state hash and document store.

use std::sync::Arc;

use crate::model::Document;

use super::versions::DocumentVersions;

/// Deterministic FNV-1a 64-bit hash helper used for `stateHash`.
struct Fnv1a64(u64);

impl Fnv1a64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.write(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write(&value.to_le_bytes());
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// Computes a deterministic hash of the persistent committed state of a document.
///
/// The hash covers the canonical [`crate::model::ModelIr`] JSON (canvas, color
/// mode/space, layers, frames, cels, tags, palettes, settings, metadata) and the
/// raw pixels of every referenced content in canonical `contentId` order.
/// Ephemeral state (selection, runtime history, leases, caches, revision) is
/// intentionally excluded so selection-only changes never mark a document modified.
pub fn compute_state_hash(document: &Document) -> String {
    let ir = document.to_ir();
    let mut hash = Fnv1a64::new();
    let json = ir.to_json_string();
    hash.write_u64(json.len() as u64);
    hash.write(json.as_bytes());
    for descriptor in &ir.contents {
        hash.write(descriptor.content_id.as_str().as_bytes());
        hash.write_u32(0);
        hash.write(descriptor.format.as_str().as_bytes());
        hash.write_u32(0);
        hash.write_u32(descriptor.width);
        hash.write_u32(descriptor.height);
        if let Some(content) = document.contents.get(&descriptor.content_id) {
            hash.write_u32(1);
            let raw = content.buffer().to_raw();
            hash.write_u64(raw.len() as u64);
            hash.write(&raw);
        } else {
            hash.write_u32(0);
        }
    }
    format!("{:016x}", hash.finish())
}

/// Immutable committed document state used by readers, history and render caches.
///
/// The inner [`Document`] is shared via `Arc`; creating a new snapshot after a
/// commit clones the document (sharing `ContentStore` handles and tile
/// references) and rebuilds only modified roots.
#[derive(Clone, Debug)]
pub struct DocumentSnapshot {
    document: Arc<Document>,
    versions: DocumentVersions,
    state_hash: String,
}

impl DocumentSnapshot {
    /// Wraps a document as an immutable snapshot with initial version stamps.
    pub fn new(document: Document) -> Self {
        let versions = DocumentVersions::for_document(&document);
        let state_hash = compute_state_hash(&document);
        Self {
            document: Arc::new(document),
            versions,
            state_hash,
        }
    }

    /// Builds a snapshot with explicit version stamps and a precomputed hash.
    pub fn from_parts(document: Document, versions: DocumentVersions, state_hash: String) -> Self {
        Self {
            document: Arc::new(document),
            versions,
            state_hash,
        }
    }

    /// Wraps a shared document Arc (used internally by history/mutator).
    pub fn from_shared(document: Arc<Document>, versions: DocumentVersions, state_hash: String) -> Self {
        Self {
            document,
            versions,
            state_hash,
        }
    }

    /// Committed document.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Shared handle to the committed document.
    pub fn shared_document(&self) -> Arc<Document> {
        Arc::clone(&self.document)
    }

    /// Version stamps for this snapshot.
    pub fn versions(&self) -> &DocumentVersions {
        &self.versions
    }

    /// Deterministic persistent state hash.
    pub fn state_hash(&self) -> &str {
        &self.state_hash
    }

    /// Document revision.
    pub fn revision(&self) -> u64 {
        self.document.revision
    }
}

impl PartialEq for DocumentSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.document == other.document
            && self.versions == other.versions
            && self.state_hash == other.state_hash
    }
}
