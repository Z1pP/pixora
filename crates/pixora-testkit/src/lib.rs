//! # Pixora Test Kit
//!
//! Test-only utilities for Pixora crates:
//!
//! * [`VirtualClock`] and [`ManualScheduler`] — deterministic time;
//! * [`DeterministicIdGenerator`] — stable ids such as `doc_000001`;
//! * [`TempWorkspace`] — self-cleaning temporary directories;
//! * [`SplitMix64`] — seeded PRNG for property tests and dataset generators;
//! * [`RecordingProgressSink`] — progress assertions;
//! * [`GoldenStore`] / [`RgbaImage`] — golden-image infrastructure;
//! * [`BenchHarness`] — benchmark results/baseline scaffold;
//! * [`TestHost`] — bundle of the deterministic ports and test policy.
//!
//! This crate must never be used by production code. Architecture tests
//! enforce that `pixora-core` does not depend on it.

pub mod bench;
pub mod clock;
pub mod fs;
pub mod generators;
pub mod golden;
pub mod host;
pub mod ids;
mod naming;
pub mod progress;
pub mod rng;
pub mod scheduler;

pub use bench::{BaselineVerdict, BenchError, BenchHarness, BenchReport, BenchResult};
pub use clock::{VirtualClock, DEFAULT_TEST_EPOCH_MS};
pub use fs::TempWorkspace;
pub use generators::{DocGen, PixelGen};
pub use golden::{GoldenError, GoldenReport, GoldenStatus, GoldenStore, PixelDiff, RgbaImage};
pub use host::TestHost;
pub use ids::DeterministicIdGenerator;
pub use progress::RecordingProgressSink;
pub use rng::SplitMix64;
pub use scheduler::ManualScheduler;
