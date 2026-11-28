//! The Oracle driver against a real server. It talks to the driver directly, as
//! if the guard had let everything through. Skipped unless
//! `ZDB_TEST_ORACLE_PORT` is set (see `scripts/test-oracle.sh`); Oracle Instant
//! Client must be loadable.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use zed_db_drivers::{DriverError, Session, Statement};
use zed_db_proto::{
    AccessMode, ConnectionSpec, Dialect, OracleSpec, Outcome, QueryResult, Secret, TlsMode, TxState,
};

fn spec() -> Option<ConnectionSpec> {
    let Ok(port) = std::env::var("ZDB_TEST_ORACLE_PORT") else {
        eprintln!("skipped: ZDB_TEST_ORACLE_PORT is not set");
        return None;
    };
    Some(ConnectionSpec {
        driver: Dialect::Oracle,
        source: "test".into(),
        host: "127.0.0.1".into(),
        port: port.parse().unwrap(),
        database: Some("FREEPDB1".into()),
        user: "zdb".into(),
        password: Some(Secret::new("zdbtest")),
        tls: TlsMode::Disable,
        ca_file: None,
        connect_timeout_secs: 30,
        ssh: None,
        oracle: None,
    })
}

async fn connect(mode: AccessMode) -> Option<Session> {
    Some(Session::connect(&spec()?, mode).await.unwrap())
}

async fn outcome(session: &mut Session, sql: &str) -> Outcome {
    let statement = Statement {
        sql,
        kind: zed_db_sql_assist::classify(sql, Dialect::Oracle).kind,
        max_rows: 10,
        max_bytes: 1 << 22,
    };
    session.execute(statement).await.unwrap()
}

async fn rows(session: &mut Session, sql: &str) -> QueryResult {
    match outcome(session, sql).await {
        Outcome::Rows(rows) => rows,
        Outcome::Failed(error) => panic!("{sql}: {} {}", error.code, error.message),
    }
}

/// The server's error code, which must be there.
async fn refused(session: &mut Session, sql: &str) -> String {
    match outcome(session, sql).await {
        Outcome::Rows(_) => panic!("the server allowed: {sql}"),
        Outcome::Failed(error) => error.code,
    }
}

async fn value(session: &mut Session, sql: &str) -> String {
    rows(session, sql).await.rows[0][0].clone().unwrap()
}

/// Drops what an earlier run left, ignoring what is not there.
async fn recreate(session: &mut Session, drops: &[&str], creates: &[&str]) {
    for sql in drops {
        outcome(session, sql).await;
    }
    for sql in creates {
        rows(session, sql).await;
    }
}

#[tokio::test]
async fn a_read_only_session_refuses_writes_even_past_the_guard() {
    let Some(mut owner) = connect(AccessMode::ReadWrite).await else {
        return;
    };
    recreate(
        &mut owner,
        &[
            "drop function ro_writes",
            "drop function ro_autonomous",
            "drop function ro_lifts",
            "drop table ro_t purge",
            "drop table ro_escaped purge",
            "drop sequence ro_s",
        ],
        &[
            "create table ro_t (id number)",
            "insert into ro_t values (1)",
            "create function ro_writes return number is begin \
             insert into ro_t values (2); return 1; end;",
            "create function ro_autonomous return number is pragma autonomous_transaction; \
             begin insert into ro_t values (3); commit; return 1; end;",
            "create function ro_lifts return number is begin \
             execute immediate 'alter session set read_only = false'; return 1; end;",
        ],
    )
    .await;

    let mut reader = connect(AccessMode::ReadOnly).await.unwrap();
    let strong = !reader.server().contains("relies on the guard");
    for sql in [
        "insert into ro_t values (4)",
        "update ro_t set id = 5",
        "delete from ro_t",
        "select * from ro_t for update",
        "select ro_writes from dual",
        "begin insert into ro_t values (6); end;",
    ] {
        refused(&mut reader, sql).await;
    }
    if strong {
        // What a read-only transaction alone lets through.
        for sql in [
            "select ro_autonomous from dual",
            "create table ro_escaped (a int)",
            "drop table ro_t",
            "lock table ro_t in exclusive mode",
            "begin commit; insert into ro_t values (7); commit; end;",
        ] {
            assert_eq!(refused(&mut reader, sql).await, "ORA-28193", "{sql}");
        }
        // While the transaction is open, the setting cannot be lifted from it.
        refused(&mut reader, "select ro_lifts from dual").await;
        // A block that lifts it gains nothing past its own statement.
        outcome(
            &mut reader,
            "begin execute immediate 'alter session set read_only = false'; end;",
        )
        .await;
        refused(&mut reader, "create table ro_escaped (a int)").await;
    }

    // The user's own transaction is read-only, whatever it asks to be.
    rows(&mut reader, "set transaction isolation level serializable").await;
    assert_eq!(reader.transaction(), TxState::Open);
    assert!(reader.take_notices()[0].contains("read-only"));
    refused(&mut reader, "insert into ro_t values (8)").await;
    assert_eq!(reader.transaction(), TxState::Open);
    rows(&mut reader, "commit").await;
    assert_eq!(reader.transaction(), TxState::Idle);
    refused(&mut reader, "insert into ro_t values (9)").await;
    rows(&mut reader, "rollback").await;
    // Reading still works, and so do harmless settings.
    rows(&mut reader, "alter session set nls_date_format = 'YYYY'").await;
    assert_eq!(value(&mut reader, "select count(*) from ro_t").await, "1");
    assert_eq!(value(&mut owner, "select count(*) from ro_t").await, "1");
}

#[tokio::test]
async fn writes_commit_unless_a_transaction_is_open() {
    let Some(mut session) = connect(AccessMode::ReadWrite).await else {
        return;
    };
    let mut other = connect(AccessMode::ReadOnly).await.unwrap();
    recreate(
        &mut session,
        &["drop table tx_t purge"],
        &["create table tx_t (id number primary key)"],
    )
    .await;
    let count = "select count(*) from tx_t";
    let inserted = rows(&mut session, "insert into tx_t values (1)").await;
    assert_eq!(inserted.affected, Some(1));
    assert_eq!(value(&mut other, count).await, "1", "committed at once");

    rows(&mut session, "set transaction read write").await;
    rows(&mut session, "insert into tx_t values (2)").await;
    // A failed statement leaves the transaction and its work in place.
    assert_eq!(
        refused(&mut session, "insert into tx_t values (2)").await,
        "ORA-00001"
    );
    assert_eq!(session.transaction(), TxState::Open);
    assert_eq!(value(&mut other, count).await, "1", "not yet visible");
    rows(&mut session, "rollback").await;
    assert_eq!(value(&mut session, count).await, "1");

    rows(&mut session, "savepoint here").await;
    rows(&mut session, "insert into tx_t values (3)").await;
    rows(&mut session, "savepoint there").await;
    rows(&mut session, "insert into tx_t values (4)").await;
    rows(&mut session, "rollback to savepoint there").await;
    assert_eq!(session.transaction(), TxState::Open);
    rows(&mut session, "commit").await;
    assert_eq!(value(&mut other, count).await, "2");

    rows(&mut session, "set transaction read write").await;
    rows(&mut session, "create table tx_extra (a int)").await;
    assert_eq!(session.transaction(), TxState::Idle);
    assert!(session.take_notices()[0].contains("schema changes commit"));
    rows(&mut session, "drop table tx_extra purge").await;
}

#[tokio::test]
async fn values_output_and_errors() {
    let Some(mut session) = connect(AccessMode::ReadOnly).await else {
        return;
    };
    assert!(session.server().starts_with("Oracle "));
    let result = rows(
        &mut session,
        "select 42 as n, 1.5 as d, 123456789012345678901234567890 as big, N'héllo ☂' as s, \
         cast(null as varchar2(1)) as nothing, hextoraw('00ff') as r, to_clob('long text') as c, \
         to_date('2026-11-29 10:11:12', 'YYYY-MM-DD HH24:MI:SS') as at from dual",
    )
    .await;
    let names: Vec<_> = result.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["N", "D", "BIG", "S", "NOTHING", "R", "C", "AT"]);
    let types: Vec<_> = result
        .columns
        .iter()
        .map(|c| c.type_name.as_str())
        .collect();
    assert_eq!(types[0], "number");
    assert_eq!(types[7], "date");
    assert_eq!(
        result.rows[0]
            .iter()
            .map(Option::as_deref)
            .collect::<Vec<_>>(),
        [
            Some("42"),
            Some("1.5"),
            Some("123456789012345678901234567890"),
            Some("héllo ☂"),
            None,
            Some("00FF"),
            Some("long text"),
            Some("2026-11-29 10:11:12"),
        ]
    );
    let many = rows(
        &mut session,
        "select level from dual connect by level <= 1000",
    )
    .await;
    assert_eq!((many.rows.len(), many.total_rows), (10, 1000));
    // The server refuses a second command in one statement.
    refused(&mut session, "select 1 from dual; select 2 from dual").await;
    match outcome(&mut session, "select * from nowhere").await {
        Outcome::Failed(error) => {
            assert_eq!(error.code, "ORA-00942");
            assert_eq!(error.position, Some(15), "{}", error.message);
        }
        Outcome::Rows(_) => panic!("there is no such table"),
    }

    let mut writer = connect(AccessMode::ReadWrite).await.unwrap();
    rows(
        &mut writer,
        "begin dbms_output.put_line('first'); dbms_output.put_line('sécond'); end;",
    )
    .await;
    assert_eq!(writer.take_notices(), ["first", "sécond"]);
    outcome(&mut writer, "drop function broken_function").await;
    rows(
        &mut writer,
        "create function broken_function return number is begin return missing; end;",
    )
    .await;
    assert!(writer.take_notices()[0].contains("compilation errors"));
    rows(&mut writer, "drop function broken_function").await;
}

#[tokio::test]
async fn a_running_statement_can_be_cancelled() {
    let Some(mut session) = connect(AccessMode::ReadWrite).await else {
        return;
    };
    let canceller = session.canceller();
    let started = Instant::now();
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        canceller.cancel().await;
    };
    let (result, ()) = tokio::join!(
        outcome(&mut session, "begin dbms_session.sleep(30); end;"),
        cancel
    );
    assert!(
        matches!(&result, Outcome::Failed(error) if error.code == "ORA-01013"),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(value(&mut session, "select 2 from dual").await, "2");
}

#[tokio::test]
async fn passwords_sids_and_forwarded_ports() {
    let Some(spec) = spec() else { return };
    let wrong = ConnectionSpec {
        password: Some(Secret::new("nope")),
        ..spec.clone()
    };
    assert!(matches!(
        Session::connect(&wrong, AccessMode::ReadOnly).await,
        Err(DriverError::PasswordRejected(_))
    ));
    let none = ConnectionSpec {
        password: None,
        ..spec.clone()
    };
    assert!(matches!(
        Session::connect(&none, AccessMode::ReadOnly).await,
        Err(DriverError::PasswordRequired)
    ));
    // The container database is reached by its SID.
    let by_sid = ConnectionSpec {
        database: None,
        user: "system".into(),
        password: Some(Secret::new("Zdbtest_1")),
        oracle: Some(OracleSpec {
            sid: Some("FREE".into()),
            ..OracleSpec::default()
        }),
        ..spec.clone()
    };
    let mut session = Session::connect(&by_sid, AccessMode::ReadOnly)
        .await
        .unwrap();
    assert_eq!(value(&mut session, "select 1 from dual").await, "1");
    // `port` is the far end's, so only the forwarded port can work.
    let behind = ConnectionSpec {
        host: "db.invalid".into(),
        port: 1,
        ..spec.clone()
    };
    let mut session = Session::connect_through(&behind, Some(spec.port), AccessMode::ReadOnly)
        .await
        .unwrap();
    assert_eq!(value(&mut session, "select 1 from dual").await, "1");
}
