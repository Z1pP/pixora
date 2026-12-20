//! Timer/scheduler port.

/// A one-shot task scheduled for later execution.
pub type ScheduledTask = Box<dyn FnOnce() + Send + 'static>;

/// Schedules delayed callbacks.
///
/// Playback and animation tests use a deterministic implementation; the
/// production default is a best-effort background timer.
pub trait Scheduler: Send + Sync {
    /// Executes `task` after at least `delay_ms` milliseconds.
    fn schedule_after(&self, delay_ms: u64, task: ScheduledTask);
}

/// Best-effort scheduler that spawns a timer thread per task.
///
/// This is intentionally simple for the P0 foundation. Latency is bounded by
/// OS scheduling; high-frequency playback uses a dedicated driver loop rather
/// than one timer per frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadScheduler;

impl ThreadScheduler {
    /// Creates a thread scheduler.
    pub const fn new() -> Self {
        Self
    }
}

impl Scheduler for ThreadScheduler {
    fn schedule_after(&self, delay_ms: u64, task: ScheduledTask) {
        let spawned = std::thread::Builder::new()
            .name("pixora-timer".to_string())
            .spawn(move || {
                if delay_ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                task();
            });
        // Best-effort timer: if the OS refuses a thread, the task is dropped.
        drop(spawned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn thread_scheduler_runs_task() {
        let (tx, rx) = mpsc::channel();
        ThreadScheduler::new().schedule_after(
            5,
            Box::new(move || {
                let _ = tx.send(42u32);
            }),
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), 42);
    }

    #[test]
    fn zero_delay_executes() {
        let (tx, rx) = mpsc::channel();
        ThreadScheduler.schedule_after(
            0,
            Box::new(move || {
                let _ = tx.send("now");
            }),
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "now");
    }
}
