//! The read-only guard for MySQL and MariaDB. It relies on the driver turning
//! off `ANSI_QUOTES` and `NO_BACKSLASH_ESCAPES`, which change how strings read.

use super::{Token, unsafe_call, words_of};

/// Functions that act outside a read-only transaction: they take locks that
/// outlast it, reach the server's files or shell, or hold the server up.
const UNSAFE_FUNCTIONS: &[&str] = &[
    "load_file",
    "sys_exec",
    "sys_eval",
    "sys_set",
    "sys_get",
    "sys_bineval",
    "get_lock",
    "release_lock",
    "release_all_locks",
    "benchmark",
    "master_pos_wait",
    "source_pos_wait",
    "master_gtid_wait",
    "wait_for_executed_gtid_set",
    "wait_until_sql_thread_after_gtids",
];

const UNSAFE_PREFIXES: &[&str] = &["service_get_", "service_release_", "group_replication_"];

/// Session variables a read-only session may change.
const SAFE_VARIABLES: &[&str] = &[
    "time_zone",
    "max_execution_time",
    "max_statement_time",
    "group_concat_max_len",
    "sql_select_limit",
    "sql_safe_updates",
    "lock_wait_timeout",
    "innodb_lock_wait_timeout",
    "cte_max_recursion_depth",
    "div_precision_increment",
];

pub fn violation(tokens: &[Token]) -> Option<String> {
    if let Some(name) = unsafe_call(tokens, UNSAFE_FUNCTIONS, UNSAFE_PREFIXES) {
        return Some(format!(
            "the function {name} can have effects outside a read-only transaction"
        ));
    }
    let words = words_of(tokens);
    let first = words.first().copied().unwrap_or_default();
    let second = words.get(1).copied().unwrap_or_default();
    match first {
        "select" | "with" | "values" | "table" => query(tokens),
        "show" | "help" | "use" => None,
        "explain" | "describe" | "desc" => explain(tokens, &words),
        "begin" if second == "not" => Some("BEGIN NOT ATOMIC blocks are not allowed".into()),
        "begin" => (words.contains(&"write")).then(read_write),
        "start" if second == "transaction" => (words.contains(&"write")).then(read_write),
        "commit" | "rollback" => {
            if words.contains(&"chain") && !words.contains(&"no") {
                // The chained transaction would start without the safeguard.
                Some("AND CHAIN is not allowed".into())
            } else if words.contains(&"release") && !words.contains(&"no") {
                Some("RELEASE closes the connection".into())
            } else {
                None
            }
        }
        "savepoint" => None,
        "release" if second == "savepoint" => None,
        "set" => setting(tokens),
        "" => Some("the statement could not be understood".into()),
        other => Some(format!("{} is not allowed", other.to_ascii_uppercase())),
    }
}

fn read_write() -> String {
    "a read-write transaction is not allowed".into()
}

fn query(tokens: &[Token]) -> Option<String> {
    for (index, token) in tokens.iter().enumerate() {
        let Token::Word(word) = token else { continue };
        let before = index.checked_sub(1).and_then(|i| match &tokens[i] {
            Token::Word(word) => Some(word.as_str()),
            _ => None,
        });
        // `INSERT()` and `REPLACE()` are also functions on strings.
        let call = tokens.get(index + 1) == Some(&Token::Punctuation(b'('));
        match word.as_str() {
            // `WITH ... DELETE` and `WITH ... UPDATE` are statements. This
            // also catches `FOR UPDATE`.
            "update" | "delete" => {
                return Some(format!("{} is not allowed", word.to_ascii_uppercase()));
            }
            "insert" | "replace" if !call => {
                return Some(format!("{} is not allowed", word.to_ascii_uppercase()));
            }
            // `INTO OUTFILE` and `INTO DUMPFILE` write files on the server.
            "into" => return Some("SELECT INTO is not allowed".into()),
            "share" if matches!(before, Some("for" | "in")) => {
                return Some("row locks are not allowed".into());
            }
            _ => {}
        }
    }
    None
}

/// `EXPLAIN` only plans, or describes a table, unless `ANALYZE` runs it.
fn explain(tokens: &[Token], words: &[&str]) -> Option<String> {
    let analyze = words
        .iter()
        .position(|word| matches!(*word, "analyze" | "analyse"));
    // Without it there is nothing to refuse.
    let analyze = analyze?;
    // What follows must be a query that reads only.
    let mut seen = 0;
    let start = tokens.iter().position(|token| {
        let is_word = matches!(token, Token::Word(_));
        seen += usize::from(is_word);
        is_word && seen > analyze + 1
    });
    let rest = start.map_or(&[][..], |at| &tokens[at..]);
    match words_of(rest)
        .into_iter()
        .find(|word| !matches!(*word, "format" | "tree" | "json" | "traditional"))
    {
        Some("select" | "with" | "table" | "values") => query(rest),
        _ => Some("EXPLAIN ANALYZE is allowed only for queries".into()),
    }
}

/// Every assignment in a `SET` must be harmless: one statement can make many.
fn setting(tokens: &[Token]) -> Option<String> {
    let refused = || Some("only harmless session variables may be changed".to_owned());
    let mut depth = 0_usize;
    let assignments = tokens.get(1..).unwrap_or_default().split(|token| {
        match token {
            Token::Punctuation(b'(') => depth += 1,
            Token::Punctuation(b')') => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && *token == Token::Punctuation(b',')
    });
    let mut any = false;
    for assignment in assignments {
        any = true;
        // A query in a value could take locks or hide another assignment.
        if words_of(assignment).contains(&"select") {
            return refused();
        }
        let mut rest = assignment;
        // A user variable, `@name`, affects nothing else. `@@name` is the
        // server's.
        if let [Token::Punctuation(b'@'), second, ..] = rest
            && *second != Token::Punctuation(b'@')
        {
            continue;
        }
        while let [Token::Punctuation(b'@'), tail @ ..] = rest {
            rest = tail;
        }
        if let [Token::Word(scope), tail @ ..] = rest
            && matches!(scope.as_str(), "session" | "local")
        {
            rest = tail;
            if let [Token::Punctuation(b'.'), tail @ ..] = rest {
                rest = tail;
            }
        }
        let name = match rest.first() {
            Some(Token::Word(name) | Token::Quoted(name)) => name.as_str(),
            _ => return refused(),
        };
        // `SET NAMES` and `SET CHARACTER SET` choose the connection's encoding,
        // which would change how text is read: refused with everything else.
        if !SAFE_VARIABLES.contains(&name) {
            return refused();
        }
    }
    if any { None } else { refused() }
}
