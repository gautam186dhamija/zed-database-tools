//! The results grid, `zed-db ui`, meant for Zed's terminal panel.

mod app;
mod explorer;
mod export;
mod grid;
mod history;
mod jobs;
mod ui;

use std::{
    io::{IsTerminal as _, Write as _},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use base64::Engine as _;
use crossterm::event::{self, Event, KeyEventKind};
use zed_db_client_core::Client;
use zed_db_proto::{CatalogReply, ClientKind, Request, Response, paths::Paths};

pub use crate::history::summary as history_summary;

use crate::app::{App, Effect, View};

/// Marks results of tables opened from the explorer. They share one session.
const EXPLORER_PATH: &str = "explorer";
/// How often to look for new results.
const POLL: Duration = Duration::from_millis(500);
/// Pages fetched between redraws while a large result loads.
const PAGES_PER_TURN: usize = 5;
/// Terminals refuse or truncate larger clipboard sequences.
const MAX_CLIPBOARD: usize = 1024 * 1024;

pub async fn run(paths: &Paths) -> Result<()> {
    anyhow::ensure!(
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        "`zed-db ui` needs a terminal"
    );
    let mut terminal = ratatui::try_init().context("cannot set up the terminal")?;
    let outcome = event_loop(&mut terminal, paths).await;
    ratatui::restore();
    outcome
}

async fn event_loop(terminal: &mut ratatui::DefaultTerminal, paths: &Paths) -> Result<()> {
    let mut app = App::default();
    let mut daemon = None;
    let mut polled: Option<Instant> = None;
    let (finished, mut outcomes) = tokio::sync::mpsc::unbounded_channel();
    loop {
        while let Ok((job, outcome)) = outcomes.try_recv() {
            app.finished(job, outcome);
            polled = None;
        }
        if polled.is_none_or(|at| at.elapsed() >= POLL) {
            refresh(&mut app, &mut daemon, paths).await;
            polled = Some(Instant::now());
        }
        load_rows(&mut app, &mut daemon).await;
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        let wait = if app.next_page().is_some() {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        };
        if !event::poll(wait)? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        let view = app.view;
        let effect = app.key(key);
        if app.view != view {
            // Show what the new view holds without waiting.
            polled = None;
        }
        match effect {
            None => {}
            Some(Effect::ReadSettings) => {
                match jobs::settings() {
                    Ok(settings) => {
                        app.explorer.set_sources(&settings);
                        app.message = settings.warnings.first().cloned();
                    }
                    Err(error) => app.message = Some(format!("{error:#}")),
                }
                polled = None;
            }
            Some(Effect::Start(job)) => jobs::start(&app, job, paths, &finished),
            Some(Effect::Quit) => return Ok(()),
            Some(Effect::Copy { text, what }) => app.message = Some(copy(&text, &what)),
            Some(Effect::Export {
                path,
                content,
                what,
            }) => {
                app.message = Some(match export::write_new(&path, &content) {
                    Ok(()) => format!("saved {what} to {path}"),
                    Err(error) => format!("not saved: {error}"),
                });
            }
        }
    }
}

/// Looks for new results, connecting again if the daemon restarted.
async fn refresh(app: &mut App, daemon: &mut Option<Client>, paths: &Paths) {
    if daemon.is_none() {
        // With no daemon there are no results, but the explorer needs one to
        // read the catalogs cached on disk.
        // The history needs one too, to read its file.
        *daemon = if app.view != View::Results {
            jobs::connect(paths).await.ok()
        } else {
            Client::connect(paths, ClientKind::Tui).await.ok().flatten()
        };
    }
    let Some(client) = daemon else {
        app.connected = false;
        return;
    };
    let pid = client.daemon_pid;
    match client.request(Request::Results).await {
        Ok(Response::Results(results)) => {
            app.connected = true;
            app.sync(pid, results);
        }
        _ => {
            app.connected = false;
            *daemon = None;
            return;
        }
    }
    if app.view == View::History {
        let request = Request::History {
            source: None,
            search: String::new(),
            limit: history::SHOWN,
        };
        if let Ok(Response::History(entries)) = client.request(request).await {
            app.history.set(entries);
        }
    }
    if app.view == View::Explorer {
        load_catalogs(app, client).await;
    }
}

/// Picks up catalogs that were loaded or reloaded since the last look.
async fn load_catalogs(app: &mut App, daemon: &mut Client) {
    let mut changed = false;
    for source in &mut app.explorer.sources {
        let request = Request::Catalog {
            key: source.key(),
            known_revision: source.revision,
        };
        if let Ok(Response::Catalog(CatalogReply::Snapshot(snapshot))) =
            daemon.request(request).await
        {
            source.revision = Some(snapshot.revision);
            source.catalog = Some(Arc::new(snapshot.catalog));
            changed = true;
        }
    }
    if changed {
        app.explorer.rebuild();
    }
}

async fn load_rows(app: &mut App, daemon: &mut Option<Client>) {
    for _ in 0..PAGES_PER_TURN {
        let (Some(client), Some(wanted)) = (daemon.as_mut(), app.next_page()) else {
            return;
        };
        if client.daemon_pid != wanted.daemon {
            return;
        }
        let request = Request::Rows {
            exec_id: wanted.exec_id,
            offset: wanted.offset,
            limit: 1000,
        };
        match client.request(request).await {
            Ok(Response::Rows(page)) => app.add_page(wanted, page),
            _ => {
                *daemon = None;
                return;
            }
        }
    }
}

/// Asks the terminal to set the clipboard (OSC 52), which also works over SSH.
fn copy(text: &str, what: &str) -> String {
    if text.len() > MAX_CLIPBOARD {
        return "too large for the clipboard: use ctrl-e to export to a file".into();
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = std::io::stdout();
    match write!(out, "\x1b]52;c;{encoded}\x07").and_then(|()| out.flush()) {
        Ok(()) => format!("copied {what}"),
        Err(error) => format!("not copied: {error}"),
    }
}
