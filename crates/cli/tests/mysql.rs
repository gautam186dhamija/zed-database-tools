//! `zed-db run` on MySQL files, through the daemon. Skipped unless
//! `ZDB_TEST_MYSQL_PORT` is set (see `scripts/test-mysql.sh`).

#![allow(clippy::unwrap_used)]

mod common;

use common::{Sandbox, text};
use serde_json::json;
use zed_db_client_core::{Client, settings::Settings};
use zed_db_proto::{
    Catalog, CatalogKey, CatalogReply, ClientKind, ObjectKind, RelationKind, Request, Response,
    TablePartKind,
};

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
        "kept\n────\n   2\n",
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
    assert_has(&ran, "kept\n────\n   0\n");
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

/// The catalog the daemon holds for the source `my`.
fn catalog(sandbox: &Sandbox) -> Catalog {
    let settings = Settings::load(Some(&sandbox.root.join("settings.json")), None).unwrap();
    let (source, _) = &settings.sources["my"];
    let key = CatalogKey::from(&source.connection("my", None));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut daemon = Client::connect(&sandbox.paths(), ClientKind::Cli)
                .await
                .unwrap()
                .unwrap();
            let request = Request::Catalog {
                key,
                known_revision: None,
            };
            match daemon.request(request).await.unwrap() {
                Response::Catalog(CatalogReply::Snapshot(snapshot)) => snapshot.catalog,
                other => panic!("no catalog: {other:?}"),
            }
        })
}

fn load_schema(sandbox: &Sandbox) {
    let output = sandbox
        .command(&["schema", "--source", "my"])
        .env("MYSQL_TEST_PASSWORD", "zdbtest")
        .output()
        .unwrap();
    assert!(
        text(&output.stdout).contains("tables and views"),
        "{}{}\n{}",
        text(&output.stdout),
        text(&output.stderr),
        sandbox.daemon_log()
    );
}

#[test]
fn the_schema_is_read_and_completes_in_the_editor() {
    let s = "t_cli_schema";
    let Some(sandbox) = sandbox(s) else { return };
    for sql in [
        // Lets a user without special rights create functions.
        "set global log_bin_trust_function_creators = 1".to_owned(),
        format!(
            "create table {s}.authors (id int primary key, full_name varchar(80) not null comment 'as printed')"
        ),
        format!(
            "create table {s}.Books (id int, part int, author_id int, price decimal(8,2), \
             primary key (id, part), unique key one_price (price), \
             constraint written_by foreign key (author_id) references {s}.authors (id), \
             constraint positive check (price > 0)) comment = 'on the shelf'"
        ),
        format!("create view {s}.cheap as select id from {s}.Books where price < 5"),
        format!(
            "create trigger {s}.touched before insert on {s}.Books for each row set new.part = 1"
        ),
        format!("create function {s}.twice(n int) returns int deterministic return n * 2"),
        format!("create procedure {s}.tidy(in older int, out done int) set done = older"),
        format!("create event {s}.nightly on schedule every 1 day disable do set @a = 1"),
    ] {
        let ran = run(&sandbox, &sql, WRITE);
        assert!(ran.ok, "{sql}: {}", ran.out);
    }
    load_schema(&sandbox);
    let catalog = catalog(&sandbox);

    assert_eq!(catalog.search_path, ["zdbtest"]);
    assert!(catalog.schemas.iter().any(|name| name == s));
    assert!(!catalog.schemas.iter().any(|name| name == "mysql"));
    let relation = |name: &str| {
        catalog
            .relations
            .iter()
            .find(|r| r.schema == s && r.name == name)
            .unwrap_or_else(|| panic!("{name} is missing"))
    };
    let books = relation("Books");
    assert_eq!(books.kind, RelationKind::Table);
    assert_eq!(books.comment.as_deref(), Some("on the shelf"));
    let columns: Vec<_> = books
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.primary_key, c.nullable))
        .collect();
    assert_eq!(
        columns,
        [
            ("id", true, false),
            ("part", true, false),
            // A unique column is not the primary key.
            ("author_id", false, true),
            ("price", false, true),
        ]
    );
    assert_eq!(books.columns[3].type_name, "decimal(8,2)");
    let author = &relation("authors").columns[1];
    assert_eq!(author.comment.as_deref(), Some("as printed"));
    assert_eq!(relation("cheap").kind, RelationKind::View);
    assert_eq!(relation("cheap").comment, None);

    let key = &books.foreign_keys[0];
    assert_eq!(
        (key.target_schema.as_str(), key.target_table.as_str()),
        (s, "authors")
    );
    assert_eq!(
        (&key.columns[..], &key.target_columns[..]),
        (&["author_id".to_owned()][..], &["id".to_owned()][..])
    );

    let part = |kind, name: &str| {
        books
            .parts
            .iter()
            .find(|p| p.kind == kind && p.name == name)
            .unwrap_or_else(|| panic!("{name} is missing in {:?}", books.parts))
            .definition
            .clone()
    };
    use TablePartKind::{Constraint, Index, Trigger};
    assert_eq!(part(Constraint, "PRIMARY"), "PRIMARY KEY (id, part)");
    assert_eq!(part(Constraint, "one_price"), "UNIQUE (price)");
    assert_eq!(
        part(Constraint, "written_by"),
        format!("FOREIGN KEY (author_id) REFERENCES {s}.authors (id)")
    );
    assert!(part(Index, "one_price").starts_with("UNIQUE INDEX (price)"));
    assert!(part(Trigger, "touched").starts_with("BEFORE INSERT: set new.part = 1"));
    // MySQL 5.7 accepts checks and forgets them.
    let ran = run(&sandbox, "select version()", &[]);
    if !ran.out.contains("MySQL 5.") {
        assert!(part(Constraint, "positive").starts_with("CHECK ("));
    }

    let function = catalog
        .functions
        .iter()
        .find(|f| f.schema == s && f.name == "twice")
        .unwrap();
    assert!(
        function.arguments.starts_with("n int"),
        "{}",
        function.arguments
    );
    assert!(function.returns.starts_with("int"), "{}", function.returns);
    let object = |kind, name: &str| {
        catalog
            .objects
            .iter()
            .find(|o| o.schema == s && o.kind == kind && o.name == name)
            .unwrap_or_else(|| panic!("{name} is missing"))
            .detail
            .clone()
    };
    let tidy = object(ObjectKind::Procedure, "tidy");
    assert!(
        tidy.starts_with("(older int") && tidy.contains("OUT done int"),
        "{tidy}"
    );
    assert_eq!(
        object(ObjectKind::Event, "nightly"),
        "every 1 day, disabled"
    );

    complete_in_the_editor(&sandbox, s);
}

fn complete_in_the_editor(sandbox: &Sandbox, s: &str) {
    let mut editor = common::LanguageClient::start(sandbox);
    editor.request("initialize", json!({"capabilities": {}}));
    editor.notify("initialized", json!({}));
    let file = sandbox.sql_file("");
    let uri = format!("file://{}", file.display().to_string().replace(' ', "%20"));
    let line = format!("select b.pri from {s}.books b join ");
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "mysql", "version": 1,
            "text": format!("-- zed-db: source=my\n{line}")}}),
    );
    let mut complete = |character: usize| {
        let reply = editor.request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri}, "position": {"line": 1, "character": character}}),
        );
        reply["items"].as_array().unwrap().clone()
    };
    let columns = complete("select b.pri".len());
    assert_eq!(columns[0]["label"], "price", "{columns:?}");
    let joins = complete(line.len());
    assert_eq!(
        joins[0]["textEdit"]["newText"],
        format!("{s}.authors a ON a.id = b.author_id"),
        "{joins:?}"
    );
}

#[test]
fn a_plan_is_shown_without_running_the_statement() {
    let Some(sandbox) = sandbox("t_cli_plan") else {
        return;
    };
    for sql in [
        "create table t_cli_plan.t (id int primary key, n int)",
        "insert into t_cli_plan.t values (1, 1), (2, 2)",
    ] {
        assert!(run(&sandbox, sql, WRITE).ok, "{sql}");
    }
    // MySQL draws a tree; MariaDB and 5.7 answer with a table.
    let ran = run(
        &sandbox,
        "select * from t_cli_plan.t where id = 1",
        &["--explain"],
    );
    assert!(ran.ok, "{}", ran.out);
    assert_has(&ran, "read-only");
    assert_has(&ran, "EXPLAIN ");
    // MySQL will not even plan a change in a read-only transaction; MariaDB
    // may. Either way nothing changes.
    for sql in [
        "update t_cli_plan.t set n = 0 where n > 0",
        "delete from t_cli_plan.t where id = 1",
    ] {
        let ran = run(&sandbox, sql, &["--explain"]);
        assert!(
            ran.ok || ran.out.contains("READ ONLY"),
            "{sql}: {}",
            ran.out
        );
    }
    let ran = run(
        &sandbox,
        "select sum(n) as untouched, count(*) as kept from t_cli_plan.t",
        &[],
    );
    assert_has(&ran, "        3 │    2");
    // A statement with a mistake reports it.
    let ran = run(&sandbox, "select nme from t_cli_plan.t", &["--explain"]);
    assert!(!ran.ok);
    assert_has(&ran, "Unknown column 'nme'");
}
