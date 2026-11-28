//! `zed-db run` on Oracle files, through the daemon. Skipped unless
//! `ZDB_TEST_ORACLE_PORT` is set (see `scripts/test-oracle.sh`).
//!
//! The daemon finds Instant Client itself: nothing here sets `LD_LIBRARY_PATH`
//! for it.

#![allow(clippy::unwrap_used)]

mod common;

use common::{Sandbox, text};

struct Ran {
    ok: bool,
    out: String,
}

fn sandbox() -> Option<Sandbox> {
    let Ok(port) = std::env::var("ZDB_TEST_ORACLE_PORT") else {
        eprintln!("skipped: ZDB_TEST_ORACLE_PORT is not set");
        return None;
    };
    let sandbox = Sandbox::new();
    sandbox.settings(&format!(
        r#"{{"default_source": "ora", "max_rows": 5, "data_sources": {{
            "ora": {{"driver": "oracle", "host": "127.0.0.1", "port": {port},
                "database": "FREEPDB1", "user": "zdb", "tls": "disable",
                "password": {{"env": "ORACLE_TEST_PASSWORD"}}}}}}}}"#
    ));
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
        .env("ZED_LANGUAGE", "Oracle SQL")
        .env("ZED_SELECTED_TEXT", sql)
        .env("ORACLE_TEST_PASSWORD", "zdbtest")
        .env_remove("LD_LIBRARY_PATH")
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
fn statements_blocks_and_read_only_work_through_the_daemon() {
    let Some(sandbox) = sandbox() else { return };
    let ran = run(
        &sandbox,
        "select 42 as n, 'héllo' as greeting from dual",
        &[],
    );
    assert!(ran.ok, "{}\n{}", ran.out, sandbox.daemon_log());
    for expected in ["ora · Oracle ", "read-only", "42", "héllo", "1 row · "] {
        assert_has(&ran, expected);
    }
    // The whole selection of a block, with the `/` that SQL*Plus needs.
    let block = run(
        &sandbox,
        "begin\n  dbms_output.put_line('printed by the block');\nend;\n/\n",
        WRITE,
    );
    assert!(block.ok, "{}", block.out);
    assert_has(&block, "printed by the block");

    run(&sandbox, "drop table cli_t purge", WRITE);
    assert!(run(&sandbox, "create table cli_t (id number)", WRITE).ok);
    let wrote = run(&sandbox, "insert into cli_t values (1)", WRITE);
    assert_has(&wrote, "Done: 1 row");

    for (sql, why) in [
        ("delete from cli_t", "DELETE is not allowed"),
        ("begin null; end;", "PL/SQL blocks are not allowed"),
        (
            "select utl_http.request('http://x') from dual",
            "utl_http.request",
        ),
        (
            "alter session set read_only = false",
            "only harmless session parameters",
        ),
    ] {
        let refused = run(&sandbox, sql, &[]);
        assert!(!refused.ok, "{sql}");
        assert_has(&refused, "blocked in a read-only session");
        assert_has(&refused, why);
    }
    assert_has(
        &run(&sandbox, "select count(*) as kept from cli_t", &[]),
        "KEPT\n────\n   1\n",
    );
    let failed = run(&sandbox, "select nme from cli_t", &[]);
    assert!(!failed.ok);
    assert_has(&failed, "ERROR [ORA-00904]");
    run(&sandbox, "drop table cli_t purge", WRITE);
}
