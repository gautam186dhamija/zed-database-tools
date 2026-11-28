//! Placeholders a person fills in when running a statement: `:name` and
//! `${name}`. The value replaces the placeholder as it is typed, as SQL, so a
//! string needs its quotes. What results is checked like any other statement.
//!
//! `?` and `$1` are left alone: PostgreSQL uses them as operators and as the
//! arguments of functions.

use std::ops::Range;

use zed_db_proto::Dialect;

use crate::lexer::{Token, TokenKind, lex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub name: String,
    /// All of it, colon or braces included.
    pub span: Range<usize>,
}

pub fn placeholders(sql: &str, dialect: Dialect) -> Vec<Placeholder> {
    let tokens: Vec<Token> = lex(sql, dialect);
    let text = |token: &Token| &sql[token.span.clone()];
    let mut found = Vec::new();
    // `a[low:high]` takes a slice of an array.
    let mut brackets = 0_u32;
    for (i, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Punctuation {
            continue;
        }
        let start = token.span.start;
        // The token right after `index`, with no space between.
        let touching = |index: usize| {
            tokens
                .get(index + 1)
                .filter(|next| next.span.start == tokens[index].span.end)
        };
        match text(token) {
            "[" => brackets += 1,
            "]" => brackets = brackets.saturating_sub(1),
            ":" if brackets == 0 => {
                // The second colon of a `::` cast.
                if sql[..start].ends_with(':') {
                    continue;
                }
                let Some(word) = touching(i).filter(|t| t.kind == TokenKind::Word) else {
                    continue;
                };
                let name = text(word);
                // In an Oracle trigger these are the row before and after.
                let row = dialect == Dialect::Oracle
                    && ["new", "old", "parent"]
                        .iter()
                        .any(|r| name.eq_ignore_ascii_case(r));
                if !row {
                    found.push(Placeholder {
                        name: name.to_owned(),
                        span: start..word.span.end,
                    });
                }
            }
            _ => {}
        }
        // `$` and `{` may be one token or two.
        if sql[start..].starts_with("${") {
            let rest = &sql[start + 2..];
            if let Some(length) = rest.find('}') {
                let name = &rest[..length];
                let plain = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_alphanumeric() || c == '_');
                if plain {
                    found.push(Placeholder {
                        name: name.to_owned(),
                        span: start..start + length + 3,
                    });
                }
            }
        }
    }
    found
}

/// The names to ask for, each once, in the order they appear.
pub fn parameter_names(sql: &str, dialect: Dialect) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for placeholder in placeholders(sql, dialect) {
        if !names.contains(&placeholder.name) {
            names.push(placeholder.name);
        }
    }
    names
}

/// Replaces every placeholder with its value. Each value must stay part of the
/// statement: it may not end it or comment out what follows.
pub fn fill(sql: &str, dialect: Dialect, values: &[(String, String)]) -> Result<String, String> {
    let mut filled = String::with_capacity(sql.len());
    let mut copied = 0;
    for placeholder in placeholders(sql, dialect) {
        let name = &placeholder.name;
        let Some((_, value)) = values.iter().find(|(n, _)| n == name) else {
            return Err(format!("no value was given for {name}"));
        };
        let value = value.trim();
        if value.is_empty() {
            return Err(format!(
                "the value for {name} is empty; write '' for empty text"
            ));
        }
        if !stays_whole(value, dialect) {
            return Err(format!(
                "the value for {name} may not hold a comment, \";\" outside quotes or an \
                 unfinished quote"
            ));
        }
        filled.push_str(&sql[copied..placeholder.span.start]);
        // Apart from its neighbours, so `-:x` with `-1` is not a comment.
        if filled.ends_with(['-', '/']) {
            filled.push(' ');
        }
        filled.push_str(value);
        copied = placeholder.span.end;
        if sql[copied..].starts_with(['-', '*']) {
            filled.push(' ');
        }
    }
    filled.push_str(&sql[copied..]);
    // Together with its neighbours, a value must not change these either.
    let after = lex(&filled, dialect);
    let before = lex(sql, dialect);
    let comments = |tokens: &[Token]| {
        tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Comment)
            .count()
    };
    if comments(&after) != comments(&before) || crate::split(&filled, dialect).len() > 1 {
        return Err("those values would change where the statement or a comment ends".into());
    }
    Ok(filled)
}

/// Whether nothing in `value` reaches past its end: what follows it must still
/// be read on its own.
fn stays_whole(value: &str, dialect: Dialect) -> bool {
    const AFTER: &str = "zdb_after_the_value";
    let probe = format!("{value}\n{AFTER}");
    let tokens = lex(&probe, dialect);
    let alone = tokens
        .last()
        .is_some_and(|t| &probe[t.span.clone()] == AFTER);
    alone
        && tokens
            .iter()
            .all(|t| t.kind != TokenKind::Comment && &probe[t.span.clone()] != ";")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sql: &str, dialect: Dialect) -> Vec<String> {
        parameter_names(sql, dialect)
    }

    #[test]
    fn finds_placeholders() {
        for dialect in [Dialect::Postgres, Dialect::MySql, Dialect::Oracle] {
            assert_eq!(
                names(
                    "select * from t where a = :id and b in (:b,:id) limit ${n}",
                    dialect
                ),
                ["id", "b", "n"],
                "{dialect:?}"
            );
        }
        assert_eq!(
            names("select ${a}+:b::int, x=:_c1", Dialect::Postgres),
            ["a", "b", "_c1"]
        );
    }

    #[test]
    fn other_colons_are_left_alone() {
        for sql in [
            "select a::text, b :: int, '10:30', \":x\" from t",
            "select a[lo:hi], a[1 :n], (array[x])[a:b] from t",
            "select 1 -- :no\n /* ${no} */",
            "select $$ :no ${no} $$, $tag$ :no $tag$, E'\\':no'",
            "select j ? 'k', j ?| array['a'] from t where id = $1",
            "select ${ spaced }, ${1}, $ {x}",
            "do $$ declare x int := 1; begin end $$",
        ] {
            assert_eq!(names(sql, Dialect::Postgres), Vec::<String>::new(), "{sql}");
        }
        assert_eq!(names("set @a := 1", Dialect::MySql), Vec::<String>::new());
        assert_eq!(
            names("select ':a', \":b\", `:c` # :d", Dialect::MySql),
            Vec::<String>::new()
        );
        assert_eq!(
            names(
                "create trigger t before insert on x for each row begin :new.id := :OLD.id; end;",
                Dialect::Oracle
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            names("select q'[:a]' from dual", Dialect::Oracle),
            Vec::<String>::new()
        );
    }

    #[test]
    fn values_replace_placeholders_without_breaking_out() {
        let values = |v: &str| vec![("v".to_owned(), v.to_owned())];
        let fill = |sql: &str, v: &str| super::fill(sql, Dialect::Postgres, &values(v));
        assert_eq!(
            fill("select :v, ${v}", " 'a;--b' "),
            Ok("select 'a;--b', 'a;--b'".into())
        );
        assert_eq!(fill("select 5-:v", "-1"), Ok("select 5- -1".into()));
        assert_eq!(
            fill("select 5 -:v- 1", "-1-"),
            Ok("select 5 - -1- - 1".into())
        );
        for value in [
            "",
            "1; drop table t",
            "1 --",
            "/* x",
            "1 /* x */",
            "'open",
            "a'",
            "\"open",
            "$$open",
            "E'a\\'",
        ] {
            let result = fill("delete from t where id = :v and note <> 'x'", value);
            assert!(result.is_err(), "{value:?} gave {result:?}");
        }
        let mysql = super::fill("select :v, 'x'", Dialect::MySql, &values(r"'a\'"));
        assert!(mysql.is_err(), "{mysql:?}");
        assert!(super::fill("select :v, :other", Dialect::Postgres, &values("1")).is_err());
    }
}
