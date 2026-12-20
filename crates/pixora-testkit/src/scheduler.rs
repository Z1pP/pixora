//! Deterministic manual scheduler driven by a [`VirtualClock`].

use std::sync::Mutex;

use pixora_core::ports::{ScheduledTask, Scheduler};

use crate::clock::VirtualClock;

struct Pending {
    due_ms: u64,
    seq: u64,
    task: ScheduledTask,
}

/// Scheduler that queues tasks until the test advances the clock and calls
/// [`ManualScheduler::run_due`].
pub struct ManualScheduler {
    clock: VirtualClock,
    state: Mutex<State>,
}

struct State {
    next_seq: u64,
    pending: Vec<Pending>,
}

impl ManualScheduler {
    /// Creates a scheduler bound to `clock`.
    pub fn new(clock: VirtualClock) -> Self {
        Self {
            clock,
            state: Mutex::new(State {
                next_seq: 0,
                pending: Vec::new(),
            }),
        }
    }

    /// Number of scheduled tasks that have not been executed yet.
    pub fn pending(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .len()
    }

    /// Executes all tasks whose due time is `<= clock.unix_ms()`.
    ///
    /// Tasks run in `(due_ms, sequence)` order. Tasks may schedule more tasks;
    /// newly scheduled tasks that are already due are executed in the same call.
    /// Returns the number of executed tasks.
    pub fn run_due(&self) -> usize {
        let mut executed = 0usize;
        loop {
            let due_tasks: Vec<Pending> = {
                let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let now = self.clock.unix_ms();
                let (mut due, future): (Vec<Pending>, Vec<Pending>) =
                    state.pending.drain(..).partition(|pending| pending.due_ms <= now);
                state.pending = future;
                due.sort_by_key(|pending| (pending.due_ms, pending.seq));
                due
            };
            if due_tasks.is_empty() {
                break;
            }
            for pending in due_tasks {
                (pending.task)();
                executed += 1;
            }
        }
        executed
    }

    /// Advances the clock by `delta_ms` and runs all tasks that became due.
    pub fn advance_and_run(&self, delta_ms: u64) -> usize {
        self.clock.advance_ms(delta_ms);
        self.run_due()
    }
}

impl Scheduler for ManualScheduler {
    fn schedule_after(&self, delay_ms: u64, task: ScheduledTask) {
        let due_ms = self.clock.unix_ms().saturating_add(delay_ms);
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.next_seq += 1;
        let seq = state.next_seq;
        state.pending.push(Pending { due_ms, seq, task });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};

    fn recorder() -> (
        Arc<StdMutex<Vec<&'static str>>>,
        impl Fn(&'static str) -> ScheduledTask,
    ) {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let factory = {
            let log = Arc::clone(&log);
            move |label: &'static str| -> ScheduledTask {
                let log = Arc::clone(&log);
                Box::new(move || log.lock().unwrap().push(label))
            }
        };
        (log, factory)
    }

    #[test]
    fn tasks_run_in_due_order() {
        let clock = VirtualClock::new(1_000);
        let scheduler = ManualScheduler::new(clock.clone());
        let (log, task) = recorder();
        scheduler.schedule_after(200, task("late"));
        scheduler.schedule_after(50, task("early"));
        scheduler.schedule_after(50, task("early2"));
        assert_eq!(scheduler.pending(), 3);
        assert_eq!(scheduler.run_due(), 0);
        assert_eq!(scheduler.advance_and_run(50), 2);
        assert_eq!(*log.lock().unwrap(), vec!["early", "early2"]);
        assert_eq!(scheduler.pending(), 1);
        assert_eq!(scheduler.advance_and_run(150), 1);
        assert_eq!(*log.lock().unwrap(), vec!["early", "early2", "late"]);
        assert_eq!(scheduler.pending(), 0);
        assert_eq!(scheduler.run_due(), 0);
    }

    #[test]
    fn tasks_can_schedule_follow_up_tasks() {
        let clock = VirtualClock::new(0);
        let scheduler = Arc::new(ManualScheduler::new(clock.clone()));
        let (log, task) = recorder();
        let s1 = Arc::clone(&scheduler);
        let t2 = task("second");
        let log_in = Arc::clone(&log);
        scheduler.schedule_after(
            10,
            Box::new(move || {
                log_in.lock().unwrap().push("first");
                s1.schedule_after(0, t2);
            }),
        );
        let executed = scheduler.advance_and_run(10);
        // "first" runs and schedules "second" at the same virtual time, which
        // runs in the same `run_due` call.
        assert_eq!(executed, 2);
        assert_eq!(*log.lock().unwrap(), vec!["first", "second"]);
        assert_eq!(scheduler.pending(), 0);
    }
}
