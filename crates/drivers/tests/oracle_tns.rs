//! TNS aliases and SYSDBA. Its own file, so its own process: Oracle reads one
//! configuration folder per process.

#![allow(clippy::unwrap_used)]

use zed_db_drivers::{DriverError, Session, Statement};
use zed_db_proto::{
    AccessMode, ConnectionSpec, Dialect, OracleRole, OracleSpec, Outcome, Secret, StatementKind,
    TlsMode,
};

async fn run(session: &mut Session, sql: &str) -> Outcome {
    let statement = Statement {
        sql,
        kind: StatementKind::Other,
        max_rows: 10,
        max_bytes: 1 << 20,
    };
    session.execute(statement).await.unwrap()
}

#[tokio::test]
async fn a_tns_alias_and_sysdba() {
    let Ok(port) = std::env::var("ZDB_TEST_ORACLE_PORT") else {
        eprintln!("skipped: ZDB_TEST_ORACLE_PORT is not set");
        return;
    };
    let directory = std::env::temp_dir().join(format!("zdb-tns-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("tnsnames.ora"),
        format!(
            "ZDB_ALIAS = (DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=127.0.0.1)(PORT={port}))\
             (CONNECT_DATA=(SERVICE_NAME=FREEPDB1)))\n"
        ),
    )
    .unwrap();
    // Nothing but the alias can reach the server.
    let spec = ConnectionSpec {
        driver: Dialect::Oracle,
        source: "test".into(),
        host: "unused.invalid".into(),
        port: 1,
        database: None,
        user: "zdb".into(),
        password: Some(Secret::new("zdbtest")),
        tls: TlsMode::Disable,
        ca_file: None,
        connect_timeout_secs: 30,
        ssh: None,
        oracle: Some(OracleSpec {
            tns: Some("ZDB_ALIAS".into()),
            tns_admin: Some(directory.to_str().unwrap().to_owned()),
            ..OracleSpec::default()
        }),
    };
    let mut session = Session::connect(&spec, AccessMode::ReadOnly).await.unwrap();
    assert!(matches!(
        run(&mut session, "select 1 from dual").await,
        Outcome::Rows(_)
    ));

    // The account that may do anything is still held to reading.
    let mut admin = spec.clone();
    admin.user = "sys".into();
    admin.password = Some(Secret::new("Zdbtest_1"));
    admin.oracle.as_mut().unwrap().role = Some(OracleRole::Sysdba);
    let mut session = Session::connect(&admin, AccessMode::ReadOnly)
        .await
        .unwrap();
    let Outcome::Rows(who) = run(
        &mut session,
        "select sys_context('userenv', 'isdba') from dual",
    )
    .await
    else {
        panic!("cannot ask who we are");
    };
    assert_eq!(who.rows[0][0].as_deref(), Some("TRUE"));
    for sql in [
        "create table zdb.sys_escaped (a int)",
        "create user zdb_intruder identified by x",
    ] {
        assert!(
            matches!(run(&mut session, sql).await, Outcome::Failed(_)),
            "the server allowed: {sql}"
        );
    }

    // A second folder cannot be used by the same process, and says so.
    let mut other = spec;
    other.oracle.as_mut().unwrap().tns_admin = Some("/elsewhere".into());
    let refused = Session::connect(&other, AccessMode::ReadOnly).await;
    assert!(
        matches!(&refused, Err(DriverError::Connect(message)) if message.contains("tns_admin"))
    );
    std::fs::remove_dir_all(directory).unwrap();
}
