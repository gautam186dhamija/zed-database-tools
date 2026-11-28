//! Oracle, through Oracle's own client library (Instant Client), which is
//! loaded when first needed. Its calls block, so each runs on a worker thread.
//!
//! OCI refuses text holding more than one command.
//!
//! ## Read-only sessions
//! Two server-side layers, and both are needed:
//! 1. `ALTER SESSION SET READ_ONLY = TRUE` (Oracle 23 and later) refuses every
//!    change, including DDL, locks, PL/SQL that commits first, and a function
//!    writing through an autonomous transaction. A function can switch it off
//!    again, so it is set before each statement.
//! 2. `SET TRANSACTION READ ONLY` refuses ordinary writes, and while it is open
//!    the session setting cannot be switched off from within it.
//!
//! What remains is a function written to defeat this: one that switches the
//! setting off and writes inside its own autonomous transaction. Before
//! Oracle 23 any autonomous function can write, so the guard is much of the
//! protection there. A user without write rights is the only guarantee.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use ::oracle as oci;
use zed_db_proto::{
    AccessMode, Catalog, Column, ConnectionSpec, DatabaseError, OracleRole, Outcome, QueryResult,
    StatementKind, TlsMode, TxState,
};

use crate::{DriverError, Kept, MAX_NOTICES, Statement};

/// A session idle this long is checked before it is used again.
const CHECK_AFTER: Duration = Duration::from_secs(30);
/// Longest `DBMS_OUTPUT` line.
const MAX_LINE: u32 = 32767;
/// Errors after which the session is gone.
const FATAL: &[i32] = &[
    28, 1012, 1033, 1034, 1089, 1090, 1092, 2396, 2399, 3113, 3114, 3135, 12153, 12170, 12537,
    12547, 12570, 12571, 25408,
];
/// Wrong or missing credentials.
const LOGON_DENIED: &[i32] = &[1005, 1017];
/// A read-only transaction cannot read a table changed in the last few
/// seconds: Oracle dates changes only that finely.
const DEFINITION_CHANGED: i32 = 1466;
const DEFINITION_RETRIES: u32 = 8;
const COMPILED_WITH_ERRORS: &str = "ORA-24344";
const INSTALL_HELP: &str = "install Oracle Instant Client from \
    https://www.oracle.com/database/technologies/instant-client.html, unpack it into \
    ~/.local/opt/oracle/ or set ZED_DB_ORACLE_CLIENT to its folder, then run \
    `zed-db daemon stop`";

pub struct Session {
    connection: Arc<oci::Connection>,
    mode: AccessMode,
    /// The user began a transaction, so statements no longer end by themselves.
    in_transaction: bool,
    /// The server can make the whole session read-only.
    session_read_only: bool,
    notices: Vec<String>,
    server: String,
    used: Instant,
    broken: bool,
}

/// Cancels the running statement from another task.
#[derive(Clone)]
pub struct Canceller {
    connection: Arc<oci::Connection>,
}

impl Canceller {
    pub async fn cancel(&self) {
        let connection = Arc::clone(&self.connection);
        match tokio::task::spawn_blocking(move || connection.break_execution()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!("cannot cancel the running statement: {error}"),
            Err(error) => tracing::warn!("cannot cancel the running statement: {error}"),
        }
    }
}

/// What a statement needs, owned so it can move to a worker thread.
struct Work {
    sql: String,
    kind: StatementKind,
    max_rows: usize,
    max_bytes: usize,
}

/// What running one statement did.
struct Ran {
    outcome: Outcome,
    in_transaction: bool,
    notices: Vec<String>,
}

impl Session {
    pub async fn connect_through(
        spec: &ConnectionSpec,
        forwarded: Option<u16>,
        mode: AccessMode,
    ) -> Result<Self, DriverError> {
        let timeout = Duration::from_secs(spec.connect_timeout_secs.into());
        let spec = spec.clone();
        let opening = tokio::task::spawn_blocking(move || open(&spec, forwarded, mode));
        tokio::time::timeout(timeout, opening)
            .await
            .map_err(|_| DriverError::Connect(format!("timed out after {timeout:?}")))?
            .map_err(stopped)?
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn transaction(&self) -> TxState {
        if self.in_transaction {
            TxState::Open
        } else {
            TxState::Idle
        }
    }

    /// The server closes idle connections without saying so.
    pub async fn is_closed(&mut self) -> bool {
        if !self.broken && self.used.elapsed() >= CHECK_AFTER {
            let connection = Arc::clone(&self.connection);
            let ping = tokio::task::spawn_blocking(move || connection.ping().is_ok());
            let alive = tokio::time::timeout(Duration::from_secs(10), ping).await;
            self.broken = !matches!(alive, Ok(Ok(true)));
            self.used = Instant::now();
        }
        self.broken
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            connection: Arc::clone(&self.connection),
        }
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        Err(DriverError::Catalog(
            "Oracle schemas cannot be read yet".into(),
        ))
    }

    pub async fn execute(&mut self, statement: Statement<'_>) -> Result<Outcome, DriverError> {
        self.notices.clear();
        let work = Work {
            sql: statement.sql.to_owned(),
            kind: statement.kind,
            max_rows: statement.max_rows,
            max_bytes: statement.max_bytes,
        };
        let connection = Arc::clone(&self.connection);
        let (mode, in_transaction, session_read_only) =
            (self.mode, self.in_transaction, self.session_read_only);
        let ran = tokio::task::spawn_blocking(move || {
            run_statement(&connection, mode, in_transaction, session_read_only, &work)
        })
        .await
        .map_err(stopped)
        .and_then(|ran| ran);
        self.used = Instant::now();
        let ran = ran.inspect_err(|_| self.broken = true)?;
        self.in_transaction = ran.in_transaction;
        self.notices = ran.notices;
        Ok(ran.outcome)
    }
}

fn stopped(error: tokio::task::JoinError) -> DriverError {
    DriverError::ConnectionLost(format!("the Oracle worker stopped: {error}"))
}

/// Loads the client library once. Its folder of configuration files, such as
/// `tnsnames.ora`, applies to the whole process.
fn load_client(config_dir: Option<&str>) -> Result<(), DriverError> {
    static LOADED: Mutex<Option<Option<String>>> = Mutex::new(None);
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(used) = loaded.as_ref() {
        return match config_dir {
            Some(wanted) if used.as_deref() != Some(wanted) => Err(DriverError::Connect(
                "Oracle's client reads one \"tns_admin\" folder per process: give all your \
                 Oracle data sources the same one, then run `zed-db daemon stop`"
                    .into(),
            )),
            _ => Ok(()),
        };
    }
    let failed = |error: oci::Error| {
        DriverError::Connect(format!(
            "Oracle's client library cannot be loaded: {error}. To fix this, {INSTALL_HELP}"
        ))
    };
    let mut parameters = oci::InitParams::new();
    if let Some(directory) = std::env::var_os("ZED_DB_ORACLE_CLIENT") {
        parameters
            .oracle_client_lib_dir(directory)
            .map_err(failed)?;
    }
    if let Some(directory) = config_dir {
        parameters
            .oracle_client_config_dir(directory)
            .map_err(failed)?;
    }
    parameters.init().map_err(failed)?;
    *loaded = Some(config_dir.map(str::to_owned));
    Ok(())
}

/// The connect string: a TNS alias, a descriptor naming a SID, or the short
/// form naming a service.
fn connect_string(spec: &ConnectionSpec, forwarded: Option<u16>) -> Result<String, String> {
    let options = spec.oracle.clone().unwrap_or_default();
    if let Some(alias) = options.tns {
        return if forwarded.is_some() {
            Err("a TNS alias cannot be used with \"ssh\": give \"host\" and \"database\"".into())
        } else {
            Ok(alias)
        };
    }
    let (host, port) = match forwarded {
        Some(port) => ("127.0.0.1", port),
        None => (spec.host.as_str(), spec.port),
    };
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let encrypted = matches!(spec.tls, TlsMode::Require | TlsMode::VerifyFull);
    let protocol = if encrypted { "tcps" } else { "tcp" };
    let check_name = if spec.tls == TlsMode::VerifyFull {
        "yes"
    } else {
        "no"
    };
    if let Some(sid) = options.sid {
        let security = if encrypted {
            format!("(SECURITY=(SSL_SERVER_DN_MATCH={check_name}))")
        } else {
            String::new()
        };
        return Ok(format!(
            "(DESCRIPTION=(ADDRESS=(PROTOCOL={protocol})(HOST={host})(PORT={port}))\
             (CONNECT_DATA=(SID={sid})){security})"
        ));
    }
    let service = spec.database.as_deref().ok_or(
        "set \"database\" to the service name, or set \"sid\" or \"tns\" under \"oracle\"",
    )?;
    let security = if encrypted {
        format!("?ssl_server_dn_match={check_name}")
    } else {
        String::new()
    };
    Ok(format!("{protocol}://{host}:{port}/{service}{security}"))
}

fn open(
    spec: &ConnectionSpec,
    forwarded: Option<u16>,
    mode: AccessMode,
) -> Result<Session, DriverError> {
    if spec.ca_file.is_some() {
        return Err(DriverError::Connect(
            "Oracle takes certificates from a wallet, not \"ca_file\"".into(),
        ));
    }
    let options = spec.oracle.clone().unwrap_or_default();
    load_client(options.tns_admin.as_deref())?;
    let password = spec
        .password
        .as_ref()
        .ok_or(DriverError::PasswordRequired)?;
    let target = connect_string(spec, forwarded).map_err(DriverError::Connect)?;
    let mut connector = oci::Connector::new(&spec.user, password.expose(), &target);
    match options.role {
        Some(OracleRole::Sysdba) => {
            connector.privilege(oci::Privilege::Sysdba);
        }
        Some(OracleRole::Sysoper) => {
            connector.privilege(oci::Privilege::Sysoper);
        }
        None => {}
    }
    let connection = connector.connect().map_err(|error| {
        let denied = error
            .db_error()
            .is_some_and(|db| LOGON_DENIED.contains(&db.code()));
        let mut message = error.to_string();
        if matches!(spec.tls, TlsMode::Require | TlsMode::VerifyFull) && !denied {
            message.push_str(
                ". This connection uses TLS (TCPS); for a server without it, set \
                 \"tls\": \"disable\"",
            );
        }
        if denied {
            DriverError::PasswordRejected(message)
        } else {
            DriverError::Connect(message)
        }
    })?;

    let failed = |error: oci::Error| DriverError::Connect(error.to_string());
    // Dates and numbers read the same whatever the machine's language.
    connection
        .execute(
            "ALTER SESSION SET NLS_DATE_FORMAT = 'YYYY-MM-DD HH24:MI:SS' \
             NLS_TIMESTAMP_FORMAT = 'YYYY-MM-DD HH24:MI:SS.FF' \
             NLS_TIMESTAMP_TZ_FORMAT = 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM' \
             NLS_NUMERIC_CHARACTERS = '.,'",
            &[],
        )
        .map_err(failed)?;
    connection
        .execute("BEGIN DBMS_OUTPUT.ENABLE(NULL); END;", &[])
        .map_err(failed)?;
    let (version, _) = connection.server_version().map_err(failed)?;
    let session_read_only = version.major() >= 23;
    let mut server = format!(
        "Oracle {}.{}.{}",
        version.major(),
        version.minor(),
        version.update()
    );
    // An alias decides this for itself. Otherwise "prefer" cannot try TCPS and
    // fall back: they listen on different ports.
    let by_alias = options.tns.is_some();
    if spec.tls == TlsMode::Prefer && !by_alias {
        server.push_str(" (unencrypted)");
    }
    if mode == AccessMode::ReadOnly && !session_read_only {
        // Shown above every result, so the weaker protection is no surprise.
        server.push_str(" (read-only relies on the guard)");
    }
    Ok(Session {
        connection: Arc::new(connection),
        mode,
        in_transaction: false,
        session_read_only,
        notices: Vec::new(),
        server,
        used: Instant::now(),
        broken: false,
    })
}

/// An `Err` means the session can no longer be used.
fn run_statement(
    connection: &oci::Connection,
    mode: AccessMode,
    mut in_transaction: bool,
    session_read_only: bool,
    work: &Work,
) -> Result<Ran, DriverError> {
    let read_only = mode == AccessMode::ReadOnly;
    // A safeguard that cannot be set must stop the statement.
    let must = |sql: &str| connection.execute(sql, &[]).map(|_| ()).map_err(lost);
    let mut notices = Vec::new();
    let mut sql = work.sql.as_str();
    if read_only && !in_transaction {
        if session_read_only {
            must("ALTER SESSION SET READ_ONLY = TRUE")?;
        }
        match work.kind {
            // The user's own transaction is made read-only, whatever it asks.
            StatementKind::Begin => {
                sql = "SET TRANSACTION READ ONLY";
                notices.push("The transaction is read-only.".to_owned());
            }
            StatementKind::EndTransaction | StatementKind::SessionSetting => {}
            StatementKind::Savepoint | StatementKind::Other => must("SET TRANSACTION READ ONLY")?,
        }
    }
    // Only a transaction begun here for one statement may be begun again.
    let wrapped = read_only && !in_transaction && work.kind == StatementKind::Other;

    let result = if work.kind == StatementKind::EndTransaction {
        // The client's own calls work in a read-only session; the SQL does not.
        let rolls_back = sql
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("rollback");
        in_transaction = false;
        if rolls_back {
            connection.rollback()
        } else {
            connection.commit()
        }
        .map(|()| empty_result())
    } else {
        let mut attempts = 0;
        loop {
            let result = run(connection, sql, work, &mut notices);
            let changed = result
                .as_ref()
                .is_err_and(|error| error_code(error) == DEFINITION_CHANGED);
            if !(wrapped && changed && attempts < DEFINITION_RETRIES) {
                break result;
            }
            attempts += 1;
            connection.rollback().map_err(lost)?;
            std::thread::sleep(Duration::from_millis(500));
            must("SET TRANSACTION READ ONLY")?;
        }
    };

    let outcome = match result {
        Ok(rows) => {
            match work.kind {
                StatementKind::Begin => in_transaction = true,
                StatementKind::Savepoint if !read_only => in_transaction = true,
                _ => {}
            }
            Outcome::Rows(rows)
        }
        Err(error) => match database_error(&error) {
            Some(database) if !FATAL.contains(&error_code(&error)) => Outcome::Failed(database),
            _ => return Err(lost(error)),
        },
    };

    // Changing the schema commits, in Oracle, whatever was open.
    let changes_schema = [
        "create", "alter", "drop", "truncate", "grant", "revoke", "rename",
    ]
    .iter()
    .any(|verb| first_word(sql).eq_ignore_ascii_case(verb));
    if in_transaction && changes_schema && work.kind == StatementKind::Other {
        in_transaction = false;
        notices.push("Oracle ended the transaction: schema changes commit.".to_owned());
    }
    // Output is read before the transaction ends and while nothing else runs.
    read_output(connection, &mut notices).map_err(lost)?;
    if !in_transaction {
        let end = if !read_only && matches!(outcome, Outcome::Rows(_)) {
            connection.commit()
        } else {
            connection.rollback()
        };
        end.map_err(lost)?;
    }
    Ok(Ran {
        outcome,
        in_transaction,
        notices,
    })
}

fn first_word(sql: &str) -> &str {
    sql.trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
}

fn empty_result() -> QueryResult {
    QueryResult {
        columns: Vec::new(),
        rows: Vec::new(),
        total_rows: 0,
        affected: None,
        cut_values: 0,
    }
}

fn run(
    connection: &oci::Connection,
    sql: &str,
    work: &Work,
    notices: &mut Vec<String>,
) -> oci::Result<QueryResult> {
    let mut statement = connection.statement(sql).build()?;
    let mut result = empty_result();
    if !statement.is_query() {
        statement.execute(&[])?;
        if statement.is_dml() {
            result.affected = Some(statement.row_count()?);
        }
        if connection
            .last_warning()
            .is_some_and(|warning| warning.to_string().contains(COMPILED_WITH_ERRORS))
        {
            notices.push(
                "Created with compilation errors: SELECT * FROM user_errors shows them.".into(),
            );
        }
        return Ok(result);
    }
    let rows = statement.query(&[])?;
    result.columns = rows
        .column_info()
        .iter()
        .map(|column| Column {
            name: column.name().to_owned(),
            type_name: type_name(&column.oracle_type().to_string()),
        })
        .collect();
    let columns = result.columns.clone();
    let limits = Statement {
        sql,
        kind: work.kind,
        max_rows: work.max_rows,
        max_bytes: work.max_bytes,
    };
    let mut kept = Kept::new(&limits);
    for row in rows {
        let row = row?;
        let values = row.sql_values();
        kept.row(&mut result, columns.len(), |index| {
            Ok::<_, oci::Error>(values.get(index).and_then(|value| {
                value
                    .get::<Option<String>>()
                    // A type with no text form, such as an object.
                    .unwrap_or_else(|_| Some(format!("<{}>", columns[index].type_name)))
            }))
        })?;
    }
    Ok(result)
}

/// `VARCHAR2(10)` is `varchar2`; `TIMESTAMP(6) WITH TIME ZONE` keeps its words.
fn type_name(declared: &str) -> String {
    let mut name = String::new();
    let mut depth = 0_usize;
    for c in declared.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => name.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    name.trim().to_owned()
}

/// What PL/SQL printed with `DBMS_OUTPUT`.
fn read_output(connection: &oci::Connection, notices: &mut Vec<String>) -> oci::Result<()> {
    let mut statement = connection
        .statement("BEGIN DBMS_OUTPUT.GET_LINE(:1, :2); END;")
        .build()?;
    statement.bind(1, &oci::sql_type::OracleType::Varchar2(MAX_LINE))?;
    statement.bind(2, &oci::sql_type::OracleType::Number(0, 0))?;
    while notices.len() < MAX_NOTICES {
        statement.execute(&[])?;
        let status: i32 = statement.bind_value(2)?;
        if status != 0 {
            break;
        }
        let line: Option<String> = statement.bind_value(1)?;
        notices.push(line.unwrap_or_default());
    }
    Ok(())
}

fn error_code(error: &oci::Error) -> i32 {
    error.db_error().map_or(0, oci::DbError::code)
}

/// `None` when the server did not send the error.
fn database_error(error: &oci::Error) -> Option<DatabaseError> {
    let db = error.db_error().filter(|db| db.code() != 0)?;
    let message = db.message();
    let message = message.split("\nHelp:").next().unwrap_or(message);
    let code = format!("ORA-{:05}", db.code());
    Some(DatabaseError {
        message: message
            .strip_prefix(&format!("{code}: "))
            .unwrap_or(message)
            .to_owned(),
        code,
        detail: None,
        hint: None,
        position: (db.offset() > 0).then(|| db.offset() + 1),
    })
}

fn lost(error: oci::Error) -> DriverError {
    DriverError::ConnectionLost(error.to_string())
}

#[cfg(test)]
mod tests {
    use zed_db_proto::OracleSpec;

    use super::*;

    fn spec(tls: TlsMode, oracle: Option<OracleSpec>) -> ConnectionSpec {
        ConnectionSpec {
            source: "t".into(),
            driver: zed_db_proto::Dialect::Oracle,
            host: "db.example.com".into(),
            port: 1521,
            database: Some("sales".into()),
            user: "u".into(),
            password: None,
            tls,
            ca_file: None,
            connect_timeout_secs: 10,
            ssh: None,
            oracle,
        }
    }

    #[test]
    fn connect_strings() {
        let string = |spec: &ConnectionSpec, port| connect_string(spec, port).unwrap();
        assert_eq!(
            string(&spec(TlsMode::Disable, None), None),
            "tcp://db.example.com:1521/sales"
        );
        assert_eq!(
            string(&spec(TlsMode::VerifyFull, None), None),
            "tcps://db.example.com:1521/sales?ssl_server_dn_match=yes"
        );
        assert_eq!(
            string(&spec(TlsMode::Disable, None), Some(4000)),
            "tcp://127.0.0.1:4000/sales"
        );
        let sid = OracleSpec {
            sid: Some("ORCL".into()),
            ..OracleSpec::default()
        };
        assert_eq!(
            string(&spec(TlsMode::Prefer, Some(sid)), None),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=db.example.com)(PORT=1521))\
             (CONNECT_DATA=(SID=ORCL)))"
        );
        let tns = OracleSpec {
            tns: Some("prod_high".into()),
            ..OracleSpec::default()
        };
        let tns = spec(TlsMode::VerifyFull, Some(tns));
        assert_eq!(string(&tns, None), "prod_high");
        assert!(connect_string(&tns, Some(4000)).is_err());
    }

    #[test]
    fn type_names_lose_their_sizes() {
        for (declared, name) in [
            ("VARCHAR2(10)", "varchar2"),
            ("NUMBER", "number"),
            ("TIMESTAMP(6) WITH TIME ZONE", "timestamp with time zone"),
            ("INTERVAL DAY(2) TO SECOND(0)", "interval day to second"),
        ] {
            assert_eq!(type_name(declared), name);
        }
    }
}
