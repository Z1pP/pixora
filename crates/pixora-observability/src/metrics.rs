//! Lock-free atomic counters for lightweight local metrics.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Registry of named `u64` counters.
///
/// Counters are created lazily on first use and updated with atomic
/// operations; reading a snapshot takes a short read lock. No external
/// telemetry is implied: metrics stay in-process unless an embedder exports them.
#[derive(Debug, Default)]
pub struct MetricsRegistry {
    counters: RwLock<BTreeMap<String, Arc<AtomicU64>>>,
}

impl MetricsRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    fn counter(&self, name: &str) -> Arc<AtomicU64> {
        {
            let guard = self
                .counters
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(counter) = guard.get(name) {
                return Arc::clone(counter);
            }
        }
        let mut guard = self
            .counters
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(name.to_string())
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        )
    }

    /// Increments a counter by one and returns the new value.
    pub fn inc(&self, name: &str) -> u64 {
        self.add(name, 1)
    }

    /// Adds `value` to a counter and returns the new value.
    pub fn add(&self, name: &str, value: u64) -> u64 {
        let counter = self.counter(name);
        let previous = counter.fetch_add(value, Ordering::Relaxed);
        previous.saturating_add(value)
    }

    /// Returns the current value of a counter (`0` if it was never incremented).
    pub fn get(&self, name: &str) -> u64 {
        let guard = self
            .counters
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(name)
            .map(|counter| counter.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    /// Returns a sorted snapshot of all counters.
    pub fn snapshot(&self) -> BTreeMap<String, u64> {
        let guard = self
            .counters
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .map(|(name, counter)| (name.clone(), counter.load(Ordering::Relaxed)))
            .collect()
    }

    /// Resets every counter to zero (names are kept).
    pub fn reset(&self) {
        let guard = self
            .counters
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for counter in guard.values() {
            counter.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inc_add_get_snapshot_reset() {
        let metrics = MetricsRegistry::new();
        assert_eq!(metrics.get("missing"), 0);
        assert_eq!(metrics.inc("calls.total"), 1);
        assert_eq!(metrics.add("calls.total", 4), 5);
        assert_eq!(metrics.add("errors", 2), 2);
        assert_eq!(metrics.get("calls.total"), 5);
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.get("calls.total"), Some(&5));
        assert_eq!(snapshot.get("errors"), Some(&2));
        assert_eq!(snapshot.len(), 2);
        metrics.reset();
        assert_eq!(metrics.get("calls.total"), 0);
        assert_eq!(metrics.snapshot().len(), 2);
    }

    #[test]
    fn concurrent_increments_are_not_lost() {
        let metrics = Arc::new(MetricsRegistry::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let metrics = Arc::clone(&metrics);
            handles.push(std::thread::spawn(move || {
                for _ in 0..500 {
                    metrics.inc("concurrent");
                    metrics.add("other", 2);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(metrics.get("concurrent"), 2000);
        assert_eq!(metrics.get("other"), 4000);
    }
}
