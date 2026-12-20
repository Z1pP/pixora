//! Deterministic virtual clock for tests.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use pixora_core::ports::Clock;

/// Default starting wall-clock value used by [`VirtualClock::default`]:
/// 2023-11-14T22:13:20Z.
pub const DEFAULT_TEST_EPOCH_MS: u64 = 1_700_000_000_000;

#[derive(Debug)]
struct ClockInner {
    unix_ms: AtomicU64,
    monotonic_ms: AtomicU64,
}

/// Manually advanced clock shared by clones.
#[derive(Clone, Debug)]
pub struct VirtualClock {
    inner: Arc<ClockInner>,
}

impl VirtualClock {
    /// Creates a clock starting at `start_unix_ms` (also used as monotonic origin).
    pub fn new(start_unix_ms: u64) -> Self {
        Self {
            inner: Arc::new(ClockInner {
                unix_ms: AtomicU64::new(start_unix_ms),
                monotonic_ms: AtomicU64::new(start_unix_ms),
            }),
        }
    }

    /// Advances both wall-clock and monotonic time.
    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        let wall = self.inner.unix_ms.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms;
        self.inner.monotonic_ms.fetch_add(delta_ms, Ordering::SeqCst);
        wall
    }

    /// Sets wall-clock time without moving monotonic time backwards.
    ///
    /// If `unix_ms` is greater than the current monotonic value, monotonic
    /// time is moved forward as well so it never remains behind wall time.
    pub fn set_unix_ms(&self, unix_ms: u64) {
        self.inner.unix_ms.store(unix_ms, Ordering::SeqCst);
        let mut current = self.inner.monotonic_ms.load(Ordering::SeqCst);
        while unix_ms > current {
            match self.inner.monotonic_ms.compare_exchange(
                current,
                unix_ms,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }

    /// Current wall-clock value.
    pub fn unix_ms(&self) -> u64 {
        self.inner.unix_ms.load(Ordering::SeqCst)
    }
}

impl Default for VirtualClock {
    fn default() -> Self {
        Self::new(DEFAULT_TEST_EPOCH_MS)
    }
}

impl Clock for VirtualClock {
    fn now_unix_ms(&self) -> u64 {
        self.inner.unix_ms.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.inner.monotonic_ms.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_epoch_is_fixed() {
        let clock = VirtualClock::default();
        assert_eq!(clock.now_unix_ms(), DEFAULT_TEST_EPOCH_MS);
        assert_eq!(clock.monotonic_ms(), DEFAULT_TEST_EPOCH_MS);
        assert_eq!(clock.unix_ms(), DEFAULT_TEST_EPOCH_MS);
    }

    #[test]
    fn advance_moves_both_clocks_and_is_shared() {
        let clock = VirtualClock::new(1_000);
        let clone = clock.clone();
        assert_eq!(clone.advance_ms(250), 1_250);
        assert_eq!(clock.now_unix_ms(), 1_250);
        assert_eq!(clock.monotonic_ms(), 1_250);
        assert_eq!(clone.monotonic_ms(), 1_250);
    }

    #[test]
    fn setting_wall_clock_backwards_keeps_monotonic() {
        let clock = VirtualClock::new(1_000);
        clock.advance_ms(500);
        clock.set_unix_ms(1_100);
        assert_eq!(clock.now_unix_ms(), 1_100);
        assert_eq!(clock.monotonic_ms(), 1_500);
        clock.set_unix_ms(5_000);
        assert_eq!(clock.now_unix_ms(), 5_000);
        assert_eq!(clock.monotonic_ms(), 5_000);
    }
}
