//! Rendering. All drawing code lives here; state changes live in `app`.

use chrono::DateTime;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{Block, Clear, Paragraph, Tabs};
use ratatui::Frame;

use crate::app::{App, View};
use crate::graph::Heat;
use crate::model::{Level, LogEntry};

const ACCENT: Color = Color::Cyan;

pub fn draw(f: &mut Frame, app: &mut App) {
    let [top, body, bottom] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1)]).areas(f.area());

    draw_header(f, app, top);
    match app.view {
        View::Logs => draw_logs(f, app, body),
        View::Traces => draw_traces(f, app, body),
        View::Graph => draw_graph(f, app, body),
    }
    draw_footer(f, app, bottom);
    if app.show_help {
        draw_help(f, f.area());
    }
}

// ------------------------------------------------------------------ helpers

pub fn fmt_ms(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.2}s", ms / 1000.0)
    } else if ms >= 10.0 {
        format!("{ms:.0}ms")
    } else {
        format!("{ms:.1}ms")
    }
}

fn fmt_ts(us: Option<i64>) -> String {
    us.and_then(DateTime::from_timestamp_micros)
        .map(|d| d.format("%H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| "--:--:--.---".to_string())
}

fn short(id: &str, n: usize) -> String {
    id.chars().take(n).collect()
}

fn level_style(l: Level) -> Style {
    match l {
        Level::Trace => Style::new().fg(Color::DarkGray),
        Level::Debug => Style::new().fg(Color::Blue),
        Level::Info => Style::new().fg(Color::Green),
        Level::Warn => Style::new().fg(Color::Yellow),
        Level::Error => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}

fn heat_color(h: Heat) -> Color {
    match h {
        Heat::Unknown => Color::Gray,
        Heat::Fast => Color::Green,
        Heat::Slow => Color::Yellow,
        Heat::Critical => Color::Red,
    }
}

fn pad(s: &str, width: usize) -> String {
    let mut out: String = s.chars().take(width).collect();
    let len = out.chars().count();
    out.extend(std::iter::repeat(' ').take(width - len));
    out
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

fn entry_line(e: &LogEntry, selected: bool) -> Line<'static> {
    let trace = e.trace_id.as_deref().map(|t| short(t, 8)).unwrap_or_default();
    let mut line = Line::from(vec![
        Span::styled(fmt_ts(e.ts_us), Style::new().fg(Color::DarkGray)),
        Span::raw(" "),
        Span::styled(e.level.label(), level_style(e.level)),
        Span::raw(" "),
        Span::styled(pad(&e.service, 14), Style::new().fg(ACCENT)),
        Span::raw(" "),
        Span::styled(pad(&trace, 8), Style::new().fg(Color::Magenta)),
        Span::raw(" "),
        Span::raw(e.message.clone()),
    ]);
    if selected {
        line = line.style(Style::new().bg(Color::Rgb(40, 48, 64)));
    }
    line
}

// ------------------------------------------------------------------- header

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let [tabs_area, stats_area] = Layout::horizontal([Constraint::Length(34), Constraint::Min(0)]).areas(area);
    let tabs = Tabs::new(View::ALL.iter().map(|v| v.title()))
        .select(app.view.index())
        .highlight_style(Style::new().fg(Color::Black).bg(ACCENT).bold())
        .divider(" ");
    f.render_widget(tabs, tabs_area);

    let mut spans = vec![
        Span::raw(format!("{} entries", app.store.entries.len())),
        Span::raw(" | "),
        Span::raw(format!("{} traces", app.store.trace_order.len())),
    ];
    if app.store.bad_count > 0 {
        spans.push(Span::raw(" | "));
        spans.push(Span::styled(format!("{} invalid", app.store.bad_count), Style::new().fg(Color::Yellow)));
    }
    spans.push(Span::raw(" | "));
    if app.ingest_done {
        spans.push(Span::styled("done", Style::new().fg(Color::DarkGray)));
    } else {
        let label = if app.config.follow { "following" } else { "reading" };
        spans.push(Span::styled(format!("● {label}"), Style::new().fg(Color::Green)));
    }
    if let Some(t) = &app.filter.trace {
        spans.push(Span::styled(format!(" | trace={}", short(t, 12)), Style::new().fg(Color::Magenta)));
    }
    if app.filter.min_level > Level::Trace {
        spans.push(Span::styled(
            format!(" | level>={}", app.filter.min_level.label().trim().to_lowercase()),
            Style::new().fg(Color::Yellow),
        ));
    }
    if !app.filter.text.is_empty() {
        spans.push(Span::styled(format!(" | /{}", app.filter.text), Style::new().fg(Color::Yellow)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)).alignment(Alignment::Right), stats_area);
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let line = if let Some(buf) = &app.input {
        Line::from(vec![
            Span::styled("filter: ", Style::new().fg(ACCENT).bold()),
            Span::raw(buf.clone()),
            Span::styled("▌", Style::new().fg(ACCENT)),
            Span::styled("   Enter keep, Esc cancel", Style::new().fg(Color::DarkGray)),
        ])
    } else if let Some((msg, _)) = &app.status {
        Line::from(Span::styled(msg.clone(), Style::new().fg(Color::Yellow)))
    } else {
        let hints = match app.view {
            View::Logs => "↑↓ move  Enter trace filter  / search  l level  f follow  Esc clear",
            View::Traces => "↑↓ select trace  PgUp/PgDn scroll timeline  Enter open graph",
            View::Graph => "click/n select node  drag/arrows pan  +/- zoom  0 fit  a all/trace  Enter logs  e/p export",
        };
        Line::from(vec![
            Span::styled(hints, Style::new().fg(Color::DarkGray)),
            Span::styled("   ? help  q quit", Style::new().fg(Color::DarkGray)),
        ])
    };
    f.render_widget(Paragraph::new(line), area);
}

// --------------------------------------------------------------------- logs

fn draw_logs(f: &mut Frame, app: &mut App, area: Rect) {
    let line_hint = app.selected_entry().map(|e| format!(" · source line {}", e.line_no)).unwrap_or_default();
    let block = Block::bordered().title(format!(" Logs ({}/{}){} ", app.visible.len(), app.store.entries.len(), line_hint));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let h = inner.height as usize;
    app.log_height = h;
    let len = app.visible.len();
    if app.follow_tail && len > 0 {
        app.log_sel = len - 1;
    }
    app.log_sel = app.log_sel.min(len.saturating_sub(1));
    if app.log_sel < app.log_top {
        app.log_top = app.log_sel;
    } else if h > 0 && app.log_sel >= app.log_top + h {
        app.log_top = app.log_sel + 1 - h;
    }
    app.log_top = app.log_top.min(len.saturating_sub(h));

    if len == 0 {
        let msg = if app.store.entries.is_empty() { "Waiting for log entries…" } else { "No entries match the current filters (Esc clears them)" };
        f.render_widget(Paragraph::new(msg).style(Style::new().fg(Color::DarkGray)), inner);
        return;
    }
    let lines: Vec<Line> = app.visible[app.log_top..(app.log_top + h).min(len)]
        .iter()
        .enumerate()
        .map(|(i, &idx)| entry_line(&app.store.entries[idx], app.log_top + i == app.log_sel))
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

// ------------------------------------------------------------------- traces

fn draw_traces(f: &mut Frame, app: &mut App, area: Rect) {
    let [left, right] = Layout::horizontal([Constraint::Percentage(38), Constraint::Min(20)]).areas(area);

    // Trace list
    let block = Block::bordered().title(format!(" Traces ({}) ", app.store.trace_order.len()));
    let inner = block.inner(left);
    f.render_widget(block, left);
    let total = app.store.trace_order.len();
    app.trace_sel = app.trace_sel.min(total.saturating_sub(1));
    let h = inner.height as usize;
    let top = (app.trace_sel + 1).saturating_sub(h);
    if total == 0 {
        f.render_widget(Paragraph::new("No traces yet").style(Style::new().fg(Color::DarkGray)), inner);
    } else {
        let lines: Vec<Line> = app
            .store
            .trace_order
            .iter()
            .enumerate()
            .skip(top)
            .take(h)
            .map(|(i, id)| {
                let t = &app.store.traces[id];
                let dur = t.duration_ms().map(fmt_ms).unwrap_or_else(|| "-".into());
                let mut spans = vec![
                    Span::styled(pad(&short(id, 10), 10), Style::new().fg(Color::Magenta)),
                    Span::raw(format!(" {:>3} svc {:>8} ", t.services.len(), dur)),
                ];
                if t.errors > 0 {
                    spans.push(Span::styled(format!("{} err", t.errors), Style::new().fg(Color::Red)));
                }
                let mut line = Line::from(spans);
                if i == app.trace_sel {
                    line = line.style(Style::new().bg(Color::Rgb(40, 48, 64)).bold());
                }
                line
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    // Timeline of the highlighted trace
    let Some(id) = app.store.trace_order.get(app.trace_sel).cloned() else {
        f.render_widget(Block::bordered().title(" Timeline "), right);
        return;
    };
    let block = Block::bordered().title(format!(" Trace {id} "));
    let inner = block.inner(right);
    f.render_widget(block, right);
    if inner.height < 3 {
        return;
    }
    let path = app.store.trace_path(&id).join(" → ");
    let [path_area, list_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(inner);
    f.render_widget(
        Paragraph::new(Line::from(vec![Span::styled("path: ", Style::new().fg(Color::DarkGray)), Span::styled(path, Style::new().fg(ACCENT).bold())]))
            .wrap(ratatui::widgets::Wrap { trim: true }),
        path_area,
    );

    let sorted = app.store.trace_entries_sorted(&id);
    let t0 = app.store.traces[&id].start_us;
    let max_scroll = sorted.len().saturating_sub(list_area.height as usize);
    app.timeline_scroll = app.timeline_scroll.min(max_scroll);
    let lines: Vec<Line> = sorted
        .iter()
        .skip(app.timeline_scroll)
        .take(list_area.height as usize)
        .map(|&i| {
            let e = &app.store.entries[i];
            let offset = match (e.ts_us, t0) {
                (Some(t), Some(s)) => format!("+{}", fmt_ms((t - s) as f64 / 1000.0)),
                _ => "?".to_string(),
            };
            let mut spans = vec![
                Span::styled(format!("{offset:>9} "), Style::new().fg(Color::DarkGray)),
                Span::styled(e.level.label(), level_style(e.level)),
                Span::raw(" "),
                Span::styled(pad(&e.service, 12), Style::new().fg(ACCENT)),
                Span::raw(" "),
                Span::raw(e.message.clone()),
            ];
            if let Some(d) = e.duration_ms {
                spans.push(Span::styled(format!("  [{}]", fmt_ms(d)), Style::new().fg(Color::Yellow)));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), list_area);
}

// -------------------------------------------------------------------- graph

fn draw_graph(f: &mut Frame, app: &mut App, area: Rect) {
    let [canvas_area, side] = Layout::horizontal([Constraint::Min(30), Constraint::Length(36)]).areas(area);

    let scope = match app.graph_trace() {
        Some(t) => format!("trace {}", short(t, 12)),
        None => "all traces".to_string(),
    };
    let block = Block::bordered().title(format!(" Service graph: {scope} "));
    let inner = block.inner(canvas_area);
    f.render_widget(block, canvas_area);

    if app.graph_dirty {
        app.rebuild_graph();
    }
    if app.graph_area != inner {
        app.graph_area = inner;
        app.fit_pending = true;
    }
    if app.fit_pending {
        app.fit_view();
    }

    draw_graph_side(f, app, side);

    if app.graph.is_empty() {
        let msg = if app.graph_trace().is_some() {
            "No entries for this trace"
        } else {
            "No services yet"
        };
        f.render_widget(Paragraph::new(msg).alignment(Alignment::Center).style(Style::new().fg(Color::DarkGray)), centered(inner, inner.width, 1));
        return;
    }

    let zoom = app.viewport.zoom;
    let th = app.config.thresholds;
    let (xb, yb) = app.world_bounds();

    struct DrawEdge {
        a: (f64, f64),
        b: (f64, f64),
        color: Color,
        label: String,
        arrow: &'static str,
    }
    let mut edges = Vec::new();
    for e in &app.graph.edges {
        let (sx, sy) = app.node_world(e.from);
        let (dx, dy) = app.node_world(e.to);
        let hw_s = app.node_cells_wide(e.from) / 2.0 / zoom;
        let hw_d = app.node_cells_wide(e.to) / 2.0 / zoom;
        let cell = 1.0 / zoom;
        let (a, b, arrow) = if dx > sx {
            ((sx + hw_s, sy), (dx - hw_d - cell * 0.5, dy), "▶")
        } else if dx < sx {
            ((sx - hw_s, sy), (dx + hw_d + cell * 0.5, dy), "◀")
        } else if dy < sy {
            ((sx, sy - cell), (dx, dy + cell), "▼")
        } else {
            ((sx, sy + cell), (dx, dy - cell), "▲")
        };
        let mut label = e.avg_ms().map(fmt_ms).unwrap_or_else(|| "n/a".to_string());
        if e.errors > 0 {
            label.push_str(&format!(" ✖{}", e.errors));
        }
        edges.push(DrawEdge { a, b, color: heat_color(th.edge_heat(e)), label, arrow });
    }

    struct DrawNode {
        pos: (f64, f64),
        text: String,
        style: Style,
    }
    let nodes: Vec<DrawNode> = app
        .graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let selected = app.selected_node.as_deref() == Some(n.name.as_str());
            let bg = if selected {
                Color::White
            } else if n.errors > 0 {
                Color::Red
            } else {
                Color::Green
            };
            let mut style = Style::new().fg(Color::Black).bg(bg);
            if selected {
                style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
            let (x, y) = app.node_world(i);
            let w = app.node_cells_wide(i);
            DrawNode { pos: (x - w / 2.0 / zoom, y), text: format!(" {} ", n.name), style }
        })
        .collect();

    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds(xb)
        .y_bounds(yb)
        .paint(|ctx| {
            for e in &edges {
                ctx.draw(&CanvasLine { x1: e.a.0, y1: e.a.1, x2: e.b.0, y2: e.b.1, color: e.color });
            }
            ctx.layer();
            for e in &edges {
                let cell = 1.0 / zoom;
                let mid = ((e.a.0 + e.b.0) / 2.0, (e.a.1 + e.b.1) / 2.0);
                let half = e.label.chars().count() as f64 / 2.0 * cell;
                ctx.print(mid.0 - half, mid.1 + cell, Line::styled(e.label.clone(), Style::new().fg(e.color)));
                ctx.print(e.b.0, e.b.1, Line::styled(e.arrow, Style::new().fg(e.color)));
            }
            for n in &nodes {
                ctx.print(n.pos.0, n.pos.1, Line::styled(n.text.clone(), n.style));
            }
        });
    f.render_widget(canvas, inner);
}

fn draw_graph_side(f: &mut Frame, app: &App, area: Rect) {
    let th = app.config.thresholds;
    let mut lines: Vec<Line> = Vec::new();
    let dim = Style::new().fg(Color::DarkGray);
    lines.push(Line::from(format!("{} services, {} links", app.graph.nodes.len(), app.graph.edges.len())));
    lines.push(Line::from(""));

    let selected = app
        .selected_node
        .as_ref()
        .and_then(|s| app.graph.nodes.iter().position(|n| &n.name == s));
    if let Some(i) = selected {
        let n = &app.graph.nodes[i];
        lines.push(Line::styled(n.name.clone(), Style::new().fg(ACCENT).bold()));
        lines.push(Line::from(format!("{} log entries", n.entries)));
        lines.push(Line::styled(
            format!("{} errors", n.errors),
            if n.errors > 0 { Style::new().fg(Color::Red) } else { dim },
        ));
        for (title, incoming) in [("Called by", true), ("Calls", false)] {
            lines.push(Line::from(""));
            lines.push(Line::styled(title, Style::new().bold()));
            let edges: Vec<_> = if incoming { app.graph.incoming(i).collect() } else { app.graph.outgoing(i).collect() };
            if edges.is_empty() {
                lines.push(Line::styled("  none", dim));
            }
            for e in edges {
                let other = &app.graph.nodes[if incoming { e.from } else { e.to }].name;
                let mut spans = vec![
                    Span::raw(format!("  {other} ")),
                    Span::styled(
                        e.avg_ms().map(fmt_ms).unwrap_or_else(|| "n/a".into()),
                        Style::new().fg(heat_color(th.edge_heat(e))),
                    ),
                ];
                if e.timed > 0 {
                    spans.push(Span::styled(format!(" max {}", fmt_ms(e.max_ms)), dim));
                }
                if e.errors > 0 {
                    spans.push(Span::styled(format!(" ✖{}", e.errors), Style::new().fg(Color::Red)));
                }
                lines.push(Line::from(spans));
            }
        }
    } else {
        lines.push(Line::styled("Select a node with a click or n/N.", dim));
        lines.push(Line::from(""));
        lines.push(Line::styled("Edge latency", Style::new().bold()));
        lines.push(Line::from(vec![Span::styled("■ ", Style::new().fg(Color::Green)), Span::raw(format!("< {}", fmt_ms(th.warn_ms)))]));
        lines.push(Line::from(vec![Span::styled("■ ", Style::new().fg(Color::Yellow)), Span::raw(format!("{} – {}", fmt_ms(th.warn_ms), fmt_ms(th.crit_ms)))]));
        lines.push(Line::from(vec![Span::styled("■ ", Style::new().fg(Color::Red)), Span::raw(format!("≥ {} or errors", fmt_ms(th.crit_ms)))]));
        lines.push(Line::from(vec![Span::styled("■ ", Style::new().fg(Color::Gray)), Span::raw("no timing data")]));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Details ")).wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

// --------------------------------------------------------------------- help

fn draw_help(f: &mut Frame, area: Rect) {
    let rect = centered(area, 72, 26);
    f.render_widget(Clear, rect);
    let key = |k: &str, d: &str| Line::from(vec![Span::styled(format!("{k:<18}"), Style::new().fg(ACCENT)), Span::raw(d.to_string())]);
    let head = |t: &str| Line::styled(t.to_string(), Style::new().bold().underlined());
    let lines = vec![
        head("Global"),
        key("1 2 3, Tab", "switch view (Logs, Traces, Graph)"),
        key("/", "text filter on service and message"),
        key("Esc", "clear all filters"),
        key("e / p", "export graph as JSON / PNG"),
        key("q, Ctrl-C", "quit"),
        Line::from(""),
        head("Logs"),
        key("↑↓ j k PgUp PgDn", "move"),
        key("g / G", "top / bottom (G resumes live tail)"),
        key("Enter", "filter by the selected entry's trace"),
        key("l", "cycle minimum level"),
        key("f", "toggle live tail"),
        Line::from(""),
        head("Traces"),
        key("↑↓", "choose trace; timeline shows on the right"),
        key("PgUp PgDn", "scroll the timeline"),
        key("Enter", "make it the active trace and open the graph"),
        Line::from(""),
        head("Graph"),
        key("click, n / N", "select node (Enter filters logs to it)"),
        key("drag, ←↓↑→ hjkl", "pan"),
        key("wheel, + / -", "zoom"),
        key("0", "fit graph to the window"),
        key("a", "toggle active trace / all traces"),
    ];
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Help (any key closes) ").border_style(Style::new().fg(ACCENT))),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(fmt_ms(0.5), "0.5ms");
        assert_eq!(fmt_ms(42.4), "42ms");
        assert_eq!(fmt_ms(1500.0), "1.50s");
    }

    #[test]
    fn pad_truncates_and_fills() {
        assert_eq!(pad("abc", 5), "abc  ");
        assert_eq!(pad("abcdef", 3), "abc");
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use crate::app::Config;
    use crate::graph::Thresholds;
    use crate::parser::parse_line;
    use crate::store::Filter;
    use ratatui::{backend::TestBackend, Terminal};

    fn text(term: &Terminal<TestBackend>) -> String {
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn every_view_renders_without_panicking() {
        let cfg = Config { thresholds: Thresholds { warn_ms: 100.0, crit_ms: 500.0 }, export_dir: ".".into(), follow: false };
        let mut app = App::new(cfg, Filter::default());
        let data = std::fs::read_to_string("examples/sample.jsonl").unwrap();
        for (i, l) in data.lines().enumerate() {
            if let Ok(e) = parse_line(l, i + 1) {
                app.ingest(crate::ingest::Msg::Entry(Box::new(e)));
            }
        }
        for size in [(120, 40), (40, 10), (10, 4)] {
            let mut term = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
            for v in View::ALL {
                app.view = v;
                app.graph_dirty = true;
                term.draw(|f| draw(f, &mut app)).unwrap();
            }
            app.show_help = true;
            term.draw(|f| draw(f, &mut app)).unwrap();
            app.show_help = false;
        }
        let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
        app.view = View::Graph;
        app.graph_area = Rect::default();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let t = text(&term);
        assert!(t.contains("api-gateway") && t.contains("payment-service"));
        app.view = View::Logs;
        term.draw(|f| draw(f, &mut app)).unwrap();
        assert!(text(&term).contains("POST /checkout received"));
    }
}
