//! Test host scaffold: bundles deterministic ports and test policy.
//!
//! P0 provides only the scaffold. Domain services (AppHost, Application API)
//! are attached to this bundle in later stages as they are implemented.

use pixora_core::policy::Policy;

use crate::clock::{VirtualClock, DEFAULT_TEST_EPOCH_MS};
use crate::fs::TempWorkspace;
use crate::ids::DeterministicIdGenerator;
use crate::progress::RecordingProgressSink;
use crate::scheduler::ManualScheduler;

/// A self-contained deterministic environment for tests.
pub struct TestHost {
    policy: Policy,
    clock: VirtualClock,
    ids: DeterministicIdGenerator,
    scheduler: ManualScheduler,
    workspace: TempWorkspace,
    progress: RecordingProgressSink,
}

impl Default for TestHost {
    fn default() -> Self {
        Self::new()
    }
}

impl TestHost {
    /// Creates a test host with [`Policy::for_tests`].
    pub fn new() -> Self {
        Self::with_policy(Policy::for_tests())
    }

    /// Creates a test host with a custom policy.
    ///
    /// # Panics
    /// Panics if the policy fails [`Policy::validate`].
    pub fn with_policy(policy: Policy) -> Self {
        policy.validate().expect("invalid test policy");
        let clock = VirtualClock::new(DEFAULT_TEST_EPOCH_MS);
        let scheduler = ManualScheduler::new(clock.clone());
        Self {
            policy,
            clock,
            ids: DeterministicIdGenerator::new(),
            scheduler,
            workspace: TempWorkspace::new("pixora-test-host"),
            progress: RecordingProgressSink::new(),
        }
    }

    /// Policy snapshot used by the host.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Deterministic clock.
    pub fn clock(&self) -> &VirtualClock {
        &self.clock
    }

    /// Deterministic identifier generator.
    pub fn ids(&self) -> &DeterministicIdGenerator {
        &self.ids
    }

    /// Deterministic scheduler bound to [`TestHost::clock`].
    pub fn scheduler(&self) -> &ManualScheduler {
        &self.scheduler
    }

    /// Temporary workspace directory (removed when the host is dropped).
    pub fn workspace(&self) -> &TempWorkspace {
        &self.workspace
    }

    /// Recorded progress updates.
    pub fn progress(&self) -> &RecordingProgressSink {
        &self.progress
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixora_core::ports::{Clock, IdGenerator, ProgressSink, ProgressUpdate, Scheduler};

    #[test]
    fn host_bundles_deterministic_ports() {
        let host = TestHost::new();
        assert_eq!(host.policy(), &Policy::for_tests());
        assert_eq!(host.clock().now_unix_ms(), DEFAULT_TEST_EPOCH_MS);
        assert_eq!(host.ids().next_document_id().as_str(), "doc_000001");
        assert!(host.workspace().root().is_dir());
        assert!(host.progress().is_empty());

        host.clock().advance_ms(100);
        assert_eq!(host.clock().monotonic_ms(), DEFAULT_TEST_EPOCH_MS + 100);
        host.scheduler().schedule_after(50, Box::new(|| {}));
        assert_eq!(host.scheduler().pending(), 1);
        assert_eq!(host.scheduler().advance_and_run(50), 1);
        assert_eq!(host.scheduler().pending(), 0);

        host.progress().report(ProgressUpdate::new(1, Some(2)));
        assert_eq!(host.progress().len(), 1);
    }
}
