//! Progress sink that records updates for assertions.

use std::sync::Mutex;

use pixora_core::ports::{ProgressSink, ProgressUpdate};

/// Records every progress update.
#[derive(Debug, Default)]
pub struct RecordingProgressSink {
    updates: Mutex<Vec<ProgressUpdate>>,
}

impl RecordingProgressSink {
    /// Creates an empty sink.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a copy of all recorded updates.
    pub fn updates(&self) -> Vec<ProgressUpdate> {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Number of recorded updates.
    pub fn len(&self) -> usize {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Returns `true` if nothing has been reported.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Removes all recorded updates.
    pub fn clear(&self) {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

impl ProgressSink for RecordingProgressSink {
    fn report(&self, update: ProgressUpdate) {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(update);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_clears_updates() {
        let sink = RecordingProgressSink::new();
        assert!(sink.is_empty());
        sink.report(ProgressUpdate::new(1, Some(3)).with_message("one"));
        sink.report(ProgressUpdate::new(2, Some(3)));
        assert_eq!(sink.len(), 2);
        assert_eq!(sink.updates()[0].message.as_deref(), Some("one"));
        sink.clear();
        assert!(sink.is_empty());
    }
}
