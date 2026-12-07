//! Service dependency graph built from log entries, plus a layered DAG layout.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::model::LogEntry;

#[derive(Debug, Clone, Serialize)]
pub struct GraphNode {
    pub name: String,
    pub entries: usize,
    pub errors: usize,
    /// Left-to-right column (0 = entry point).
    pub layer: usize,
    /// Vertical position within the column, centred across the graph.
    pub row: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
    pub calls: usize,
    pub errors: usize,
    /// Number of calls that had a measurable latency.
    pub timed: usize,
    pub total_ms: f64,
    pub max_ms: f64,
}

impl GraphEdge {
    pub fn avg_ms(&self) -> Option<f64> {
        (self.timed > 0).then(|| self.total_ms / self.timed as f64)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heat {
    Unknown,
    Fast,
    Slow,
    Critical,
}

#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub warn_ms: f64,
    pub crit_ms: f64,
}

impl Thresholds {
    pub fn classify(&self, ms: Option<f64>) -> Heat {
        match ms {
            None => Heat::Unknown,
            Some(v) if v >= self.crit_ms => Heat::Critical,
            Some(v) if v >= self.warn_ms => Heat::Slow,
            Some(_) => Heat::Fast,
        }
    }

    /// Edge colour class: any error makes the edge critical.
    pub fn edge_heat(&self, e: &GraphEdge) -> Heat {
        if e.errors > 0 {
            Heat::Critical
        } else {
            self.classify(e.avg_ms())
        }
    }
}

struct Span {
    service: String,
    parent: Option<String>,
    start_us: Option<i64>,
    duration_ms: Option<f64>,
    error: bool,
}

struct Builder {
    nodes: Vec<GraphNode>,
    node_ix: HashMap<String, usize>,
    edges: Vec<GraphEdge>,
    edge_ix: HashMap<(usize, usize), usize>,
}

impl Builder {
    fn node(&mut self, name: &str) -> usize {
        if let Some(&i) = self.node_ix.get(name) {
            return i;
        }
        let i = self.nodes.len();
        self.nodes.push(GraphNode {
            name: name.to_string(),
            entries: 0,
            errors: 0,
            layer: 0,
            row: 0.0,
        });
        self.node_ix.insert(name.to_string(), i);
        i
    }

    fn edge(&mut self, from: &str, to: &str, latency_ms: Option<f64>, error: bool) {
        let (f, t) = (self.node(from), self.node(to));
        let ix = *self.edge_ix.entry((f, t)).or_insert_with(|| {
            self.edges.push(GraphEdge {
                from: f,
                to: t,
                calls: 0,
                errors: 0,
                timed: 0,
                total_ms: 0.0,
                max_ms: 0.0,
            });
            self.edges.len() - 1
        });
        let e = &mut self.edges[ix];
        e.calls += 1;
        if error {
            e.errors += 1;
        }
        if let Some(ms) = latency_ms.filter(|m| *m >= 0.0) {
            e.timed += 1;
            e.total_ms += ms;
            e.max_ms = e.max_ms.max(ms);
        }
    }
}

impl Graph {
    /// Builds a laid-out graph from the given entries. Entries are grouped by
    /// trace id. Within a trace, `parent_span_id` links produce edges; traces
    /// without span ids fall back to the order of service hand-offs.
    pub fn build<'a>(entries: impl IntoIterator<Item = &'a LogEntry>) -> Graph {
        let mut groups: Vec<(Option<&str>, Vec<&LogEntry>)> = Vec::new();
        let mut group_ix: HashMap<Option<&str>, usize> = HashMap::new();
        for e in entries {
            let key = e.trace_id.as_deref();
            let i = *group_ix.entry(key).or_insert_with(|| {
                groups.push((key, Vec::new()));
                groups.len() - 1
            });
            groups[i].1.push(e);
        }

        let mut b = Builder {
            nodes: Vec::new(),
            node_ix: HashMap::new(),
            edges: Vec::new(),
            edge_ix: HashMap::new(),
        };

        for (_, group) in &groups {
            for e in group {
                let n = b.node(&e.service);
                b.nodes[n].entries += 1;
                if e.is_error() {
                    b.nodes[n].errors += 1;
                }
            }
            if group.iter().any(|e| e.span_id.is_some()) {
                Self::edges_from_spans(&mut b, group);
            } else {
                Self::edges_from_sequence(&mut b, group);
            }
        }

        let mut g = Graph { nodes: b.nodes, edges: b.edges };
        g.layout();
        g
    }

    fn edges_from_spans(b: &mut Builder, group: &[&LogEntry]) {
        let mut spans: HashMap<&str, Span> = HashMap::new();
        let mut order: Vec<&str> = Vec::new();
        for e in group {
            let Some(id) = e.span_id.as_deref() else { continue };
            let span = spans.entry(id).or_insert_with(|| {
                order.push(id);
                Span {
                    service: e.service.clone(),
                    parent: e.parent_span_id.clone(),
                    start_us: e.ts_us,
                    duration_ms: None,
                    error: false,
                }
            });
            if span.parent.is_none() {
                span.parent = e.parent_span_id.clone();
            }
            if e.ts_us.is_some() && (span.start_us.is_none() || e.ts_us < span.start_us) {
                span.start_us = e.ts_us;
            }
            if e.duration_ms.is_some() {
                span.duration_ms = e.duration_ms;
            }
            span.error |= e.is_error();
        }
        for id in order {
            let span = &spans[id];
            let Some(parent) = span.parent.as_deref().and_then(|p| spans.get(p)) else {
                continue;
            };
            if parent.service == span.service {
                continue;
            }
            let latency = span.duration_ms.or_else(|| match (parent.start_us, span.start_us) {
                (Some(p), Some(c)) => Some((c - p) as f64 / 1000.0),
                _ => None,
            });
            b.edge(&parent.service, &span.service, latency, span.error);
        }
    }

    fn edges_from_sequence(b: &mut Builder, group: &[&LogEntry]) {
        let mut sorted: Vec<&&LogEntry> = group.iter().collect();
        sorted.sort_by_key(|e| e.ts_us.unwrap_or(i64::MAX)); // stable: keeps file order on ties
        for pair in sorted.windows(2) {
            let (prev, cur) = (pair[0], pair[1]);
            if prev.service == cur.service {
                continue;
            }
            let latency = match (prev.ts_us, cur.ts_us) {
                (Some(p), Some(c)) => Some((c - p) as f64 / 1000.0),
                _ => None,
            };
            b.edge(&prev.service, &cur.service, latency, cur.is_error());
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn incoming(&self, node: usize) -> impl Iterator<Item = &GraphEdge> {
        self.edges.iter().filter(move |e| e.to == node)
    }

    pub fn outgoing(&self, node: usize) -> impl Iterator<Item = &GraphEdge> {
        self.edges.iter().filter(move |e| e.from == node)
    }

    /// Layered layout (Sugiyama-style): break cycles, assign layers by longest
    /// path, then reduce crossings with barycenter sweeps.
    fn layout(&mut self) {
        let n = self.nodes.len();
        if n == 0 {
            return;
        }

        // 1. Cycle breaking: edges that point back to a node on the DFS stack
        //    are ignored for layering.
        let mut adj = vec![Vec::new(); n];
        for (i, e) in self.edges.iter().enumerate() {
            if e.from != e.to {
                adj[e.from].push((e.to, i));
            }
        }
        let mut state = vec![0u8; n]; // 0 new, 1 on stack, 2 done
        let mut back: HashSet<usize> = HashSet::new();
        fn dfs(u: usize, adj: &[Vec<(usize, usize)>], state: &mut [u8], back: &mut HashSet<usize>) {
            state[u] = 1;
            for &(v, ei) in &adj[u] {
                match state[v] {
                    0 => dfs(v, adj, state, back),
                    1 => {
                        back.insert(ei);
                    }
                    _ => {}
                }
            }
            state[u] = 2;
        }
        // Start from nodes without incoming edges so entry points come first.
        let mut has_in = vec![false; n];
        for e in &self.edges {
            if e.from != e.to {
                has_in[e.to] = true;
            }
        }
        for u in (0..n).filter(|&u| !has_in[u]).chain(0..n) {
            if state[u] == 0 {
                dfs(u, &adj, &mut state, &mut back);
            }
        }

        // 2. Longest-path layering over the acyclic edge set (Kahn).
        let forward: Vec<(usize, usize)> = self
            .edges
            .iter()
            .enumerate()
            .filter(|(i, e)| e.from != e.to && !back.contains(i))
            .map(|(_, e)| (e.from, e.to))
            .collect();
        let mut indeg = vec![0usize; n];
        let mut succ = vec![Vec::new(); n];
        let mut pred = vec![Vec::new(); n];
        for &(f, t) in &forward {
            indeg[t] += 1;
            succ[f].push(t);
            pred[t].push(f);
        }
        let mut layer = vec![0usize; n];
        let mut queue: Vec<usize> = (0..n).filter(|&u| indeg[u] == 0).collect();
        let mut head = 0;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            for &v in &succ[u] {
                layer[v] = layer[v].max(layer[u] + 1);
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    queue.push(v);
                }
            }
        }

        // 3. Ordering within layers.
        let max_layer = *layer.iter().max().unwrap_or(&0);
        let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_layer + 1];
        for u in 0..n {
            layers[layer[u]].push(u);
        }
        let mut pos = vec![0f64; n];
        let refresh = |layers: &Vec<Vec<usize>>, pos: &mut Vec<f64>| {
            for l in layers {
                for (i, &u) in l.iter().enumerate() {
                    pos[u] = i as f64;
                }
            }
        };
        refresh(&layers, &mut pos);
        for _ in 0..4 {
            for l in 1..layers.len() {
                sort_by_barycenter(&mut layers[l], &pred, &pos);
                refresh(&layers, &mut pos);
            }
            for l in (0..layers.len().saturating_sub(1)).rev() {
                sort_by_barycenter(&mut layers[l], &succ, &pos);
                refresh(&layers, &mut pos);
            }
        }

        let tallest = layers.iter().map(Vec::len).max().unwrap_or(1) as f64;
        for (l, members) in layers.iter().enumerate() {
            let offset = (tallest - members.len() as f64) / 2.0;
            for (i, &u) in members.iter().enumerate() {
                self.nodes[u].layer = l;
                self.nodes[u].row = i as f64 + offset;
            }
        }
    }
}

fn sort_by_barycenter(layer: &mut [usize], neighbours: &[Vec<usize>], pos: &[f64]) {
    let key = |u: usize| -> f64 {
        let ns = &neighbours[u];
        if ns.is_empty() {
            pos[u]
        } else {
            ns.iter().map(|&v| pos[v]).sum::<f64>() / ns.len() as f64
        }
    };
    layer.sort_by(|&a, &b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_line;

    fn entries(lines: &[&str]) -> Vec<LogEntry> {
        lines.iter().enumerate().map(|(i, l)| parse_line(l, i + 1).unwrap()).collect()
    }

    #[test]
    fn builds_edges_from_span_parents() {
        let es = entries(&[
            r#"{"trace_id":"t","span_id":"1","service":"gw","message":"in"}"#,
            r#"{"trace_id":"t","span_id":"2","parent_span_id":"1","service":"auth","duration_ms":12}"#,
            r#"{"trace_id":"t","span_id":"3","parent_span_id":"1","service":"orders","duration_ms":80}"#,
            r#"{"trace_id":"t","span_id":"4","parent_span_id":"3","service":"db","level":"error","duration_ms":300,"message":"x"}"#,
            r#"{"trace_id":"t","span_id":"5","parent_span_id":"3","service":"orders","message":"same service"}"#,
        ]);
        let g = Graph::build(&es);
        assert_eq!(g.nodes.len(), 4);
        assert_eq!(g.edges.len(), 3);
        let name = |i: usize| g.nodes[i].name.as_str();
        let db = g.edges.iter().find(|e| name(e.to) == "db").unwrap();
        assert_eq!(name(db.from), "orders");
        assert_eq!(db.errors, 1);
        assert_eq!(db.avg_ms(), Some(300.0));
        let layer = |n: &str| g.nodes.iter().find(|x| x.name == n).unwrap().layer;
        assert_eq!((layer("gw"), layer("auth"), layer("orders"), layer("db")), (0, 1, 1, 2));
    }

    #[test]
    fn falls_back_to_service_handoffs_without_spans() {
        let es = entries(&[
            r#"{"ts":1700000000.000,"trace_id":"t","service":"a","message":"1"}"#,
            r#"{"ts":1700000000.050,"trace_id":"t","service":"b","message":"2"}"#,
            r#"{"ts":1700000000.060,"trace_id":"t","service":"b","message":"3"}"#,
            r#"{"ts":1700000000.200,"trace_id":"t","service":"c","message":"4"}"#,
        ]);
        let g = Graph::build(&es);
        assert_eq!(g.edges.len(), 2);
        assert!((g.edges[0].avg_ms().unwrap() - 50.0).abs() < 1.0);
        assert!((g.edges[1].avg_ms().unwrap() - 140.0).abs() < 1.0);
    }

    #[test]
    fn cycles_do_not_hang_layout() {
        let es = entries(&[
            r#"{"ts":1,"trace_id":"t","service":"a","message":"1"}"#,
            r#"{"ts":2,"trace_id":"t","service":"b","message":"2"}"#,
            r#"{"ts":3,"trace_id":"t","service":"a","message":"3"}"#,
        ]);
        let g = Graph::build(&es);
        assert_eq!(g.edges.len(), 2);
        assert_eq!(g.nodes[0].layer, 0);
        assert_eq!(g.nodes[1].layer, 1);
    }

    #[test]
    fn heat_thresholds() {
        let t = Thresholds { warn_ms: 100.0, crit_ms: 500.0 };
        assert_eq!(t.classify(None), Heat::Unknown);
        assert_eq!(t.classify(Some(5.0)), Heat::Fast);
        assert_eq!(t.classify(Some(100.0)), Heat::Slow);
        assert_eq!(t.classify(Some(900.0)), Heat::Critical);
    }

    #[test]
    fn empty_graph_is_fine() {
        let g = Graph::build(std::iter::empty());
        assert!(g.is_empty());
    }
}
