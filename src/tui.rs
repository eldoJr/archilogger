//! Terminal setup and the event loop.

use std::io::stdout;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream};
use crossterm::execute;
use futures::StreamExt;
use tokio::sync::mpsc::Receiver;

use crate::app::App;
use crate::ingest::Msg;
use crate::ui;

/// Restores the terminal even if the event loop returns early or panics.
struct TerminalGuard {
    mouse: bool,
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.mouse {
            let _ = execute!(stdout(), DisableMouseCapture);
        }
        ratatui::restore();
    }
}

pub async fn run(mut app: App, mut rx: Receiver<Msg>, mouse: bool) -> Result<()> {
    let mut terminal = ratatui::init(); // also installs a panic hook that restores the terminal
    if mouse {
        execute!(stdout(), EnableMouseCapture)?;
    }
    let _guard = TerminalGuard { mouse };

    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut rx_open = true;
    let mut dirty = true;

    while !app.should_quit {
        if dirty {
            terminal.draw(|f| ui::draw(f, &mut app))?;
            dirty = false;
        }
        tokio::select! {
            _ = tick.tick() => {
                app.on_tick();
                dirty = true;
            }
            ev = events.next() => match ev {
                Some(Ok(Event::Key(k))) => { app.handle_key(k); dirty = true; }
                Some(Ok(Event::Mouse(m))) => { app.handle_mouse(m); dirty = true; }
                Some(Ok(Event::Resize(..))) => dirty = true,
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            msg = rx.recv(), if rx_open => match msg {
                Some(m) => {
                    app.ingest(m);
                    // Drain a burst so heavy input doesn't starve rendering.
                    for _ in 0..4096 {
                        match rx.try_recv() {
                            Ok(m) => app.ingest(m),
                            Err(_) => break,
                        }
                    }
                    dirty = true;
                }
                None => rx_open = false,
            },
        }
    }
    Ok(())
}
