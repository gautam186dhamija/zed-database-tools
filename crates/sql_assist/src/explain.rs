//! Turns a statement into one that only shows how the server would run it.

use zed_db_proto::Dialect;

use crate::lexer::{TokenKind, lex};

/// The statements to try, in order: the first the server understands is used.
/// None of them runs the statement.
pub fn explain_statements(statement: &str, dialect: Dialect) -> Result<Vec<String>, String> {
    if dialect == Dialect::Oracle {
        return Err("showing the plan is not available for Oracle yet".into());
    }
    let words: Vec<String> = lex(statement, dialect)
        .iter()
        .filter(|token| token.kind != TokenKind::Comment)
        .map(|token| statement[token.span.clone()].to_ascii_lowercase())
        .collect();
    let first = words.iter().find(|word| *word != "(").map(String::as_str);
    match first {
        Some("select" | "with" | "insert" | "update" | "delete" | "values" | "table") => {}
        Some("merge") if dialect == Dialect::Postgres => {}
        Some("replace") if dialect == Dialect::MySql => {}
        Some("explain" | "describe" | "desc" | "analyze") => {
            return Err("this is already an EXPLAIN: run it as it is".into());
        }
        _ => return Err("only queries and statements that change rows have a plan to show".into()),
    }
    Ok(match dialect {
        // A tree where the server can draw one; MariaDB and MySQL 5.7 cannot.
        Dialect::MySql => vec![
            format!("EXPLAIN FORMAT=TREE {statement}"),
            format!("EXPLAIN {statement}"),
        ],
        _ => vec![format!("EXPLAIN {statement}")],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plan_is_ever_asked_for() {
        let one = |sql: &str| explain_statements(sql, Dialect::Postgres);
        assert_eq!(
            one("delete from t"),
            Ok(vec!["EXPLAIN delete from t".into()])
        );
        assert!(one("-- why\n ((select 1) union select 2)").is_ok());
        // `EXPLAIN ANALYZE …` would run it, and so would these after the word
        // EXPLAIN: `ANALYZE delete …`.
        for sql in [
            "analyze delete from t",
            "explain analyze delete from t",
            "analyse t",
            "verbose analyze delete from t",
            "(analyze) delete from t",
            "analyze (delete from t)",
            "create table x as select 1",
            "execute prepared",
            "",
        ] {
            assert!(one(sql).is_err(), "{sql}");
        }
        assert_eq!(
            explain_statements("select 1", Dialect::MySql).map(|s| s.len()),
            Ok(2)
        );
        assert!(explain_statements("select 1 from dual", Dialect::Oracle).is_err());
    }
}
