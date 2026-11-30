//! Edits offered in the editor's code-actions menu (Zed: option-enter on macOS,
//! or `editor: toggle code actions`). They only change text; nothing is run.

use tower_lsp_server::ls_types::{Position, Range, TextEdit};
use zed_db_proto::Dialect;

use crate::position;

const HEADER: &str = "-- zed-db:";

/// A titled edit.
pub struct Action {
    pub title: &'static str,
    pub edit: TextEdit,
}

/// The actions that make sense for `range` of `text`.
pub fn available(text: &str, range: Range, dialect: Dialect) -> Vec<Action> {
    let mut actions = Vec::new();
    let (start, end) = (
        position::offset(text, range.start),
        position::offset(text, range.end),
    );
    let selected = text[start..end].trim();
    if !selected.is_empty() {
        let at = |edit: String| TextEdit {
            range,
            new_text: edit,
        };
        if dialect != Dialect::Oracle && !selected.to_ascii_lowercase().starts_with("explain") {
            // Oracle's EXPLAIN PLAN is a different statement, so it is not offered.
            actions.push(Action {
                title: "Database: put EXPLAIN in front",
                edit: at(format!("EXPLAIN {selected}")),
            });
        }
        actions.push(Action {
            title: "Database: wrap in BEGIN … ROLLBACK (try it, keep nothing)",
            edit: at(format!(
                "BEGIN;\n{selected}{}\nROLLBACK;",
                if selected.ends_with(';') { "" } else { ";" }
            )),
        });
    }
    if let Some(edit) = read_only(text) {
        actions.push(Action {
            title: "Database: make this file read-only (mode=ro)",
            edit,
        });
    }
    actions
}

/// Adds `mode=ro` to the file's first line, or a first line with it.
fn read_only(text: &str) -> Option<TextEdit> {
    let first = text.lines().next().unwrap_or_default();
    let top = Position::new(0, 0);
    if let Some(settings) = first.strip_prefix(HEADER) {
        if settings
            .split_whitespace()
            .any(|word| word.starts_with("mode="))
        {
            return None;
        }
        let end = Position::new(
            0,
            u32::try_from(first.encode_utf16().count()).unwrap_or(u32::MAX),
        );
        return Some(TextEdit {
            range: Range::new(end, end),
            new_text: " mode=ro".into(),
        });
    }
    Some(TextEdit {
        range: Range::new(top, top),
        new_text: format!("{HEADER} mode=ro\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(text: &str, range: Range, dialect: Dialect) -> Vec<&'static str> {
        available(text, range, dialect)
            .iter()
            .map(|a| a.title)
            .collect()
    }

    fn selection(line: u32, from: u32, to: u32) -> Range {
        Range::new(Position::new(line, from), Position::new(line, to))
    }

    #[test]
    fn nothing_selected_offers_only_the_file_action() {
        let all = titles("SELECT 1;", selection(0, 0, 0), Dialect::Postgres);
        assert_eq!(all, ["Database: make this file read-only (mode=ro)"]);
    }

    #[test]
    fn selection_can_be_explained_or_wrapped() {
        let text = "SELECT 1;\nDELETE FROM t WHERE id = 1;";
        let actions = available(text, selection(1, 0, 28), Dialect::Postgres);
        assert_eq!(
            actions[0].edit.new_text,
            "EXPLAIN DELETE FROM t WHERE id = 1;"
        );
        assert_eq!(
            actions[1].edit.new_text,
            "BEGIN;\nDELETE FROM t WHERE id = 1;\nROLLBACK;"
        );
    }

    #[test]
    fn explain_is_not_offered_twice_or_for_oracle() {
        let text = "EXPLAIN SELECT 1";
        assert_eq!(
            titles(text, selection(0, 0, 16), Dialect::Postgres).len(),
            2
        );
        assert_eq!(
            titles("SELECT 1", selection(0, 0, 8), Dialect::Oracle).len(),
            2
        );
    }

    #[test]
    fn read_only_edits_the_header_once() {
        let none = read_only("SELECT 1").unwrap();
        assert_eq!(none.new_text, "-- zed-db: mode=ro\n");
        let some = read_only("-- zed-db: source=prod\nSELECT 1").unwrap();
        assert_eq!(
            (some.range.start.character, some.new_text.as_str()),
            (22, " mode=ro")
        );
        assert!(read_only("-- zed-db: mode=rw source=x\nSELECT 1").is_none());
    }
}
