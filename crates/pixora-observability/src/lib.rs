//! # Pixora Observability
//!
//! Infrastructure logging and metrics scaffolding for Pixora (P0):
//!
//! * [`Redactor`] — best-effort redaction of secrets, tokens and absolute paths;
//! * [`Logger`], [`LogSink`], [`StderrLogSink`], [`MemoryLogSink`] — structured
//!   JSON logs; the `stderr` sink keeps MCP `stdout` clean;
//! * [`MetricsRegistry`] — in-process atomic counters.
//!
//! This crate depends on `pixora-core` only for the shared JSON value model;
//! `pixora-core` never depends on observability.

pub mod log;
pub mod metrics;
pub mod redact;

pub use log::{LogLevel, LogRecord, LogSink, Logger, MemoryLogSink, StderrLogSink};
pub use metrics::MetricsRegistry;
pub use redact::{Redactor, REDACTED, REDACTED_PATH};
