//! Graph export to JSON and PNG.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use font8x8::{UnicodeFonts, BASIC_FONTS};
use image::{Rgb, RgbImage};
use serde::Serialize;

use crate::graph::{Graph, Heat, Thresholds};

#[derive(Serialize)]
struct JsonExport<'a> {
    generated_at: String,
    trace_id: Option<&'a str>,
    warn_ms: f64,
    crit_ms: f64,
    nodes: Vec<JsonNode<'a>>,
    edges: Vec<JsonEdge<'a>>,
}

#[derive(Serialize)]
struct JsonNode<'a> {
    name: &'a str,
    entries: usize,
    errors: usize,
    layer: usize,
}

#[derive(Serialize)]
struct JsonEdge<'a> {
    from: &'a str,
    to: &'a str,
    calls: usize,
    errors: usize,
    avg_ms: Option<f64>,
    max_ms: Option<f64>,
    heat: &'static str,
}

fn heat_name(h: Heat) -> &'static str {
    match h {
        Heat::Unknown => "unknown",
        Heat::Fast => "ok",
        Heat::Slow => "slow",
        Heat::Critical => "critical",
    }
}

pub fn to_json(graph: &Graph, trace_id: Option<&str>, th: Thresholds) -> Result<String> {
    let export = JsonExport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        trace_id,
        warn_ms: th.warn_ms,
        crit_ms: th.crit_ms,
        nodes: graph
            .nodes
            .iter()
            .map(|n| JsonNode { name: &n.name, entries: n.entries, errors: n.errors, layer: n.layer })
            .collect(),
        edges: graph
            .edges
            .iter()
            .map(|e| JsonEdge {
                from: &graph.nodes[e.from].name,
                to: &graph.nodes[e.to].name,
                calls: e.calls,
                errors: e.errors,
                avg_ms: e.avg_ms(),
                max_ms: (e.timed > 0).then_some(e.max_ms),
                heat: heat_name(th.edge_heat(e)),
            })
            .collect(),
    };
    Ok(serde_json::to_string_pretty(&export)?)
}

pub fn write_json(path: &Path, graph: &Graph, trace_id: Option<&str>, th: Thresholds) -> Result<()> {
    let json = to_json(graph, trace_id, th)?;
    std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))
}

/// Default file name such as `archilogger-3f9a1c2b-20240501-120000.png`.
pub fn default_path(dir: &Path, trace_id: Option<&str>, ext: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let label: String = trace_id
        .map(|t| t.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| "all".to_string());
    dir.join(format!("archilogger-{label}-{stamp}.{ext}"))
}

// ---------------------------------------------------------------- PNG

const BG: Rgb<u8> = Rgb([16, 20, 26]);
const NODE_FILL: Rgb<u8> = Rgb([30, 38, 48]);
const TEXT: Rgb<u8> = Rgb([230, 235, 240]);
const MUTED: Rgb<u8> = Rgb([140, 150, 160]);
const OK: Rgb<u8> = Rgb([80, 200, 120]);
const SLOW: Rgb<u8> = Rgb([240, 190, 60]);
const CRIT: Rgb<u8> = Rgb([235, 80, 80]);
const NEUTRAL: Rgb<u8> = Rgb([110, 130, 150]);

fn heat_color(h: Heat) -> Rgb<u8> {
    match h {
        Heat::Unknown => NEUTRAL,
        Heat::Fast => OK,
        Heat::Slow => SLOW,
        Heat::Critical => CRIT,
    }
}

const MARGIN: i32 = 48;
const TITLE_H: i32 = 40;
const ROW_H: i32 = 110;
const NODE_H: i32 = 56;
const GAP: i32 = 240;

fn text_width(s: &str, scale: i32) -> i32 {
    s.chars().count() as i32 * 8 * scale
}

fn put(img: &mut RgbImage, x: i32, y: i32, c: Rgb<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, c);
    }
}

fn fill_rect(img: &mut RgbImage, x: i32, y: i32, w: i32, h: i32, c: Rgb<u8>) {
    for yy in y..y + h {
        for xx in x..x + w {
            put(img, xx, yy, c);
        }
    }
}

fn stroke_rect(img: &mut RgbImage, x: i32, y: i32, w: i32, h: i32, t: i32, c: Rgb<u8>) {
    fill_rect(img, x, y, w, t, c);
    fill_rect(img, x, y + h - t, w, t, c);
    fill_rect(img, x, y, t, h, c);
    fill_rect(img, x + w - t, y, t, h, c);
}

fn line(img: &mut RgbImage, (x0, y0): (i32, i32), (x1, y1): (i32, i32), t: i32, c: Rgb<u8>) {
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y, mut err) = (x0, y0, dx + dy);
    loop {
        fill_rect(img, x - t / 2, y - t / 2, t, t, c);
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

fn draw_text(img: &mut RgbImage, x: i32, y: i32, s: &str, scale: i32, c: Rgb<u8>) {
    for (i, ch) in s.chars().enumerate() {
        let glyph = BASIC_FONTS.get(ch).or_else(|| BASIC_FONTS.get('?')).unwrap_or([0; 8]);
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..8 {
                if bits >> col & 1 == 1 {
                    fill_rect(
                        img,
                        x + (i as i32 * 8 + col) * scale,
                        y + row as i32 * scale,
                        scale,
                        scale,
                        c,
                    );
                }
            }
        }
    }
}

fn arrow_head(img: &mut RgbImage, tip: (i32, i32), from: (i32, i32), c: Rgb<u8>) {
    let (dx, dy) = ((tip.0 - from.0) as f64, (tip.1 - from.1) as f64);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let (ux, uy) = (dx / len, dy / len);
    for sign in [-1.0, 1.0] {
        let bx = tip.0 as f64 - ux * 14.0 - sign * uy * 7.0;
        let by = tip.1 as f64 - uy * 14.0 + sign * ux * 7.0;
        line(img, tip, (bx as i32, by as i32), 3, c);
    }
}

pub fn render_png(
    graph: &Graph,
    trace_id: Option<&str>,
    th: Thresholds,
) -> RgbImage {
    let node_w = graph
        .nodes
        .iter()
        .map(|n| text_width(&n.name, 2) + 40)
        .max()
        .unwrap_or(120)
        .max(120);
    let layers = graph.nodes.iter().map(|n| n.layer).max().unwrap_or(0) as i32 + 1;
    let rows = graph.nodes.iter().map(|n| n.row).fold(0.0_f64, f64::max);
    let legend_w = text_width("legend: ok  slow  critical / error", 1) + 2 * MARGIN;
    let width = (MARGIN * 2 + layers * node_w + (layers - 1) * GAP).max(legend_w).max(480);
    let height = MARGIN * 2 + TITLE_H + (rows.ceil() as i32) * ROW_H + NODE_H + 30;
    let mut img = RgbImage::from_pixel(width as u32, height as u32, BG);

    let title = match trace_id {
        Some(t) => format!("ArchiLogger - trace {t}"),
        None => "ArchiLogger - all traces".to_string(),
    };
    draw_text(&mut img, MARGIN, MARGIN / 2, &title, 2, TEXT);

    let origin = |layer: usize, row: f64| -> (i32, i32) {
        (
            MARGIN + layer as i32 * (node_w + GAP),
            MARGIN + TITLE_H + (row * ROW_H as f64) as i32,
        )
    };

    // Edges first so nodes draw over their ends.
    for e in &graph.edges {
        let (a, b) = (&graph.nodes[e.from], &graph.nodes[e.to]);
        let (ax, ay) = origin(a.layer, a.row);
        let (bx, by) = origin(b.layer, b.row);
        let color = heat_color(th.edge_heat(e));
        let (start, end) = if b.layer > a.layer {
            ((ax + node_w, ay + NODE_H / 2), (bx, by + NODE_H / 2))
        } else if b.layer < a.layer {
            ((ax, ay + NODE_H / 2), (bx + node_w, by + NODE_H / 2))
        } else {
            ((ax + node_w / 2, ay + NODE_H), (bx + node_w / 2, by))
        };
        line(&mut img, start, end, 3, color);
        arrow_head(&mut img, end, start, color);

        let mut label = match e.avg_ms() {
            Some(ms) if ms >= 1000.0 => format!("{:.1}s", ms / 1000.0),
            Some(ms) => format!("{ms:.0}ms"),
            None => "n/a".to_string(),
        };
        if e.errors > 0 {
            label.push_str(&format!(" {}err", e.errors));
        }
        let (mx, my) = ((start.0 + end.0) / 2, (start.1 + end.1) / 2);
        let lw = text_width(&label, 2);
        fill_rect(&mut img, mx - lw / 2 - 4, my - 22, lw + 8, 22, BG);
        draw_text(&mut img, mx - lw / 2, my - 19, &label, 2, color);
    }

    for n in &graph.nodes {
        let (x, y) = origin(n.layer, n.row);
        let border = if n.errors > 0 { CRIT } else { OK };
        fill_rect(&mut img, x, y, node_w, NODE_H, NODE_FILL);
        stroke_rect(&mut img, x, y, node_w, NODE_H, 3, border);
        let tw = text_width(&n.name, 2);
        draw_text(&mut img, x + (node_w - tw) / 2, y + 12, &n.name, 2, TEXT);
        let sub = format!("{} logs, {} err", n.entries, n.errors);
        let sw = text_width(&sub, 1);
        draw_text(&mut img, x + (node_w - sw) / 2, y + 38, &sub, 1, MUTED);
    }

    // Legend
    let ly = height - 26;
    let mut lx = MARGIN;
    draw_text(&mut img, lx, ly, "legend:", 1, MUTED);
    lx += text_width("legend: ", 1);
    for (label, c) in [("ok", OK), ("slow", SLOW), ("critical / error", CRIT)] {
        fill_rect(&mut img, lx, ly, 8, 8, c);
        lx += 12;
        draw_text(&mut img, lx, ly, label, 1, TEXT);
        lx += text_width(label, 1) + 14;
    }
    img
}

pub fn write_png(path: &Path, graph: &Graph, trace_id: Option<&str>, th: Thresholds) -> Result<()> {
    render_png(graph, trace_id, th)
        .save_with_format(path, image::ImageFormat::Png)
        .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_line;

    fn sample() -> Graph {
        let es: Vec<_> = [
            r#"{"trace_id":"t","span_id":"1","service":"gateway","message":"in"}"#,
            r#"{"trace_id":"t","span_id":"2","parent_span_id":"1","service":"orders","duration_ms":700}"#,
            r#"{"trace_id":"t","span_id":"3","parent_span_id":"2","service":"db","level":"error","duration_ms":20}"#,
        ]
        .iter()
        .enumerate()
        .map(|(i, l)| parse_line(l, i + 1).unwrap())
        .collect();
        Graph::build(&es)
    }

    const TH: Thresholds = Thresholds { warn_ms: 100.0, crit_ms: 500.0 };

    #[test]
    fn json_contains_nodes_edges_and_heat() {
        let json = to_json(&sample(), Some("t"), TH).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["trace_id"], "t");
        assert_eq!(v["nodes"].as_array().unwrap().len(), 3);
        let edges = v["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0]["from"], "gateway");
        assert_eq!(edges[0]["heat"], "critical");
        assert_eq!(edges[1]["heat"], "critical"); // error on the db span
    }

    #[test]
    fn png_is_written_and_decodable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.png");
        write_png(&path, &sample(), Some("t"), TH).unwrap();
        let img = image::open(&path).unwrap();
        assert!(img.width() >= 480 && img.height() > 100);
    }

    #[test]
    fn png_handles_empty_graph() {
        let img = render_png(&Graph::default(), None, TH);
        assert!(img.width() > 0);
    }

    #[test]
    fn default_path_sanitizes_trace_id() {
        let p = default_path(Path::new("out"), Some("../../etc"), "json");
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("archilogger-etc-"));
        assert_eq!(p.parent().unwrap(), Path::new("out"));
    }
}
