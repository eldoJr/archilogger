//! Asynchronous log ingestion from stdin or a file (optionally tailing it).

use std::io::SeekFrom;
use std::path::PathBuf;
use std::time::Duration;

use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncSeekExt, BufReader};
use tokio::sync::mpsc::Sender;

use crate::model::LogEntry;
use crate::parser::parse_line;

#[derive(Debug, Clone)]
pub enum Source {
    Stdin,
    File(PathBuf),
}

#[derive(Debug)]
pub enum Msg {
    Entry(Box<LogEntry>),
    Invalid { line_no: usize, error: String },
    /// The source reached EOF and is not being followed.
    Done,
}

const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// Reads the source line by line and forwards parsed messages.
/// Returns when the source ends (never, when following a file) or when the
/// receiver is dropped.
pub async fn run(source: Source, follow: bool, tx: Sender<Msg>) -> std::io::Result<()> {
    tracing::info!(?source, follow, "starting ingestion");
    let result = match source {
        Source::Stdin => read_lines(Box::new(tokio::io::stdin()), false, None, &tx).await,
        Source::File(path) => {
            let file = File::open(&path).await?;
            let watch = follow.then(|| path.clone());
            read_lines(Box::new(file), follow, watch, &tx).await
        }
    };
    if let Err(e) = &result {
        tracing::error!(error = %e, "ingestion failed");
    }
    let _ = tx.send(Msg::Done).await;
    result
}

type Reader = Box<dyn AsyncRead + Unpin + Send>;

async fn read_lines(
    reader: Reader,
    follow: bool,
    watch: Option<PathBuf>,
    tx: &Sender<Msg>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(reader);
    let mut buf = String::new();
    let mut line_no = 0usize;
    let mut offset = 0u64;

    loop {
        let n = match reader.read_line(&mut buf).await {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                // Non-UTF-8 bytes: report and keep going.
                line_no += 1;
                buf.clear();
                if tx.send(Msg::Invalid { line_no, error: e.to_string() }).await.is_err() {
                    return Ok(());
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        offset += n as u64;

        let complete = buf.ends_with('\n');
        if n == 0 || !complete {
            // EOF, possibly with a trailing partial line.
            if !follow {
                if !buf.trim().is_empty() {
                    line_no += 1;
                    if !emit(&buf, line_no, tx).await {
                        return Ok(());
                    }
                }
                return Ok(());
            }
            if tx.is_closed() {
                return Ok(());
            }
            tokio::time::sleep(POLL_INTERVAL).await;
            if let Some(path) = &watch {
                // Handle log rotation / truncation.
                if let Ok(meta) = tokio::fs::metadata(path).await {
                    if meta.len() < offset {
                        tracing::info!("file truncated, restarting from the beginning");
                        let mut file = File::open(path).await?;
                        file.seek(SeekFrom::Start(0)).await?;
                        reader = BufReader::new(Box::new(file));
                        buf.clear();
                        offset = 0;
                    }
                }
            }
            continue;
        }

        line_no += 1;
        let ok = if buf.trim().is_empty() { true } else { emit(&buf, line_no, tx).await };
        buf.clear();
        if !ok {
            return Ok(());
        }
    }
}

/// Parses and sends one line. Returns false when the receiver is gone.
async fn emit(line: &str, line_no: usize, tx: &Sender<Msg>) -> bool {
    let msg = match parse_line(line, line_no) {
        Ok(entry) => Msg::Entry(Box::new(entry)),
        Err(e) => {
            tracing::debug!(line_no, error = %e, "skipping invalid line");
            Msg::Invalid { line_no, error: e.to_string() }
        }
    };
    tx.send(msg).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::sync::mpsc;

    async fn collect(rx: &mut mpsc::Receiver<Msg>) -> (usize, usize) {
        let (mut ok, mut bad) = (0, 0);
        while let Some(m) = rx.recv().await {
            match m {
                Msg::Entry(_) => ok += 1,
                Msg::Invalid { .. } => bad += 1,
                Msg::Done => break,
            }
        }
        (ok, bad)
    }

    #[tokio::test]
    async fn reads_file_and_reports_bad_lines() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, r#"{{"message":"a","service":"x"}}"#).unwrap();
        writeln!(f).unwrap();
        writeln!(f, "garbage").unwrap();
        write!(f, r#"{{"message":"no trailing newline"}}"#).unwrap();
        f.flush().unwrap();

        let (tx, mut rx) = mpsc::channel(16);
        let path = f.path().to_path_buf();
        tokio::spawn(run(Source::File(path), false, tx));
        assert_eq!(collect(&mut rx).await, (2, 1));
    }

    #[tokio::test]
    async fn missing_file_is_an_error() {
        let (tx, _rx) = mpsc::channel(1);
        let r = run(Source::File("/definitely/not/here.jsonl".into()), false, tx).await;
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn follow_picks_up_appended_lines() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, r#"{{"message":"first"}}"#).unwrap();
        f.flush().unwrap();

        let (tx, mut rx) = mpsc::channel(16);
        tokio::spawn(run(Source::File(f.path().to_path_buf()), true, tx));
        assert!(matches!(rx.recv().await, Some(Msg::Entry(_))));

        writeln!(f, r#"{{"message":"second"}}"#).unwrap();
        f.flush().unwrap();
        let next = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.unwrap();
        assert!(matches!(next, Some(Msg::Entry(e)) if e.message == "second"));
    }
}
