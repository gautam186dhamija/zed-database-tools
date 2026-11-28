//! The statements that have run, newest first.

use zed_db_client_core::safe_text::line;
use zed_db_proto::{AccessMode, HistoryEntry, HistoryResult};

/// Entries asked of the daemon.
pub const SHOWN: u32 = 500;

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<HistoryEntry>,
    /// Words a statement must hold.
    pub filter: String,
    /// Position among the entries that match.
    pub cursor: usize,
    pub top: usize,
}

impl History {
    pub fn matching(&self) -> Vec<&HistoryEntry> {
        let words: Vec<String> = self
            .filter
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.entries
            .iter()
            .filter(|entry| {
                let text =
                    format!("{} {} {}", entry.source, entry.origin, entry.statement).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect()
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        self.matching().get(self.cursor).copied()
    }

    pub fn move_to(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.matching().len().saturating_sub(1));
    }

    /// Takes a newer list, staying on the same entry. At the top, the newest
    /// stays selected.
    pub fn set(&mut self, entries: Vec<HistoryEntry>) {
        if entries == self.entries {
            return;
        }
        let selected = (self.cursor > 0).then(|| self.current().cloned()).flatten();
        self.entries = entries;
        let cursor = selected
            .and_then(|wanted| self.matching().iter().position(|entry| **entry == wanted))
            .unwrap_or(0);
        self.move_to(cursor);
    }

    pub fn search(&mut self, filter: String) {
        self.filter = filter;
        self.cursor = 0;
    }
}

/// How long before `now` something happened, both in seconds since 1970.
pub fn age(now: u64, at: u64) -> String {
    let seconds = now.saturating_sub(at);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// When, where, who and what happened, then the statement on one line.
pub fn summary(entry: &HistoryEntry, now: u64) -> (String, String) {
    let result = match &entry.result {
        HistoryResult::Rows(1) => "1 row".to_owned(),
        HistoryResult::Rows(rows) => format!("{rows} rows"),
        HistoryResult::Failed(code) => format!("failed {}", line(code)),
    };
    let mode = match entry.mode {
        AccessMode::ReadOnly => "",
        AccessMode::ReadWrite => " rw",
    };
    let origin = if entry.origin == "you" {
        String::new()
    } else {
        format!(" · {}", line(&entry.origin))
    };
    let about = format!(
        "{:>3}  {}{mode}{origin} · {result} · {} ms",
        age(now, entry.at),
        line(&entry.source),
        entry.elapsed_ms
    );
    let statement = line(
        &entry
            .statement
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    );
    (about, statement)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: u64, statement: &str) -> HistoryEntry {
        HistoryEntry {
            at,
            source: "local".into(),
            origin: "agent test".into(),
            mode: AccessMode::ReadWrite,
            statement: statement.into(),
            result: HistoryResult::Failed("42601".into()),
            elapsed_ms: 3,
        }
    }

    #[test]
    fn the_selection_stays_on_its_entry_as_new_ones_arrive() {
        let mut history = History::default();
        history.set(vec![entry(2, "b"), entry(1, "a")]);
        history.move_to(1);
        history.set(vec![entry(3, "c"), entry(2, "b"), entry(1, "a")]);
        assert_eq!(history.current().map(|e| e.at), Some(1));
        // At the top, newer entries come into view.
        history.move_to(0);
        history.set(vec![entry(4, "delta"), entry(3, "charlie")]);
        assert_eq!(history.current().map(|e| e.at), Some(4));
        history.search("CHARLIE agent".into());
        assert_eq!(history.matching().len(), 1);
        history.move_to(9);
        assert_eq!(history.cursor, 0);
    }

    #[test]
    fn an_entry_is_summed_up_on_safe_lines() {
        let (about, statement) = summary(&entry(100, "select\n\t1\u{1b}[2J"), 220);
        assert_eq!(about, " 2m  local rw · agent test · failed 42601 · 3 ms");
        assert_eq!(statement, "select 1\u{fffd}[2J");
    }
}
