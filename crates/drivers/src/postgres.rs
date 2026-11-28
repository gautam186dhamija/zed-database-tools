//! PostgreSQL.
//!
//! Each statement is first *prepared*. The server refuses to prepare more than
//! one command, so a statement-splitting mistake can never smuggle a second
//! command through. It is then executed with the simple query protocol, which
//! returns every type as the text the server itself would show.
//!
//! ## Read-only sessions
//! `default_transaction_read_only` alone is not a safeguard: any statement can
//! switch it off, even a `SELECT` calling `set_config`. So every statement runs
//! in a `READ ONLY` transaction that has already taken a snapshot, after which
//! the server refuses to make it read-write. Being inside a transaction block
//! also stops a procedure committing its way out. Outside a user's own
//! transaction it is rolled back, which also undoes any session settings it
//! changed.
//!
//! This stops writes to the database, not every side effect: a function can
//! still signal other sessions or reach outside the server. The guard refuses
//! the known ones. Only a database user without those rights is a guarantee.

mod catalog;

use std::{future::poll_fn, pin::pin, time::Duration};

use futures_util::StreamExt as _;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};
use tokio_postgres::{
    AsyncMessage, CancelToken, Client, Config, Connection, NoTls, SimpleQueryMessage,
    config::SslMode,
    error::{ErrorPosition, SqlState},
    tls::TlsStream,
};
use tokio_postgres_rustls::MakeRustlsConnect;
use zed_db_proto::{
    AccessMode, Column, ConnectionSpec, DatabaseError, Outcome, QueryResult, StatementKind,
    TlsMode, TxState,
};

use crate::{DriverError, tls};

/// Longest value kept, in bytes.
const MAX_VALUE_LEN: usize = 1024 * 1024;
/// Once a row's values add up to this, the rest are cut short, so that any one
/// row fits in a reply.
const MAX_ROW_BYTES: usize = 8 * 1024 * 1024;
const SHORT_VALUE_LEN: usize = 4096;
const MAX_NOTICES: usize = 100;

/// Takes the snapshot that stops the transaction being made read-write. The
/// server takes one by itself before most commands, but not before `SET`.
const SEAL: &str = "SELECT 1";

pub struct Session {
    client: Client,
    mode: AccessMode,
    transaction: TxState,
    notices: mpsc::UnboundedReceiver<String>,
    tls: Option<MakeRustlsConnect>,
    server: String,
}

/// Cancels the running statement from another task.
#[derive(Clone)]
pub struct Canceller {
    token: CancelToken,
    tls: Option<MakeRustlsConnect>,
}

impl Canceller {
    pub async fn cancel(&self) {
        let result = match &self.tls {
            Some(tls) => self.token.cancel_query(tls.clone()).await,
            None => self.token.cancel_query(NoTls).await,
        };
        if let Err(error) = result {
            tracing::warn!("cannot cancel the running statement: {error}");
        }
    }
}

pub struct Statement<'a> {
    pub sql: &'a str,
    pub kind: StatementKind,
    pub max_rows: usize,
    /// Stop keeping rows once their values add up to this.
    pub max_bytes: usize,
}

impl Session {
    /// A read-only session also relies on the caller refusing whatever its
    /// guard rejects; this applies the server-side safeguards.
    pub async fn connect(spec: &ConnectionSpec, mode: AccessMode) -> Result<Self, DriverError> {
        Self::connect_through(spec, None, mode).await
    }

    /// Like [`Self::connect`], reaching the server through a local port that
    /// forwards to it. TLS still checks the server's own name.
    pub async fn connect_through(
        spec: &ConnectionSpec,
        forwarded: Option<u16>,
        mode: AccessMode,
    ) -> Result<Self, DriverError> {
        let (notice_sender, notices) = mpsc::unbounded_channel();
        // The configured timeout covers only TCP, so the handshake is timed too.
        let timeout = Duration::from_secs(spec.connect_timeout_secs.into());
        let (client, tls) = tokio::time::timeout(timeout, open(spec, forwarded, notice_sender))
            .await
            .map_err(|_| DriverError::Connect(format!("timed out after {timeout:?}")))??;

        if mode == AccessMode::ReadOnly {
            // Covers anything that runs outside the per-statement transaction.
            client
                .batch_execute("SET default_transaction_read_only = on")
                .await
                .map_err(lost)?;
        }
        let mut session = Self {
            client,
            mode,
            transaction: TxState::Idle,
            notices,
            tls,
            server: String::new(),
        };
        let version = session
            .scalar("SELECT pg_catalog.current_setting('server_version')")
            .await
            .map_err(lost)?;
        let version = version.split_whitespace().next().unwrap_or_default();
        session.server = format!("PostgreSQL {version}");
        Ok(session)
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn transaction(&self) -> TxState {
        self.transaction
    }

    pub fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            token: self.client.cancel_token(),
            tls: self.tls.clone(),
        }
    }

    /// Messages the server sent while the last statement ran.
    pub fn take_notices(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        while let Ok(notice) = self.notices.try_recv() {
            if notices.len() < MAX_NOTICES {
                notices.push(notice);
            }
        }
        notices
    }

    /// Runs one statement. An `Err` means the session is unusable; a statement
    /// the server rejected is an [`Outcome::Failed`].
    pub async fn execute(&mut self, statement: Statement<'_>) -> Result<Outcome, DriverError> {
        self.take_notices();
        let read_only = self.mode == AccessMode::ReadOnly;
        let outside_transaction = self.transaction == TxState::Idle;

        let wrapped = read_only && outside_transaction && statement.kind == StatementKind::Other;
        if wrapped {
            self.client
                .batch_execute(&format!("BEGIN READ ONLY; {SEAL}"))
                .await
                .map_err(lost)?;
        }
        let result = self.run(&statement).await;
        if wrapped {
            self.client.batch_execute("ROLLBACK").await.map_err(lost)?;
        } else if read_only && statement.kind == StatementKind::Begin && result.is_ok() {
            // The user's own transaction gets the same safeguard.
            self.client
                .batch_execute(&format!("SET TRANSACTION READ ONLY; {SEAL}"))
                .await
                .map_err(lost)?;
        }

        let outcome = match result {
            Ok(rows) => Outcome::Rows(rows),
            Err(error) => match database_error(&error) {
                Some(error) if !self.client.is_closed() => Outcome::Failed(error),
                _ => return Err(lost(error)),
            },
        };
        self.transaction = self.probe_transaction().await?;
        Ok(outcome)
    }

    async fn run(&self, statement: &Statement<'_>) -> Result<QueryResult, tokio_postgres::Error> {
        // Rejects text holding more than one command, and reports column types.
        let prepared = self.client.prepare(statement.sql).await?;
        let columns: Vec<Column> = prepared
            .columns()
            .iter()
            .map(|column| Column {
                name: column.name().to_owned(),
                type_name: column.type_().name().to_owned(),
            })
            .collect();

        let mut result = QueryResult {
            columns,
            rows: Vec::new(),
            total_rows: 0,
            affected: None,
            cut_values: 0,
        };
        let mut bytes = 0;
        let mut stream = pin!(self.client.simple_query_raw(statement.sql).await?);
        while let Some(message) = stream.next().await {
            match message? {
                SimpleQueryMessage::Row(row) => {
                    result.total_rows += 1;
                    // Excess rows are still read, to keep the connection usable.
                    if result.rows.len() < statement.max_rows && bytes < statement.max_bytes {
                        let mut values = Vec::with_capacity(row.len());
                        let mut row_bytes = 0;
                        for index in 0..row.len() {
                            let limit = if row_bytes < MAX_ROW_BYTES {
                                MAX_VALUE_LEN
                            } else {
                                SHORT_VALUE_LEN
                            };
                            let value = row.try_get(index)?.map(|value| {
                                result.cut_values += u64::from(value.len() > limit);
                                shorten(value, limit)
                            });
                            let size = value.as_ref().map_or(1, String::len);
                            row_bytes += size;
                            bytes += size;
                            values.push(value);
                        }
                        result.rows.push(values);
                    }
                }
                SimpleQueryMessage::CommandComplete(count) if result.columns.is_empty() => {
                    result.affected = Some(count);
                }
                _ => {}
            }
        }
        Ok(result)
    }

    /// The client library does not expose the transaction status. In a
    /// transaction block `now()` stays at the block's start, while otherwise it
    /// equals the current statement's timestamp.
    async fn probe_transaction(&mut self) -> Result<TxState, DriverError> {
        let probe =
            "SELECT pg_catalog.now() OPERATOR(pg_catalog.<>) pg_catalog.statement_timestamp()";
        match self.scalar(probe).await {
            Ok(value) if value == "t" => Ok(TxState::Open),
            Ok(_) => Ok(TxState::Idle),
            Err(error) if error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {
                Ok(TxState::Failed)
            }
            Err(error) => Err(lost(error)),
        }
    }

    async fn scalar(&mut self, sql: &str) -> Result<String, tokio_postgres::Error> {
        let messages = self.client.simple_query(sql).await?;
        let value = messages.iter().find_map(|message| match message {
            SimpleQueryMessage::Row(row) => row.get(0),
            _ => None,
        });
        Ok(value.unwrap_or_default().to_owned())
    }
}

async fn open(
    spec: &ConnectionSpec,
    forwarded: Option<u16>,
    notices: mpsc::UnboundedSender<String>,
) -> Result<(Client, Option<MakeRustlsConnect>), DriverError> {
    let mut config = Config::new();
    // `host` is the name TLS checks; `hostaddr` is where to actually connect.
    if let Some(port) = forwarded {
        config.hostaddr(std::net::Ipv4Addr::LOCALHOST.into());
        config.port(port);
    } else {
        config.port(spec.port);
    }
    config
        .user(&spec.user)
        .application_name("zed-db")
        .connect_timeout(Duration::from_secs(spec.connect_timeout_secs.into()));
    if let Some(database) = &spec.database {
        config.dbname(database);
    }
    if let Some(password) = &spec.password {
        config.password(password.expose());
    }

    let unix_socket = cfg!(unix) && spec.host.starts_with('/');
    #[cfg(unix)]
    if unix_socket {
        config.host_path(&spec.host);
    }
    if !unix_socket {
        config.host(&spec.host);
    }

    let failed = |error: tokio_postgres::Error| connect_error(spec, &error);
    if spec.tls == TlsMode::Disable || unix_socket {
        config.ssl_mode(SslMode::Disable);
        let (client, connection) = config.connect(NoTls).await.map_err(failed)?;
        spawn_connection(connection, notices);
        Ok((client, None))
    } else {
        config.ssl_mode(if spec.tls == TlsMode::Prefer {
            SslMode::Prefer
        } else {
            SslMode::Require
        });
        let connector = tls::connector(spec)?;
        let (client, connection) = config.connect(connector.clone()).await.map_err(failed)?;
        spawn_connection(connection, notices);
        Ok((client, Some(connector)))
    }
}

/// Drives the connection, collecting the server's notices.
fn spawn_connection<S, T>(mut connection: Connection<S, T>, notices: mpsc::UnboundedSender<String>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    T: TlsStream + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        loop {
            match poll_fn(|context| connection.poll_message(context)).await {
                Some(Ok(AsyncMessage::Notice(notice))) => {
                    // Nobody listening just means the session is being dropped.
                    let _ = notices.send(format!("{}: {}", notice.severity(), notice.message()));
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => {
                    tracing::warn!("database connection failed: {error}");
                    break;
                }
                None => break,
            }
        }
    });
}

fn connect_error(spec: &ConnectionSpec, error: &tokio_postgres::Error) -> DriverError {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message = format!("{message}: {cause}");
        source = cause.source();
    }
    if spec.password.is_none() && message.contains("password missing") {
        DriverError::PasswordRequired
    } else if error.code() == Some(&SqlState::INVALID_PASSWORD) {
        DriverError::PasswordRejected(message)
    } else {
        DriverError::Connect(message)
    }
}

fn lost(error: tokio_postgres::Error) -> DriverError {
    let detail = error
        .as_db_error()
        .map_or_else(|| error.to_string(), |db| db.message().to_owned());
    DriverError::ConnectionLost(detail)
}

/// `None` when the error did not come from the server, or ended the session.
fn database_error(error: &tokio_postgres::Error) -> Option<DatabaseError> {
    let Some(db) = error.as_db_error() else {
        // Raised by the client library without breaking the connection, for
        // example when a statement needs parameters.
        return (!error.is_closed()).then(|| DatabaseError {
            code: "client".into(),
            message: error.to_string(),
            detail: None,
            hint: None,
            position: None,
        });
    };
    if matches!(db.severity(), "FATAL" | "PANIC") {
        return None;
    }
    Some(DatabaseError {
        code: db.code().code().to_owned(),
        message: db.message().to_owned(),
        detail: db.detail().map(str::to_owned),
        hint: db.hint().map(str::to_owned),
        position: match db.position() {
            Some(ErrorPosition::Original(position)) => Some(*position),
            _ => None,
        },
    })
}

fn shorten(value: &str, limit: usize) -> String {
    if value.len() <= limit {
        return value.to_owned();
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}
