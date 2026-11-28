//! Tests against a real PostgreSQL, started by `scripts/test-postgres.sh`.
//! They are skipped unless `ZDB_TEST_PG_PORT` is set.

#![allow(clippy::unwrap_used)]

mod common;

use std::{
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use common::{Sandbox, text};

const PASSWORD: &str = "zdbtest";

/// A sandbox whose default source is the test server, with a schema of its own.
struct Database {
    sandbox: Sandbox,
    file: PathBuf,
    schema: String,
}

struct Ran {
    ok: bool,
    out: String,
}

impl Database {
    fn new(schema: &str) -> Option<Self> {
        let Ok(port) = std::env::var("ZDB_TEST_PG_PORT") else {
            eprintln!("skipped: ZDB_TEST_PG_PORT is not set");
            return None;
        };
        let sandbox = Sandbox::new();
        let source = |extra: &str| {
            format!(
                r#"{{"driver": "postgres", "host": "127.0.0.1", "port": {port},
                    "database": "zdbtest", "user": "postgres",
                    "password": {{"env": "PG_TEST_PASSWORD"}}{extra}}}"#
            )
        };
        let ca = std::env::var("ZDB_TEST_PG_CA").unwrap_or_default();
        let by_name = |tls: &str, ca: &str| {
            source(&format!(r#", "tls": "{tls}"{ca}"#)).replace("127.0.0.1", "localhost")
        };
        sandbox.settings(&format!(
            r#"{{"default_source": "pg", "max_rows": 5, "data_sources": {{
                "pg": {}, "plain": {}, "required": {}, "unverified": {}, "verified": {},
                "wrongname": {}, "prod": {}, "nopassword": {}
            }}}}"#,
            source(""),
            source(r#", "tls": "disable""#),
            source(r#", "tls": "require""#),
            by_name("verify-full", ""),
            by_name("verify-full", &format!(r#", "ca_file": "{ca}""#)),
            // The certificate names `localhost`, not this address.
            source(&format!(r#", "tls": "verify-full", "ca_file": "{ca}""#)),
            source(r#", "color": "prod""#),
            source("").replace(
                r#""password": {"env": "PG_TEST_PASSWORD"}"#,
                r#""tls": null"#
            ),
        ));
        let file = sandbox.sql_file("");
        let database = Self {
            sandbox,
            file,
            schema: schema.into(),
        };
        database.write(&format!("drop schema if exists {schema} cascade"));
        database.write(&format!("create schema {schema}"));
        Some(database)
    }

    fn command(&self, file: &PathBuf, sql: &str, flags: &[&str]) -> std::process::Command {
        let mut args = vec!["run"];
        args.extend(flags);
        let mut command = self.sandbox.command(&args);
        command
            .env("ZED_FILE", file)
            .env("ZED_LANGUAGE", "PostgreSQL")
            .env("ZED_SELECTED_TEXT", sql)
            .env("PG_TEST_PASSWORD", PASSWORD);
        command
    }

    fn run_in(&self, file: &PathBuf, sql: &str, flags: &[&str]) -> Ran {
        let output = self.command(file, sql, flags).output().unwrap();
        Ran {
            ok: output.status.success(),
            out: text(&output.stdout) + &text(&output.stderr),
        }
    }

    /// Runs read-write from this test's file.
    fn write(&self, sql: &str) -> String {
        let ran = self.run_in(&self.file, sql, &["--read-write"]);
        assert!(ran.ok, "{sql}: {}", ran.out);
        ran.out
    }

    /// Runs read-only: there is no terminal and no flag.
    fn read(&self, sql: &str) -> Ran {
        self.run_in(&self.file, sql, &[])
    }

    fn other_file(&self) -> PathBuf {
        let path = self.sandbox.root.join("other.sql");
        std::fs::write(&path, "").unwrap();
        path
    }

    fn rows(&self, table: &str) -> String {
        let out = self.write(&format!(
            "select 'count=' || count(*) from {}.{table}",
            self.schema
        ));
        let line = out.lines().find(|line| line.starts_with("count=")).unwrap();
        line.trim_start_matches("count=").to_owned()
    }

    /// A table `t` holding one row.
    fn table(&self) -> String {
        let table = format!("{}.t", self.schema);
        self.write(&format!("create table {table} (id int)"));
        self.write(&format!("insert into {table} values (1)"));
        table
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
fn shows_values_as_the_server_formats_them() {
    let Some(db) = Database::new("t_values") else {
        return;
    };
    let ran = db.read(
        "select 42 as n, 1.50::numeric as price, true as flag, null::text as missing,
         'héllo 世界' as greeting, '{1,2}'::int[] as list, '{\"a\":1}'::jsonb as doc,
         '2026-01-02 03:04:05+00'::timestamptz at time zone 'UTC' as at",
    );
    assert!(ran.ok, "{}", ran.out);
    for expected in [
        "pg · PostgreSQL ",
        "read-only (not run from a terminal)",
        "42",
        "1.50",
        " t ",
        "NULL",
        "héllo 世界",
        "{1,2}",
        "{\"a\": 1}",
        "2026-01-02 03:04:05",
        "1 row · ",
    ] {
        assert_has(&ran, expected);
    }
    assert_has(
        &db.read("select g from generate_series(1, 10000) g"),
        "first 5 of 10000 rows",
    );
    assert_has(&db.read("explain select 1"), "Result  (cost=");
    assert_has(&db.read("select 1 where false"), "0 rows · ");
    let out = db.write(&format!("create table {}.e (id int)", db.schema));
    assert!(out.contains("Done: 0 rows affected"), "{out}");
    let out = db.write(&format!("insert into {}.e values (1), (2)", db.schema));
    assert!(out.contains("Done: 2 rows affected"), "{out}");
}

#[test]
fn errors_and_notices_are_shown() {
    let Some(db) = Database::new("t_errors") else {
        return;
    };
    let ran = db.read("select 1,\n  nme from pg_class");
    assert!(!ran.ok);
    assert_has(&ran, "ERROR [42703] column \"nme\" does not exist");
    assert_has(&ran, "line 2 |   nme from pg_class\n         ");
    // The session survives.
    assert_has(&db.read("select 'still here'"), "still here");

    let out = db.write("do $$ begin raise notice 'from the server'; end $$");
    assert!(out.contains("NOTICE: from the server"), "{out}");
}

#[test]
fn one_run_cannot_carry_a_second_command() {
    let Some(db) = Database::new("t_smuggle") else {
        return;
    };
    let table = db.table();
    for flags in [&["--read-write"][..], &[]] {
        let ran = db.run_in(&db.file, &format!("select 1; select 2 from {table}"), flags);
        assert!(!ran.ok);
        assert_has(&ran, "cannot insert multiple commands");
    }
    let ran = db.run_in(
        &db.file,
        &format!("select 1; delete from {table}"),
        &["--read-write"],
    );
    assert!(!ran.ok, "{}", ran.out);
    assert_eq!(db.rows("t"), "1");
}

#[test]
fn a_transaction_spans_runs_from_one_file_only() {
    let Some(db) = Database::new("t_tx") else {
        return;
    };
    let table = db.table();
    let other = db.other_file();

    assert!(db.write("begin").contains("Transaction open"));
    db.write(&format!("insert into {table} values (2)"));
    let elsewhere = db.run_in(
        &other,
        &format!("select 'seen=' || count(*) from {table}"),
        &["--read-write"],
    );
    assert_has(&elsewhere, "seen=1");
    let status = text(&db.sandbox.output(&["daemon", "status"]).stdout);
    assert!(status.contains("read-write · transaction open"), "{status}");
    db.write("rollback");
    assert_eq!(db.rows("t"), "1");

    db.write("begin");
    db.write(&format!("insert into {table} values (3)"));
    let failed = db.run_in(&db.file, "select 1/0", &["--read-write"]);
    assert_has(&failed, "The transaction failed. Run ROLLBACK");
    assert_has(&db.run_in(&db.file, "select 1", &["--read-write"]), "25P02");
    let out = db.write("rollback");
    assert!(
        !out.contains("transaction failed") && !out.contains("Transaction open"),
        "{out}"
    );

    db.write("begin");
    db.write(&format!("insert into {table} values (4)"));
    db.write("commit");
    assert_eq!(db.rows("t"), "2");

    db.write("begin");
    let stop = text(&db.sandbox.output(&["daemon", "stop"]).stdout);
    assert!(stop.contains("rolling back 1 open transaction"), "{stop}");
}

/// Starts a daemon that exits after one idle second. The one just stopped may
/// still hold the lock, in which case a replacement gives up, so this retries
/// until the new process is the one answering.
fn short_lived_daemon(sandbox: &Sandbox) -> std::process::Child {
    let started = Instant::now();
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "daemon did not start"
        );
        let mut daemon = sandbox
            .command(&["daemon", "run", "--idle-timeout-secs", "1"])
            .spawn()
            .unwrap();
        while daemon.try_wait().unwrap().is_none() {
            let status = text(&sandbox.output(&["daemon", "status"]).stdout);
            if status.contains(&format!("pid {}", daemon.id())) {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn an_open_transaction_keeps_the_daemon_alive() {
    let Some(db) = Database::new("t_idle") else {
        return;
    };
    db.sandbox.output(&["daemon", "stop"]);
    let mut daemon = short_lived_daemon(&db.sandbox);
    db.write("begin");
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "exited with a transaction open"
    );
    db.write("commit");
    let started = Instant::now();
    while daemon.try_wait().unwrap().is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "never became idle"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_lost_connection_never_continues_a_transaction() {
    let Some(db) = Database::new("t_lost") else {
        return;
    };
    let table = db.table();
    db.write("begin");
    db.write(&format!("insert into {table} values (2)"));
    let out = db.write("select 'pid=' || pg_backend_pid()");
    let pid = out
        .split("pid=")
        .last()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let killed = db.run_in(
        &db.other_file(),
        &format!("select pg_terminate_backend({pid})"),
        &["--read-write"],
    );
    assert!(killed.ok, "{}", killed.out);
    std::thread::sleep(Duration::from_millis(300));

    let commit = db.run_in(&db.file, "commit", &["--read-write"]);
    assert!(!commit.ok, "{}", commit.out);
    assert_has(&commit, "connection");
    assert_eq!(db.rows("t"), "1");
}

#[test]
fn the_server_enforces_read_only_even_past_the_guard() {
    let Some(db) = Database::new("t_readonly") else {
        return;
    };
    let table = db.table();
    let schema = &db.schema;
    // Writes and switch-it-off tricks hidden in functions, which the guard cannot see.
    for (name, body) in [
        ("wipe", format!("delete from {table};")),
        (
            "unlock_tx",
            format!(
                "perform set_config('transaction_read_only', 'off', true); delete from {table};"
            ),
        ),
        (
            "unlock_session",
            "perform set_config('default_transaction_read_only', 'off', false);".to_owned(),
        ),
    ] {
        db.write(&format!(
            "create function {schema}.{name}() returns void language plpgsql as $$ begin {body} end $$"
        ));
    }
    db.write(&format!("create sequence {schema}.s"));

    assert_has(
        &db.read(&format!("select {schema}.wipe()")),
        "read-only transaction",
    );
    assert_has(
        &db.read(&format!("select {schema}.unlock_tx()")),
        "must be set before any query",
    );
    assert!(db.read(&format!("select {schema}.unlock_session()")).ok);
    assert_has(
        &db.read(&format!("select {schema}.wipe()")),
        "read-only transaction",
    );
    assert_has(
        &db.read(&format!("select nextval('{schema}.s')")),
        "read-only transaction",
    );
    assert_has(&db.read("explain analyze select 1"), "Execution Time");

    // The same inside a transaction the user opened.
    assert_has(
        &db.read("begin isolation level repeatable read"),
        "Transaction open",
    );
    assert_has(
        &db.read(&format!("select {schema}.unlock_tx()")),
        "must be set before any query",
    );
    db.read("rollback");
    db.read("begin");
    assert!(db.read(&format!("select {schema}.unlock_session()")).ok);
    assert!(db.read("commit").ok);
    assert_has(
        &db.read(&format!("select {schema}.wipe()")),
        "read-only transaction",
    );
    db.read("begin");
    db.read("savepoint a");
    assert_has(
        &db.read(&format!("select {schema}.wipe()")),
        "read-only transaction",
    );
    db.read("rollback");

    assert_eq!(db.rows("t"), "1");
    assert_has(
        &db.read(&format!("delete from {table}")),
        "blocked in a read-only session: DELETE",
    );
}

#[test]
fn read_only_sessions_keep_harmless_settings() {
    let Some(db) = Database::new("t_settings") else {
        return;
    };
    db.table();
    assert!(db.read(&format!("set search_path to {}", db.schema)).ok);
    assert_has(&db.read("select 'found=' || count(*) from t"), "found=1");
}

#[test]
fn prod_sources_are_read_only_and_cannot_be_lifted_without_a_terminal() {
    let Some(db) = Database::new("t_prod") else {
        return;
    };
    assert_has(
        &db.run_in(&db.file, "select 1", &["--source", "prod"]),
        "read-only",
    );
    let lifted = db.run_in(&db.file, "select 1", &["--source", "prod", "--read-write"]);
    assert!(!lifted.ok);
    assert_has(&lifted, "must be confirmed in a terminal");
}

#[test]
fn stopping_the_client_cancels_the_statement() {
    let Some(db) = Database::new("t_cancel") else {
        return;
    };
    let running = "select 'running=' || count(*) from pg_stat_activity \
                   where state = 'active' and query like 'select pg_sleep(3_)'";
    let count = |expected: &str| {
        let started = Instant::now();
        loop {
            let ran = db.run_in(&db.other_file(), running, &["--read-write"]);
            if ran.out.contains(&format!("running={expected}\n")) {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "{}", ran.out);
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    for flags in [&["--read-write"][..], &[]] {
        let mut client = db
            .command(&db.file, "select pg_sleep(30)", flags)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        count("1");
        // A second run from the same file does not queue behind the first.
        assert_has(
            &db.run_in(&db.file, "select 1", flags),
            "still running another statement",
        );
        client.kill().unwrap();
        client.wait().unwrap();
        count("0");
        let after = db.run_in(&db.file, "select 'usable'", flags);
        assert_has(&after, "usable");
    }
}

#[test]
fn passwords_are_required_checked_and_never_logged() {
    let Some(db) = Database::new("t_password") else {
        return;
    };
    let missing = db.run_in(&db.file, "select 1", &["--source", "nopassword"]);
    assert_has(&missing, "requires a password");

    let wrong = db
        .command(&db.other_file(), "select 1", &[])
        .env("PG_TEST_PASSWORD", "not-the-password")
        .output()
        .unwrap();
    assert!(text(&wrong.stderr).contains("password authentication failed"));

    assert!(db.read("select 'a-secret-literal'").ok);
    db.read("select 'another-secret' from no_such_table");
    let log = db.sandbox.daemon_log();
    assert!(
        log.contains("succeeded") && log.contains("statement failed"),
        "{log}"
    );
    for secret in [
        PASSWORD,
        "a-secret-literal",
        "another-secret",
        "no_such_table",
    ] {
        // The sandbox path and database name also contain "zdbtest".
        let leaked = log.replace("database=zdbtest", "").contains(secret);
        assert!(!leaked, "{secret} is in the log:\n{log}");
    }
}

#[test]
fn tls_modes() {
    let Some(db) = Database::new("t_tls") else {
        return;
    };
    if std::env::var_os("ZDB_TEST_PG_CA").is_none() {
        eprintln!("skipped: ZDB_TEST_PG_CA is not set");
        return;
    }
    let encrypted = "select 'ssl=' || ssl from pg_stat_ssl where pid = pg_backend_pid()";
    let run = |source: &str| db.run_in(&db.file, encrypted, &["--source", source]);
    assert_has(&run("plain"), "ssl=false");
    assert_has(&run("pg"), "ssl=true"); // loopback defaults to `prefer`
    assert_has(&run("required"), "ssl=true");
    assert_has(&run("verified"), "ssl=true");
    for source in ["unverified", "wrongname"] {
        let ran = run(source);
        assert!(!ran.ok, "{source}: {}", ran.out);
        assert_has(&ran, "certificate");
    }
}
