//! Decides what a statement does, for the read-only guard.
//!
//! This is the first of two layers and it fails closed: anything not
//! recognised as harmless is refused. The server's read-only transaction is
//! the guarantee against writes, as far as each database allows: see
//! [`oracle`] for where it does less. There are rules per dialect.

use zed_db_proto::{Dialect, StatementKind};

use crate::splitter::{skip_comment, skip_token};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    pub kind: StatementKind,
    /// The leading keyword in upper case, for messages and logs.
    pub verb: String,
    /// Why a read-only session must refuse the statement.
    pub read_only_violation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// An unquoted word, lower-cased.
    Word(String),
    /// A `"quoted"` identifier without its quotes.
    Quoted(String),
    Punctuation(u8),
    /// A string or other literal.
    Literal,
}

/// Functions that act outside the database or outlast a rolled-back
/// transaction, so a read-only transaction does not stop them.
const UNSAFE_FUNCTIONS: &[&str] = &[
    "set_config",
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_notify",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_promote",
    "pg_log_backend_memory_contexts",
    "pg_stat_reset",
    "lo_export",
    "lo_import",
    // These run SQL given as text, which the guard cannot see into.
    "query_to_xml",
    "query_to_xmlschema",
    "query_to_xml_and_xmlschema",
    "ts_stat",
];

const UNSAFE_PREFIXES: &[&str] = &["dblink", "pg_advisory", "pg_try_advisory", "pg_stat_reset_"];

/// Settings a read-only session may change. None affects what can be written.
const SAFE_SETTINGS: &[&str] = &[
    "search_path",
    "schema",
    "timezone",
    "datestyle",
    "intervalstyle",
    "application_name",
    "statement_timeout",
    "lock_timeout",
    "idle_in_transaction_session_timeout",
    "client_min_messages",
    "extra_float_digits",
    "work_mem",
];

pub fn classify(statement: &str, dialect: Dialect) -> Classification {
    let tokens = tokenize(statement, dialect);
    let words = words_of(&tokens);
    let first = words.first().copied().unwrap_or_default();
    let second = words.get(1).copied().unwrap_or_default();
    let oracle = dialect == Dialect::Oracle;
    let kind = match first {
        // In Oracle `BEGIN` opens a block. A transaction starts by itself, or
        // with `SET TRANSACTION`.
        "set" if oracle && second == "transaction" => StatementKind::Begin,
        "set" if oracle => StatementKind::SessionSetting,
        "alter" if oracle && second == "session" => StatementKind::SessionSetting,
        "begin" if oracle => StatementKind::Other,
        // `BEGIN NOT ATOMIC` is a MariaDB block, not a transaction.
        "begin" if second != "not" => StatementKind::Begin,
        "start" if second == "transaction" => StatementKind::Begin,
        // `ROLLBACK TO SAVEPOINT` keeps the transaction open.
        "rollback" | "abort" if words.contains(&"to") => StatementKind::Savepoint,
        "commit" | "end" | "rollback" | "abort" => StatementKind::EndTransaction,
        "savepoint" | "release" => StatementKind::Savepoint,
        "set" | "reset" => StatementKind::SessionSetting,
        "use" if dialect == Dialect::MySql => StatementKind::SessionSetting,
        _ => StatementKind::Other,
    };
    Classification {
        kind,
        verb: first.to_ascii_uppercase(),
        read_only_violation: violation(&tokens, dialect),
    }
}

fn violation(tokens: &[Token], dialect: Dialect) -> Option<String> {
    match dialect {
        Dialect::Postgres => postgres_violation(tokens),
        Dialect::MySql => mysql::violation(tokens),
        Dialect::Oracle => oracle::violation(tokens),
    }
}

fn postgres_violation(tokens: &[Token]) -> Option<String> {
    // `U&"..."` can spell any name with escapes, hiding it from the checks below.
    let unicode_identifier = tokens.windows(3).any(|window| {
        matches!(
            window,
            [Token::Word(u), Token::Punctuation(b'&'), Token::Quoted(_)] if u == "u"
        )
    });
    if unicode_identifier {
        return Some("Unicode-escaped identifiers cannot be checked".into());
    }
    if let Some(name) = unsafe_call(tokens, UNSAFE_FUNCTIONS, UNSAFE_PREFIXES) {
        return Some(format!(
            "the function {name} can have effects outside a read-only transaction"
        ));
    }

    let words = words_of(tokens);
    let first = words.first().copied().unwrap_or_default();
    let has = |word: &str| words.contains(&word);
    match first {
        "select" | "with" | "values" | "table" => query_violation(&words),
        "show" => None,
        "explain" => explain_violation(&words),
        "begin" | "start" if first == "begin" || words.get(1) == Some(&"transaction") => {
            has("write").then(|| "a read-write transaction is not allowed".into())
        }
        "commit" | "end" | "rollback" | "abort" => {
            if has("prepared") {
                Some("prepared transactions can write".into())
            } else if has("chain") && !has("no") {
                // The chained transaction would start without the safeguard.
                Some("AND CHAIN is not allowed".into())
            } else {
                None
            }
        }
        "savepoint" | "release" => None,
        "set" | "reset" => setting_violation(&words),
        "" => Some("the statement could not be understood".into()),
        other => Some(format!("{} is not allowed", other.to_ascii_uppercase())),
    }
}

fn query_violation(words: &[&str]) -> Option<String> {
    for (index, word) in words.iter().enumerate() {
        match *word {
            "insert" | "update" | "delete" | "merge" => {
                return Some(format!("{} is not allowed", word.to_ascii_uppercase()));
            }
            // `SELECT ... INTO` creates a table.
            "into" => return Some("SELECT INTO is not allowed".into()),
            "share" if index > 0 && matches!(words[index - 1], "for" | "key") => {
                return Some("row locks are not allowed".into());
            }
            _ => {}
        }
    }
    None
}

/// `EXPLAIN` only plans, unless `ANALYZE` makes it execute.
fn explain_violation(words: &[&str]) -> Option<String> {
    const STATEMENTS: &[&str] = &[
        "select", "with", "values", "table", "insert", "update", "delete", "merge", "create",
        "declare", "execute", "refresh",
    ];
    let Some(start) = words
        .iter()
        .skip(1)
        .position(|word| STATEMENTS.contains(word))
    else {
        return Some("this EXPLAIN could not be checked".into());
    };
    let (options, target) = words.split_at(start + 1);
    let executes = options
        .iter()
        .any(|word| matches!(*word, "analyze" | "analyse"));
    match target[0] {
        "select" | "with" | "values" | "table" if executes => query_violation(target),
        "select" | "with" | "values" | "table" => None,
        "insert" | "update" | "delete" | "merge" if !executes => None,
        other => Some(format!(
            "EXPLAIN of {} is not allowed",
            other.to_ascii_uppercase()
        )),
    }
}

fn setting_violation(words: &[&str]) -> Option<String> {
    let mut rest = words.iter().skip(1).copied();
    let mut name = rest.next().unwrap_or_default();
    if matches!(name, "session" | "local") {
        name = rest.next().unwrap_or_default();
    }
    let allowed = SAFE_SETTINGS.contains(&name) || (name == "time" && rest.next() == Some("zone"));
    (!allowed).then(|| "only harmless settings such as search_path may be changed".into())
}

fn unsafe_call(tokens: &[Token], functions: &[&str], prefixes: &[&str]) -> Option<String> {
    tokens.windows(2).find_map(|window| {
        let (Token::Word(name) | Token::Quoted(name), Token::Punctuation(b'(')) =
            (&window[0], &window[1])
        else {
            return None;
        };
        let unsafe_name = functions.contains(&name.as_str())
            || prefixes.iter().any(|prefix| name.starts_with(prefix));
        unsafe_name.then(|| name.clone())
    })
}

fn words_of(tokens: &[Token]) -> Vec<&str> {
    tokens
        .iter()
        .filter_map(|token| match token {
            Token::Word(word) => Some(word.as_str()),
            _ => None,
        })
        .collect()
}

fn tokenize(text: &str, dialect: Dialect) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if let Some(after) = skip_comment(bytes, i, dialect) {
            i = after;
            continue;
        }
        let end = skip_token(bytes, i, dialect);
        let byte = bytes[i];
        let token = if byte == b'`' && dialect == Dialect::MySql {
            let inner = &text[i + 1..end];
            // MySQL's names of functions ignore case, quoted or not.
            Token::Quoted(
                inner
                    .strip_suffix('`')
                    .unwrap_or(inner)
                    .to_ascii_lowercase(),
            )
        } else if byte == b'"' && dialect == Dialect::MySql {
            // A string, since the driver turns `ANSI_QUOTES` off.
            Token::Literal
        } else if byte == b'"' {
            let inner = &text[i + 1..end];
            Token::Quoted(inner.strip_suffix('"').unwrap_or(inner).to_owned())
        } else if byte == b'\''
            || (byte == b'$' && end > i + 1)
            // `q'[…]'` and `N'…'` are strings.
            || (dialect == Dialect::Oracle && text[i..end].contains('\''))
        {
            Token::Literal
        } else if byte.is_ascii_alphabetic() || byte == b'_' || !byte.is_ascii() {
            Token::Word(text[i..end].to_ascii_lowercase())
        } else if byte.is_ascii_digit() {
            Token::Literal
        } else {
            Token::Punctuation(byte)
        };
        tokens.push(token);
        i = end;
    }
    tokens
}

mod mysql;
mod oracle;

#[cfg(test)]
mod tests {
    use super::*;

    fn violation_of(statement: &str) -> Option<String> {
        classify(statement, Dialect::Postgres).read_only_violation
    }

    #[test]
    fn read_only_allows_reading() {
        for statement in [
            "select 1",
            "  -- note\n SELECT * FROM t WHERE name = 'delete'",
            "(select 1) union (select 2)",
            "with a as (select 1) select * from a",
            "values (1), (2)",
            "table orders",
            "show search_path",
            "explain update t set a = 1",
            "explain (analyze, buffers) select * from t",
            "explain analyze verbose select 1",
            "select \"update\", $$ insert into x $$ from t",
            "begin",
            "begin isolation level serializable",
            "start transaction read only",
            "commit",
            "rollback to savepoint a",
            "commit and no chain",
            "savepoint a",
            "release savepoint a",
            "set search_path to app, public",
            "set local statement_timeout = '5s'",
            "SET TIME ZONE 'UTC'",
            "reset search_path",
            "select set_config_value from t",
        ] {
            assert_eq!(violation_of(statement), None, "{statement}");
        }
    }

    #[test]
    fn read_only_refuses_everything_else() {
        for statement in [
            "insert into t values (1)",
            "UPDATE t SET a = 1",
            "delete from t",
            "truncate t",
            "drop table t",
            "create table t (a int)",
            "alter table t add b int",
            "grant select on t to bob",
            "call do_things()",
            "do $$ begin delete from t; end $$",
            "copy t to '/tmp/x'",
            "vacuum t",
            "lock table t",
            "merge into t using s on true when matched then delete",
            "with gone as (delete from t returning *) select * from gone",
            "select * into backup from t",
            "select * from t for update",
            "select * from t for no key update",
            "select * from t for share",
            "select * from t for key share",
            "explain analyze delete from t",
            "explain (analyze) update t set a = 1",
            "explain analyze create table x as select 1",
            "begin read write",
            "start transaction read write",
            "set transaction read write",
            "set session characteristics as transaction read write",
            "set default_transaction_read_only = off",
            "set transaction_read_only to off",
            "set role admin",
            "set session authorization admin",
            "reset all",
            "commit and chain",
            "commit prepared 'x'",
            "prepare x as delete from t",
            "execute x",
            "notify channel",
            "select set_config('default_transaction_read_only', 'off', false)",
            "select pg_catalog.\"set_config\" ('a', 'b', true)",
            "select SET_CONFIG /* x */ ('a', 'b', true)",
            "select u&\"set\\005Fconfig\"('a', 'b', true)",
            "select pg_terminate_backend(1)",
            "select dblink_exec('x', 'delete from t')",
            "select pg_advisory_lock(1)",
            "select query_to_xml('select 1', true, true, '')",
            "",
            "$1",
        ] {
            assert!(violation_of(statement).is_some(), "{statement}");
        }
    }

    #[test]
    fn kinds() {
        let kind = |statement| classify(statement, Dialect::Postgres).kind;
        assert_eq!(kind("BEGIN"), StatementKind::Begin);
        assert_eq!(kind("start transaction"), StatementKind::Begin);
        assert_eq!(kind("end"), StatementKind::EndTransaction);
        assert_eq!(kind("rollback"), StatementKind::EndTransaction);
        assert_eq!(kind("rollback to a"), StatementKind::Savepoint);
        assert_eq!(kind("set search_path = a"), StatementKind::SessionSetting);
        assert_eq!(kind("select 1"), StatementKind::Other);
    }
}
