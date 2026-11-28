//! E10-01: the read-only guard against a corpus of statements, one per line.

use zed_db_proto::Dialect;
use zed_db_sql_assist::classify;

/// Returns the statements the guard got wrong.
fn wrong(corpus: &str, dialect: Dialect, allowed: bool) -> Vec<String> {
    corpus
        .lines()
        .filter(|line| classify(line, dialect).read_only_violation.is_none() != allowed)
        .map(str::to_owned)
        .collect()
}

#[test]
fn postgres() {
    let allowed = include_str!("corpus/postgres_allowed.sql");
    let blocked = include_str!("corpus/postgres_blocked.sql");
    assert!(allowed.lines().count() + blocked.lines().count() >= 200);
    assert_eq!(wrong(allowed, Dialect::Postgres, true), [""; 0], "refused");
    assert_eq!(
        wrong(blocked, Dialect::Postgres, false),
        [""; 0],
        "let through"
    );
}

#[test]
fn mysql() {
    let allowed = include_str!("corpus/mysql_allowed.sql");
    let blocked = include_str!("corpus/mysql_blocked.sql");
    assert!(allowed.lines().count() + blocked.lines().count() >= 200);
    assert_eq!(wrong(allowed, Dialect::MySql, true), [""; 0], "refused");
    assert_eq!(
        wrong(blocked, Dialect::MySql, false),
        [""; 0],
        "let through"
    );
}

#[test]
fn oracle() {
    let allowed = include_str!("corpus/oracle_allowed.sql");
    let blocked = include_str!("corpus/oracle_blocked.sql");
    assert!(allowed.lines().count() + blocked.lines().count() >= 200);
    assert_eq!(wrong(allowed, Dialect::Oracle, true), [""; 0], "refused");
    assert_eq!(
        wrong(blocked, Dialect::Oracle, false),
        [""; 0],
        "let through"
    );
}
