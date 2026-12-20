//! Clock port.

use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Source of wall-clock and monotonic time.
///
/// Domain code depends on this port instead of calling the OS clock directly,
/// so tests can use a deterministic virtual clock.
pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch (wall clock, may jump).
    fn now_unix_ms(&self) -> u64;

    /// Milliseconds since an arbitrary fixed origin (monotonic, never decreases).
    fn monotonic_ms(&self) -> u64;
}

/// Default production clock backed by the operating system.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl SystemClock {
    /// Creates a system clock.
    pub const fn new() -> Self {
        Self
    }
}

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

impl Clock for SystemClock {
    fn now_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }

    fn monotonic_ms(&self) -> u64 {
        let start = PROCESS_START.get_or_init(Instant::now);
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_is_plausible_and_monotonic() {
        let clock = SystemClock::new();
        let wall = clock.now_unix_ms();
        // Later than 2020-01-01 and earlier than year 2100 (sanity bounds only).
        assert!(wall > 1_577_836_800_000, "wall clock looks wrong: {wall}");
        assert!(wall < 4_102_444_800_000, "wall clock looks wrong: {wall}");
        let a = clock.monotonic_ms();
        let b = clock.monotonic_ms();
        assert!(b >= a);
    }
}
