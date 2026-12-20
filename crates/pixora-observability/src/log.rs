//! Structured logging with mandatory redaction.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use pixora_core::util::JsonValue;

use crate::redact::Redactor;

/// Severity of a log record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    /// Detailed diagnostics, disabled in production defaults.
    Debug,
    /// Normal operational events.
    Info,
    /// Recoverable problems worth attention.
    Warn,
    /// Failures requiring attention.
    Error,
}

impl LogLevel {
    /// Lower-case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        }
    }
}

/// A structured log record after redaction.
#[derive(Clone, Debug, PartialEq)]
pub struct LogRecord {
    /// Unix timestamp in milliseconds.
    pub ts_ms: u64,
    /// Severity.
    pub level: LogLevel,
    /// Subsystem/component name.
    pub target: String,
    /// Redacted message.
    pub message: String,
    /// Redacted structured fields.
    pub fields: BTreeMap<String, JsonValue>,
}

impl LogRecord {
    /// Converts the record to a single-line JSON object.
    pub fn to_json_value(&self) -> JsonValue {
        JsonValue::object([
            ("ts_ms", self.ts_ms.into()),
            ("level", self.level.as_str().into()),
            ("target", self.target.clone().into()),
            ("message", self.message.clone().into()),
            ("fields", JsonValue::Object(self.fields.clone())),
        ])
    }

    /// Serializes the record as canonical compact JSON.
    pub fn to_json_string(&self) -> String {
        self.to_json_value().to_json_string()
    }
}

/// Destination for log records.
///
/// For the MCP stdio transport logs MUST go to `stderr` (stdout is reserved
/// for JSON-RPC), which is why [`StderrLogSink`] is the production default.
pub trait LogSink: Send + Sync {
    /// Writes one record. Implementations must not panic.
    fn write(&self, record: &LogRecord);
}

/// Writes each record as one JSON line to `stderr`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StderrLogSink;

impl LogSink for StderrLogSink {
    fn write(&self, record: &LogRecord) {
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "{}", record.to_json_string());
    }
}

/// Collects records in memory for tests.
#[derive(Debug, Default)]
pub struct MemoryLogSink {
    records: Mutex<Vec<LogRecord>>,
}

impl MemoryLogSink {
    /// Creates an empty sink.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a copy of all records.
    pub fn records(&self) -> Vec<LogRecord> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Number of records.
    pub fn len(&self) -> usize {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Returns `true` if no records were written.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl LogSink for MemoryLogSink {
    fn write(&self, record: &LogRecord) {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(record.clone());
    }
}

/// Structured logger that filters by level and redacts every message/field.
pub struct Logger {
    sink: Box<dyn LogSink>,
    min_level: LogLevel,
    redactor: Redactor,
}

impl Logger {
    /// Creates a logger writing to `sink` at `min_level` and above.
    pub fn new(sink: impl LogSink + 'static, min_level: LogLevel) -> Self {
        Self {
            sink: Box::new(sink),
            min_level,
            redactor: Redactor::new(),
        }
    }

    /// Creates a logger from a boxed sink.
    pub fn with_boxed_sink(sink: Box<dyn LogSink>, min_level: LogLevel) -> Self {
        Self {
            sink,
            min_level,
            redactor: Redactor::new(),
        }
    }

    /// Minimum enabled level.
    pub fn min_level(&self) -> LogLevel {
        self.min_level
    }

    /// Logs an event if `level >= min_level`.
    pub fn log(&self, level: LogLevel, target: &str, message: &str, fields: BTreeMap<String, JsonValue>) {
        if level < self.min_level {
            return;
        }
        let redacted_fields = match self.redactor.redact_json(&JsonValue::Object(fields)) {
            JsonValue::Object(map) => map,
            _ => BTreeMap::new(),
        };
        let record = LogRecord {
            ts_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or(0),
            level,
            target: self.redactor.redact_text(target),
            message: self.redactor.redact_text(message),
            fields: redacted_fields,
        };
        self.sink.write(&record);
    }

    /// Logs a debug message without fields.
    pub fn debug(&self, target: &str, message: &str) {
        self.log(LogLevel::Debug, target, message, BTreeMap::new());
    }

    /// Logs an info message without fields.
    pub fn info(&self, target: &str, message: &str) {
        self.log(LogLevel::Info, target, message, BTreeMap::new());
    }

    /// Logs a warning without fields.
    pub fn warn(&self, target: &str, message: &str) {
        self.log(LogLevel::Warn, target, message, BTreeMap::new());
    }

    /// Logs an error without fields.
    pub fn error(&self, target: &str, message: &str) {
        self.log(LogLevel::Error, target, message, BTreeMap::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_filtering_works() {
        let sink = std::sync::Arc::new(MemoryLogSink::new());
        struct Shared(std::sync::Arc<MemoryLogSink>);
        impl LogSink for Shared {
            fn write(&self, record: &LogRecord) {
                self.0.write(record);
            }
        }
        let logger = Logger::new(Shared(std::sync::Arc::clone(&sink)), LogLevel::Info);
        logger.debug("core", "hidden");
        logger.info("core", "visible info");
        logger.warn("core", "visible warn");
        logger.error("core", "visible error");
        let records = sink.records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].level, LogLevel::Info);
        assert_eq!(records[2].level, LogLevel::Error);
        assert_eq!(logger.min_level(), LogLevel::Info);
    }

    #[test]
    fn messages_and_fields_are_redacted() {
        let sink = std::sync::Arc::new(MemoryLogSink::new());
        struct Shared(std::sync::Arc<MemoryLogSink>);
        impl LogSink for Shared {
            fn write(&self, record: &LogRecord) {
                self.0.write(record);
            }
        }
        let logger = Logger::new(Shared(std::sync::Arc::clone(&sink)), LogLevel::Debug);
        let mut fields = BTreeMap::new();
        fields.insert("token".to_string(), JsonValue::String("abcdef".into()));
        fields.insert(
            "note".to_string(),
            JsonValue::String("Authorization: Bearer zzz and C:\\Users\\Alice\\file.pixora".into()),
        );
        fields.insert("count".to_string(), JsonValue::Int(7));
        logger.log(
            LogLevel::Info,
            "mcp/http",
            "request failed: api_key=sk-123",
            fields,
        );
        logger.debug("core", "plain");

        let records = sink.records();
        assert_eq!(records.len(), 2);
        let first = &records[0];
        assert_eq!(first.message, "request failed: api_key=[REDACTED]");
        assert_eq!(
            first.fields.get("token").and_then(JsonValue::as_str),
            Some("[REDACTED]")
        );
        let note = first.fields.get("note").and_then(JsonValue::as_str).unwrap();
        assert!(!note.contains("zzz"));
        assert!(!note.contains("Alice"));
        assert!(note.contains("[REDACTED]"));
        assert_eq!(first.fields.get("count").and_then(JsonValue::as_i64), Some(7));
        assert!(first.ts_ms > 0);

        let json = first.to_json_value();
        assert_eq!(json.get("level").and_then(JsonValue::as_str), Some("info"));
        assert_eq!(json.get("target").and_then(JsonValue::as_str), Some("mcp/http"));
        let serialized = first.to_json_string();
        assert!(!serialized.contains("sk-123"));
        assert_eq!(JsonValue::parse(&serialized).unwrap(), json);
    }

    #[test]
    fn stderr_sink_writes_valid_json_lines() {
        let record = LogRecord {
            ts_ms: 10,
            level: LogLevel::Warn,
            target: "core".into(),
            message: "hello".into(),
            fields: BTreeMap::new(),
        };
        StderrLogSink.write(&record);
        let json = JsonValue::parse(&record.to_json_string()).unwrap();
        assert_eq!(json.get("fields").unwrap().as_object().unwrap().len(), 0);
    }

    /// The sink must stay usable via a shared reference to test logging from multiple threads.
    #[test]
    fn sink_is_object_safe_and_thread_safe() {
        static SINK: std::sync::OnceLock<MemoryLogSink> = std::sync::OnceLock::new();
        let _ = SINK.get_or_init(MemoryLogSink::new);
        let sink: &'static MemoryLogSink = SINK.get().unwrap();
        struct Shared(&'static MemoryLogSink);
        impl LogSink for Shared {
            fn write(&self, record: &LogRecord) {
                self.0.write(record);
            }
        }
        let logger = std::sync::Arc::new(Logger::new(Shared(sink), LogLevel::Info));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let logger = std::sync::Arc::clone(&logger);
            handles.push(std::thread::spawn(move || {
                for _ in 0..25 {
                    logger.info("core", "message");
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(sink.len(), 100);
    }
}
