//! Core data types shared across the application.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn from_str_lossy(s: &str) -> Level {
        match s.trim().to_ascii_lowercase().as_str() {
            "trace" | "trc" | "verbose" => Level::Trace,
            "debug" | "dbg" => Level::Debug,
            "warn" | "warning" | "wrn" => Level::Warn,
            "error" | "err" | "fatal" | "critical" | "crit" | "panic" | "alert" | "emerg" => {
                Level::Error
            }
            _ => Level::Info,
        }
    }

    /// Numeric levels as used by pino/bunyan (10..60).
    pub fn from_number(n: f64) -> Level {
        if n <= 10.0 {
            Level::Trace
        } else if n <= 20.0 {
            Level::Debug
        } else if n <= 30.0 {
            Level::Info
        } else if n <= 40.0 {
            Level::Warn
        } else {
            Level::Error
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }

    pub fn next(self) -> Level {
        match self {
            Level::Trace => Level::Debug,
            Level::Debug => Level::Info,
            Level::Info => Level::Warn,
            Level::Warn => Level::Error,
            Level::Error => Level::Trace,
        }
    }
}

/// One parsed structured log line.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    pub line_no: usize,
    /// Microseconds since the Unix epoch.
    pub ts_us: Option<i64>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
    pub parent_span_id: Option<String>,
    pub service: String,
    pub level: Level,
    pub message: String,
    pub duration_ms: Option<f64>,
    pub status: Option<u16>,
}

impl LogEntry {
    pub fn is_error(&self) -> bool {
        self.level >= Level::Error || self.status.is_some_and(|s| s >= 500)
    }
}
