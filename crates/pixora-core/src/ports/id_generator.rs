//! Identifier generator port and the default production implementation.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::ports::clock::{Clock, SystemClock};
use crate::util::id::{
    ArtifactId, CheckpointId, ContentId, ContextId, DocumentId, FrameId, HistoryEntryId, HistoryEpochId,
    IdKind, LayerId, PaletteId, RequestId, SessionId, SubscriptionId, TagId, TaskId, TransactionId,
};

/// Generates opaque suffixes for prefixed identifiers.
pub trait IdGenerator: Send + Sync {
    /// Returns a fresh suffix for the given identifier kind.
    ///
    /// The suffix must contain 1..=64 ASCII alphanumeric or `-` characters.
    fn next_suffix(&self, kind: IdKind) -> String;

    /// Generates a new document id.
    fn next_document_id(&self) -> DocumentId {
        DocumentId::from_generated_suffix(&self.next_suffix(IdKind::Document))
    }

    /// Generates a new layer id.
    fn next_layer_id(&self) -> LayerId {
        LayerId::from_generated_suffix(&self.next_suffix(IdKind::Layer))
    }

    /// Generates a new frame id.
    fn next_frame_id(&self) -> FrameId {
        FrameId::from_generated_suffix(&self.next_suffix(IdKind::Frame))
    }

    /// Generates a new content id.
    fn next_content_id(&self) -> ContentId {
        ContentId::from_generated_suffix(&self.next_suffix(IdKind::Content))
    }

    /// Generates a new tag id.
    fn next_tag_id(&self) -> TagId {
        TagId::from_generated_suffix(&self.next_suffix(IdKind::Tag))
    }

    /// Generates a new palette id.
    fn next_palette_id(&self) -> PaletteId {
        PaletteId::from_generated_suffix(&self.next_suffix(IdKind::Palette))
    }

    /// Generates a new transaction id.
    fn next_transaction_id(&self) -> TransactionId {
        TransactionId::from_generated_suffix(&self.next_suffix(IdKind::Transaction))
    }

    /// Generates a new task id.
    fn next_task_id(&self) -> TaskId {
        TaskId::from_generated_suffix(&self.next_suffix(IdKind::Task))
    }

    /// Generates a new context id.
    fn next_context_id(&self) -> ContextId {
        ContextId::from_generated_suffix(&self.next_suffix(IdKind::Context))
    }

    /// Generates a new artifact id.
    fn next_artifact_id(&self) -> ArtifactId {
        ArtifactId::from_generated_suffix(&self.next_suffix(IdKind::Artifact))
    }

    /// Generates a new subscription id.
    fn next_subscription_id(&self) -> SubscriptionId {
        SubscriptionId::from_generated_suffix(&self.next_suffix(IdKind::Subscription))
    }

    /// Generates a new interactive session id.
    fn next_session_id(&self) -> SessionId {
        SessionId::from_generated_suffix(&self.next_suffix(IdKind::Session))
    }

    /// Generates a new checkpoint id.
    fn next_checkpoint_id(&self) -> CheckpointId {
        CheckpointId::from_generated_suffix(&self.next_suffix(IdKind::Checkpoint))
    }

    /// Generates a new history entry id.
    fn next_history_entry_id(&self) -> HistoryEntryId {
        HistoryEntryId::from_generated_suffix(&self.next_suffix(IdKind::HistoryEntry))
    }

    /// Generates a new request correlation id.
    fn next_request_id(&self) -> RequestId {
        RequestId::from_generated_suffix(&self.next_suffix(IdKind::Request))
    }

    /// Generates a new history epoch id.
    fn next_history_epoch_id(&self) -> HistoryEpochId {
        HistoryEpochId::from_generated_suffix(&self.next_suffix(IdKind::HistoryEpoch))
    }
}

const MASK_48: u64 = (1u64 << 48) - 1;
const MASK_80: u128 = (1u128 << 80) - 1;
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const ULID_CHARS: usize = 26;

/// Production identifier generator: emits monotonic 128-bit ULID-like values
/// (48-bit timestamp in ms + 80-bit randomness/counter) encoded with Crockford
/// base32, independent of the identifier kind (the prefix is added by the
/// typed identifiers).
///
/// Uniqueness relies on a per-call OS-seeded hash state plus a monotonic
/// counter within the same millisecond. The generator is not a cryptographic
/// RNG and must not be used to create secrets or capabilities.
pub struct SystemIdGenerator {
    state: Mutex<IdState>,
}

#[derive(Debug)]
struct IdState {
    initialized: bool,
    last_ms: u64,
    last_random: u128,
}

impl Default for SystemIdGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemIdGenerator {
    /// Creates a generator.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(IdState {
                initialized: false,
                last_ms: 0,
                last_random: 0,
            }),
        }
    }
}

static ENTROPY_COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_random_80() -> u128 {
    let seq = ENTROPY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut value: u128 = 0;
    for round in 0..2u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seq);
        hasher.write_u64(round);
        hasher.write_u32(std::process::id());
        value = (value << 64) | u128::from(hasher.finish());
    }
    let masked = value & MASK_80;
    if masked == 0 {
        1
    } else {
        masked
    }
}

fn encode_crockford(value: u128) -> String {
    let mut out = String::with_capacity(ULID_CHARS);
    for idx in (0..ULID_CHARS).rev() {
        let shift = idx * 5;
        let digit = ((value >> shift) & 31) as usize;
        out.push(CROCKFORD[digit] as char);
    }
    out
}

impl IdGenerator for SystemIdGenerator {
    fn next_suffix(&self, _kind: IdKind) -> String {
        let now = SystemClock::new().now_unix_ms() & MASK_48;
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (ms, random) = if state.initialized && now <= state.last_ms {
            let mut next = (state.last_random + 1) & MASK_80;
            let mut ms = state.last_ms;
            if next == 0 {
                ms = (ms + 1) & MASK_48;
                next = fresh_random_80();
            }
            (ms, next)
        } else {
            (now, fresh_random_80())
        };
        state.initialized = true;
        state.last_ms = ms;
        state.last_random = random;
        let value = (u128::from(ms) << 80) | random;
        encode_crockford(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn generated_ids_are_valid_prefixed_and_unique() {
        let generator = SystemIdGenerator::new();
        let mut seen = BTreeSet::new();
        for _ in 0..2000 {
            let doc = generator.next_document_id();
            assert!(doc.as_str().starts_with("doc_"));
            assert_eq!(doc.suffix().len(), ULID_CHARS);
            assert!(seen.insert(doc.as_str().to_string()), "duplicate id {doc}");
            let task = generator.next_task_id();
            assert!(task.as_str().starts_with("task_"));
            assert_eq!(task.suffix().len(), ULID_CHARS);
            assert!(seen.insert(task.as_str().to_string()));
        }
    }

    #[test]
    fn ulid_values_are_lexicographically_monotonic() {
        let generator = SystemIdGenerator::new();
        let first = generator.next_suffix(IdKind::Document);
        let second = generator.next_suffix(IdKind::Document);
        let third = generator.next_suffix(IdKind::Layer);
        assert!(first < second, "{first} !< {second}");
        assert!(second < third, "{second} !< {third}");
    }

    #[test]
    fn typed_helpers_use_kind_prefixes() {
        let generator = SystemIdGenerator::new();
        assert!(generator.next_layer_id().as_str().starts_with("lyr_"));
        assert!(generator.next_frame_id().as_str().starts_with("frm_"));
        assert!(generator.next_content_id().as_str().starts_with("cnt_"));
        assert!(generator.next_tag_id().as_str().starts_with("tag_"));
        assert!(generator.next_palette_id().as_str().starts_with("pal_"));
        assert!(generator.next_transaction_id().as_str().starts_with("tx_"));
        assert!(generator.next_context_id().as_str().starts_with("ctx_"));
        assert!(generator.next_artifact_id().as_str().starts_with("art_"));
        assert!(generator.next_subscription_id().as_str().starts_with("sub_"));
        assert!(generator.next_session_id().as_str().starts_with("sess_"));
        assert!(generator.next_checkpoint_id().as_str().starts_with("chk_"));
        assert!(generator.next_history_entry_id().as_str().starts_with("undo_"));
        assert!(generator.next_request_id().as_str().starts_with("req_"));
    }

    #[test]
    fn generator_is_safe_to_share_across_threads() {
        let generator = std::sync::Arc::new(SystemIdGenerator::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let generator = std::sync::Arc::clone(&generator);
            handles.push(std::thread::spawn(move || {
                (0..500)
                    .map(|_| generator.next_document_id().as_str().to_string())
                    .collect::<Vec<_>>()
            }));
        }
        let mut all = BTreeSet::new();
        for handle in handles {
            for id in handle.join().unwrap() {
                assert!(all.insert(id), "duplicate id across threads");
            }
        }
        assert_eq!(all.len(), 2000);
    }

    #[test]
    fn trait_object_works() {
        let generator: Box<dyn IdGenerator> = Box::new(SystemIdGenerator::new());
        let id = generator.next_document_id();
        assert!(DocumentId::parse(id.as_str()).is_ok());
    }
}
