//! The state of the whole screen and what each key does.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zed_db_proto::{ResultInfo, RowPage, Secret};

use crate::{
    explorer::{self, Explorer, Target, Template},
    export::{self, Format},
    grid::Grid,
    history::History,
};

const MAX_TABS: usize = 10;

pub struct Tab {
    pub grid: Grid,
    pub pinned: bool,
    /// The process holding the rest of the rows.
    daemon: u32,
    /// No more rows can be had, though some are missing.
    pub partial: bool,
}

impl Tab {
    pub fn is_loading(&self) -> bool {
        !self.partial && (self.grid.rows.len() as u64) < self.grid.info.held_rows
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Help,
    /// The whole of one value, scrolled by lines.
    Value {
        scroll: u16,
    },
    /// One row as a list of columns.
    Record {
        scroll: u16,
    },
    CopyAs,
    ExportAs,
    ExportPath {
        format: Format,
        input: String,
    },
    Search {
        before: String,
    },
    /// Text to read, such as the definition of an index.
    Text {
        title: String,
        text: String,
        scroll: u16,
    },
    HistorySearch {
        before: String,
    },
    ExplorerSearch {
        before: String,
    },
    Password {
        job: Job,
        input: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Results,
    Explorer,
    History,
}

/// Something that talks to a database, run without blocking the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub source: String,
    pub kind: JobKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobKind {
    /// Reload the source's catalog.
    Load,
    /// Read a table's first rows.
    Open { schema: String, table: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Loaded { relations: u64 },
    Opened,
    PasswordNeeded,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Quit,
    Copy {
        text: String,
        what: String,
    },
    Export {
        path: String,
        content: String,
        what: String,
    },
    Start(Job),
    /// The explorer was opened; the settings may have changed.
    ReadSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    pub daemon: u32,
    pub exec_id: u64,
    pub offset: u64,
}

pub struct App {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub overlay: Option<Overlay>,
    pub message: Option<String>,
    pub connected: bool,
    pub view: View,
    pub explorer: Explorer,
    pub history: History,
    /// Typed passwords, kept only while the grid runs.
    pub passwords: HashMap<String, Secret>,
    /// Rows the grid showed when last drawn, for paging.
    pub page_rows: usize,
    /// The daemon and newest result seen, so closed tabs stay closed.
    seen: (u32, u64),
}

impl Default for App {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            overlay: None,
            message: None,
            connected: false,
            view: View::default(),
            explorer: Explorer::default(),
            history: History::default(),
            passwords: HashMap::new(),
            page_rows: 10,
            seen: (0, 0),
        }
    }
}

impl App {
    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn grid(&mut self) -> Option<&mut Grid> {
        Some(&mut self.tabs.get_mut(self.active)?.grid)
    }

    /// Opens tabs for new results. A file's unpinned tab is reused.
    pub fn sync(&mut self, daemon: u32, mut results: Vec<ResultInfo>) {
        if self.seen.0 != daemon {
            // A new daemon numbers results afresh and lacks the old ones.
            for tab in &mut self.tabs {
                tab.partial |= tab.is_loading();
            }
            self.seen = (daemon, 0);
        }
        results.retain(|result| result.exec_id > self.seen.1);
        results.sort_by_key(|result| result.exec_id);
        for info in results {
            self.seen.1 = info.exec_id;
            let same_file = self.tabs.iter().position(|tab| {
                !tab.pinned
                    && tab.grid.info.path == info.path
                    && tab.grid.info.source == info.source
            });
            let follow = self.tab().is_none_or(|tab| !tab.pinned);
            let tab = Tab {
                grid: Grid::new(info),
                pinned: false,
                daemon,
                partial: false,
            };
            let index = match same_file {
                Some(index) => {
                    self.tabs[index] = tab;
                    index
                }
                None => {
                    self.tabs.push(tab);
                    self.tabs.len() - 1
                }
            };
            if follow {
                self.active = index;
                // Whatever was open belonged to the old rows.
                self.overlay = None;
            }
            self.trim();
        }
    }

    /// Closes the oldest unpinned tabs beyond the limit.
    fn trim(&mut self) {
        while self.tabs.len() > MAX_TABS {
            let Some(oldest) = (0..self.tabs.len())
                .filter(|i| !self.tabs[*i].pinned && *i != self.active)
                .min_by_key(|i| self.tabs[*i].grid.info.exec_id)
            else {
                return;
            };
            self.close(oldest);
        }
    }

    fn close(&mut self, index: usize) {
        self.tabs.remove(index);
        if self.active > index {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
    }

    /// The next rows to fetch, the tab on screen first.
    pub fn next_page(&self) -> Option<PageRequest> {
        let daemon = self.seen.0;
        self.tab()
            .into_iter()
            .chain(&self.tabs)
            .find(|tab| tab.is_loading() && tab.daemon == daemon && self.connected)
            .map(|tab| PageRequest {
                daemon: tab.daemon,
                exec_id: tab.grid.info.exec_id,
                offset: tab.grid.rows.len() as u64,
            })
    }

    pub fn add_page(&mut self, wanted: PageRequest, page: Option<RowPage>) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.daemon == wanted.daemon && tab.grid.info.exec_id == wanted.exec_id)
        else {
            return;
        };
        if tab.grid.rows.len() as u64 != wanted.offset {
            return;
        }
        match page {
            Some(page) if !page.rows.is_empty() => tab.grid.add_rows(page.rows),
            _ => tab.partial = true,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<Effect> {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && key.code == KeyCode::Char('c') {
            return Some(Effect::Quit);
        }
        self.message = None;
        if self.overlay.is_some() {
            return self.overlay_key(key);
        }
        match key.code {
            KeyCode::Char('q') => return Some(Effect::Quit),
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('R') => {
                self.view = if self.view == View::History {
                    View::Results
                } else {
                    View::History
                };
            }
            _ if self.view == View::History => return self.history_key(key),
            KeyCode::Char('b') => {
                if self.view == View::Explorer {
                    self.view = View::Results;
                } else {
                    self.view = View::Explorer;
                    return Some(Effect::ReadSettings);
                }
            }
            _ if self.view == View::Explorer => return self.explorer_key(key),
            KeyCode::Tab if !self.tabs.is_empty() => {
                self.active = (self.active + 1) % self.tabs.len();
            }
            KeyCode::BackTab if !self.tabs.is_empty() => {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
            }
            _ => return self.grid_key(key, control),
        }
        None
    }

    fn history_key(&mut self, key: KeyEvent) -> Option<Effect> {
        let page = self.page_rows.max(1);
        let cursor = self.history.cursor;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.history.move_to(cursor.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.history.move_to(cursor + 1),
            KeyCode::PageUp => self.history.move_to(cursor.saturating_sub(page)),
            KeyCode::PageDown => self.history.move_to(cursor + page),
            KeyCode::Char('g') | KeyCode::Home => self.history.move_to(0),
            KeyCode::Char('G') | KeyCode::End => self.history.move_to(usize::MAX),
            KeyCode::Enter | KeyCode::Char('v') => {
                let entry = self.history.current()?;
                self.overlay = Some(Overlay::Text {
                    title: entry.source.clone(),
                    text: entry.statement.clone(),
                    scroll: 0,
                });
            }
            KeyCode::Char('y') => {
                let text = self.history.current()?.statement.clone();
                return Some(Effect::Copy {
                    text,
                    what: "the statement".into(),
                });
            }
            KeyCode::Char('/') => {
                self.overlay = Some(Overlay::HistorySearch {
                    before: self.history.filter.clone(),
                });
            }
            KeyCode::Esc => self.history.search(String::new()),
            KeyCode::Char('b') => self.view = View::Results,
            _ => {}
        }
        None
    }

    fn explorer_key(&mut self, key: KeyEvent) -> Option<Effect> {
        let page = self.page_rows.max(1);
        let explorer = &mut self.explorer;
        let cursor = explorer.cursor;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => explorer.move_to(cursor.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => explorer.move_to(cursor + 1),
            KeyCode::PageUp => explorer.move_to(cursor.saturating_sub(page)),
            KeyCode::PageDown => explorer.move_to(cursor + page),
            KeyCode::Char('g') | KeyCode::Home => explorer.move_to(0),
            KeyCode::Char('G') | KeyCode::End => explorer.move_to(usize::MAX),
            KeyCode::Right | KeyCode::Char('l') => {
                if explorer.current()?.target != Target::Group {
                    explorer.expand();
                } else if !explorer.current()?.expanded {
                    explorer.toggle_group();
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                let node = explorer.current()?;
                if node.target == Target::Group && node.expanded {
                    explorer.toggle_group();
                } else {
                    explorer.collapse();
                }
            }
            KeyCode::Char(' ') => match explorer.current()?.target {
                Target::Group => explorer.toggle_group(),
                _ => explorer.toggle(),
            },
            KeyCode::Enter => match explorer.current()?.target.clone() {
                Target::Group => explorer.toggle_group(),
                Target::Relation {
                    source,
                    schema,
                    name,
                } => {
                    let source = explorer.sources.get(source)?.name.clone();
                    return self.start(Job {
                        source,
                        kind: JobKind::Open {
                            schema,
                            table: name,
                        },
                    });
                }
                Target::Definition(text) => {
                    let title = explorer.current()?.label.clone();
                    self.overlay = Some(Overlay::Text {
                        title,
                        text,
                        scroll: 0,
                    });
                }
                _ => explorer.toggle(),
            },
            KeyCode::Char('r') => {
                let source = explorer.sources.get(explorer.current_source()?)?;
                let job = Job {
                    source: source.name.clone(),
                    kind: JobKind::Load,
                };
                return self.start(job);
            }
            KeyCode::Char('/') => {
                self.overlay = Some(Overlay::ExplorerSearch {
                    before: explorer.filter.clone(),
                });
            }
            KeyCode::Esc => {
                explorer.filter.clear();
                explorer.rebuild();
            }
            KeyCode::Char('.') => {
                explorer.show_system = !explorer.show_system;
                explorer.rebuild();
            }
            KeyCode::Char('y') => {
                let text = explorer::qualified_name(explorer)?;
                let what = text.clone();
                return Some(Effect::Copy { text, what });
            }
            KeyCode::Char(letter @ ('S' | 'I' | 'U')) => {
                let Target::Relation {
                    source,
                    schema,
                    name,
                } = &explorer.current()?.target
                else {
                    self.message = Some("select a table first".into());
                    return None;
                };
                let relation = explorer.relation(*source, schema, name)?;
                let (template, what) = match letter {
                    'S' => (Template::Select, "SELECT"),
                    'I' => (Template::Insert, "INSERT"),
                    _ => (Template::Update, "UPDATE"),
                };
                return Some(Effect::Copy {
                    text: explorer::template(template, relation, explorer.dialect(*source)),
                    what: format!("a {what} for {name}"),
                });
            }
            _ => {}
        }
        None
    }

    /// Marks the source busy and asks for the job to be run.
    fn start(&mut self, job: Job) -> Option<Effect> {
        let source = self
            .explorer
            .sources
            .iter_mut()
            .find(|s| s.name == job.source)?;
        if source.busy {
            self.message = Some("still working on this source".into());
            return None;
        }
        source.busy = true;
        self.explorer.rebuild();
        Some(Effect::Start(job))
    }

    pub fn finished(&mut self, job: Job, outcome: JobOutcome) {
        if let Some(source) = self
            .explorer
            .sources
            .iter_mut()
            .find(|s| s.name == job.source)
        {
            source.busy = false;
        }
        self.explorer.rebuild();
        match outcome {
            JobOutcome::Loaded { relations } => {
                self.message = Some(format!(
                    "{}: loaded {relations} tables and views",
                    job.source
                ));
            }
            // The new result arrives with the next poll.
            JobOutcome::Opened => self.view = View::Results,
            JobOutcome::PasswordNeeded => {
                // A remembered one was wrong.
                self.passwords.remove(&job.source);
                self.overlay = Some(Overlay::Password {
                    job,
                    input: String::new(),
                });
            }
            JobOutcome::Failed(why) => self.message = Some(why),
        }
    }

    fn grid_key(&mut self, key: KeyEvent, control: bool) -> Option<Effect> {
        let page = self.page_rows.max(1);
        match key.code {
            KeyCode::Char('p') => {
                let tab = self.tabs.get_mut(self.active)?;
                tab.pinned = !tab.pinned;
            }
            KeyCode::Char('x') if !self.tabs.is_empty() => self.close(self.active),
            KeyCode::Char('e') if control && self.tab().is_some() => {
                self.overlay = Some(Overlay::ExportAs);
            }
            _ => {
                let grid = self.grid()?;
                let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                let (row, column) = (grid.row, grid.column);
                let last = grid.len().saturating_sub(1);
                match key.code {
                    KeyCode::Up => grid.move_to(row.saturating_sub(1), column, shift),
                    KeyCode::Down => grid.move_to(row + 1, column, shift),
                    KeyCode::Left => grid.move_to(row, column.saturating_sub(1), shift),
                    KeyCode::Right => grid.move_to(row, column + 1, shift),
                    KeyCode::Char('k') => grid.move_to(row.saturating_sub(1), column, false),
                    KeyCode::Char('j') => grid.move_to(row + 1, column, false),
                    KeyCode::Char('h') => grid.move_to(row, column.saturating_sub(1), false),
                    KeyCode::Char('l') => grid.move_to(row, column + 1, false),
                    KeyCode::Char('K') => grid.move_to(row.saturating_sub(1), column, true),
                    KeyCode::Char('J') => grid.move_to(row + 1, column, true),
                    KeyCode::Char('H') => grid.move_to(row, column.saturating_sub(1), true),
                    KeyCode::Char('L') => grid.move_to(row, column + 1, true),
                    KeyCode::PageUp => grid.move_to(row.saturating_sub(page), column, shift),
                    KeyCode::PageDown => grid.move_to(row + page, column, shift),
                    KeyCode::Char('g') => grid.move_to(0, column, false),
                    KeyCode::Char('G') => grid.move_to(last, column, false),
                    KeyCode::Home => grid.move_to(row, 0, shift),
                    KeyCode::End => grid.move_to(row, usize::MAX, shift),
                    KeyCode::Char('a') if control => {
                        grid.move_to(0, 0, false);
                        grid.move_to(last, usize::MAX, true);
                    }
                    KeyCode::Esc if grid.anchor.is_some() => grid.anchor = None,
                    KeyCode::Esc => grid.set_search(String::new()),
                    KeyCode::Char('s') => grid.cycle_sort(),
                    KeyCode::Char('-') => grid.hide_column(),
                    KeyCode::Char('=') => grid.show_columns(),
                    KeyCode::Char('<') => grid.resize_column(false),
                    KeyCode::Char('>') => grid.resize_column(true),
                    KeyCode::Char('y') => {
                        let (columns, rows) = grid.selected();
                        // One cell is copied exactly, without quoting.
                        let text = match (columns.as_slice(), rows.as_slice()) {
                            ([column], [row]) => row.get(*column)?.clone().unwrap_or_default(),
                            _ => export::format(
                                Format::Tsv,
                                &grid.info.columns,
                                &columns,
                                &rows,
                                false,
                                grid.info.dialect,
                            ),
                        };
                        let what = size(rows.len(), columns.len());
                        return Some(Effect::Copy { text, what });
                    }
                    KeyCode::Char('/') => {
                        let before = grid.search.clone();
                        self.overlay = Some(Overlay::Search { before });
                    }
                    KeyCode::Char('Y') => self.overlay = Some(Overlay::CopyAs),
                    KeyCode::Char('v') | KeyCode::Enter if grid.current_value().is_some() => {
                        self.overlay = Some(Overlay::Value { scroll: 0 });
                    }
                    KeyCode::Char('t') if grid.len() > 0 => {
                        self.overlay = Some(Overlay::Record { scroll: 0 });
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn overlay_key(&mut self, key: KeyEvent) -> Option<Effect> {
        let mut overlay = self.overlay.take()?;
        if key.code == KeyCode::Esc {
            match overlay {
                Overlay::Search { before } => self.grid()?.set_search(before),
                Overlay::ExplorerSearch { before } => {
                    self.explorer.filter = before;
                    self.explorer.rebuild();
                }
                Overlay::HistorySearch { before } => self.history.search(before),
                _ => {}
            }
            return None;
        }
        match &mut overlay {
            Overlay::Help => return None,
            Overlay::HistorySearch { .. } => {
                let mut filter = self.history.filter.clone();
                match key.code {
                    KeyCode::Enter => return None,
                    KeyCode::Backspace => {
                        filter.pop();
                    }
                    KeyCode::Char(c) => filter.push(c),
                    _ => {}
                }
                self.history.search(filter);
            }
            Overlay::ExplorerSearch { .. } => {
                match key.code {
                    KeyCode::Enter => return None,
                    KeyCode::Backspace => {
                        self.explorer.filter.pop();
                    }
                    KeyCode::Char(c) => self.explorer.filter.push(c),
                    _ => {}
                }
                self.explorer.rebuild();
                // Jump to the first thing found.
                if let Some(at) = self.explorer.nodes.iter().position(|node| {
                    matches!(node.target, Target::Relation { .. } | Target::Named(_))
                }) {
                    self.explorer.move_to(at);
                }
            }
            Overlay::Password { job, input } => match key.code {
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) => input.push(c),
                KeyCode::Enter => {
                    let (job, password) = (job.clone(), Secret::new(std::mem::take(input)));
                    self.passwords.insert(job.source.clone(), password);
                    return self.start(job);
                }
                _ => {}
            },
            Overlay::Text { text, scroll, .. } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::Char('y') => {
                    let text = text.clone();
                    self.overlay = Some(overlay);
                    return Some(Effect::Copy {
                        text,
                        what: "the definition".into(),
                    });
                }
                KeyCode::Char('q') | KeyCode::Enter => return None,
                _ => {}
            },
            Overlay::Search { .. } => {
                let grid = self.grid()?;
                let mut search = grid.search.clone();
                match key.code {
                    KeyCode::Enter => return None,
                    KeyCode::Backspace => {
                        search.pop();
                    }
                    KeyCode::Char(c) => search.push(c),
                    _ => {}
                }
                grid.set_search(search);
            }
            Overlay::Value { scroll } | Overlay::Record { scroll } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown => *scroll = scroll.saturating_add(10),
                KeyCode::Left | KeyCode::Char('h') => {
                    let grid = self.grid()?;
                    grid.move_to(grid.row.saturating_sub(1), grid.column, false);
                }
                KeyCode::Right | KeyCode::Char('l') => {
                    let grid = self.grid()?;
                    grid.move_to(grid.row + 1, grid.column, false);
                }
                KeyCode::Char('y') => {
                    let text = self.grid()?.current_value()?.unwrap_or_default().to_owned();
                    self.overlay = Some(overlay);
                    return Some(Effect::Copy {
                        text,
                        what: "the value".into(),
                    });
                }
                KeyCode::Char('q' | 'v' | 't') | KeyCode::Enter => return None,
                _ => {}
            },
            Overlay::CopyAs => {
                let format = chosen(key)?;
                let grid = self.grid()?;
                let (columns, rows) = grid.selected();
                return Some(Effect::Copy {
                    text: export::format(
                        format,
                        &grid.info.columns,
                        &columns,
                        &rows,
                        true,
                        grid.info.dialect,
                    ),
                    what: format!("{} as {}", size(rows.len(), columns.len()), format.name()),
                });
            }
            Overlay::ExportAs => {
                let format = chosen(key)?;
                overlay = Overlay::ExportPath {
                    format,
                    input: format!("result.{}", format.extension()),
                };
            }
            Overlay::ExportPath { format, input } => match key.code {
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) => input.push(c),
                KeyCode::Enter if !input.trim().is_empty() => {
                    let (format, path) = (*format, input.trim().to_owned());
                    let partial = self.tab().is_some_and(Tab::is_loading);
                    if partial {
                        self.message = Some("still loading: export again in a moment".into());
                        return None;
                    }
                    let grid = self.grid()?;
                    let (columns, rows) = grid.all();
                    let mut what = size(rows.len(), columns.len());
                    if (grid.info.held_rows) < grid.info.total_rows {
                        what.push_str(&format!(
                            " (of {} rows; the rest were not kept)",
                            grid.info.total_rows
                        ));
                    }
                    if grid.info.cut_values > 0 {
                        what.push_str(" (some very long values are cut)");
                    }
                    return Some(Effect::Export {
                        content: export::format(
                            format,
                            &grid.info.columns,
                            &columns,
                            &rows,
                            true,
                            grid.info.dialect,
                        ),
                        path,
                        what,
                    });
                }
                _ => {}
            },
        }
        self.overlay = Some(overlay);
        None
    }
}

fn chosen(key: KeyEvent) -> Option<Format> {
    Format::ALL
        .iter()
        .find(|(letter, _, _)| key.code == KeyCode::Char(*letter))
        .map(|(_, format, _)| *format)
}

fn size(rows: usize, columns: usize) -> String {
    format!("{rows} × {columns}")
}
