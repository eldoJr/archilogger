//! Tolerant parser for structured JSON log lines.
//!
//! Real-world services name their fields differently, so each logical field
//! is looked up under a list of common aliases (dotted paths reach into
//! nested objects).

use chrono::DateTime;
use serde_json::{Map, Value};

use crate::model::{Level, LogEntry};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("invalid JSON: {0}")]
    Json(String),
    #[error("expected a JSON object, found {0}")]
    NotObject(&'static str),
    #[error("no recognizable log fields (message, service or trace id)")]
    NoFields,
}

const TRACE_KEYS: &[&str] = &[
    "trace_id", "traceId", "traceID", "trace.id", "dd.trace_id", "request_id", "requestId",
    "x-request-id", "correlation_id", "correlationId",
];
const SPAN_KEYS: &[&str] = &["span_id", "spanId", "spanID", "span.id", "dd.span_id"];
const PARENT_KEYS: &[&str] = &[
    "parent_span_id", "parentSpanId", "parent_id", "parentId", "parentSpanID", "span.parent_id",
];
const SERVICE_KEYS: &[&str] = &[
    "service", "service_name", "serviceName", "service.name", "app", "application", "component",
    "kubernetes.container_name", "container_name", "name",
];
const LEVEL_KEYS: &[&str] = &["level", "severity", "lvl", "log.level", "levelname"];
const MESSAGE_KEYS: &[&str] = &["message", "msg", "event", "text"];
const TS_KEYS: &[&str] = &["timestamp", "ts", "time", "@timestamp", "t", "datetime"];
const DURATION_KEYS: &[&str] = &[
    "duration_ms", "durationMs", "latency_ms", "latencyMs", "elapsed_ms", "took_ms", "duration",
    "latency", "elapsed",
];
const STATUS_KEYS: &[&str] = &["status", "status_code", "statusCode", "http.status_code", "http.status"];

fn lookup<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if !v.is_null() {
                return Some(v);
            }
        }
        if key.contains('.') {
            let mut parts = key.split('.');
            let mut cur = obj.get(parts.next()?);
            for p in parts {
                cur = cur.and_then(|v| v.get(p));
            }
            if let Some(v) = cur {
                if !v.is_null() {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_timestamp_us(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => {
            if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
                return Some(dt.timestamp_micros());
            }
            s.trim().parse::<f64>().ok().map(epoch_to_us)
        }
        Value::Number(n) => n.as_f64().map(epoch_to_us),
        _ => None,
    }
}

/// Guess the unit of an epoch number from its magnitude.
fn epoch_to_us(n: f64) -> i64 {
    let us = if n >= 1e17 {
        n / 1e3 // nanoseconds
    } else if n >= 1e14 {
        n // microseconds
    } else if n >= 1e11 {
        n * 1e3 // milliseconds
    } else {
        n * 1e6 // seconds
    };
    us as i64
}

fn parse_duration_ms(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let s = s.trim();
            let (num, scale) = if let Some(x) = s.strip_suffix("ms") {
                (x, 1.0)
            } else if let Some(x) = s.strip_suffix("µs").or_else(|| s.strip_suffix("us")) {
                (x, 0.001)
            } else if let Some(x) = s.strip_suffix('s') {
                (x, 1000.0)
            } else {
                (s, 1.0)
            };
            num.trim().parse::<f64>().ok().map(|n| n * scale)
        }
        _ => None,
    }
}

fn parse_status(v: &Value) -> Option<u16> {
    match v {
        Value::Number(n) => n.as_u64().filter(|n| (100..600).contains(n)).map(|n| n as u16),
        Value::String(s) => s.trim().parse::<u16>().ok().filter(|n| (100..600).contains(n)),
        _ => None,
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn parse_line(line: &str, line_no: usize) -> Result<LogEntry, ParseError> {
    let value: Value =
        serde_json::from_str(line.trim()).map_err(|e| ParseError::Json(e.to_string()))?;
    let obj = match &value {
        Value::Object(o) => o,
        other => return Err(ParseError::NotObject(kind(other))),
    };

    let trace_id = lookup(obj, TRACE_KEYS).and_then(as_string);
    let service = lookup(obj, SERVICE_KEYS).and_then(as_string);
    let message = lookup(obj, MESSAGE_KEYS).and_then(as_string);
    if trace_id.is_none() && service.is_none() && message.is_none() {
        return Err(ParseError::NoFields);
    }

    let level = match lookup(obj, LEVEL_KEYS) {
        Some(Value::String(s)) => Level::from_str_lossy(s),
        Some(Value::Number(n)) => Level::from_number(n.as_f64().unwrap_or(30.0)),
        _ => Level::Info,
    };

    Ok(LogEntry {
        line_no,
        ts_us: lookup(obj, TS_KEYS).and_then(parse_timestamp_us),
        trace_id,
        span_id: lookup(obj, SPAN_KEYS).and_then(as_string),
        parent_span_id: lookup(obj, PARENT_KEYS).and_then(as_string),
        service: service.unwrap_or_else(|| "unknown".to_string()),
        level,
        message: message.unwrap_or_default(),
        duration_ms: lookup(obj, DURATION_KEYS).and_then(parse_duration_ms),
        status: lookup(obj, STATUS_KEYS).and_then(parse_status),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_entry() {
        let e = parse_line(
            r#"{"timestamp":"2024-05-01T12:00:00.500Z","trace_id":"abc","span_id":"s1","parent_span_id":"s0","service":"auth","level":"warn","message":"slow","duration_ms":12.5,"status":503}"#,
            7,
        )
        .unwrap();
        assert_eq!(e.line_no, 7);
        assert_eq!(e.trace_id.as_deref(), Some("abc"));
        assert_eq!(e.parent_span_id.as_deref(), Some("s0"));
        assert_eq!(e.service, "auth");
        assert_eq!(e.level, Level::Warn);
        assert_eq!(e.duration_ms, Some(12.5));
        assert_eq!(e.ts_us, Some(1_714_564_800_500_000));
        assert!(e.is_error());
    }

    #[test]
    fn understands_aliases_and_nested_fields() {
        let e = parse_line(
            r#"{"time":1714564800123,"traceId":42,"kubernetes":{"container_name":"api"},"lvl":50,"msg":"boom","latency":"2s"}"#,
            1,
        )
        .unwrap();
        assert_eq!(e.trace_id.as_deref(), Some("42"));
        assert_eq!(e.service, "api");
        assert_eq!(e.level, Level::Error);
        assert_eq!(e.duration_ms, Some(2000.0));
        assert_eq!(e.ts_us, Some(1_714_564_800_123_000));
    }

    #[test]
    fn epoch_units_are_detected() {
        assert_eq!(epoch_to_us(1_714_564_800.0), 1_714_564_800_000_000);
        assert_eq!(epoch_to_us(1_714_564_800_000_000_000.0), 1_714_564_800_000_000);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(matches!(parse_line("not json", 1), Err(ParseError::Json(_))));
        assert_eq!(parse_line("[1,2]", 1), Err(ParseError::NotObject("array")));
        assert_eq!(parse_line(r#"{"foo":1}"#, 1), Err(ParseError::NoFields));
    }

    #[test]
    fn missing_service_defaults_to_unknown() {
        let e = parse_line(r#"{"message":"hi"}"#, 1).unwrap();
        assert_eq!(e.service, "unknown");
        assert_eq!(e.level, Level::Info);
    }
}
