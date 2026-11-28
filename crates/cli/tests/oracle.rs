//! `zed-db run` on Oracle files, through the daemon. Skipped unless
//! `ZDB_TEST_ORACLE_PORT` is set (see `scripts/test-oracle.sh`).
//!
//! The daemon finds Instant Client itself: nothing here sets `LD_LIBRARY_PATH`
//! for it.

#![allow(clippy::unwrap_used)]

mod common;

use common::{LanguageClient, Sandbox, text};
use serde_json::json;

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

#[test]
fn the_schema_loads_and_completes_in_the_editor() {
    let Some(sandbox) = sandbox() else { return };
    for sql in [
        "drop table lsp_books purge",
        "drop table lsp_authors purge",
        "drop table \"Lsp Notes\" purge",
    ] {
        run(&sandbox, sql, WRITE);
    }
    for sql in [
        "create table lsp_authors (id number primary key, name varchar2(40))",
        "create table lsp_books (id number primary key, price number(8,2), \
         author_id number references lsp_authors (id))",
        "create table \"Lsp Notes\" (\"Body\" varchar2(40))",
    ] {
        let ran = run(&sandbox, sql, WRITE);
        assert!(ran.ok, "{sql}: {}", ran.out);
    }
    let output = sandbox
        .command(&["schema", "--source", "ora"])
        .env("ORACLE_TEST_PASSWORD", "zdbtest")
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(
        text(&output.stdout).contains("tables and views"),
        "{}{}\n{}",
        text(&output.stdout),
        text(&output.stderr),
        sandbox.daemon_log()
    );

    let mut editor = LanguageClient::start(&sandbox);
    editor.request("initialize", json!({"capabilities": {}}));
    editor.notify("initialized", json!({}));
    let file = sandbox.sql_file("");
    let uri = format!("file://{}", file.display().to_string().replace(' ', "%20"));
    // Written in lower case, as people do.
    let lines = [
        "select b.pri from lsp_books b join ",
        "select * from lsp_books b join lsp_authors a on ",
        "select * from lspn",
        "select bo from \"Lsp Notes\"",
    ];
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "oracle sql", "version": 1,
            "text": format!("-- zed-db: source=ora\n{}", lines.join(";\n"))}}),
    );
    let mut first = |line: usize, character: usize| {
        let reply = editor.request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri},
                "position": {"line": line + 1, "character": character}}),
        );
        let items = reply["items"].as_array().unwrap();
        items
            .first()
            .map(|item| item["textEdit"]["newText"].as_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    assert_eq!(first(0, "select b.pri".len()), "PRICE");
    assert_eq!(
        first(0, lines[0].len()),
        "LSP_AUTHORS la ON la.ID = b.AUTHOR_ID"
    );
    assert_eq!(first(1, lines[1].len()), "a.ID = b.AUTHOR_ID");
    assert_eq!(first(2, lines[2].len()), "\"Lsp Notes\"");
    assert_eq!(first(3, "select bo".len()), "\"Body\"");

    // What completion writes must run.
    let joined = run(
        &sandbox,
        "select b.PRICE from lsp_books b join LSP_AUTHORS la ON la.ID = b.AUTHOR_ID",
        &[],
    );
    assert!(joined.ok, "{}", joined.out);
    for sql in [
        "drop table lsp_books purge",
        "drop table lsp_authors purge",
        "drop table \"Lsp Notes\" purge",
    ] {
        run(&sandbox, sql, WRITE);
    }
}
