//! Reads a half-typed statement: where the cursor is and which tables are in
//! play, including those named after the cursor.

use std::{borrow::Cow, ops::Range};

use zed_db_proto::Dialect;

use super::names::can_be_alias;
use crate::lexer::{Token, TokenKind, lex};

/// A token of the statement around the cursor, with identifiers already read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// An unquoted word, lower-cased as the server would.
    Word(String),
    /// A quoted identifier, exactly.
    Quoted(String),
    Symbol(char),
    Literal,
}

impl Part {
    /// The identifier this names, if it can name anything.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Word(name) | Self::Quoted(name) => Some(name),
            _ => None,
        }
    }

    pub fn word(&self) -> Option<&str> {
        match self {
            Self::Word(word) => Some(word),
            _ => None,
        }
    }
}

/// A table named in the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
    pub alias: Option<String>,
}

impl TableRef {
    /// The name that qualifies this table's columns.
    pub fn qualifier(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

pub struct Context {
    /// The text a chosen completion replaces: what has been typed of the word.
    pub replace: Range<usize>,
    /// That text without any opening quote.
    pub prefix: String,
    /// The statement's tokens before the word being typed.
    pub before: Vec<Part>,
    pub tables: Vec<TableRef>,
    /// Names defined by `WITH`.
    pub with_names: Vec<String>,
}

/// `None` inside a comment or string, where nothing should be offered.
pub fn analyze(text: &str, offset: usize, dialect: Dialect) -> Option<Context> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let mut tokens = lex(text, dialect);
    let mut text = Cow::Borrowed(text);
    // What opens a quoted name.
    let mark = if dialect == Dialect::MySql { '`' } else { '"' };
    // An unfinished quoted name would swallow the rest of the statement, and
    // with it the tables named there. Close it at the cursor. Its quote may
    // also pair with that of a later name, leaving the last one unclosed.
    let unfinished = tokens
        .iter()
        .position(|token| {
            token.kind == TokenKind::Quoted && token.span.start < offset && offset <= token.span.end
        })
        .is_some_and(|at| {
            tokens[at..].iter().any(|token| {
                token.kind == TokenKind::Quoted
                    && text[token.span.clone()].matches(mark).count() % 2 == 1
            })
        });
    if unfinished {
        text.to_mut().insert(offset, mark);
        tokens = lex(&text, dialect);
    }
    let text = text.as_ref();
    let inside = |token: &Token| {
        let open_ended = match token.kind {
            // A line comment still covers the position at its end.
            TokenKind::Comment => !text[token.span.clone()].ends_with("*/"),
            TokenKind::Literal => {
                let literal = &text[token.span.clone()];
                // MySQL's `"…"` is a string too.
                let quote = if dialect == Dialect::MySql && literal.starts_with('"') {
                    '"'
                } else {
                    '\''
                };
                literal.matches(quote).count() % 2 == 1
            }
            _ => false,
        };
        token.span.start < offset
            && (offset < token.span.end || (open_ended && offset == token.span.end))
    };
    if tokens
        .iter()
        .any(|t| matches!(t.kind, TokenKind::Comment | TokenKind::Literal) && inside(t))
    {
        return None;
    }

    let typing = tokens.iter().find(|token| {
        matches!(token.kind, TokenKind::Word | TokenKind::Quoted)
            && token.span.start < offset
            && offset <= token.span.end
    });
    let start = typing.map_or(offset, |token| token.span.start);
    let prefix = text[start..offset].trim_start_matches(mark).to_owned();

    let code: Vec<&Token> = tokens
        .iter()
        .filter(|token| token.kind != TokenKind::Comment)
        .collect();
    let separator = |token: &&Token| &text[token.span.clone()] == ";";
    let first = code
        .iter()
        .rposition(|token| separator(token) && token.span.end <= start)
        .map_or(0, |at| at + 1);
    let last = code
        .iter()
        .position(|token| separator(token) && token.span.start >= offset)
        .unwrap_or(code.len());

    let mut before = Vec::new();
    let mut statement = Vec::new();
    for token in code.get(first..last).unwrap_or_default() {
        if typing.is_some_and(|typed| typed.span == token.span) {
            continue;
        }
        let part = read(&text[token.span.clone()], token.kind, mark);
        if token.span.end <= start {
            before.push(part.clone());
        }
        // The cursor separates what is on either side of it.
        if token.span.start >= offset && statement.len() == before.len() {
            statement.push(Part::Symbol('\0'));
        }
        statement.push(part);
    }

    Some(Context {
        replace: start..offset,
        prefix,
        tables: tables(&statement, dialect),
        with_names: with_names(&statement),
        before,
    })
}

fn read(text: &str, kind: TokenKind, mark: char) -> Part {
    match kind {
        TokenKind::Word => Part::Word(text.to_ascii_lowercase()),
        TokenKind::Quoted => {
            let inner = &text[1..];
            Part::Quoted(
                inner
                    .strip_suffix(mark)
                    .unwrap_or(inner)
                    .replace(&format!("{mark}{mark}"), &mark.to_string()),
            )
        }
        TokenKind::Punctuation => Part::Symbol(text.chars().next().unwrap_or('\0')),
        TokenKind::Literal | TokenKind::Comment => Part::Literal,
    }
}

/// Every table after `FROM`, `JOIN`, `UPDATE` or `INTO`. Scoping is not
/// tracked, so a subquery's tables are visible outside it too.
fn tables(parts: &[Part], dialect: Dialect) -> Vec<TableRef> {
    let mut found = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let Some(keyword @ ("from" | "join" | "update" | "into")) = part.word() else {
            continue;
        };
        let mut at = index + 1;
        while let Some((table, next)) = table_at(parts, at, dialect) {
            found.push(table);
            // Only `FROM` takes a comma-separated list.
            if keyword != "from" || parts.get(next) != Some(&Part::Symbol(',')) {
                break;
            }
            at = next + 1;
        }
    }
    found
}

/// Reads `[ONLY] [schema.]name [[AS] alias]`, returning where it ends.
fn table_at(parts: &[Part], mut at: usize, dialect: Dialect) -> Option<(TableRef, usize)> {
    if parts.get(at).and_then(Part::word) == Some("only") {
        at += 1;
    }
    let identifier = |part: &Part| match part {
        Part::Quoted(name) => Some(name.clone()),
        Part::Word(name) if can_be_alias(name, dialect) => Some(name.clone()),
        _ => None,
    };
    let mut name = identifier(parts.get(at)?)?;
    at += 1;
    let mut schema = None;
    if parts.get(at) == Some(&Part::Symbol('.')) {
        schema = Some(name);
        name = identifier(parts.get(at + 1)?)?;
        at += 2;
    }
    let explicit = parts.get(at).and_then(Part::word) == Some("as");
    if explicit {
        at += 1;
    }
    let alias = parts.get(at).and_then(identifier);
    if alias.is_some() {
        at += 1;
    }
    Some((
        TableRef {
            schema,
            name,
            alias,
        },
        at,
    ))
}

/// Names introduced as `name [(columns)] AS (`.
fn with_names(parts: &[Part]) -> Vec<String> {
    if !parts.iter().any(|part| part.word() == Some("with")) {
        return Vec::new();
    }
    let mut names = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if part.word() != Some("as") || parts.get(index + 1) != Some(&Part::Symbol('(')) {
            continue;
        }
        let mut at = index;
        // Step back over an optional column list.
        if at > 0 && parts[at - 1] == Part::Symbol(')') {
            let Some(open) = parts[..at].iter().rposition(|p| *p == Part::Symbol('(')) else {
                continue;
            };
            at = open;
        }
        if let Some(name) = at.checked_sub(1).and_then(|i| parts[i].name()) {
            names.push(name.to_owned());
        }
    }
    names
}
