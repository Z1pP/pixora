//! Progress reporting port.

/// Snapshot of progress for a long-running operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressUpdate {
    /// Completed work units.
    pub current: u64,
    /// Total work units, when known.
    pub total: Option<u64>,
    /// Optional human-readable message.
    pub message: Option<String>,
}

impl ProgressUpdate {
    /// Creates a progress update.
    pub fn new(current: u64, total: Option<u64>) -> Self {
        Self {
            current,
            total,
            message: None,
        }
    }

    /// Attaches a status message.
    #[must_use]
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Receiver of progress updates. Implementations must be cheap and non-blocking.
pub trait ProgressSink: Send + Sync {
    /// Reports a progress snapshot.
    fn report(&self, update: ProgressUpdate);
}

/// Sink that ignores all updates.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopProgressSink;

impl ProgressSink for NoopProgressSink {
    fn report(&self, _update: ProgressUpdate) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn noop_sink_accepts_updates() {
        NoopProgressSink.report(ProgressUpdate::new(1, Some(2)));
    }

    #[test]
    fn progress_update_builder() {
        let update = ProgressUpdate::new(3, Some(10)).with_message("frame 3 of 10");
        assert_eq!(update.current, 3);
        assert_eq!(update.total, Some(10));
        assert_eq!(update.message.as_deref(), Some("frame 3 of 10"));
    }

    #[derive(Default)]
    struct Collector(Mutex<Vec<ProgressUpdate>>);

    impl ProgressSink for Collector {
        fn report(&self, update: ProgressUpdate) {
            self.0.lock().unwrap().push(update);
        }
    }

    #[test]
    fn trait_object_receives_updates() {
        let collector = Collector::default();
        let sink: &dyn ProgressSink = &collector;
        sink.report(ProgressUpdate::new(1, Some(2)));
        sink.report(ProgressUpdate::new(2, Some(2)));
        assert_eq!(collector.0.lock().unwrap().len(), 2);
    }
}
