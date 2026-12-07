mod app;
mod cli;
mod export;
mod graph;
mod ingest;
mod model;
mod parser;
mod store;
mod tui;
mod ui;

use anyhow::{bail, Context, Result};
use clap::Parser;
use tokio::sync::mpsc;

use app::{App, Config};
use cli::{Cli, ExportFormat};
use graph::{Graph, Thresholds};
use ingest::Msg;
use store::Filter;

fn init_tracing(cli: &Cli) -> Result<()> {
    // The TUI owns the terminal, so diagnostics go to a file or nowhere.
    let Some(path) = &cli.debug_log else { return Ok(()) };
    let file = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "debug".into()))
        .init();
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    cli.validate()?;
    init_tracing(&cli)?;
    let source = cli.source()?;

    let thresholds = Thresholds { warn_ms: cli.warn_ms, crit_ms: cli.crit_ms };
    let filter = Filter {
        trace: cli.trace.clone(),
        min_level: cli.level.map(Into::into).unwrap_or(model::Level::Trace),
        text: cli.filter.clone().unwrap_or_default().to_lowercase(),
    };

    let (tx, rx) = mpsc::channel(10_000);
    let reader = tokio::spawn(ingest::run(source, cli.follow, tx));

    if let Some(format) = cli.export {
        return export_headless(&cli, format, filter, thresholds, rx, reader).await;
    }

    let config = Config { thresholds, export_dir: cli.export_dir.clone(), follow: cli.follow };
    let mut app = App::new(config, filter);
    app.fit_pending = true;
    tui::run(app, rx, !cli.no_mouse).await?;

    // Surface read errors that happened while the UI was up (e.g. missing file).
    if reader.is_finished() {
        reader.await??;
    }
    Ok(())
}

async fn export_headless(
    cli: &Cli,
    format: ExportFormat,
    filter: Filter,
    th: Thresholds,
    mut rx: mpsc::Receiver<Msg>,
    reader: tokio::task::JoinHandle<std::io::Result<()>>,
) -> Result<()> {
    let mut store = store::Store::default();
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::Entry(e) => {
                store.push(*e);
            }
            Msg::Invalid { line_no, error } => {
                store.push_bad();
                eprintln!("warning: line {line_no}: {error}");
            }
            Msg::Done => break,
        }
    }
    reader.await??;

    if let Some(t) = &filter.trace {
        if !store.traces.contains_key(t) {
            bail!("trace {t} not found in input");
        }
    }
    let graph = Graph::build(store.entries.iter().filter(|e| filter.matches(e)));
    if graph.is_empty() {
        bail!("nothing to export: no entries match");
    }
    let trace = filter.trace.as_deref();
    let ext = if format == ExportFormat::Json { "json" } else { "png" };
    let path = cli.output.clone().unwrap_or_else(|| export::default_path(&cli.export_dir, trace, ext));
    match format {
        ExportFormat::Json => export::write_json(&path, &graph, trace, th)?,
        ExportFormat::Png => export::write_png(&path, &graph, trace, th)?,
    }
    println!("{}", path.display());
    Ok(())
}
