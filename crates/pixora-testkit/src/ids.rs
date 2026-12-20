//! Deterministic identifier generator for tests (`doc_000001`, `lyr_000001`, ...).

use std::collections::BTreeMap;
use std::sync::Mutex;

use pixora_core::ports::IdGenerator;
use pixora_core::util::IdKind;

/// Generates stable, human-readable suffixes: a per-kind counter starting at 1,
/// formatted as six zero-padded digits.
#[derive(Debug, Default)]
pub struct DeterministicIdGenerator {
    counters: Mutex<BTreeMap<IdKind, u64>>,
}

impl DeterministicIdGenerator {
    /// Creates a fresh generator.
    pub fn new() -> Self {
        Self::default()
    }
}

impl IdGenerator for DeterministicIdGenerator {
    fn next_suffix(&self, kind: IdKind) -> String {
        let mut counters = self
            .counters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let counter = counters.entry(kind).or_insert(0);
        *counter += 1;
        format!("{:06}", *counter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixora_core::util::{DocumentId, LayerId};

    #[test]
    fn counters_are_per_kind_and_start_at_one() {
        let ids = DeterministicIdGenerator::new();
        assert_eq!(ids.next_document_id().as_str(), "doc_000001");
        assert_eq!(ids.next_document_id().as_str(), "doc_000002");
        assert_eq!(ids.next_layer_id().as_str(), "lyr_000001");
        assert_eq!(ids.next_document_id().as_str(), "doc_000003");
        assert_eq!(ids.next_history_entry_id().as_str(), "undo_000001");
        assert_eq!(ids.next_request_id().as_str(), "req_000001");
    }

    #[test]
    fn generated_ids_parse_as_typed_ids() {
        let ids = DeterministicIdGenerator::new();
        let doc = ids.next_document_id();
        assert_eq!(DocumentId::parse(doc.as_str()).unwrap(), doc);
        let layer = ids.next_layer_id();
        assert_eq!(LayerId::parse(layer.as_str()).unwrap(), layer);
    }

    #[test]
    fn generator_is_shared_between_threads() {
        let ids = std::sync::Arc::new(DeterministicIdGenerator::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let ids = std::sync::Arc::clone(&ids);
            handles.push(std::thread::spawn(move || {
                (0..50)
                    .map(|_| ids.next_document_id().suffix().to_string())
                    .collect::<Vec<_>>()
            }));
        }
        let mut suffixes: Vec<String> = handles.into_iter().flat_map(|h| h.join().unwrap()).collect();
        suffixes.sort();
        suffixes.dedup();
        assert_eq!(suffixes.len(), 200);
    }
}
