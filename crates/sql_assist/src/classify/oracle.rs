//! The read-only guard for Oracle.
//!
//! The server does less here than for PostgreSQL or MySQL, so the guard is
//! stricter. A function can write from a query through an autonomous
//! transaction, which only Oracle 23's read-only sessions refuse. PL/SQL is
//! refused whole, since a block can commit its way out of a read-only
//! transaction.

use super::{Token, words_of};

/// Packages whose functions a query may call, by function.
const SAFE_PACKAGED: &[(&str, &[&str])] = &[
    (
        "dbms_lob",
        &["getlength", "substr", "instr", "compare", "getchunksize"],
    ),
    ("dbms_random", &["value", "string", "normal"]),
    ("dbms_utility", &["get_time", "format_error_backtrace"]),
    ("dbms_transaction", &["local_transaction_id"]),
    (
        "dbms_rowid",
        &["rowid_block_number", "rowid_row_number", "rowid_object"],
    ),
];

/// Names of packages that reach outside the database or change its state.
const UNSAFE_PACKAGE_PREFIXES: &[&str] = &["dbms_", "utl_", "ctx_", "apex_", "sys."];

/// Types and functions that fetch from the network or reach server files, from
/// a plain query.
const UNSAFE_NAMES: &[&str] = &[
    "httpuritype",
    "dburitype",
    "xdburitype",
    "urifactory",
    "uritype",
    "bfilename",
];

/// Session parameters a read-only session may change.
const SAFE_PARAMETERS: &[&str] = &[
    "current_schema",
    "nls_date_format",
    "nls_timestamp_format",
    "nls_timestamp_tz_format",
    "nls_numeric_characters",
    "nls_language",
    "nls_territory",
    "nls_sort",
    "nls_comp",
    "time_zone",
];

pub fn violation(tokens: &[Token]) -> Option<String> {
    // `name@link` runs on another database, which none of this covers.
    if tokens.contains(&Token::Punctuation(b'@')) {
        return Some("database links are not allowed".into());
    }
    if let Some(name) = unsafe_package_call(tokens) {
        return Some(format!(
            "{name} can have effects outside a read-only transaction"
        ));
    }
    if let Some(name) = unsafe_name(tokens) {
        return Some(format!("{name} reaches outside the database"));
    }
    let words = words_of(tokens);
    let first = words.first().copied().unwrap_or_default();
    let second = words.get(1).copied().unwrap_or_default();
    match first {
        "select" => query(tokens, &words),
        "with" => {
            // `WITH FUNCTION` declares PL/SQL inside a query.
            if matches!(second, "function" | "procedure") {
                Some("PL/SQL inside a query is not allowed".into())
            } else {
                query(tokens, &words)
            }
        }
        "commit" | "rollback" => {
            if words.contains(&"force") {
                Some("forcing a distributed transaction is not allowed".into())
            } else if words.contains(&"to") {
                Some("savepoints are not available in a read-only session".into())
            } else {
                None
            }
        }
        "set" if second == "transaction" => {
            (words.contains(&"write")).then(|| "a read-write transaction is not allowed".into())
        }
        "alter" if second == "session" => alter_session(tokens),
        "" => Some("the statement could not be understood".into()),
        "begin" | "declare" => Some("PL/SQL blocks are not allowed".into()),
        other => Some(format!("{} is not allowed", other.to_ascii_uppercase())),
    }
}

fn query(tokens: &[Token], words: &[&str]) -> Option<String> {
    for (index, word) in words.iter().enumerate() {
        match *word {
            "insert" | "delete" | "merge" => {
                return Some(format!("{} is not allowed", word.to_ascii_uppercase()));
            }
            // `FOR UPDATE` locks rows.
            "update" => return Some("UPDATE is not allowed".into()),
            // PL/SQL declared in a subquery.
            "pragma" => return Some("PL/SQL inside a query is not allowed".into()),
            "function" | "procedure" if index > 0 && words[index - 1] == "with" => {
                return Some("PL/SQL inside a query is not allowed".into());
            }
            _ => {}
        }
    }
    // Taking a sequence's next value changes it, even in a read-only
    // transaction.
    tokens
        .iter()
        .any(|token| matches!(token, Token::Word(name) | Token::Quoted(name) if name.eq_ignore_ascii_case("nextval")))
        .then(|| "NEXTVAL changes the sequence".into())
}

fn unsafe_name(tokens: &[Token]) -> Option<&'static str> {
    tokens.iter().find_map(|token| {
        let (Token::Word(name) | Token::Quoted(name)) = token else {
            return None;
        };
        UNSAFE_NAMES
            .iter()
            .find(|unsafe_name| name.eq_ignore_ascii_case(unsafe_name))
            .copied()
    })
}

/// A call such as `utl_http.request(…)`, with or without parentheses, unless
/// it is known to be harmless.
fn unsafe_package_call(tokens: &[Token]) -> Option<String> {
    let name = |token: &Token| match token {
        Token::Word(name) | Token::Quoted(name) => Some(name.to_ascii_lowercase()),
        _ => None,
    };
    tokens.windows(3).find_map(|window| {
        let package = name(&window[0])?;
        if window[1] != Token::Punctuation(b'.') {
            return None;
        }
        let function = name(&window[2])?;
        let guarded = UNSAFE_PACKAGE_PREFIXES
            .iter()
            .any(|prefix| format!("{package}.").starts_with(prefix));
        let safe = SAFE_PACKAGED
            .iter()
            .any(|(safe, functions)| *safe == package && functions.contains(&function.as_str()));
        (guarded && !safe).then(|| format!("{package}.{function}"))
    })
}

/// `ALTER SESSION SET a = x b = y`: every parameter must be harmless.
fn alter_session(tokens: &[Token]) -> Option<String> {
    let refused = || Some("only harmless session parameters may be changed".to_owned());
    let [_, _, Token::Word(set), rest @ ..] = tokens else {
        return refused();
    };
    if set != "set" || rest.is_empty() {
        return refused();
    }
    let mut rest = rest;
    while !rest.is_empty() {
        let [
            Token::Word(name),
            Token::Punctuation(b'='),
            value,
            tail @ ..,
        ] = rest
        else {
            return refused();
        };
        // One token for a value, so nothing can hide behind it.
        if !SAFE_PARAMETERS.contains(&name.as_str()) || matches!(value, Token::Punctuation(_)) {
            return refused();
        }
        rest = tail;
    }
    None
}
