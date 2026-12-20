//! Document snapshots, stores and render-relevant version stamps.

pub mod snapshot;
pub mod store;
pub mod versions;

pub use snapshot::{compute_state_hash, DocumentSnapshot};
pub use store::DocumentStore;
pub use versions::DocumentVersions;

use std::collections::BTreeSet;

use crate::model::Document;
use crate::util::ContentId;

/// Returns all content ids currently referenced by cels.
pub fn referenced_content_ids(document: &Document) -> BTreeSet<ContentId> {
    document
        .sprite
        .cels
        .iter()
        .map(|cel| cel.content_id.clone())
        .collect()
}

/// Removes contents that are no longer referenced by any cel.
///
/// History entries and checkpoints keep their own `Arc<CelContent>` handles, so
/// pruning a document snapshot only releases references owned by that snapshot.
pub fn prune_unreferenced_contents(document: &mut Document) -> usize {
    let referenced = referenced_content_ids(document);
    let stale: Vec<ContentId> = document
        .contents
        .ids()
        .filter(|id| !referenced.contains(*id))
        .cloned()
        .collect();
    let removed = stale.len();
    for id in stale {
        document.contents.remove(&id);
    }
    removed
}
