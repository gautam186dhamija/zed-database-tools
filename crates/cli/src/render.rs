//! Plain-text output for Zed's task terminal.

use std::fmt::Write as _;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr as _};
pub use zed_db_client_core::safe_text::{block, line};
use zed_db_proto::{DatabaseError, Execution, Outcome, QueryResult, TxState, is_numeric_type};

const MAX_COLUMN_WIDTH: usize = 60;

fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut fitted = String::new();
    let mut used = 0;
    for c in text.chars() {
        let next = c.width().unwrap_or(0);
        if used + next >= width {
            break;
        }
        used += next;
        fitted.push(c);
    }
    fitted.push('…');
    fitted
}

fn pad(out: &mut String, text: &str, width: usize, right: bool) {
    let space = " ".repeat(width.saturating_sub(text.width()));
    if right {
        out.push_str(&space);
        out.push_str(text);
    } else {
        out.push_str(text);
        out.push_str(&space);
    }
}

fn table(result: &QueryResult) -> String {
    // A query plan's indentation matters, so it is not forced into cells.
    if let [column] = result.columns.as_slice()
        && column.name == "QUERY PLAN"
    {
        return result
            .rows
            .iter()
            .filter_map(|row| row.first()?.as_deref())
            .map(|value| block(value) + "\n")
            .collect();
    }

    let names: Vec<String> = result
        .columns
        .iter()
        .map(|column| fit(&line(&column.name), MAX_COLUMN_WIDTH))
        .collect();
    let rows: Vec<Vec<String>> = result
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|value| match value {
                    Some(value) => fit(&line(value), MAX_COLUMN_WIDTH),
                    None => "NULL".into(),
                })
                .collect()
        })
        .collect();
    let widths: Vec<usize> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            rows.iter()
                .filter_map(|row| row.get(index))
                .map(|cell| cell.width())
                .chain([name.width()])
                .max()
                .unwrap_or(0)
        })
        .collect();

    let mut out = String::new();
    let push_row = |out: &mut String, cells: &[String], numbers: bool| {
        let mut text = String::new();
        for (index, (cell, width)) in cells.iter().zip(&widths).enumerate() {
            if index > 0 {
                text.push_str(" │ ");
            }
            let right = numbers
                && result
                    .columns
                    .get(index)
                    .is_some_and(|column| is_numeric_type(&column.type_name));
            pad(&mut text, cell, *width, right);
        }
        out.push_str(text.trim_end());
        out.push('\n');
    };
    push_row(&mut out, &names, false);
    let rule: Vec<String> = widths.iter().map(|width| "─".repeat(*width)).collect();
    out.push_str(&rule.join("─┼─"));
    out.push('\n');
    for row in &rows {
        push_row(&mut out, row, true);
    }
    out
}

fn error(statement: &str, error: &DatabaseError) -> String {
    let mut out = format!("ERROR [{}] {}\n", line(&error.code), line(&error.message));
    if let Some(detail) = &error.detail {
        let _ = writeln!(out, "Detail: {}", line(detail));
    }
    if let Some(hint) = &error.hint {
        let _ = writeln!(out, "Hint: {}", line(hint));
    }
    if let Some(position) = error.position {
        let before: String = statement
            .chars()
            .take(position.saturating_sub(1) as usize)
            .collect();
        let row = before.matches('\n').count();
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count();
        if let Some(source) = statement.split('\n').nth(row) {
            let prefix = format!("line {} | ", row + 1);
            let indent = " ".repeat(prefix.len() + line(&before_on_line(source, column)).width());
            let _ = writeln!(out, "{prefix}{}\n{indent}^", line(source));
        }
    }
    out
}

fn before_on_line(source: &str, column: usize) -> String {
    source.chars().take(column).collect()
}

fn plural(count: u64, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

/// One column of text answering an EXPLAIN, which is how PostgreSQL and
/// MySQL's tree format send a plan.
fn is_plan(execution: &Execution, result: &QueryResult) -> bool {
    matches!(&result.columns[..], [only] if only.name == "QUERY PLAN" || only.name == "EXPLAIN")
        && execution
            .statement
            .trim_start()
            .get(..7)
            .is_some_and(|word| word.eq_ignore_ascii_case("explain"))
}

/// Everything shown after a statement ran.
pub fn execution(execution: &Execution) -> String {
    let mut out = String::new();
    for notice in &execution.notices {
        let _ = writeln!(out, "{}", line(notice));
    }
    match &execution.outcome {
        Outcome::Failed(failure) => out.push_str(&error(&execution.statement, failure)),
        Outcome::Rows(result) if result.columns.is_empty() => {
            // Not every statement counts rows: an export does not.
            let done = result.affected.map_or_else(
                || "Done".to_owned(),
                |count| format!("Done: {} affected", plural(count, "row")),
            );
            let _ = writeln!(out, "{done} · {} ms", execution.elapsed_ms);
        }
        Outcome::Rows(result) if is_plan(execution, result) => {
            // A plan is a drawing: a table around it would flatten it.
            for value in result.rows.iter().filter_map(|row| row.first()?.as_deref()) {
                let _ = writeln!(out, "{}", block(value));
            }
            let _ = writeln!(out, "{} ms", execution.elapsed_ms);
        }
        Outcome::Rows(result) => {
            out.push_str(&table(result));
            let shown = result.rows.len() as u64;
            let count = if shown < result.total_rows {
                format!("first {shown} of {}", plural(result.total_rows, "row"))
            } else {
                plural(result.total_rows, "row")
            };
            let _ = writeln!(out, "{count} · {} ms", execution.elapsed_ms);
        }
    }
    match execution.transaction {
        TxState::Idle => {}
        TxState::Open => out.push_str(
            "\nTransaction open, held for this file. Run COMMIT or ROLLBACK from here.\n",
        ),
        TxState::Failed => {
            out.push_str("\nThe transaction failed. Run ROLLBACK from this file.\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zed_db_proto::Column;

    fn run(outcome: Outcome, statement: &str) -> String {
        execution(&Execution {
            exec_id: 1,
            statement: statement.into(),
            server: "s".into(),
            outcome,
            notices: vec![],
            transaction: TxState::Idle,
            elapsed_ms: 3,
        })
    }

    #[test]
    fn tables_align_and_neutralise_control_characters() {
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
        };
        let output = run(
            Outcome::Rows(QueryResult {
                columns: vec![column("id", "int4"), column("name", "text")],
                rows: vec![
                    vec![Some("7".into()), Some("\u{1b}[2Jgone\u{202e}\nx".into())],
                    vec![Some("100".into()), None],
                ],
                total_rows: 9,
                cut_values: 0,
                affected: None,
            }),
            "select",
        );
        let expected = [
            "id  │ name",
            "────┼────────────",
            "  7 │ \u{fffd}[2Jgone\u{fffd}⏎x",
            "100 │ NULL",
            "first 2 of 9 rows · 3 ms",
        ];
        assert_eq!(output.lines().collect::<Vec<_>>(), expected);
        assert!(!output.contains('\u{1b}'));
    }

    #[test]
    fn errors_point_at_the_position() {
        let output = run(
            Outcome::Failed(DatabaseError {
                code: "42703".into(),
                message: "no column".into(),
                detail: None,
                hint: None,
                position: Some(18),
            }),
            "select 1,\n       nme",
        );
        assert_eq!(
            output,
            "ERROR [42703] no column\nline 2 |        nme\n                ^\n"
        );
    }
}
