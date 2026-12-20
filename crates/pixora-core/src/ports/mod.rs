//! Ports: abstract infrastructure boundaries used by Core and Application.
//!
//! Production implementations live here when they have no platform-specific
//! dependencies (system clock, ULID generator, byte streams); test
//! implementations live in `pixora-testkit`.

pub mod bytes;
pub mod cancellation;
pub mod clock;
pub mod id_generator;
pub mod progress;
pub mod scheduler;

pub use bytes::{ByteSink, ByteSource};
pub use cancellation::CancelToken;
pub use clock::{Clock, SystemClock};
pub use id_generator::{IdGenerator, SystemIdGenerator};
pub use progress::{NoopProgressSink, ProgressSink, ProgressUpdate};
pub use scheduler::{ScheduledTask, Scheduler, ThreadScheduler};
