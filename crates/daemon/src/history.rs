//! The statements that have run, in a file only the user can read. One JSON
//! object a line, oldest first.
//!
//! It holds statements as they were written, so never the values typed for
//! placeholders, and no rows. A statement that may hold a secret is not kept.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    path::PathBuf,
    sync::Mutex,
};

use zed_db_proto::HistoryEntry;

use crate::{files, sessions::lock};

/// Beyond this the older half is dropped.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Longest statement kept.
const MAX_STATEMENT: usize = 20_000;
/// Most entries sent at once.
const MAX_ENTRIES: usize = 1000;
const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;

pub const WITHHELD: &str = "(not kept: it may hold a secret)";

/// Errs on the side of not keeping: a lost entry costs less than a saved
/// password.
fn may_hold_secret(statement: &str) -> bool {
    let lower = statement.to_lowercase();
    [
        "password",
        "passwd",
        "pwd=",
        "identified",
        "secret",
        "credential",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "encrypt",
        "crypt(",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// What is written down of a statement.
pub fn kept(statement: &str) -> String {
    if may_hold_secret(statement) {
        return WITHHELD.into();
    }
    match statement.char_indices().nth(MAX_STATEMENT) {
        Some((end, _)) => format!("{}…", &statement[..end]),
        None => statement.to_owned(),
    }
}

pub struct History {
    file: PathBuf,
    /// One writer or reader at a time.
    turn: Mutex<()>,
}

impl History {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            turn: Mutex::default(),
        }
    }

    pub fn add(&self, entry: &HistoryEntry) -> anyhow::Result<()> {
        let mut line = serde_json::to_string(entry)?;
        line.push('\n');
        let _turn = lock(&self.turn);
        let mut file = files::open_private_append(&self.file)?;
        file.write_all(line.as_bytes())?;
        if file.metadata()?.len() > MAX_BYTES {
            self.trim()?;
        }
        Ok(())
    }

    fn trim(&self) -> anyhow::Result<()> {
        let text = std::fs::read(&self.file)?;
        let from = text.len().saturating_sub(MAX_BYTES as usize / 2);
        // Starting after a line break keeps entries whole.
        let start = text[from..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(text.len(), |at| from + at + 1);
        files::write_private(&self.file, &text[start..])
    }

    /// Newest first. Lines that cannot be read are skipped.
    pub fn find(&self, source: Option<&str>, search: &str, limit: usize) -> Vec<HistoryEntry> {
        let _turn = lock(&self.turn);
        let Ok(file) = std::fs::File::open(&self.file) else {
            return Vec::new();
        };
        let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
        let matching: Vec<HistoryEntry> = BufReader::new(file)
            .split(b'\n')
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_slice::<HistoryEntry>(&line).ok())
            .filter(|entry| source.is_none_or(|wanted| entry.source == wanted))
            .filter(|entry| {
                let text = entry.statement.to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect();
        let mut bytes = 0;
        matching
            .into_iter()
            .rev()
            .take(limit.min(MAX_ENTRIES))
            .take_while(|entry| {
                bytes += entry.statement.len();
                bytes <= MAX_REPLY_BYTES
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use zed_db_proto::{AccessMode, HistoryResult};

    use super::*;

    fn entry(source: &str, statement: &str) -> HistoryEntry {
        HistoryEntry {
            at: 1,
            source: source.into(),
            origin: "you".into(),
            mode: AccessMode::ReadOnly,
            statement: statement.into(),
            result: HistoryResult::Rows(1),
            elapsed_ms: 2,
        }
    }

    #[test]
    fn statements_that_may_hold_secrets_are_not_kept() {
        for statement in [
            "create user bo password 'hunter2'",
            "ALTER USER bo IDENTIFIED BY hunter2",
            "select dblink('host=x pwd=hunter2', 'select 1')",
            "insert into settings values ('API_KEY', 'abc')",
            "select pgp_sym_encrypt('x', 'k')",
        ] {
            assert_eq!(kept(statement), WITHHELD, "{statement}");
        }
        assert_eq!(kept("select 1"), "select 1");
        let long = "☂".repeat(MAX_STATEMENT + 5);
        assert_eq!(kept(&long).chars().count(), MAX_STATEMENT + 1);
    }

    #[test]
    fn entries_are_found_newest_first_and_old_ones_are_dropped() -> anyhow::Result<()> {
        let directory = std::env::temp_dir().join(format!("zdb-history-{}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let path = directory.join("history.jsonl");
        let _ = std::fs::remove_file(&path);
        let history = History::new(path.clone());
        assert!(history.find(None, "", 10).is_empty());
        history.add(&entry("a", "select * from Orders"))?;
        history.add(&entry("b", "select\n'two lines'"))?;
        history.add(&entry("a", "select 3"))?;
        let all: Vec<_> = history.find(None, "", 10);
        assert_eq!(all[0].statement, "select 3");
        assert_eq!(all[1].statement, "select\n'two lines'");
        assert_eq!(history.find(Some("a"), "orders SELECT", 10).len(), 1);
        assert_eq!(history.find(None, "", 2).len(), 2);

        let big = "x".repeat(MAX_STATEMENT);
        for _ in 0..300 {
            history.add(&entry("a", &big))?;
        }
        history.add(&entry("a", "the last one"))?;
        assert!(std::fs::metadata(&path)?.len() <= MAX_BYTES);
        let found = history.find(None, "", 5);
        assert_eq!(found[0].statement, "the last one");
        assert_eq!(found.len(), 5);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)?.permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }
}
