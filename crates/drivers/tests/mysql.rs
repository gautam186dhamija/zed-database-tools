//! The MySQL driver against a real server, MySQL or MariaDB. It talks to the
//! driver directly, as if the guard had let everything through. Skipped unless
//! `ZDB_TEST_MYSQL_PORT` is set (see `scripts/test-mysql.sh`).

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use zed_db_drivers::{DriverError, Session, Statement};
use zed_db_proto::{
    AccessMode, ConnectionSpec, Dialect, Outcome, QueryResult, Secret, StatementKind, TlsMode,
    TxState,
};

fn spec() -> Option<ConnectionSpec> {
    let Ok(port) = std::env::var("ZDB_TEST_MYSQL_PORT") else {
        eprintln!("skipped: ZDB_TEST_MYSQL_PORT is not set");
        return None;
    };
    Some(ConnectionSpec {
        driver: Dialect::MySql,
        source: "test".into(),
        host: "127.0.0.1".into(),
        port: port.parse().unwrap(),
        database: Some("zdbtest".into()),
        user: "root".into(),
        password: Some(Secret::new("zdbtest")),
        tls: TlsMode::Disable,
        ca_file: None,
        connect_timeout_secs: 10,
        ssh: None,
        oracle: None,
    })
}

fn kind(sql: &str) -> StatementKind {
    zed_db_sql_assist::classify(sql, Dialect::MySql).kind
}

async fn outcome(session: &mut Session, sql: &str) -> Outcome {
    let statement = Statement {
        sql,
        kind: kind(sql),
        max_rows: 10,
        max_bytes: 1 << 22,
    };
    session.execute(statement).await.unwrap()
}

async fn rows(session: &mut Session, sql: &str) -> QueryResult {
    match outcome(session, sql).await {
        Outcome::Rows(rows) => rows,
        Outcome::Failed(error) => panic!("{sql}: {}", error.message),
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

/// Creates a database for one test.
async fn database(owner: &mut Session, name: &str) {
    for sql in [
        format!("drop database if exists {name}"),
        format!("create database {name}"),
        format!("create table {name}.t (id int primary key)"),
        format!("insert into {name}.t values (1)"),
    ] {
        rows(owner, &sql).await;
    }
}

#[tokio::test]
async fn nothing_can_make_a_read_only_session_write() {
    let Some(spec) = spec() else { return };
    let mut owner = Session::connect(&spec, AccessMode::ReadWrite)
        .await
        .unwrap();
    database(&mut owner, "t_readonly").await;
    // A function that has side effects, and one that tries to lift read-only.
    rows(&mut owner, "set global log_bin_trust_function_creators = 1").await;
    for body in [
        "create function t_readonly.writes() returns int deterministic \
         begin insert into t_readonly.t values (2); return 1; end",
        "create function t_readonly.lifts() returns int deterministic \
         begin set session sql_mode = 'ANSI_QUOTES'; return 1; end",
    ] {
        // Bodies hold `;`, which only a statement the server can prepare may.
        // The test creates them through the client library directly.
        raw(&spec, body).await;
    }

    let mut reader = Session::connect(&spec, AccessMode::ReadOnly).await.unwrap();
    for sql in [
        "insert into t_readonly.t values (3)",
        "update t_readonly.t set id = 4",
        "delete from t_readonly.t",
        "create table t_readonly.other (a int)",
        "drop table t_readonly.t",
        "truncate table t_readonly.t",
        "select t_readonly.writes()",
    ] {
        refused(&mut reader, sql).await;
    }
    // Lifting the safeguard lasts until the next statement at most.
    for lift in [
        "set session transaction read write",
        "select t_readonly.lifts()",
    ] {
        rows(&mut reader, lift).await;
        refused(&mut reader, "insert into t_readonly.t values (5)").await;
        assert!(
            !value(&mut reader, "select @@session.sql_mode")
                .await
                .contains("ANSI_QUOTES")
        );
    }
    // The user's own transaction is read-only too, and cannot be changed.
    rows(&mut reader, "begin").await;
    assert_eq!(reader.transaction(), TxState::Open);
    refused(&mut reader, "insert into t_readonly.t values (6)").await;
    assert_eq!(
        reader.transaction(),
        TxState::Open,
        "an error keeps it open"
    );
    refused(&mut reader, "set transaction read write").await;
    rows(&mut reader, "commit").await;
    assert_eq!(reader.transaction(), TxState::Idle);
    refused(&mut reader, "insert into t_readonly.t values (7)").await;

    assert_eq!(
        value(&mut owner, "select group_concat(id) from t_readonly.t").await,
        "1"
    );
}

/// Runs text the session itself refuses, such as a function body.
async fn raw(spec: &ConnectionSpec, sql: &str) {
    use mysql_async::prelude::Queryable as _;
    let options = mysql_async::OptsBuilder::default()
        .ip_or_hostname(spec.host.clone())
        .tcp_port(spec.port)
        .user(Some("root"))
        .pass(Some("zdbtest"))
        .prefer_socket(false);
    let mut connection = mysql_async::Conn::new(options).await.unwrap();
    connection.query_drop(sql).await.unwrap();
    connection.disconnect().await.unwrap();
}

#[tokio::test]
async fn one_statement_can_never_carry_a_second() {
    let Some(spec) = spec() else { return };
    let mut owner = Session::connect(&spec, AccessMode::ReadWrite)
        .await
        .unwrap();
    database(&mut owner, "t_multi").await;
    // The client library asks the server to accept several statements at once.
    for sql in [
        "select 1; delete from t_multi.t",
        "select 1;delete from t_multi.t;",
        "begin; delete from t_multi.t",
        "use zdbtest; delete from t_multi.t",
        "savepoint a; delete from t_multi.t",
        "select 1 /*! ; delete from t_multi.t */",
        "select :a; delete from t_multi.t",
        "select ':a'; delete from t_multi.t",
    ] {
        refused(&mut owner, sql).await;
        assert_eq!(
            value(&mut owner, "select count(*) from t_multi.t").await,
            "1",
            "{sql}"
        );
    }
    // A `;` that is only text is fine, as is `:name` inside a string.
    assert_eq!(value(&mut owner, "select ';:a'").await, ";:a");
    // Statements the server cannot prepare still work.
    for sql in [
        "start transaction",
        "savepoint a",
        "rollback to savepoint a",
        "release savepoint a",
        "rollback",
        "use t_multi",
    ] {
        rows(&mut owner, sql).await;
    }
    assert_eq!(value(&mut owner, "select count(*) from t").await, "1");
}

#[tokio::test]
async fn values_arrive_as_the_server_writes_them() {
    let Some(spec) = spec() else { return };
    let mut session = Session::connect(&spec, AccessMode::ReadOnly).await.unwrap();
    assert!(session.server().contains(' '), "{}", session.server());
    let result = rows(
        &mut session,
        "select cast(-5 as signed) as i, cast('18446744073709551615' as unsigned) as u, \
         cast('1.50' as decimal(5,2)) as d, 'héllo ☂' as s, null as n, x'00ff' as b, \
         cast('2026-11-29 10:11:12' as datetime) as at, '' as blank",
    )
    .await;
    let names: Vec<_> = result.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["i", "u", "d", "s", "n", "b", "at", "blank"]);
    assert_eq!(result.columns[2].type_name, "decimal");
    assert_eq!(result.columns[6].type_name, "datetime");
    let expected = [
        Some("-5"),
        Some("18446744073709551615"),
        Some("1.50"),
        Some("héllo ☂"),
        None,
        Some("0x00FF"),
        Some("2026-11-29 10:11:12"),
        Some(""),
    ];
    assert_eq!(
        result.rows[0]
            .iter()
            .map(Option::as_deref)
            .collect::<Vec<_>>(),
        expected
    );

    // More rows than are kept are counted, and long values are cut.
    let digits = (0..10)
        .map(|digit| format!("select {digit} as d"))
        .collect::<Vec<_>>()
        .join(" union all ");
    let hundred = format!("select a.d from ({digits}) a, ({digits}) b");
    let result = rows(&mut session, &hundred).await;
    assert_eq!((result.rows.len(), result.total_rows), (10, 100));
    let result = rows(&mut session, "select repeat('x', 2000000)").await;
    assert_eq!(result.cut_values, 1);

    // Warnings reach the user.
    rows(&mut session, "select cast('abc' as unsigned)").await;
    let notices = session.take_notices();
    assert!(
        notices.iter().any(|n| n.starts_with("Warning ")),
        "{notices:?}"
    );
    let error = refused(&mut session, "select * from nowhere").await;
    assert_eq!(error, "1146 (42S02)");
    assert_eq!(value(&mut session, "select 1").await, "1");
}

#[tokio::test]
async fn a_running_statement_can_be_cancelled() {
    let Some(spec) = spec() else { return };
    let mut session = Session::connect(&spec, AccessMode::ReadOnly).await.unwrap();
    let canceller = session.canceller();
    let started = Instant::now();
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        canceller.cancel().await;
    };
    // Interrupted, MySQL's `sleep` returns 1 and MariaDB's fails.
    let (result, ()) = tokio::join!(outcome(&mut session, "select sleep(30)"), cancel);
    match result {
        Outcome::Rows(rows) => assert_eq!(rows.rows[0][0].as_deref(), Some("1")),
        Outcome::Failed(error) => assert_eq!(error.code, "1317 (70100)"),
    }
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(value(&mut session, "select 2").await, "2");
}

#[tokio::test]
async fn tls_and_passwords() {
    let Some(spec) = spec() else { return };
    let Ok(ca) = std::env::var("ZDB_TEST_MYSQL_CA") else {
        panic!("ZDB_TEST_MYSQL_CA is not set");
    };
    let encrypted = async |spec: &ConnectionSpec| {
        let mut session = Session::connect(spec, AccessMode::ReadOnly).await?;
        let result = rows(&mut session, "show session status like 'Ssl_cipher'").await;
        Ok::<_, DriverError>(result.rows[0][1].clone().unwrap_or_default() != "")
    };
    let with = |tls, host: &str, ca_file: Option<&str>| ConnectionSpec {
        tls,
        host: host.into(),
        ca_file: ca_file.map(str::to_owned),
        ..spec.clone()
    };
    let disabled = with(TlsMode::Disable, "127.0.0.1", None);
    assert!(!encrypted(&disabled).await.unwrap());
    let old = Session::connect(&disabled, AccessMode::ReadOnly)
        .await
        .unwrap()
        .server()
        .starts_with("MySQL 5.");
    if old {
        // No key exchange both sides accept. `prefer` carries on and says so.
        let preferred = with(TlsMode::Prefer, "127.0.0.1", None);
        assert!(!encrypted(&preferred).await.unwrap());
        let session = Session::connect(&preferred, AccessMode::ReadOnly)
            .await
            .unwrap();
        assert!(session.server().ends_with("(unencrypted)"));
        // `require` fails and says what to do.
        let error = encrypted(&with(TlsMode::Require, "127.0.0.1", None))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("MySQL 5.7"), "{error}");
    } else {
        for mode in [TlsMode::Prefer, TlsMode::Require] {
            assert!(encrypted(&with(mode, "127.0.0.1", None)).await.unwrap());
        }
        // The certificate is for `localhost`, from a CA only `ca_file` names.
        let verified = with(TlsMode::VerifyFull, "localhost", Some(&ca));
        assert!(encrypted(&verified).await.unwrap());
        let unknown_authority = with(TlsMode::VerifyFull, "localhost", None);
        assert!(encrypted(&unknown_authority).await.is_err());
        let other_name = with(TlsMode::VerifyFull, "127.0.0.1", Some(&ca));
        assert!(encrypted(&other_name).await.is_err(), "the name must match");
    }

    let wrong = ConnectionSpec {
        password: Some(Secret::new("wrong")),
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
}

#[tokio::test]
async fn the_server_cannot_ask_for_a_local_file() {
    let Some(spec) = spec() else { return };
    let mut owner = Session::connect(&spec, AccessMode::ReadWrite)
        .await
        .unwrap();
    database(&mut owner, "t_infile").await;
    rows(&mut owner, "set global local_infile = 1").await;
    let statement = Statement {
        sql: "load data local infile '/etc/hostname' into table t_infile.t",
        kind: StatementKind::Other,
        max_rows: 10,
        max_bytes: 1024,
    };
    // Either a rejected statement or a dropped session: never the file's text.
    let sent = matches!(owner.execute(statement).await, Ok(Outcome::Rows(_)));
    assert!(!sent, "the client sent a local file");
}

#[tokio::test]
async fn a_forwarded_port_keeps_the_servers_name_for_tls() {
    let Some(spec) = spec() else { return };
    let Ok(ca) = std::env::var("ZDB_TEST_MYSQL_CA") else {
        panic!("ZDB_TEST_MYSQL_CA is not set");
    };
    let forwarded = Some(spec.port);
    // `port` is the far end's, so only the forwarded port can work.
    let behind = |host: &str, tls| ConnectionSpec {
        host: host.into(),
        port: 1,
        tls,
        ca_file: Some(ca.clone()),
        ..spec.clone()
    };
    let connect = async |spec: ConnectionSpec| {
        Session::connect_through(&spec, forwarded, AccessMode::ReadOnly).await
    };
    let plain = behind("db.invalid", TlsMode::Disable);
    let mut session = connect(plain).await.unwrap();
    assert_eq!(value(&mut session, "select 1").await, "1");
    if session.server().starts_with("MySQL 5.") {
        return;
    }
    // The certificate names `localhost`: that is checked, not 127.0.0.1.
    assert!(
        connect(behind("localhost", TlsMode::VerifyFull))
            .await
            .is_ok()
    );
    assert!(
        connect(behind("db.invalid", TlsMode::VerifyFull))
            .await
            .is_err()
    );
}

/// The server's socket is inside its container, so a local socket that passes
/// everything on to its TCP port stands in for it.
#[cfg(unix)]
#[tokio::test]
async fn a_unix_socket_connects_and_cancels() {
    let Some(spec) = spec() else { return };
    let directory = std::env::temp_dir().join(format!("zdb-mysock-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("mysql.sock");
    // Left over from an earlier run with the same process ID.
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let port = spec.port;
    tokio::spawn(async move {
        while let Ok((mut local, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut server = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                // Ends when either side closes.
                let _ = tokio::io::copy_bidirectional(&mut local, &mut server).await;
            });
        }
    });
    let socket = ConnectionSpec {
        host: path.to_str().unwrap().into(),
        port: 1,
        ..spec
    };
    let mut session = Session::connect(&socket, AccessMode::ReadOnly)
        .await
        .unwrap();
    assert_eq!(value(&mut session, "select 1").await, "1");
    let canceller = session.canceller();
    let started = Instant::now();
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        canceller.cancel().await;
    };
    let _ = tokio::join!(outcome(&mut session, "select sleep(30)"), cancel);
    assert!(started.elapsed() < Duration::from_secs(10));
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&directory).unwrap();
}
