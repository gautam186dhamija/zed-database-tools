//! MySQL and MariaDB.
//!
//! Each statement is first *prepared*. The server refuses to prepare more than
//! one command, which matters because the client library always lets one query
//! hold several. It is then executed with the text protocol, which returns
//! every value as the text the server itself would show. The few statements
//! the server cannot prepare, such as `BEGIN` and `USE`, are accepted only if
//! they contain no `;` at all.
//!
//! ## Read-only sessions
//! Before each statement the session is made read-only again, since a function
//! can change that setting, and a statement then runs in a
//! `START TRANSACTION READ ONLY` that is rolled back. A function cannot commit,
//! so it cannot leave that transaction. A procedure can, which is why the guard
//! refuses `CALL`. Temporary tables stay writable.

use std::time::{Duration, Instant};

use mysql_async::{
    Conn, Opts, OptsBuilder, SslOpts, Value,
    consts::{ColumnFlags, ColumnType, StatusFlags},
    prelude::Queryable as _,
};
use zed_db_proto::{
    AccessMode, Catalog, Column, ConnectionSpec, DatabaseError, Outcome, QueryResult,
    StatementKind, TlsMode, TxState,
};

use crate::{DriverError, Kept, MAX_NOTICES, Statement, tls};

/// The server does not support preparing the statement.
const CANNOT_PREPARE: u16 = 1295;
const ACCESS_DENIED: [u16; 2] = [1045, 1698];
/// The binary "character set": bytes that are not text.
const BINARY_CHARSET: u16 = 63;
/// A session idle this long is checked before it is used again.
const CHECK_AFTER: Duration = Duration::from_secs(30);

/// Modes that change how quotes and backslashes read, which the read-only guard
/// and the statement splitter rely on. The last six include `ANSI_QUOTES`.
const UNWANTED_SQL_MODES: &[&str] = &[
    "ANSI_QUOTES",
    "NO_BACKSLASH_ESCAPES",
    "ANSI",
    "ORACLE",
    "MSSQL",
    "DB2",
    "POSTGRESQL",
    "MAXDB",
];

pub struct Session {
    connection: Conn,
    options: Opts,
    mode: AccessMode,
    transaction: TxState,
    /// `SET`s the SQL mode the session must keep.
    keep_sql_mode: String,
    notices: Vec<String>,
    server: String,
    used: Instant,
    broken: bool,
}

/// Cancels the running statement from another task, over a second connection.
#[derive(Clone)]
pub struct Canceller {
    options: Opts,
    connection_id: u32,
}

impl Canceller {
    pub async fn cancel(&self) {
        let kill = async {
            let mut connection = Conn::new(self.options.clone()).await?;
            connection
                .query_drop(format!("KILL QUERY {}", self.connection_id))
                .await?;
            connection.disconnect().await
        };
        if let Err(error) = kill.await {
            tracing::warn!("cannot cancel the running statement: {error}");
        }
    }
}

impl Session {
    pub async fn connect_through(
        spec: &ConnectionSpec,
        forwarded: Option<u16>,
        mode: AccessMode,
    ) -> Result<Self, DriverError> {
        let timeout = Duration::from_secs(spec.connect_timeout_secs.into());
        let (connection, options, fell_back) = tokio::time::timeout(timeout, open(spec, forwarded))
            .await
            .map_err(|_| DriverError::Connect(format!("timed out after {timeout:?}")))??;
        let mut session = Self {
            connection,
            options,
            mode,
            transaction: TxState::Idle,
            keep_sql_mode: String::new(),
            notices: Vec::new(),
            server: String::new(),
            used: Instant::now(),
            broken: false,
        };
        let (version, sql_mode): (String, String) = session
            .connection
            .query_first("SELECT VERSION(), @@SESSION.sql_mode")
            .await
            .map_err(lost)?
            .ok_or_else(|| DriverError::Connect("the server did not report its version".into()))?;
        session.server = server_name(&version);
        if fell_back {
            // Shown above every result, so it is never a surprise.
            session.server.push_str(" (unencrypted)");
        }
        let sql_mode = wanted_sql_mode(&sql_mode);
        session.keep_sql_mode = format!("SET SESSION sql_mode = '{sql_mode}'");
        session.prepare_session().await.map_err(lost)?;
        Ok(session)
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn transaction(&self) -> TxState {
        self.transaction
    }

    /// The server closes idle connections without saying so.
    pub async fn is_closed(&mut self) -> bool {
        if !self.broken && self.used.elapsed() >= CHECK_AFTER {
            let ping = tokio::time::timeout(Duration::from_secs(10), self.connection.ping());
            self.broken = !matches!(ping.await, Ok(Ok(())));
            self.used = Instant::now();
        }
        self.broken
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            options: self.options.clone(),
            connection_id: self.connection.id(),
        }
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        Err(DriverError::Catalog(
            "MySQL schemas cannot be read yet".into(),
        ))
    }

    /// Restores the settings the session depends on, which a function or an
    /// earlier statement may have changed.
    async fn prepare_session(&mut self) -> Result<(), mysql_async::Error> {
        self.connection.query_drop(&self.keep_sql_mode).await?;
        if self.mode == AccessMode::ReadOnly {
            self.connection
                .query_drop("SET SESSION TRANSACTION READ ONLY")
                .await?;
        }
        Ok(())
    }

    pub async fn execute(&mut self, statement: Statement<'_>) -> Result<Outcome, DriverError> {
        self.notices.clear();
        let outcome = self.execute_inner(statement).await;
        self.used = Instant::now();
        self.broken |= outcome.is_err();
        outcome
    }

    async fn execute_inner(&mut self, statement: Statement<'_>) -> Result<Outcome, DriverError> {
        let read_only = self.mode == AccessMode::ReadOnly;
        let outside_transaction = self.transaction == TxState::Idle;
        // Inside the user's own transaction the settings are left alone: it
        // started read-only and stays so.
        if outside_transaction {
            self.prepare_session().await.map_err(lost)?;
        }
        let wrapped = read_only && outside_transaction && statement.kind == StatementKind::Other;
        if wrapped {
            self.connection
                .query_drop("START TRANSACTION READ ONLY")
                .await
                .map_err(lost)?;
        }
        let result = self.run(&statement).await;
        let outcome = match result {
            Ok((rows, warnings)) => {
                if warnings > 0 {
                    // Before anything else, which would clear them.
                    self.read_warnings().await.map_err(lost)?;
                }
                Outcome::Rows(rows)
            }
            Err(mysql_async::Error::Server(error)) => Outcome::Failed(database_error(&error)),
            Err(error) => return Err(lost(error)),
        };
        if wrapped {
            self.connection.query_drop("ROLLBACK").await.map_err(lost)?;
        }
        // Every reply says whether a transaction is open, but an error does not.
        self.connection.query_drop("DO 0").await.map_err(lost)?;
        let open = self.connection.last_ok_packet().is_some_and(|reply| {
            reply
                .status_flags()
                .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
        });
        self.transaction = if open { TxState::Open } else { TxState::Idle };
        Ok(outcome)
    }

    /// Returns the result and the number of warnings.
    async fn run(
        &mut self,
        statement: &Statement<'_>,
    ) -> Result<(QueryResult, u16), mysql_async::Error> {
        // Rejects text holding more than one command.
        match self.connection.prep(statement.sql).await {
            Ok(prepared) => self.connection.close(prepared).await?,
            Err(mysql_async::Error::Server(error))
                if error.code == CANNOT_PREPARE && !statement.sql.contains(';') => {}
            Err(error) => return Err(error),
        }

        let mut result = QueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            total_rows: 0,
            affected: None,
            cut_values: 0,
        };
        let mut reply = self.connection.query_iter(statement.sql).await?;
        let definitions = reply.columns();
        let definitions = definitions.as_deref().unwrap_or_default();
        result.columns = definitions
            .iter()
            .map(|column| Column {
                name: column.name_str().into_owned(),
                type_name: type_name(column).to_owned(),
            })
            .collect();
        let binary: Vec<bool> = definitions.iter().map(is_binary).collect();
        let mut kept = Kept::new(statement);
        while let Some(row) = reply.next().await? {
            kept.row(&mut result, binary.len(), |index| {
                Ok::<_, mysql_async::Error>(match row.as_ref(index) {
                    None | Some(Value::NULL) => None,
                    Some(Value::Bytes(bytes)) => Some(text(bytes, binary[index])),
                    // The text protocol sends only the two above.
                    Some(other) => Some(other.as_sql(false)),
                })
            })?;
        }
        // A procedure may return several results: only the first is kept.
        reply.drop_result().await?;
        if result.columns.is_empty() {
            result.affected = Some(self.connection.affected_rows());
        }
        Ok((result, self.connection.get_warnings()))
    }

    async fn read_warnings(&mut self) -> Result<(), mysql_async::Error> {
        let warnings: Vec<(String, u32, String)> = self
            .connection
            .query(format!("SHOW WARNINGS LIMIT {MAX_NOTICES}"))
            .await?;
        self.notices = warnings
            .into_iter()
            .map(|(level, code, message)| format!("{level} {code}: {message}"))
            .collect();
        Ok(())
    }
}

/// Returns whether `prefer` had to do without encryption.
async fn open(
    spec: &ConnectionSpec,
    forwarded: Option<u16>,
) -> Result<(Conn, Opts, bool), DriverError> {
    let unix_socket = cfg!(unix) && spec.host.starts_with('/');
    let mut builder = OptsBuilder::default()
        .user(Some(spec.user.clone()))
        .pass(
            spec.password
                .as_ref()
                .map(|secret| secret.expose().to_owned()),
        )
        .db_name(spec.database.clone())
        // The library would otherwise move a TCP connection to the server's
        // local socket, leaving a tunnel and TLS behind.
        .prefer_socket(false);
    builder = if unix_socket {
        // For MySQL, `host` names the socket itself.
        builder.socket(Some(spec.host.clone()))
    } else if let Some(port) = forwarded {
        builder.ip_or_hostname("127.0.0.1").tcp_port(port)
    } else {
        builder
            .ip_or_hostname(spec.host.clone())
            .tcp_port(spec.port)
    };
    let encrypted = spec.tls != TlsMode::Disable && !unix_socket;
    let options = |ssl: Option<SslOpts>| Opts::from(builder.clone().ssl_opts(ssl));
    let first = options(if encrypted {
        Some(ssl_options(spec, forwarded.is_some())?)
    } else {
        None
    });
    match Conn::new(first.clone()).await {
        Ok(connection) => Ok((connection, first, false)),
        // `prefer` means: without TLS if the server offers none that works. It
        // proves nothing about the server, so this gives nothing more away.
        Err(error) if spec.tls == TlsMode::Prefer && encrypted && no_usable_tls(&error) => {
            let plain = options(None);
            match Conn::new(plain.clone()).await {
                Ok(connection) => Ok((connection, plain, true)),
                Err(error) => Err(connect_error(spec, &error)),
            }
        }
        Err(error) => Err(connect_error(spec, &error)),
    }
}

fn no_usable_tls(error: &mysql_async::Error) -> bool {
    matches!(
        error,
        mysql_async::Error::Driver(mysql_async::DriverError::NoClientSslFlagFromServer)
    ) || error_chain(error).contains("HandshakeFailure")
}

/// The error and its causes.
fn error_chain(error: &mysql_async::Error) -> String {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !message.contains(&cause_text) {
            message = format!("{message}: {cause_text}");
        }
        source = cause.source();
    }
    message
}

/// The same trust as for PostgreSQL: the system's authorities and `ca_file`.
fn ssl_options(spec: &ConnectionSpec, forwarded: bool) -> Result<SslOpts, DriverError> {
    if spec.tls != TlsMode::VerifyFull {
        // `prefer` and `require`: encryption without proof of the other end.
        return Ok(SslOpts::default()
            .with_danger_accept_invalid_certs(true)
            .with_danger_skip_domain_validation(true));
    }
    let roots = tls::root_certificates(spec.ca_file.as_deref())?
        .into_iter()
        .map(|certificate| certificate.to_vec().into())
        .collect();
    let options = SslOpts::default()
        .with_disable_built_in_roots(true)
        .with_root_certs(roots);
    Ok(if forwarded {
        // Connecting to the tunnel's local end, but checking the server's name.
        options.with_danger_tls_hostname_override(Some(spec.host.clone()))
    } else {
        options
    })
}

fn connect_error(spec: &ConnectionSpec, error: &mysql_async::Error) -> DriverError {
    let message = error_chain(error);
    match error {
        mysql_async::Error::Server(error) if ACCESS_DENIED.contains(&error.code) => {
            if spec.password.is_none() {
                DriverError::PasswordRequired
            } else {
                DriverError::PasswordRejected(message)
            }
        }
        _ if message.contains("HandshakeFailure") => DriverError::Connect(format!(
            "{message}. The server may offer no encryption method zed-db supports, as MySQL 5.7 \
             does not. \"tls\": \"disable\" connects without encryption: use it only on a \
             trusted network or with \"ssh\""
        )),
        _ => DriverError::Connect(message),
    }
}

fn lost(error: mysql_async::Error) -> DriverError {
    DriverError::ConnectionLost(error.to_string())
}

fn database_error(error: &mysql_async::ServerError) -> DatabaseError {
    DatabaseError {
        code: format!("{} ({})", error.code, error.state),
        message: error.message.clone(),
        detail: None,
        hint: None,
        position: None,
    }
}

fn server_name(version: &str) -> String {
    let number = version.split('-').next().unwrap_or_default();
    if version.contains("MariaDB") {
        format!("MariaDB {number}")
    } else {
        format!("MySQL {number}")
    }
}

/// `sql_mode` without the unwanted modes. Mode names are letters, digits and
/// underscores; anything else is dropped, since the result is quoted into SQL.
fn wanted_sql_mode(current: &str) -> String {
    current
        .split(',')
        .filter(|mode| {
            !mode.is_empty()
                && mode.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !UNWANTED_SQL_MODES
                    .iter()
                    .any(|unwanted| mode.eq_ignore_ascii_case(unwanted))
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn is_binary(column: &mysql_async::Column) -> bool {
    use ColumnType::*;
    match column.column_type() {
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR => true,
        MYSQL_TYPE_STRING
        | MYSQL_TYPE_VAR_STRING
        | MYSQL_TYPE_VARCHAR
        | MYSQL_TYPE_TINY_BLOB
        | MYSQL_TYPE_BLOB
        | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB => column.character_set() == BINARY_CHARSET,
        _ => false,
    }
}

/// Binary data is shown in hexadecimal, as `0x…`.
fn text(bytes: &[u8], binary: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) if !binary => text.to_owned(),
        _ => {
            // No more than can be kept, plus enough to be seen as cut short.
            let shown = &bytes[..bytes.len().min(crate::MAX_VALUE_LEN / 2 + 1)];
            let mut text = String::with_capacity(2 + shown.len() * 2);
            text.push_str("0x");
            for byte in shown {
                use std::fmt::Write as _;
                // Writing to a string cannot fail.
                let _ = write!(text, "{byte:02X}");
            }
            text
        }
    }
}

fn type_name(column: &mysql_async::Column) -> &'static str {
    use ColumnType::*;
    let binary = column.character_set() == BINARY_CHARSET;
    let flags = column.flags();
    match column.column_type() {
        MYSQL_TYPE_TINY => "tinyint",
        MYSQL_TYPE_SHORT => "smallint",
        MYSQL_TYPE_INT24 => "mediumint",
        MYSQL_TYPE_LONG => "int",
        MYSQL_TYPE_LONGLONG => "bigint",
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "decimal",
        MYSQL_TYPE_FLOAT => "float",
        MYSQL_TYPE_DOUBLE => "double",
        MYSQL_TYPE_NULL => "null",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "date",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "time",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "datetime",
        MYSQL_TYPE_YEAR => "year",
        MYSQL_TYPE_BIT => "bit",
        MYSQL_TYPE_JSON => "json",
        MYSQL_TYPE_GEOMETRY => "geometry",
        MYSQL_TYPE_VECTOR => "vector",
        _ if flags.contains(ColumnFlags::ENUM_FLAG) => "enum",
        _ if flags.contains(ColumnFlags::SET_FLAG) => "set",
        MYSQL_TYPE_ENUM => "enum",
        MYSQL_TYPE_SET => "set",
        MYSQL_TYPE_STRING if binary => "binary",
        MYSQL_TYPE_STRING => "char",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING if binary => "varbinary",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => "varchar",
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB => {
            if binary {
                "blob"
            } else {
                "text"
            }
        }
        MYSQL_TYPE_TYPED_ARRAY | MYSQL_TYPE_UNKNOWN => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_changing_sql_modes_are_removed() {
        assert_eq!(
            wanted_sql_mode(
                "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ANSI,\
                 NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES"
            ),
            "REAL_AS_FLOAT,PIPES_AS_CONCAT,IGNORE_SPACE,STRICT_TRANS_TABLES"
        );
        assert_eq!(wanted_sql_mode(""), "");
        assert_eq!(wanted_sql_mode("A';DROP TABLE t;--"), "");
    }

    #[test]
    fn server_names() {
        assert_eq!(server_name("8.4.13"), "MySQL 8.4.13");
        assert_eq!(server_name("11.4.2-MariaDB-ubu2404"), "MariaDB 11.4.2");
    }
}
