//! Command-line interface.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{bail, Result};
use clap::{Parser, ValueEnum};

use crate::ingest::Source;
use crate::model::Level;

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Png,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum LevelArg {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl From<LevelArg> for Level {
    fn from(l: LevelArg) -> Level {
        match l {
            LevelArg::Trace => Level::Trace,
            LevelArg::Debug => Level::Debug,
            LevelArg::Info => Level::Info,
            LevelArg::Warn => Level::Warn,
            LevelArg::Error => Level::Error,
        }
    }
}

/// Visualize request traces across microservice boundaries from structured JSON logs.
///
/// Reads newline-delimited JSON from FILE or stdin, groups entries by trace ID,
/// and shows them as a log view, a per-trace timeline and a service graph.
/// Press `?` inside the UI for key bindings.
#[derive(Debug, Parser)]
#[command(name = "archilogger", version, about, long_about, after_help = EXAMPLES)]
pub struct Cli {
    /// Log file to read (JSON lines). Use `-` or omit to read stdin.
    #[arg(value_name = "FILE")]
    pub file: Option<PathBuf>,

    /// Keep reading new lines appended to FILE (like `tail -f`).
    #[arg(short, long, requires = "file")]
    pub follow: bool,

    /// Start with this trace ID selected.
    #[arg(short, long, value_name = "ID")]
    pub trace: Option<String>,

    /// Start with only entries at or above this level.
    #[arg(short, long, value_enum, value_name = "LEVEL")]
    pub level: Option<LevelArg>,

    /// Start with a case-insensitive text filter on service and message.
    #[arg(short = 'F', long, value_name = "TEXT")]
    pub filter: Option<String>,

    /// Edge latency (ms) at which the graph turns yellow.
    #[arg(long, default_value_t = 100.0, value_name = "MS")]
    pub warn_ms: f64,

    /// Edge latency (ms) at which the graph turns red.
    #[arg(long, default_value_t = 500.0, value_name = "MS")]
    pub crit_ms: f64,

    /// Directory for exports triggered from the UI (`e` / `p`).
    #[arg(long, default_value = ".", value_name = "DIR")]
    pub export_dir: PathBuf,

    /// Export the graph and exit without starting the UI (needs a finite input).
    #[arg(long, value_enum, value_name = "FORMAT", conflicts_with = "follow")]
    pub export: Option<ExportFormat>,

    /// Output path for --export. Defaults to a generated name in --export-dir.
    #[arg(short, long, requires = "export", value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Disable mouse support.
    #[arg(long)]
    pub no_mouse: bool,

    /// Write diagnostic logs (tracing) to this file. Honors RUST_LOG.
    #[arg(long, value_name = "PATH")]
    pub debug_log: Option<PathBuf>,
}

const EXAMPLES: &str = "\
Examples:
  archilogger app.jsonl                     Browse a log file
  kubectl logs -f deploy/api | archilogger  Read from a pipe
  archilogger -f /var/log/app.jsonl -l warn Tail a file, warnings and above
  archilogger app.jsonl --export png -t abc Write a PNG of one trace's graph";

impl Cli {
    pub fn validate(&self) -> Result<()> {
        if !(self.warn_ms >= 0.0 && self.crit_ms >= self.warn_ms) {
            bail!("--crit-ms must be greater than or equal to --warn-ms, and both non-negative");
        }
        Ok(())
    }

    pub fn source(&self) -> Result<Source> {
        match &self.file {
            Some(p) if p.as_os_str() != "-" => {
                if !p.is_file() {
                    bail!("{}: not a readable file", p.display());
                }
                Ok(Source::File(p.clone()))
            }
            _ => {
                if std::io::stdin().is_terminal() {
                    bail!("no input: pass a FILE or pipe logs into stdin (see --help)");
                }
                Ok(Source::Stdin)
            }
        }
    }
}
