//! `zed-db run` on MySQL files, through the daemon. Skipped unless
//! `ZDB_TEST_MYSQL_PORT` is set (see `scripts/test-mysql.sh`).

#![allow(clippy::unwrap_used)]

mod common;

use common::{Sandbox, text};

struct Ran {
    ok: bool,
    out: String,
}

fn sandbox(database: &str) -> Option<Sandbox> {
    let Ok(port) = std::env::var("ZDB_TEST_MYSQL_PORT") else {
        eprintln!("skipped: ZDB_TEST_MYSQL_PORT is not set");
        return None;
    };
    let source = |driver: &str, extra: &str| {
        format!(
            r#"{{"driver": "{driver}", "host": "127.0.0.1", "port": {port},
                "database": "zdbtest", "user": "root",
                "password": {{"env": "MYSQL_TEST_PASSWORD"}}{extra}}}"#
        )
    };
    let sandbox = Sandbox::new();
    sandbox.settings(&format!(
        r#"{{"default_source": "my", "max_rows": 5,
            "data_sources": {{"my": {}, "maria": {}, "pg": {}}}}}"#,
        source("mysql", ""),
        source("mariadb", ""),
        source("postgres", ""),
    ));
    sandbox.sql_file("");
    let made = run(
        &sandbox,
        &format!("drop database if exists {database}"),
        WRITE,
    );
    assert!(made.ok, "{}", made.out);
    let made = run(&sandbox, &format!("create database {database}"), WRITE);
    assert!(made.ok, "{}", made.out);
    Some(sandbox)
}

const WRITE: &[&str] = &["--read-write"];

fn run(sandbox: &Sandbox, sql: &str, flags: &[&str]) -> Ran {
    let file = sandbox.sql_file("");
    let mut args = vec!["run"];
    args.extend(flags);
    let output = sandbox
        .command(&args)
        .env("ZED_FILE", file)
        .env("ZED_LANGUAGE", "MySQL")
        .env("ZED_SELECTED_TEXT", sql)
        .env("MYSQL_TEST_PASSWORD", "zdbtest")
        .output()
        .unwrap();
    Ran {
        ok: output.status.success(),
        out: text(&output.stdout) + &text(&output.stderr),
    }
}

#[track_caller]
fn assert_has(ran: &Ran, expected: &str) {
    assert!(
        ran.out.contains(expected),
        "wanted {expected:?} in:\n{}",
        ran.out
    );
}

#[test]
fn statements_run_and_read_only_is_the_default_without_a_terminal() {
    let Some(sandbox) = sandbox("t_cli") else {
        return;
    };
    let ran = run(&sandbox, "select 42 as n, 'héllo' as greeting", &[]);
    assert!(ran.ok, "{}", ran.out);
    for expected in ["my · My", "read-only", "42", "héllo", "1 row · "] {
        // MariaDB names itself.
        if expected == "my · My" {
            assert!(ran.out.contains("my · MySQL ") || ran.out.contains("my · MariaDB "));
        } else {
            assert_has(&ran, expected);
        }
    }
    assert_has(
        &run(&sandbox, "show databases", &["--source", "maria"]),
        "t_cli",
    );

    assert!(run(&sandbox, "create table t_cli.t (id int)", WRITE).ok);
    let wrote = run(&sandbox, "insert into t_cli.t values (1), (2)", WRITE);
    assert_has(&wrote, "Done: 2 rows affected");

    let refused = run(&sandbox, "delete from t_cli.t", &[]);
    assert!(!refused.ok);
    assert_has(
        &refused,
        "blocked in a read-only session: DELETE is not allowed",
    );
    let hidden = run(&sandbox, "select 1 /*! into outfile '/tmp/x' */", &[]);
    assert!(!hidden.ok);
    assert_has(&hidden, "blocked in a read-only session");
    assert_has(
        &run(&sandbox, "select count(*) as kept from t_cli.t", &[]),
        "kept\n────\n2\n",
    );

    let failed = run(&sandbox, "select nme from t_cli.t", &[]);
    assert!(!failed.ok);
    assert_has(&failed, "ERROR [1054 (42S22)] Unknown column 'nme'");
}

#[test]
fn a_transaction_spans_runs_from_one_file() {
    let Some(sandbox) = sandbox("t_cli_tx") else {
        return;
    };
    assert!(run(&sandbox, "create table t_cli_tx.t (id int)", WRITE).ok);
    for sql in ["begin", "insert into t_cli_tx.t values (1)", "rollback"] {
        let ran = run(&sandbox, sql, WRITE);
        assert!(ran.ok, "{sql}: {}", ran.out);
    }
    let ran = run(&sandbox, "select count(*) as kept from t_cli_tx.t", &[]);
    assert_has(&ran, "kept\n────\n0\n");
}

#[test]
fn the_file_and_the_source_must_speak_the_same_sql() {
    let Some(sandbox) = sandbox("t_cli_dialect") else {
        return;
    };
    let ran = run(&sandbox, "select 1", &["--source", "pg"]);
    assert!(!ran.ok);
    assert_has(
        &ran,
        "this file is MySQL but the data source \"pg\" is PostgreSQL",
    );
}
