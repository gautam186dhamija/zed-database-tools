use std::ops::Range;

use zed_db_proto::Dialect;

/// Returns the byte range of each statement, without its terminating `;`.
///
/// Oracle's PL/SQL units hold many `;`. As in SQL*Plus, such a unit keeps them
/// and ends at a line holding only `/`.
///
/// A range starts at the statement's first token (leading whitespace and
/// comments are excluded) and ends after its last token.
pub fn split(text: &str, dialect: Dialect) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut statements = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0;
    let mut i = 0;
    let mut plsql = false;

    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_whitespace() {
            i += 1;
        } else if let Some(after) = skip_comment(bytes, i, dialect) {
            i = after;
        } else if dialect == Dialect::Oracle && byte == b'/' && alone_on_line(bytes, i) {
            if let Some(from) = start.take() {
                statements.push(from..end);
            }
            plsql = false;
            i += 1;
        } else if byte == b';' && !plsql {
            if let Some(from) = start.take() {
                statements.push(from..end);
            }
            i += 1;
        } else {
            if start.is_none() {
                start = Some(i);
                plsql = dialect == Dialect::Oracle && starts_plsql(bytes, i);
            }
            // Inside a unit, `;` is just another token.
            i = skip_token(bytes, i, dialect);
            end = i;
        }
    }
    if let Some(from) = start {
        statements.push(from..end);
    }
    statements
}

fn alone_on_line(bytes: &[u8], at: usize) -> bool {
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r');
    let before = bytes[..at].iter().rev().find(|b| !blank(b));
    let after = bytes[at + 1..].iter().find(|b| !blank(b));
    before.is_none_or(|b| *b == b'\n') && after.is_none_or(|b| *b == b'\n')
}

/// Whether the statement starting at `at` is a block, or creates stored code.
fn starts_plsql(bytes: &[u8], mut at: usize) -> bool {
    let mut words = Vec::new();
    // `CREATE OR REPLACE NONEDITIONABLE PACKAGE` is the longest start.
    while at < bytes.len() && words.len() < 5 {
        if bytes[at].is_ascii_whitespace() {
            at += 1;
        } else if let Some(after) = skip_comment(bytes, at, Dialect::Oracle) {
            at = after;
        } else if is_word(bytes[at]) {
            let end = skip_word(bytes, at);
            words.push(bytes[at..end].to_ascii_lowercase());
            at = end;
        } else {
            break;
        }
    }
    let mut words = words.iter().map(Vec::as_slice);
    match words.next() {
        Some(b"begin" | b"declare") => true,
        Some(b"create") => matches!(
            words.find(|word| {
                !matches!(
                    *word,
                    b"or" | b"replace" | b"editionable" | b"noneditionable"
                )
            }),
            Some(b"procedure" | b"function" | b"package" | b"trigger" | b"type")
        ),
        _ => false,
    }
}

/// Finds the statement for a cursor at 1-based `row` and byte `column`.
///
/// Picks the statement containing the position. Failing that, the nearest one
/// that shares the cursor's line, preferring the one before the cursor.
pub fn statement_at(text: &str, row: u32, column: u32, dialect: Dialect) -> Option<&str> {
    let line_index = usize::try_from(row.checked_sub(1)?).ok()?;
    let line_start = if line_index == 0 {
        0
    } else {
        text.match_indices('\n').nth(line_index - 1)?.0 + 1
    };
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |length| line_start + length);
    let column_offset = usize::try_from(column.saturating_sub(1)).ok()?;
    let offset = line_start.saturating_add(column_offset).min(line_end);

    let statements = split(text, dialect);
    let containing = statements
        .iter()
        .find(|range| range.start <= offset && offset < range.end);
    let before_on_line = || {
        statements
            .iter()
            .rev()
            .find(|range| range.end <= offset && range.end > line_start)
    };
    let after_on_line = || {
        statements
            .iter()
            .find(|range| range.start >= offset && range.start <= line_end)
    };
    containing
        .or_else(before_on_line)
        .or_else(after_on_line)
        .map(|range| &text[range.clone()])
}

/// If a comment starts at `i`, returns the offset just past it.
pub(crate) fn skip_comment(bytes: &[u8], i: usize, dialect: Dialect) -> Option<usize> {
    let rest = &bytes[i..];
    let line_comment = match dialect {
        Dialect::MySql => {
            // MySQL needs whitespace after `--`, otherwise it is two minus signs.
            rest.starts_with(b"#")
                || (rest.starts_with(b"--") && rest.get(2).is_none_or(u8::is_ascii_whitespace))
        }
        Dialect::Postgres | Dialect::Oracle => rest.starts_with(b"--"),
    };
    if line_comment {
        let length = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        return Some(i + length);
    }
    // MySQL executes `/*! ... */`, and MariaDB also `/*M! ... */`, so these
    // are parts of statements, not comments.
    let executed = rest.starts_with(b"/*!") || rest.starts_with(b"/*M!");
    if !rest.starts_with(b"/*") || (dialect == Dialect::MySql && executed) {
        return None;
    }
    Some(skip_block_comment(bytes, i, dialect))
}

fn skip_block_comment(bytes: &[u8], mut i: usize, dialect: Dialect) -> usize {
    let mut depth = 0_usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") && (depth == 0 || dialect == Dialect::Postgres) {
            depth += 1;
            i += 2;
        } else if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// Consumes one token starting at `i`, keeping quoted regions whole.
/// Unterminated quotes run to the end of the text.
pub(crate) fn skip_token(bytes: &[u8], i: usize, dialect: Dialect) -> usize {
    let byte = bytes[i];
    match byte {
        b'\'' | b'"' => {
            let escape_string = dialect == Dialect::Postgres
                && byte == b'\''
                && i > 0
                && bytes[i - 1].eq_ignore_ascii_case(&b'e')
                && (i < 2 || !is_word(bytes[i - 2]));
            skip_quoted(bytes, i, byte, dialect == Dialect::MySql || escape_string)
        }
        b'`' if dialect == Dialect::MySql => skip_quoted(bytes, i, b'`', false),
        b'$' if dialect == Dialect::Postgres => skip_dollar_quoted(bytes, i).unwrap_or(i + 1),
        b'q' | b'Q' if dialect == Dialect::Oracle => {
            skip_oracle_q_quoted(bytes, i).unwrap_or_else(|| skip_word(bytes, i))
        }
        _ if is_word(byte) => skip_word(bytes, i),
        _ => i + 1,
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

fn skip_word(bytes: &[u8], mut i: usize) -> usize {
    // `$` may appear inside identifiers (`a$b`), where it does not open a dollar quote.
    while i < bytes.len() && (is_word(bytes[i]) || bytes[i] == b'$') {
        i += 1;
    }
    i
}

/// A doubled quote (`''`) needs no special case: it reads as two adjacent strings.
fn skip_quoted(bytes: &[u8], i: usize, quote: u8, backslash_escapes: bool) -> usize {
    let mut j = i + 1;
    while j < bytes.len() {
        if backslash_escapes && bytes[j] == b'\\' {
            j += 2;
        } else if bytes[j] == quote {
            return j + 1;
        } else {
            j += 1;
        }
    }
    bytes.len()
}

fn skip_dollar_quoted(bytes: &[u8], i: usize) -> Option<usize> {
    let tag_length = bytes[i + 1..].iter().position(|&b| !is_word(b))?;
    let close = i + 1 + tag_length;
    // `$1` is a parameter; a tag cannot start with a digit.
    if bytes[close] != b'$' || bytes[i + 1].is_ascii_digit() {
        return None;
    }
    let delimiter = &bytes[i..=close];
    let body = close + 1;
    Some(
        bytes[body..]
            .windows(delimiter.len())
            .position(|window| window == delimiter)
            .map_or(bytes.len(), |at| body + at + delimiter.len()),
    )
}

fn skip_oracle_q_quoted(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i + 1) != Some(&b'\'') {
        return None;
    }
    let closing = match *bytes.get(i + 2)? {
        b'[' => b']',
        b'(' => b')',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    };
    let body = i + 3;
    Some(
        bytes
            .get(body..)?
            .windows(2)
            .position(|window| window == [closing, b'\''])
            .map_or(bytes.len(), |at| body + at + 2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statements(text: &str, dialect: Dialect) -> Vec<&str> {
        split(text, dialect)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn splits_and_trims_comments() {
        assert_eq!(
            statements(
                "-- head\nSELECT 1; /* ; */ ;\n\n  select 2 -- tail ;\n",
                Dialect::Postgres
            ),
            ["SELECT 1", "select 2"]
        );
    }

    #[test]
    fn semicolons_inside_quotes_do_not_split() {
        assert_eq!(
            statements(
                r#"select ';', "a;b", 'it''s;'; select 2"#,
                Dialect::Postgres
            ),
            [r#"select ';', "a;b", 'it''s;'"#, "select 2"]
        );
        assert_eq!(
            statements(r"select 'a\';b', `c;d`; select 2", Dialect::MySql),
            [r"select 'a\';b', `c;d`", "select 2"]
        );
        assert_eq!(
            statements(r"select E'a\';b'; select 'c\'; select 3", Dialect::Postgres),
            [r"select E'a\';b'", r"select 'c\'", "select 3"]
        );
    }

    #[test]
    fn oracle_units_end_at_a_slash() {
        let block = "declare\n  n number;\nbegin\n  n := 4\n  / 2;\nend;";
        let procedure = "create or replace procedure p is begin null; end;";
        let text = format!(
            "select 1 from dual;\n{block}\n/\n{procedure}\n  /  \nselect 2 / 1 from dual\n/\n\
             create table t (a int); create type_x; /* c */ begin null; end;"
        );
        assert_eq!(
            statements(&text, Dialect::Oracle),
            [
                "select 1 from dual",
                block,
                procedure,
                "select 2 / 1 from dual",
                "create table t (a int)",
                "create type_x",
                "begin null; end;",
            ]
        );
        // Only Oracle's statements work this way.
        assert_eq!(
            statements("begin; select 1", Dialect::Postgres),
            ["begin", "select 1"]
        );
    }

    #[test]
    fn postgres_dollar_quotes_and_nested_comments() {
        let function = "create function f() returns int as $body$ select 1; $body$ language sql";
        assert_eq!(
            statements(
                &format!("{function}; select $1, a$b; select 3"),
                Dialect::Postgres
            ),
            [function, "select $1, a$b", "select 3"]
        );
        assert_eq!(
            statements("/* a /* b */ ; */ select 1", Dialect::Postgres),
            ["select 1"]
        );
    }

    #[test]
    fn mysql_comment_rules() {
        assert_eq!(
            statements(
                "select 1 # ;\n; select 2--1; /*!40101 set @a=1 */;",
                Dialect::MySql
            ),
            ["select 1", "select 2--1", "/*!40101 set @a=1 */"]
        );
    }

    #[test]
    fn oracle_q_quotes() {
        assert_eq!(
            statements(
                "select q'[it's; here]' from dual; select quota from t",
                Dialect::Oracle
            ),
            ["select q'[it's; here]' from dual", "select quota from t"]
        );
    }

    #[test]
    fn unterminated_input_does_not_panic() {
        for dialect in [Dialect::Postgres, Dialect::MySql, Dialect::Oracle] {
            for text in [
                "'", "\"", "/*", "$$ x", "$a$", "q'[", "q'", "e'\\", "`", "$", "é '",
            ] {
                split(text, dialect);
            }
        }
    }

    #[test]
    fn finds_statement_at_cursor() {
        let text = "select 1;\nselect 2\n  from t; select 3;\n\nselect 4";
        let at = |row, column| statement_at(text, row, column, Dialect::Postgres);
        assert_eq!(at(1, 1), Some("select 1"));
        assert_eq!(at(1, 10), Some("select 1"), "just after the semicolon");
        assert_eq!(at(3, 3), Some("select 2\n  from t"));
        assert_eq!(at(3, 11), Some("select 3"));
        assert_eq!(at(4, 1), None, "blank line");
        assert_eq!(at(5, 99), Some("select 4"), "column past end of line");
        assert_eq!(at(99, 1), None);
        assert_eq!(at(0, 1), None);
    }
}
