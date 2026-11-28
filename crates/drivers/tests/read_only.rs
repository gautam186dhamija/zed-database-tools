//! The server-side half of read-only mode on its own, as if the guard had let
//! everything through. Skipped unless `ZDB_TEST_PG_PORT` is set.

#![allow(clippy::unwrap_used)]

use zed_db_drivers::{Session, Statement};
use zed_db_proto::{AccessMode, ConnectionSpec, Outcome, Secret, StatementKind, TlsMode};

async fn connect(port: u16, mode: AccessMode) -> Session {
    let spec = ConnectionSpec {
        driver: zed_db_proto::Dialect::Postgres,
        source: "test".into(),
        host: "127.0.0.1".into(),
        port,
        database: Some("zdbtest".into()),
        user: "postgres".into(),
        password: Some(Secret::new("zdbtest")),
        tls: TlsMode::Disable,
        ca_file: None,
        connect_timeout_secs: 10,
        ssh: None,
        oracle: None,
    };
    Session::connect(&spec, mode).await.unwrap()
}

/// Returns the server's error message, if the statement failed.
async fn run(session: &mut Session, sql: &str, kind: StatementKind) -> Option<String> {
    let statement = Statement {
        sql,
        kind,
        max_rows: 10,
        max_bytes: 1024,
    };
    match session.execute(statement).await.unwrap() {
        Outcome::Rows(_) => None,
        Outcome::Failed(error) => Some(error.message),
    }
}

#[tokio::test]
async fn nothing_can_make_a_read_only_session_write() {
    let Ok(port) = std::env::var("ZDB_TEST_PG_PORT") else {
        eprintln!("skipped: ZDB_TEST_PG_PORT is not set");
        return;
    };
    let port = port.parse().unwrap();
    let mut owner = connect(port, AccessMode::ReadWrite).await;
    for sql in [
        "drop schema if exists t_driver cascade",
        "create schema t_driver",
        "create table t_driver.t (id int)",
        "insert into t_driver.t values (1)",
        "create procedure t_driver.escape() language plpgsql as \
         $$ begin commit; set transaction read write; delete from t_driver.t; end $$",
    ] {
        assert_eq!(
            run(&mut owner, sql, StatementKind::Other).await,
            None,
            "{sql}"
        );
    }

    let mut reader = connect(port, AccessMode::ReadOnly).await;
    // A procedural block that could commit would escape the transaction and
    // write outside it.
    let escapes = [
        ("set transaction read write", "before any query"),
        (
            "do $$ begin set transaction read write; delete from t_driver.t; end $$",
            "before any query",
        ),
        (
            "do $$ begin perform set_config('transaction_read_only', 'off', true); delete from t_driver.t; end $$",
            "before any query",
        ),
        (
            "do $$ begin commit; set transaction read write; delete from t_driver.t; end $$",
            "invalid transaction termination",
        ),
        ("call t_driver.escape()", "invalid transaction termination"),
    ];
    for (sql, expected) in escapes {
        let error = run(&mut reader, sql, StatementKind::Other).await;
        assert!(
            error.as_deref().is_some_and(|e| e.contains(expected)),
            "{sql}: {error:?}"
        );
    }
    // The same inside the user's own transaction.
    for (sql, expected) in escapes {
        assert_eq!(run(&mut reader, "begin", StatementKind::Begin).await, None);
        let error = run(&mut reader, sql, StatementKind::Other).await;
        assert!(
            error.as_deref().is_some_and(|e| e.contains(expected)),
            "in a transaction, {sql}: {error:?}"
        );
        assert_eq!(
            run(&mut reader, "rollback", StatementKind::EndTransaction).await,
            None
        );
    }
    // Switching the session default off changes nothing.
    run(
        &mut reader,
        "set default_transaction_read_only = off",
        StatementKind::SessionSetting,
    )
    .await;
    let error = run(&mut reader, "delete from t_driver.t", StatementKind::Other).await;
    assert!(error.is_some_and(|e| e.contains("read-only transaction")));

    let count = owner
        .execute(Statement {
            sql: "select count(*) from t_driver.t",
            kind: StatementKind::Other,
            max_rows: 1,
            max_bytes: 1024,
        })
        .await
        .unwrap();
    let Outcome::Rows(rows) = count else {
        panic!("{count:?}");
    };
    assert_eq!(rows.rows, [[Some("1".to_owned())]]);
}
