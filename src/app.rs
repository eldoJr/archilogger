//! Application state and input handling. Rendering lives in `ui`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::export;
use crate::graph::{Graph, Thresholds};
use crate::ingest::Msg;
use crate::model::LogEntry;
use crate::store::{Filter, Store};

/// Horizontal distance between graph layers, in terminal columns at zoom 1.
pub const LAYER_W: f64 = 32.0;
/// Vertical distance between graph rows, in terminal rows at zoom 1.
pub const ROW_H: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Logs,
    Traces,
    Graph,
}

impl View {
    pub const ALL: [View; 3] = [View::Logs, View::Traces, View::Graph];

    pub fn title(self) -> &'static str {
        match self {
            View::Logs => "1 Logs",
            View::Traces => "2 Traces",
            View::Graph => "3 Graph",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

pub struct Config {
    pub thresholds: Thresholds,
    pub export_dir: PathBuf,
    pub follow: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Viewport {
    pub cx: f64,
    pub cy: f64,
    pub zoom: f64,
}

pub struct App {
    pub config: Config,
    pub store: Store,
    pub view: View,
    pub filter: Filter,
    pub should_quit: bool,
    pub show_help: bool,
    pub ingest_done: bool,
    pub status: Option<(String, Instant)>,
    /// `Some` while the user is typing a text filter.
    pub input: Option<String>,
    input_backup: String,

    // Logs view
    pub visible: Vec<usize>,
    pub log_sel: usize,
    pub log_top: usize,
    pub log_height: usize,
    pub follow_tail: bool,

    // Traces view
    pub trace_sel: usize,
    pub timeline_scroll: usize,

    // Graph view
    pub graph: Graph,
    pub graph_all: bool,
    pub graph_dirty: bool,
    graph_built: Option<Instant>,
    pub graph_area: Rect,
    pub viewport: Viewport,
    pub fit_pending: bool,
    pub selected_node: Option<String>,
    drag_last: Option<(u16, u16)>,
}

impl App {
    pub fn new(config: Config, filter: Filter) -> App {
        App {
            config,
            store: Store::default(),
            view: View::Logs,
            filter,
            should_quit: false,
            show_help: false,
            ingest_done: false,
            status: None,
            input: None,
            input_backup: String::new(),
            visible: Vec::new(),
            log_sel: 0,
            log_top: 0,
            log_height: 20,
            follow_tail: true,
            trace_sel: 0,
            timeline_scroll: 0,
            graph: Graph::default(),
            graph_all: false,
            graph_dirty: true,
            graph_built: None,
            graph_area: Rect::default(),
            viewport: Viewport { cx: 0.0, cy: 0.0, zoom: 1.0 },
            fit_pending: true,
            selected_node: None,
            drag_last: None,
        }
    }

    // ------------------------------------------------------------ ingestion

    pub fn ingest(&mut self, msg: Msg) {
        match msg {
            Msg::Entry(entry) => {
                let idx = self.store.push(*entry);
                if self.filter.matches(&self.store.entries[idx]) {
                    self.visible.push(idx);
                }
                self.graph_dirty = true;
            }
            Msg::Invalid { .. } => self.store.push_bad(),
            Msg::Done => self.ingest_done = true,
        }
    }

    pub fn on_tick(&mut self) {
        if let Some((_, at)) = &self.status {
            if at.elapsed() > Duration::from_secs(5) {
                self.status = None;
            }
        }
        if self.view == View::Graph && self.graph_dirty {
            let stale = self.graph_built.map_or(true, |t| t.elapsed() > Duration::from_millis(250));
            if stale {
                self.rebuild_graph();
            }
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    // -------------------------------------------------------------- filters

    pub fn rebuild_visible(&mut self) {
        let filter = &self.filter;
        self.visible = self
            .store
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| filter.matches(e))
            .map(|(i, _)| i)
            .collect();
        self.log_sel = self.log_sel.min(self.visible.len().saturating_sub(1));
        self.graph_dirty = true;
    }

    fn filters_changed(&mut self) {
        self.rebuild_visible();
        self.fit_pending = true;
    }

    pub fn selected_entry(&self) -> Option<&LogEntry> {
        self.visible.get(self.log_sel).map(|&i| &self.store.entries[i])
    }

    /// Trace id the graph currently shows, if scoped to a single trace.
    pub fn graph_trace(&self) -> Option<&str> {
        if self.graph_all {
            None
        } else {
            self.filter.trace.as_deref()
        }
    }

    // --------------------------------------------------------------- graph

    pub fn rebuild_graph(&mut self) {
        self.graph = match self.graph_trace().and_then(|t| self.store.traces.get(t)) {
            Some(t) => Graph::build(t.entries.iter().map(|&i| &self.store.entries[i])),
            None if self.graph_trace().is_some() => Graph::default(),
            None => Graph::build(self.store.entries.iter()),
        };
        self.graph_dirty = false;
        self.graph_built = Some(Instant::now());
        if let Some(sel) = &self.selected_node {
            if !self.graph.nodes.iter().any(|n| &n.name == sel) {
                self.selected_node = None;
            }
        }
        if self.fit_pending {
            self.fit_view();
        }
    }

    pub fn node_world(&self, i: usize) -> (f64, f64) {
        let n = &self.graph.nodes[i];
        (n.layer as f64 * LAYER_W, -n.row * ROW_H)
    }

    pub fn node_cells_wide(&self, i: usize) -> f64 {
        self.graph.nodes[i].name.chars().count() as f64 + 2.0
    }

    pub fn fit_view(&mut self) {
        let a = self.graph_area;
        if a.width == 0 || a.height == 0 || self.graph.is_empty() {
            self.fit_pending = self.graph.is_empty() || a.width == 0;
            if self.graph.is_empty() {
                self.viewport = Viewport { cx: 0.0, cy: 0.0, zoom: 1.0 };
            }
            return;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for i in 0..self.graph.nodes.len() {
            let (x, y) = self.node_world(i);
            let hw = self.node_cells_wide(i) / 2.0;
            x0 = x0.min(x - hw);
            x1 = x1.max(x + hw);
            y0 = y0.min(y - 1.0);
            y1 = y1.max(y + 1.0);
        }
        let zoom_x = a.width as f64 * 0.85 / (x1 - x0).max(1.0);
        let zoom_y = a.height as f64 * 0.8 / (y1 - y0).max(1.0);
        self.viewport = Viewport {
            cx: (x0 + x1) / 2.0,
            cy: (y0 + y1) / 2.0,
            zoom: zoom_x.min(zoom_y).clamp(0.15, 1.0),
        };
        self.fit_pending = false;
    }

    /// World coordinates to terminal cell coordinates (fractional, absolute).
    pub fn world_to_cell(&self, wx: f64, wy: f64) -> (f64, f64) {
        let v = self.viewport;
        let a = self.graph_area;
        (
            a.x as f64 + a.width as f64 / 2.0 + (wx - v.cx) * v.zoom,
            a.y as f64 + a.height as f64 / 2.0 - (wy - v.cy) * v.zoom,
        )
    }

    /// Visible world bounds as `([x0, x1], [y0, y1])`.
    pub fn world_bounds(&self) -> ([f64; 2], [f64; 2]) {
        let v = self.viewport;
        let (hw, hh) = (self.graph_area.width as f64 / 2.0 / v.zoom, self.graph_area.height as f64 / 2.0 / v.zoom);
        ([v.cx - hw, v.cx + hw], [v.cy - hh, v.cy + hh])
    }

    pub fn node_at(&self, col: u16, row: u16) -> Option<usize> {
        let (px, py) = (col as f64 + 0.5, row as f64 + 0.5);
        (0..self.graph.nodes.len())
            .filter_map(|i| {
                let (wx, wy) = self.node_world(i);
                let (cx, cy) = self.world_to_cell(wx, wy);
                let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
                (dx <= self.node_cells_wide(i) / 2.0 + 0.5 && dy <= 1.0).then_some((i, dx + dy * 4.0))
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| i)
    }

    fn zoom_by(&mut self, factor: f64) {
        self.viewport.zoom = (self.viewport.zoom * factor).clamp(0.1, 6.0);
    }

    fn pan_cells(&mut self, dx: f64, dy: f64) {
        self.viewport.cx += dx / self.viewport.zoom;
        self.viewport.cy -= dy / self.viewport.zoom;
    }

    fn cycle_node(&mut self, step: isize) {
        if self.graph.is_empty() {
            return;
        }
        let n = self.graph.nodes.len() as isize;
        let cur = self
            .selected_node
            .as_ref()
            .and_then(|s| self.graph.nodes.iter().position(|x| &x.name == s))
            .map_or(if step > 0 { -1 } else { 0 }, |i| i as isize);
        let next = (cur + step).rem_euclid(n) as usize;
        self.selected_node = Some(self.graph.nodes[next].name.clone());
        let (wx, wy) = self.node_world(next);
        self.viewport.cx = wx;
        self.viewport.cy = wy;
    }

    // -------------------------------------------------------------- export

    fn export(&mut self, png: bool) {
        if self.graph_dirty {
            self.rebuild_graph();
        }
        if self.graph.is_empty() {
            self.set_status("nothing to export: the graph is empty");
            return;
        }
        let trace = self.graph_trace().map(str::to_owned);
        let path = export::default_path(&self.config.export_dir, trace.as_deref(), if png { "png" } else { "json" });
        let th = self.config.thresholds;
        let res = if png {
            export::write_png(&path, &self.graph, trace.as_deref(), th)
        } else {
            export::write_json(&path, &self.graph, trace.as_deref(), th)
        };
        match res {
            Ok(()) => self.set_status(format!("exported {}", path.display())),
            Err(e) => self.set_status(format!("export failed: {e:#}")),
        }
    }

    // --------------------------------------------------------------- input

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if self.input.is_some() {
            self.handle_search_key(key);
            return;
        }
        if self.show_help {
            self.show_help = false;
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('1') => self.switch_view(View::Logs),
            KeyCode::Char('2') => self.switch_view(View::Traces),
            KeyCode::Char('3') => self.switch_view(View::Graph),
            KeyCode::Tab => self.switch_view(View::ALL[(self.view.index() + 1) % 3]),
            KeyCode::BackTab => self.switch_view(View::ALL[(self.view.index() + 2) % 3]),
            KeyCode::Char('/') => {
                self.input_backup = self.filter.text.clone();
                self.input = Some(self.filter.text.clone());
            }
            KeyCode::Char('e') => self.export(false),
            KeyCode::Char('p') => self.export(true),
            KeyCode::Esc => {
                self.filter = Filter::default();
                self.selected_node = None;
                self.filters_changed();
                self.set_status("filters cleared");
            }
            _ => match self.view {
                View::Logs => self.logs_key(key),
                View::Traces => self.traces_key(key),
                View::Graph => self.graph_key(key),
            },
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        let Some(buf) = self.input.as_mut() else { return };
        match key.code {
            KeyCode::Enter => self.input = None,
            KeyCode::Esc => {
                self.filter.text = std::mem::take(&mut self.input_backup);
                self.input = None;
                self.filters_changed();
            }
            KeyCode::Backspace => {
                buf.pop();
                self.filter.text = buf.to_lowercase();
                self.filters_changed();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                buf.push(c);
                self.filter.text = buf.to_lowercase();
                self.filters_changed();
            }
            _ => {}
        }
    }

    fn switch_view(&mut self, v: View) {
        self.view = v;
        if v == View::Graph {
            self.graph_dirty = true;
            self.rebuild_graph();
        }
    }

    fn move_log_sel(&mut self, delta: isize) {
        let last = self.visible.len().saturating_sub(1);
        self.log_sel = (self.log_sel as isize + delta).clamp(0, last as isize) as usize;
        self.follow_tail = self.log_sel == last;
    }

    fn logs_key(&mut self, key: KeyEvent) {
        let page = self.log_height.max(2) as isize - 1;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_log_sel(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_log_sel(1),
            KeyCode::PageUp => self.move_log_sel(-page),
            KeyCode::PageDown => self.move_log_sel(page),
            KeyCode::Home | KeyCode::Char('g') => {
                self.log_sel = 0;
                self.follow_tail = false;
            }
            KeyCode::End | KeyCode::Char('G') => self.move_log_sel(isize::MAX / 2),
            KeyCode::Char('f') => {
                self.follow_tail = !self.follow_tail;
                if self.follow_tail {
                    self.move_log_sel(isize::MAX / 2);
                }
            }
            KeyCode::Char('l') => {
                self.filter.min_level = self.filter.min_level.next();
                self.filters_changed();
            }
            KeyCode::Enter => {
                let id = self.selected_entry().and_then(|e| e.trace_id.clone());
                match id {
                    Some(id) => {
                        self.set_status(format!("trace filter: {id}"));
                        self.filter.trace = Some(id);
                        self.filters_changed();
                        self.follow_tail = false;
                    }
                    None => self.set_status("this entry has no trace id"),
                }
            }
            _ => {}
        }
    }

    fn traces_key(&mut self, key: KeyEvent) {
        let count = self.store.trace_order.len();
        let last = count.saturating_sub(1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.trace_sel = self.trace_sel.saturating_sub(1);
                self.timeline_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.trace_sel = (self.trace_sel + 1).min(last);
                self.timeline_scroll = 0;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.trace_sel = 0;
                self.timeline_scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.trace_sel = last;
                self.timeline_scroll = 0;
            }
            KeyCode::PageDown => self.timeline_scroll += 10,
            KeyCode::PageUp => self.timeline_scroll = self.timeline_scroll.saturating_sub(10),
            KeyCode::Enter => {
                if let Some(id) = self.store.trace_order.get(self.trace_sel).cloned() {
                    self.filter.trace = Some(id.clone());
                    self.graph_all = false;
                    self.filters_changed();
                    self.follow_tail = false;
                    self.set_status(format!("trace filter: {id}"));
                    self.switch_view(View::Graph);
                }
            }
            _ => {}
        }
    }

    fn graph_key(&mut self, key: KeyEvent) {
        let step = 4.0;
        match key.code {
            KeyCode::Left | KeyCode::Char('h') => self.pan_cells(-step, 0.0),
            KeyCode::Right | KeyCode::Char('l') => self.pan_cells(step, 0.0),
            KeyCode::Up | KeyCode::Char('k') => self.pan_cells(0.0, -step / 2.0),
            KeyCode::Down | KeyCode::Char('j') => self.pan_cells(0.0, step / 2.0),
            KeyCode::Char('+') | KeyCode::Char('=') => self.zoom_by(1.25),
            KeyCode::Char('-') | KeyCode::Char('_') => self.zoom_by(0.8),
            KeyCode::Char('0') => {
                self.fit_pending = true;
                self.fit_view();
            }
            KeyCode::Char('n') => self.cycle_node(1),
            KeyCode::Char('N') => self.cycle_node(-1),
            KeyCode::Char('a') => {
                self.graph_all = !self.graph_all;
                self.fit_pending = true;
                self.rebuild_graph();
                self.set_status(if self.graph_all { "graph: all traces" } else { "graph: active trace" });
            }
            KeyCode::Enter => {
                if let Some(name) = self.selected_node.clone() {
                    self.filter.text = name.to_lowercase();
                    self.filters_changed();
                    self.follow_tail = false;
                    self.switch_view(View::Logs);
                    self.set_status(format!("filtering logs by service: {name}"));
                }
            }
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, ev: MouseEvent) {
        if self.view != View::Graph || self.show_help || self.input.is_some() {
            return;
        }
        let a = self.graph_area;
        let inside = ev.column >= a.x && ev.column < a.x + a.width && ev.row >= a.y && ev.row < a.y + a.height;
        match ev.kind {
            MouseEventKind::Down(MouseButton::Left) if inside => {
                match self.node_at(ev.column, ev.row) {
                    Some(i) => self.selected_node = Some(self.graph.nodes[i].name.clone()),
                    None => self.selected_node = None,
                }
                self.drag_last = Some((ev.column, ev.row));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((lc, lr)) = self.drag_last {
                    let dx = lc as f64 - ev.column as f64;
                    let dy = lr as f64 - ev.row as f64;
                    self.pan_cells(dx, -dy);
                    self.drag_last = Some((ev.column, ev.row));
                }
            }
            MouseEventKind::Up(_) => self.drag_last = None,
            MouseEventKind::ScrollUp if inside => self.zoom_by(1.15),
            MouseEventKind::ScrollDown if inside => self.zoom_by(1.0 / 1.15),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_line;
    use crossterm::event::KeyEventState;

    fn app() -> App {
        let cfg = Config {
            thresholds: Thresholds { warn_ms: 100.0, crit_ms: 500.0 },
            export_dir: std::env::temp_dir(),
            follow: false,
        };
        let mut app = App::new(cfg, Filter::default());
        let lines = [
            r#"{"ts":1,"trace_id":"a","span_id":"1","service":"gw","message":"in"}"#,
            r#"{"ts":2,"trace_id":"a","span_id":"2","parent_span_id":"1","service":"db","level":"error","message":"fail","duration_ms":9}"#,
            r#"{"ts":3,"trace_id":"b","span_id":"1","service":"gw","message":"other"}"#,
        ];
        for (i, l) in lines.iter().enumerate() {
            app.ingest(Msg::Entry(Box::new(parse_line(l, i + 1).unwrap())));
        }
        app
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent { code: c, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE }
    }

    #[test]
    fn enter_in_logs_filters_by_trace() {
        let mut a = app();
        assert_eq!(a.visible.len(), 3);
        a.log_sel = 1;
        a.handle_key(key(KeyCode::Enter));
        assert_eq!(a.filter.trace.as_deref(), Some("a"));
        assert_eq!(a.visible.len(), 2);
        a.handle_key(key(KeyCode::Esc));
        assert_eq!(a.visible.len(), 3);
    }

    #[test]
    fn text_search_filters_live_and_esc_restores() {
        let mut a = app();
        a.handle_key(key(KeyCode::Char('/')));
        for c in "fail".chars() {
            a.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(a.visible.len(), 1);
        a.handle_key(key(KeyCode::Esc));
        assert_eq!(a.visible.len(), 3);
        assert!(a.input.is_none());
    }

    #[test]
    fn level_key_cycles_min_level() {
        let mut a = app();
        for _ in 0..4 {
            a.handle_key(key(KeyCode::Char('l')));
        }
        // trace -> debug -> info -> warn -> error
        assert_eq!(a.visible.len(), 1);
    }

    #[test]
    fn graph_view_selects_trace_from_traces_view() {
        let mut a = app();
        a.handle_key(key(KeyCode::Char('2')));
        a.handle_key(key(KeyCode::Down));
        a.handle_key(key(KeyCode::Enter));
        assert_eq!(a.view, View::Graph);
        assert_eq!(a.filter.trace.as_deref(), Some("b"));
        assert_eq!(a.graph.nodes.len(), 1);
        a.handle_key(key(KeyCode::Char('a')));
        assert_eq!(a.graph.nodes.len(), 2);
    }

    #[test]
    fn click_selects_node() {
        let mut a = app();
        a.graph_area = Rect::new(0, 0, 100, 30);
        a.switch_view(View::Graph);
        a.graph_area = Rect::new(0, 0, 100, 30);
        a.fit_pending = true;
        a.fit_view();
        let i = a.graph.nodes.iter().position(|n| n.name == "db").unwrap();
        let (wx, wy) = a.node_world(i);
        let (cx, cy) = a.world_to_cell(wx, wy);
        assert_eq!(a.node_at(cx as u16, cy as u16), Some(i));
        assert_eq!(a.node_at(0, 0), None);
    }

    #[test]
    fn quit_keys() {
        let mut a = app();
        a.handle_key(key(KeyCode::Char('q')));
        assert!(a.should_quit);
    }
}
