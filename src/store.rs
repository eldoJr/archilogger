//! In-memory log storage with a trace index.

use std::collections::{BTreeSet, HashMap};

use crate::model::{Level, LogEntry};

#[derive(Debug, Clone)]
pub struct TraceSummary {
    /// Indices into `Store::entries`.
    pub entries: Vec<usize>,
    pub start_us: Option<i64>,
    pub end_us: Option<i64>,
    pub services: BTreeSet<String>,
    pub errors: usize,
}

impl TraceSummary {
    pub fn duration_ms(&self) -> Option<f64> {
        match (self.start_us, self.end_us) {
            (Some(s), Some(e)) => Some((e - s) as f64 / 1000.0),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Store {
    pub entries: Vec<LogEntry>,
    pub traces: HashMap<String, TraceSummary>,
    /// Trace ids in order of first appearance.
    pub trace_order: Vec<String>,
    pub bad_count: usize,
}

impl Store {
    /// Adds an entry and returns its index.
    pub fn push(&mut self, entry: LogEntry) -> usize {
        let idx = self.entries.len();
        if let Some(id) = &entry.trace_id {
            let summary = match self.traces.get_mut(id) {
                Some(s) => s,
                None => {
                    self.trace_order.push(id.clone());
                    self.traces.entry(id.clone()).or_insert_with(|| TraceSummary {
                        entries: Vec::new(),
                        start_us: None,
                        end_us: None,
                        services: BTreeSet::new(),
                        errors: 0,
                    })
                }
            };
            summary.entries.push(idx);
            if !summary.services.contains(&entry.service) {
                summary.services.insert(entry.service.clone());
            }
            if let Some(ts) = entry.ts_us {
                let end = ts + (entry.duration_ms.unwrap_or(0.0) * 1000.0) as i64;
                summary.start_us = Some(summary.start_us.map_or(ts, |s| s.min(ts)));
                summary.end_us = Some(summary.end_us.map_or(end, |e| e.max(end)));
            }
            if entry.is_error() {
                summary.errors += 1;
            }
        }
        self.entries.push(entry);
        idx
    }

    pub fn push_bad(&mut self) {
        self.bad_count += 1;
    }

    /// Entry indices of a trace sorted by timestamp (file order breaks ties).
    pub fn trace_entries_sorted(&self, id: &str) -> Vec<usize> {
        let Some(t) = self.traces.get(id) else {
            return Vec::new();
        };
        let mut idx = t.entries.clone();
        idx.sort_by_key(|&i| (self.entries[i].ts_us.unwrap_or(i64::MAX), i));
        idx
    }

    /// Services visited by a trace in order, with consecutive repeats collapsed.
    pub fn trace_path(&self, id: &str) -> Vec<String> {
        let mut path: Vec<String> = Vec::new();
        for i in self.trace_entries_sorted(id) {
            let svc = &self.entries[i].service;
            if path.last() != Some(svc) {
                path.push(svc.clone());
            }
        }
        path
    }
}

#[derive(Debug, Clone)]
pub struct Filter {
    pub trace: Option<String>,
    pub min_level: Level,
    /// Lower-cased substring matched against service and message.
    pub text: String,
}

impl Default for Filter {
    fn default() -> Self {
        Filter { trace: None, min_level: Level::Trace, text: String::new() }
    }
}

impl Filter {
    pub fn matches(&self, e: &LogEntry) -> bool {
        if e.level < self.min_level {
            return false;
        }
        if let Some(t) = &self.trace {
            if e.trace_id.as_deref() != Some(t.as_str()) {
                return false;
            }
        }
        if !self.text.is_empty()
            && !e.message.to_lowercase().contains(&self.text)
            && !e.service.to_lowercase().contains(&self.text)
        {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_line;

    fn entry(json: &str) -> LogEntry {
        parse_line(json, 1).unwrap()
    }

    #[test]
    fn groups_entries_by_trace() {
        let mut s = Store::default();
        s.push(entry(r#"{"ts":1700000000,"trace_id":"a","service":"gw","message":"in"}"#));
        s.push(entry(r#"{"ts":1700000001,"trace_id":"a","service":"db","level":"error","message":"x"}"#));
        s.push(entry(r#"{"ts":1700000002,"trace_id":"b","service":"gw","message":"in"}"#));
        assert_eq!(s.trace_order, vec!["a", "b"]);
        let a = &s.traces["a"];
        assert_eq!(a.entries.len(), 2);
        assert_eq!(a.errors, 1);
        assert_eq!(a.duration_ms(), Some(1000.0));
        assert_eq!(s.trace_path("a"), vec!["gw", "db"]);
    }

    #[test]
    fn filter_combines_conditions() {
        let e = entry(r#"{"trace_id":"a","service":"Gateway","level":"warn","message":"Slow upstream"}"#);
        let mut f = Filter::default();
        assert!(f.matches(&e));
        f.min_level = Level::Error;
        assert!(!f.matches(&e));
        f.min_level = Level::Warn;
        f.text = "upstream".into();
        assert!(f.matches(&e));
        f.trace = Some("b".into());
        assert!(!f.matches(&e));
    }

}
