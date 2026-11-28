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
        // The database as the SSH test server sees it.
        let behind_ssh = |bastion: &str, extra: &str| {
            format!(
                r#"{{"driver": "postgres", "host": "zdb-test-pg", "port": 5432,
                    "database": "zdbtest", "user": "postgres",
                    "password": {{"env": "PG_TEST_PASSWORD"}},
                    "ssh": {{"host": "{bastion}"}}{extra}}}"#
            )
        };
        let by_name = |tls: &str, ca: &str| {
            source(&format!(r#", "tls": "{tls}"{ca}"#)).replace("127.0.0.1", "localhost")
        };
        sandbox.settings(&format!(
            r#"{{"default_source": "pg", "max_rows": 5, "data_sources": {{
                "pg": {}, "plain": {}, "required": {}, "unverified": {}, "verified": {},
                "wrongname": {}, "prod": {}, "nopassword": {}, "socket": {},
                "tunnel": {}, "tunnelverify": {}, "unknownhost": {}, "changedhost": {}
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
            source("").replace(
                "127.0.0.1",
                &sandbox.root.join("pgsock").display().to_string()
            ),
            behind_ssh("zdb-test-bastion", r#", "tls": "require""#),
            // The certificate names `localhost`, not the server's name here.
            behind_ssh(
                "zdb-test-bastion",
                &format!(r#", "tls": "verify-full", "ca_file": "{ca}""#)
            ),
            behind_ssh("zdb-test-unknown", ""),
            behind_ssh("zdb-test-changed", ""),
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
        // `ssh` with the test's own settings. The daemon inherits it.
        if let Ok(ssh) = std::env::var("ZDB_TEST_SSH") {
            command.env("ZED_DB_SSH", ssh);
        }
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
    for (flags, seconds) in [(&["--read-write"][..], 30), (&[], 31)] {
        cancels_when_the_client_stops(&db, flags, seconds, || {
            // A second run from the same file does not queue behind the first.
            assert_has(
                &db.run_in(&db.file, "select 1", flags),
                "still running another statement",
            );
        });
        assert_has(&db.run_in(&db.file, "select 'usable'", flags), "usable");
    }
}

/// Serves a Unix socket where PostgreSQL would, relaying to the test server.
/// The server is in a container, whose own socket cannot be reached from here.
#[cfg(unix)]
fn socket_relay(directory: &std::path::Path, port: u16) {
    use std::{net::TcpStream, os::unix::net::UnixListener};
    std::fs::create_dir_all(directory).unwrap();
    let listener = UnixListener::bind(directory.join(format!(".s.PGSQL.{port}"))).unwrap();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.unwrap();
            let server = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (mut from_client, mut to_server) =
                (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_client, &mut to_server);
                let _ = to_server.shutdown(std::net::Shutdown::Write);
            });
            let (mut from_server, mut to_client) = (server, client);
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_server, &mut to_client);
                let _ = to_client.shutdown(std::net::Shutdown::Write);
            });
        }
    });
}

#[cfg(unix)]
#[test]
fn a_unix_socket_connects_queries_and_cancels() {
    let Some(db) = Database::new("t_socket") else {
        return;
    };
    let port = std::env::var("ZDB_TEST_PG_PORT").unwrap().parse().unwrap();
    socket_relay(&db.sandbox.root.join("pgsock"), port);
    let socket = &["--source", "socket"];
    let ran = db.run_in(&db.file, "select 'by' || ' socket' as via", socket);
    assert_has(&ran, "by socket");

    cancels_when_the_client_stops(&db, socket, 40, || {});
}

/// Kills a client mid-statement and checks the server stops running it.
fn cancels_when_the_client_stops(
    db: &Database,
    flags: &[&str],
    seconds: u32,
    while_running: impl FnOnce(),
) {
    let sleep = format!("select pg_sleep({seconds})");
    let running = format!(
        "select 'running=' || count(*) as found from pg_stat_activity \
         where state = 'active' and query = '{sleep}'"
    );
    let count = |expected: &str| {
        let started = Instant::now();
        loop {
            let ran = db.run_in(&db.other_file(), &running, flags);
            if ran.out.contains(&format!("running={expected}\n")) {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "{}", ran.out);
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut client = db
        .command(&db.file, &sleep, flags)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    count("1");
    while_running();
    client.kill().unwrap();
    client.wait().unwrap();
    count("0");
}

/// `ssh` processes started for this machine's SSH test server.
#[cfg(unix)]
fn tunnel_processes() -> usize {
    let found = std::process::Command::new("pgrep")
        .args(["-f", "^ssh -F [^ ]*test-ssh/config -N"])
        .output()
        .unwrap();
    text(&found.stdout).lines().count()
}

#[cfg(unix)]
#[test]
fn an_ssh_tunnel_carries_queries_cancels_and_the_catalog() {
    if std::env::var_os("ZDB_TEST_SSH").is_none() {
        return;
    }
    let Some(db) = Database::new("t_tunnel") else {
        return;
    };
    let tunnel = &["--source", "tunnel"];
    let ran = db.run_in(
        &db.file,
        "select 'through-' || ssl as tls from pg_stat_ssl where pid = pg_backend_pid()",
        tunnel,
    );
    assert_has(&ran, "through-true");
    cancels_when_the_client_stops(&db, tunnel, 41, || {});
    // Several sessions share one tunnel.
    assert_eq!(tunnel_processes(), 1);

    let loaded = db
        .sandbox
        .command(&["schema", "--source", "tunnel"])
        .env("PG_TEST_PASSWORD", PASSWORD)
        .env("ZED_DB_SSH", std::env::var("ZDB_TEST_SSH").unwrap())
        .output()
        .unwrap();
    assert!(
        text(&loaded.stdout).contains("tables and views"),
        "{}",
        text(&loaded.stderr)
    );

    for (source, wanted) in [
        ("tunnelverify", "certificate"),
        ("unknownhost", "Connect once with `ssh`"),
        ("changedhost", "Find out why"),
    ] {
        let ran = db.run_in(&db.file, "select 1", &["--source", source]);
        assert!(!ran.ok && ran.out.contains(wanted), "{source}: {}", ran.out);
    }

    db.sandbox.output(&["daemon", "stop"]);
    let started = Instant::now();
    while tunnel_processes() > 0 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "ssh outlived the daemon"
        );
        std::thread::sleep(Duration::from_millis(100));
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

fn catalog(db: &Database) -> Option<zed_db_proto::Catalog> {
    use zed_db_proto::{CatalogKey, CatalogReply, ClientKind, Request, Response};
    let key = CatalogKey {
        host: "127.0.0.1".into(),
        port: std::env::var("ZDB_TEST_PG_PORT").unwrap().parse().unwrap(),
        database: Some("zdbtest".into()),
        user: "postgres".into(),
        via: None,
        oracle: None,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut daemon =
                zed_db_client_core::Client::connect(&db.sandbox.paths(), ClientKind::Lsp)
                    .await
                    .unwrap()?;
            let request = Request::Catalog {
                key,
                known_revision: None,
            };
            match daemon.request(request).await.unwrap() {
                Response::Catalog(CatalogReply::Snapshot(snapshot)) => Some(snapshot.catalog),
                _ => None,
            }
        })
}

/// Waits for a background load to satisfy `wanted`.
fn wait_for_catalog(
    db: &Database,
    wanted: impl Fn(&zed_db_proto::Catalog) -> bool,
) -> zed_db_proto::Catalog {
    let started = Instant::now();
    loop {
        if let Some(catalog) = catalog(db)
            && wanted(&catalog)
        {
            return catalog;
        }
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "the catalog never caught up:\n{}",
            db.sandbox.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_catalog_describes_tables_keys_and_comments() {
    use zed_db_proto::{ObjectKind, RelationKind, TablePartKind};
    let Some(db) = Database::new("t_catalog") else {
        return;
    };
    let s = &db.schema;
    for sql in [
        format!("create table {s}.parent (a int, b text, primary key (a, b))"),
        format!(
            "create table {s}.\"Child\" (id serial primary key, pa int not null, pb text, \
             price numeric(10,2), foreign key (pa, pb) references {s}.parent (a, b))"
        ),
        format!("comment on table {s}.parent is 'the parent'"),
        format!("comment on column {s}.parent.b is 'second half'"),
        format!("create view {s}.v as select a from {s}.parent"),
        format!("create function {s}.twice(n int) returns int language sql as 'select n * 2'"),
        format!("create table {s}.parts (n int) partition by range (n)"),
        format!("create table {s}.parts_1 partition of {s}.parts for values from (0) to (10)"),
        format!("create index child_pa on {s}.\"Child\" (pa) where pa > 0"),
        format!("alter table {s}.\"Child\" add constraint positive check (price > 0)"),
        format!(
            "create function {s}.touch() returns trigger language plpgsql as 'begin return new; end'"
        ),
        format!(
            "create trigger touched before update on {s}.\"Child\" for each row \
             execute function {s}.touch()"
        ),
        format!("create sequence {s}.counter increment 5"),
        format!("create type {s}.mood as enum ('sad', 'ok')"),
        format!("create domain {s}.percent as numeric(5,2) check (value <= 100)"),
        format!("create type {s}.pair as (x int, y int)"),
        format!("create procedure {s}.tidy(n int) language sql as 'select n'"),
    ] {
        db.write(&sql);
    }

    // The catalog reloads while these run, and a load overlapping them can see
    // later objects but not earlier ones. The last load sees everything: wait
    // for the newest of each kind of thing checked below.
    let found = wait_for_catalog(&db, |catalog| {
        let tables_and_parts = catalog
            .relations
            .iter()
            .any(|r| r.schema == *s && r.name == "parts")
            && catalog
                .relations
                .iter()
                .any(|r| r.schema == *s && r.parts.iter().any(|part| part.name == "touched"));
        tables_and_parts
            && catalog
                .objects
                .iter()
                .any(|o| o.schema == *s && o.name == "tidy")
    });
    assert!(found.schemas.contains(s));
    assert!(found.search_path.contains(&"public".to_owned()));
    let relation = |name: &str| {
        found
            .relations
            .iter()
            .find(|r| r.schema == *s && r.name == name)
    };
    let child = relation("Child").unwrap();
    let columns: Vec<_> = child
        .columns
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.type_name.as_str(),
                c.nullable,
                c.primary_key,
            )
        })
        .collect();
    assert_eq!(
        columns,
        [
            ("id", "integer", false, true),
            ("pa", "integer", false, false),
            ("pb", "text", true, false),
            ("price", "numeric(10,2)", true, false),
        ]
    );
    let key = &child.foreign_keys[0];
    assert_eq!(key.target_table, "parent");
    assert_eq!(key.columns, ["pa", "pb"]);
    assert_eq!(key.target_columns, ["a", "b"]);
    let parent = relation("parent").unwrap();
    assert_eq!(parent.comment.as_deref(), Some("the parent"));
    assert_eq!(parent.columns[1].comment.as_deref(), Some("second half"));
    assert_eq!(relation("v").unwrap().kind, RelationKind::View);
    assert!(relation("parts_1").is_none(), "partitions are hidden");
    assert!(
        found
            .functions
            .iter()
            .any(|f| f.schema == *s && f.name == "twice")
    );
    assert!(
        found
            .relations
            .iter()
            .any(|r| r.schema == "pg_catalog" && r.name == "pg_class")
    );

    let part = |name: &str| {
        let part = child.parts.iter().find(|part| part.name == name);
        part.unwrap_or_else(|| panic!("no {name}: {:?}", child.parts))
    };
    assert_eq!(part("child_pa").kind, TablePartKind::Index);
    assert!(part("child_pa").definition.contains("WHERE (pa > 0)"));
    assert_eq!(part("positive").kind, TablePartKind::Constraint);
    assert!(part("positive").definition.starts_with("CHECK"));
    assert_eq!(part("touched").kind, TablePartKind::Trigger);
    let objects: Vec<_> = found
        .objects
        .iter()
        .filter(|object| object.schema == *s)
        .map(|object| (object.kind, object.name.as_str(), object.detail.as_str()))
        .collect();
    for wanted in [
        (ObjectKind::Sequence, "Child_id_seq", "integer, step 1"),
        (ObjectKind::Sequence, "counter", "bigint, step 5"),
        (ObjectKind::Type, "mood", "enum: sad, ok"),
        (ObjectKind::Type, "percent", "domain over numeric(5,2)"),
        (ObjectKind::Type, "pair", "composite type"),
    ] {
        assert!(objects.contains(&wanted), "{wanted:?}: {objects:?}");
    }
    assert!(
        objects
            .iter()
            .any(|o| o.0 == ObjectKind::Procedure && o.1 == "tidy")
    );
    assert_eq!(
        objects.len(),
        6,
        "table row types are left out: {objects:?}"
    );
    assert!(
        found
            .objects
            .iter()
            .any(|o| o.kind == ObjectKind::Extension && o.name == "plpgsql")
    );

    // A change inside a transaction appears only once committed.
    db.write("begin");
    db.write(&format!("create table {s}.later (id int)"));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !catalog(&db)
            .unwrap()
            .relations
            .iter()
            .any(|r| r.name == "later")
    );
    db.write("commit");
    wait_for_catalog(&db, |catalog| {
        catalog.relations.iter().any(|r| r.name == "later")
    });

    // The cache outlives the daemon, and `schema` reloads on demand.
    db.sandbox.output(&["daemon", "stop"]);
    db.write("select 1");
    assert!(catalog(&db).is_some());
    let loaded = db
        .sandbox
        .command(&["schema", "--source", "pg"])
        .env("PG_TEST_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert!(
        text(&loaded.stdout).contains("tables and views"),
        "{}",
        text(&loaded.stderr)
    );
}

#[test]
fn the_editor_completes_from_the_real_schema() {
    use serde_json::json;
    let Some(db) = Database::new("t_editor") else {
        return;
    };
    let s = &db.schema;
    db.write(&format!(
        "create table {s}.authors (id int primary key, full_name text)"
    ));
    db.write(&format!(
        "create table {s}.books (id int primary key, author_id int references {s}.authors, title text)"
    ));
    wait_for_catalog(&db, |catalog| {
        catalog
            .relations
            .iter()
            .any(|r| r.schema == *s && r.name == "books")
    });

    let mut editor = common::LanguageClient::start(&db.sandbox);
    editor.request("initialize", json!({"capabilities": {}}));
    editor.notify("initialized", json!({}));
    let uri = format!(
        "file://{}",
        db.file.display().to_string().replace(' ', "%20")
    );
    // `é` and the emoji check that columns are counted in UTF-16 units.
    let line = format!("select 'é😀', b.ti from {s}.books b join ");
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "postgresql", "version": 1,
            "text": format!("-- zed-db: source=pg\n{line}")}}),
    );
    let mut complete = |character: usize| {
        let reply = editor.request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri}, "position": {"line": 1, "character": character}}),
        );
        reply["items"].as_array().unwrap().clone()
    };
    let units = |text: &str| text.encode_utf16().count();

    let after_ti = units(&line[..line.find("b.ti").unwrap() + 4]);
    let columns = complete(after_ti);
    assert_eq!(columns[0]["label"], "title", "{columns:?}");
    assert_eq!(columns[0]["detail"], "text · books");
    assert_eq!(
        columns[0]["textEdit"]["range"]["start"]["character"],
        after_ti - 2
    );

    let joins = complete(units(&line));
    assert_eq!(
        joins[0]["textEdit"]["newText"],
        format!("{s}.authors a ON a.id = b.author_id"),
        "{joins:?}"
    );
}

#[test]
fn the_catalog_loads_while_tables_are_being_dropped() {
    let Some(db) = Database::new("t_churn") else {
        return;
    };
    let s = &db.schema;
    // Creates and drops indexed tables, each change committed at once.
    db.write(&format!(
        "create procedure {s}.churn() language plpgsql as $$ begin \
           for i in 1..600 loop \
             execute 'create table {s}.gone (id int primary key, note text unique)'; commit; \
             execute 'drop table {s}.gone'; commit; \
           end loop; end $$"
    ));
    let mut churn = db
        .command(
            &db.other_file(),
            &format!("call {s}.churn()"),
            &["--read-write"],
        )
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut loads = 0;
    while churn.try_wait().unwrap().is_none() {
        let loaded = db
            .sandbox
            .command(&["schema", "--source", "pg"])
            .env("PG_TEST_PASSWORD", PASSWORD)
            .output()
            .unwrap();
        assert!(
            text(&loaded.stdout).contains("tables and views"),
            "load {loads}: {}",
            text(&loaded.stderr)
        );
        loads += 1;
    }
    assert!(churn.wait().unwrap().success());
}

#[test]
fn the_daemon_holds_results_for_the_grid() {
    use zed_db_proto::{ClientKind, Request, Response};
    let Some(db) = Database::new("t_results") else {
        return;
    };
    // `max_rows` is 5 in these settings.
    let printed = db.write("select n, case when n % 2 = 0 then null else 'x' end as odd from generate_series(1, 3000) n");
    assert!(printed.contains("first 5 of 3000 rows"), "{printed}");
    db.write(&format!("create table {}.made (id int)", db.schema));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut daemon =
                zed_db_client_core::Client::connect(&db.sandbox.paths(), ClientKind::Tui)
                    .await
                    .unwrap()
                    .unwrap();
            let Response::Results(results) = daemon.request(Request::Results).await.unwrap() else {
                panic!("expected a list");
            };
            // Statements without a result set add nothing.
            assert_eq!(results.len(), 1);
            let result = &results[0];
            assert_eq!((result.held_rows, result.total_rows), (3000, 3000));
            assert_eq!(result.source, "pg");
            assert_eq!(result.columns[1].name, "odd");
            let rows = Request::Rows {
                exec_id: result.exec_id,
                offset: 2998,
                limit: 100,
            };
            let Response::Rows(Some(page)) = daemon.request(rows).await.unwrap() else {
                panic!("expected rows");
            };
            assert_eq!(
                page.rows,
                [
                    [Some("2999".to_owned()), Some("x".to_owned())],
                    [Some("3000".to_owned()), None]
                ]
            );
        });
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

#[test]
fn a_read_only_run_does_not_hide_an_open_transaction() {
    let Some(db) = Database::new("t_hidden_tx") else {
        return;
    };
    db.write("create table t_hidden_tx.t (id int)");
    db.write("begin");
    db.write("insert into t_hidden_tx.t values (1)");
    let count = "select count(*) as kept from t_hidden_tx.t";
    // No terminal and no flag: read-only, as ▶ is on a production source.
    let ran = db.read(count);
    assert!(!ran.ok);
    assert!(
        ran.out.contains("open read-write transaction"),
        "{}",
        ran.out
    );
    // Another file is not affected, and sees nothing uncommitted.
    let elsewhere = db.run_in(&db.other_file(), count, &[]);
    assert!(elsewhere.ok, "{}", elsewhere.out);
    db.write("rollback");
    assert!(db.read(count).ok);
}

#[test]
fn changing_every_row_takes_a_confirmation_of_that_very_statement() {
    use zed_db_proto::{
        AccessMode, ClientKind, Dialect, ExecuteRequest, Outcome, Request, Response,
    };
    let Some(db) = Database::new("t_confirm") else {
        return;
    };
    db.write("create table t_confirm.t (id int)");
    db.write("insert into t_confirm.t values (1), (2)");

    // Without a terminal there is nobody to ask, even with the flag.
    let ran = db.run_in(&db.file, "delete from t_confirm.t", &["--read-write"]);
    assert!(!ran.ok);
    assert!(
        ran.out.contains("has no WHERE") && ran.out.contains("confirmed in a terminal"),
        "{}",
        ran.out
    );

    // What the daemon itself enforces, whatever the client.
    let settings = zed_db_client_core::settings::Settings::load(
        Some(&db.sandbox.root.join("settings.json")),
        None,
    )
    .unwrap();
    let connection = settings.sources["pg"]
        .0
        .connection("pg", Some(zed_db_proto::Secret::new(PASSWORD)));
    let send = |sql: &str, confirmed: Option<&str>| {
        let request = Request::Execute(Box::new(ExecuteRequest {
            path: db.file.display().to_string(),
            row: 1,
            column: 1,
            selection: Some(sql.into()),
            dialect: Dialect::Postgres,
            connection: connection.clone(),
            mode: AccessMode::ReadWrite,
            max_rows: 5,
            confirmed: confirmed.map(str::to_owned),
            copy_file: None,
            parameters: zed_db_proto::Parameters::Ask,
            record: true,
            explain: false,
        }));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let mut daemon =
                    zed_db_client_core::Client::connect(&db.sandbox.paths(), ClientKind::Cli)
                        .await
                        .unwrap()
                        .unwrap();
                daemon.request(request).await.unwrap()
            })
    };
    let delete = "delete from t_confirm.t";
    // A confirmation of other text is no confirmation.
    for confirmed in [None, Some("delete from t_confirm.other")] {
        match send(delete, confirmed) {
            Response::Confirm { statement, reason } => {
                assert_eq!(statement, delete);
                assert!(reason.contains("no WHERE"), "{reason}");
            }
            other => panic!("it did not ask: {other:?}"),
        }
    }
    assert!(
        db.read("select 1 / (count(*) - 1) from t_confirm.t").ok,
        "rows were lost"
    );
    match send(delete, Some(delete)) {
        Response::Executed(execution) => {
            assert!(matches!(execution.outcome, Outcome::Rows(r) if r.affected == Some(2)));
        }
        other => panic!("it did not run: {other:?}"),
    }
}

#[test]
fn copy_moves_data_between_a_table_and_a_file_here() {
    let Some(db) = Database::new("t_copy") else {
        return;
    };
    let path = |name: &str| db.sandbox.root.join(name).display().to_string();
    let copy = |sql: &str, file: &str, flags: &[&str]| {
        let mut all = vec!["--copy-file", file];
        all.extend(flags);
        db.run_in(&db.file, sql, &all)
    };
    db.write("create table t_copy.a (id int primary key, note text)");
    db.write("create table t_copy.b (like t_copy.a including all)");
    db.write(
        "insert into t_copy.a values (1, 'plain'), (2, E'two\\nlines, \"quoted\" ☂'), \
         (3, null), (4, '')",
    );

    // Without a terminal, a file must be given.
    let ran = db.read("copy t_copy.a to stdout");
    assert!(!ran.ok);
    assert!(ran.out.contains("--copy-file"), "{}", ran.out);

    // Reading is allowed read-only.
    let export = path("a.csv");
    let ran = copy(
        "copy t_copy.a to stdout with (format csv, header)",
        &export,
        &[],
    );
    assert!(ran.ok, "{}\n{}", ran.out, db.sandbox.daemon_log());
    assert!(
        ran.out.contains("Wrote ") && ran.out.contains("read-only"),
        "{}",
        ran.out
    );
    let exported = std::fs::read_to_string(&export).unwrap();
    assert!(exported.starts_with("id,note\n1,plain\n"), "{exported}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&export).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Loading a file is writing.
    let load = "copy t_copy.b from stdin with (format csv, header)";
    let ran = copy(load, &export, &[]);
    assert!(!ran.ok);
    assert!(
        ran.out.contains("blocked in a read-only session"),
        "{}",
        ran.out
    );
    let ran = copy(load, &export, &["--read-write"]);
    assert!(ran.ok && ran.out.contains("4 rows"), "{}", ran.out);
    // The round trip loses nothing, nulls and empty strings included.
    db.write(
        "do $$ begin if exists ((table t_copy.a except table t_copy.b) union all \
         (table t_copy.b except table t_copy.a)) then raise 'differs'; end if; end $$",
    );

    // A bad file changes nothing.
    let bad = path("bad.csv");
    std::fs::write(&bad, "id,note\n10,fine\nnot-a-number,x\n").unwrap();
    let ran = copy(load, &bad, &["--read-write"]);
    assert!(!ran.ok);
    assert!(ran.out.contains("ERROR [22P02]"), "{}", ran.out);
    assert!(db.read("select 1 / (5 - count(*)) from t_copy.b").ok);
    let ran = copy(load, &path("missing.csv"), &["--read-write"]);
    assert!(!ran.ok);
    assert!(ran.out.contains("cannot read"), "{}", ran.out);

    // No terminal to ask, so nothing is replaced.
    let ran = copy("copy t_copy.a to stdout", &export, &[]);
    assert!(!ran.ok);
    assert!(ran.out.contains("already exists"), "{}", ran.out);
    // A failed export leaves neither a file nor a part of one.
    let failed = path("failed.txt");
    let ran = copy(
        "copy (select 1 / (3 - n) from generate_series(1, 5) n) to stdout",
        &failed,
        &[],
    );
    assert!(!ran.ok);
    assert!(ran.out.contains("division by zero"), "{}", ran.out);

    // The server's own files and programs are out of reach while read-only.
    for sql in [
        "copy t_copy.a to program 'cat > /tmp/zdb_escaped'",
        "copy t_copy.a to '/tmp/zdb_escaped'",
    ] {
        let ran = db.read(sql);
        assert!(!ran.ok);
        assert!(ran.out.contains("only COPY … TO STDOUT"), "{}", ran.out);
    }

    // Stopping the task cancels the export.
    let slow = path("slow.txt");
    let mut child = db
        .command(
            &db.file,
            "copy (select n, pg_sleep(0.05), repeat('x', 100) from generate_series(1, 2000) n) \
             to stdout",
            &["--copy-file", &slow],
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    child.kill().unwrap();
    child.wait().unwrap();
    // The session answers again once the server has stopped.
    let started = Instant::now();
    while !db.read("select 1").ok {
        assert!(started.elapsed() < Duration::from_secs(10), "still busy");
        std::thread::sleep(Duration::from_millis(100));
    }
    let left: Vec<_> = std::fs::read_dir(&db.sandbox.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("slow") || name.starts_with("failed"))
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[test]
fn placeholders_are_filled_in_before_anything_judges_the_statement() {
    let Some(db) = Database::new("t_params") else {
        return;
    };
    db.write("create table t_params.t (id int, name text)");
    db.write("insert into t_params.t values (1, 'Ann'), (2, 'Bo')");

    // Without a terminal the values must be given.
    let select = "select name from t_params.t where id = :id or name = ${who}";
    let ran = db.read(select);
    assert!(!ran.ok);
    assert!(ran.out.contains("needs values for id, who"), "{}", ran.out);
    let run = |sql: &str, flags: &[&str]| db.run_in(&db.file, sql, flags);
    let ran = run(select, &["--param", "id=1", "--param", "who='Bo'"]);
    assert!(
        ran.ok && ran.out.contains("Ann") && ran.out.contains("Bo"),
        "{}",
        ran.out
    );

    // A value cannot add a statement, and a wrong name runs nothing.
    let ran = run(
        "select :x",
        &["--param", "x=1; drop table t_params.t", "--read-write"],
    );
    assert!(!ran.ok && ran.out.contains("may not hold"), "{}", ran.out);
    let ran = run("select :x", &["--param", "y=1"]);
    assert!(!ran.ok && ran.out.contains("no placeholder"), "{}", ran.out);

    // The guard sees the filled statement.
    let ran = run(
        "select ${call}",
        &["--param", "call=set_config('a.b', 'c', false)"],
    );
    assert!(
        !ran.ok && ran.out.contains("blocked in a read-only session"),
        "{}",
        ran.out
    );
    // So does the question about changing every row.
    let ran = run(
        "delete from t_params.t ${filter}",
        &["--read-write", "--param", "filter=returning id"],
    );
    assert!(
        !ran.ok && ran.out.contains("must be confirmed"),
        "{}",
        ran.out
    );
    assert!(db.read("select count(*) from t_params.t").out.contains('2'));

    // As written, the server judges the text.
    let ran = run("select :id", &["--no-params"]);
    assert!(!ran.ok && ran.out.contains("42601"), "{}", ran.out);

    // Values never reach the log.
    run("select :secret", &["--param", "secret='hunter2-value'"]);
    let log = db.sandbox.daemon_log();
    assert!(!log.contains("hunter2-value"), "{log}");
}

#[test]
fn statements_are_remembered_without_secrets_or_values() {
    let Some(db) = Database::new("t_history") else {
        return;
    };
    let history = |flags: &[&str]| {
        let mut args = vec!["history", "--limit", "100"];
        args.extend(flags);
        let output = db.sandbox.command(&args).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let ran = db.run_in(
        &db.file,
        "select :who as greeting",
        &["--param", "who='value-typed-by-a-person'"],
    );
    assert!(ran.ok, "{}", ran.out);
    assert!(!db.read("select nothing_here").ok);
    db.write("create role t_history_role login password 'hunter2-secret'");
    db.write("drop role t_history_role");

    let shown = history(&[]);
    assert!(shown.contains("select :who as greeting"), "{shown}");
    assert!(
        shown.contains("1 row") && shown.contains("failed 42703"),
        "{shown}"
    );
    assert!(
        shown.contains("(not kept: it may hold a secret)"),
        "{shown}"
    );
    for hidden in [
        "value-typed-by-a-person",
        "hunter2-secret",
        "t_history_role login",
    ] {
        assert!(!shown.contains(hidden), "{shown}");
    }
    // Oldest first, so the newest is by the prompt.
    assert!(
        shown.find("greeting") < shown.find("nothing_here"),
        "{shown}"
    );
    let found = history(&["--search", "NOTHING_here"]);
    assert!(
        found.contains("nothing_here") && !found.contains("greeting"),
        "{found}"
    );
    assert!(history(&["--source", "elsewhere"]).contains("No statements"));
    let file = std::fs::read_to_string(db.sandbox.paths().state_dir.join("history.jsonl")).unwrap();
    assert!(
        !file.contains("hunter2") && !file.contains("value-typed"),
        "{file}"
    );

    // The user can turn it off. A project cannot.
    let settings = db.sandbox.root.join("settings.json");
    let on = std::fs::read_to_string(&settings).unwrap();
    std::fs::write(
        &settings,
        on.replace(
            r#""default_source""#,
            r#""history": false, "default_source""#,
        ),
    )
    .unwrap();
    assert!(db.read("select 'unrecorded'").ok);
    std::fs::write(&settings, on).unwrap();
    let zed = db.sandbox.root.join(".zed");
    std::fs::create_dir_all(&zed).unwrap();
    std::fs::write(
        zed.join("settings.json"),
        r#"{"lsp": {"database-tools": {"settings": {"history": false}}}}"#,
    )
    .unwrap();
    let ran = db.read("select 'still recorded'");
    assert!(ran.ok && ran.out.contains("is ignored"), "{}", ran.out);
    let shown = history(&[]);
    assert!(shown.contains("still recorded"), "{shown}");
    assert!(!shown.contains("unrecorded"), "{shown}");
}

#[test]
fn a_plan_is_shown_without_running_the_statement() {
    let Some(db) = Database::new("t_plan") else {
        return;
    };
    db.write("create table t_plan.t (id int)");
    db.write("insert into t_plan.t values (1), (2)");
    let explain = |sql: &str| db.run_in(&db.file, sql, &["--explain"]);
    let ran = explain("delete from t_plan.t where id = :id");
    assert!(!ran.ok && ran.out.contains("needs values"), "{}", ran.out);
    let ran = db.run_in(
        &db.file,
        "delete from t_plan.t where id = :id",
        &["--explain", "--param", "id=1"],
    );
    assert!(ran.ok, "{}\n{}", ran.out, db.sandbox.daemon_log());
    // Drawn as the server drew it, without a table around it.
    assert!(ran.out.contains("\nDelete on t "), "{}", ran.out);
    assert!(ran.out.contains("\n  ->  Seq Scan on t "), "{}", ran.out);
    assert!(
        db.read("select count(*) as kept from t_plan.t")
            .out
            .contains("   2")
    );
    for sql in [
        "explain analyze delete from t_plan.t",
        "analyze delete from t_plan.t",
        "(analyze) delete from t_plan.t",
        "select 1; delete from t_plan.t",
    ] {
        let ran = explain(sql);
        assert!(!ran.ok, "{sql}: {}", ran.out);
    }
    assert!(
        db.read("select count(*) as kept from t_plan.t")
            .out
            .contains("   2")
    );
    let ran = db.run_in(&db.file, "select 1", &["--explain", "--read-write"]);
    assert!(
        !ran.ok && ran.out.contains("cannot be used with"),
        "{}",
        ran.out
    );
}
