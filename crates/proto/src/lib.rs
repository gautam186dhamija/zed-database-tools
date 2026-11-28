//! Messages and framing shared by the daemon and its clients.
//!
//! A frame is a big-endian `u32` length followed by a MessagePack [`Envelope`].

mod catalog;
pub mod paths;
mod query;

pub use catalog::*;
pub use query::*;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Bump on any incompatible change to the messages below.
pub const PROTOCOL_VERSION: u32 = 15;

/// Largest frame accepted from a peer.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientKind {
    Lsp,
    Tui,
    Cli,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dialect {
    Postgres,
    MySql,
    Oracle,
}

impl Dialect {
    /// Maps a Zed language name or LSP language id to a dialect.
    pub fn from_language(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "postgresql" => Some(Self::Postgres),
            "mysql" => Some(Self::MySql),
            "oracle sql" | "oracle-sql" => Some(Self::Oracle),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Envelope {
    Hello {
        protocol: u32,
        token: String,
        client: ClientKind,
    },
    HelloAck {
        daemon_version: String,
        pid: u32,
    },
    /// The handshake failed; the daemon closes the connection after this.
    Rejected(RpcError),
    Request {
        id: u64,
        body: Request,
    },
    Response {
        id: u64,
        result: Result<Response, RpcError>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Ping,
    Execute(Box<ExecuteRequest>),
    /// Lists open database sessions.
    Sessions,
    /// Reads the cached catalog. Never connects to a database.
    Catalog {
        key: CatalogKey,
        known_revision: Option<u64>,
    },
    /// Connects and loads the catalog now.
    RefreshCatalog(Box<ConnectionSpec>),
    /// Lists the result sets the daemon still holds, newest first.
    Results,
    /// Reads part of a held result set.
    Rows {
        exec_id: u64,
        offset: u64,
        limit: u32,
    },
    /// Statements that have run, newest first.
    History {
        source: Option<String>,
        /// Words a statement must all hold.
        search: String,
        limit: u32,
    },
    /// Its encoding must never change: a newer client uses it to stop an older daemon.
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecuteRequest {
    pub path: String,
    /// 1-based line of the cursor or clicked run button.
    pub row: u32,
    /// 1-based byte column.
    pub column: u32,
    /// When present, runs exactly this text instead of the statement at the cursor.
    pub selection: Option<String>,
    pub dialect: Dialect,
    pub connection: ConnectionSpec,
    pub mode: AccessMode,
    /// Rows beyond this are counted but not returned.
    pub max_rows: u32,
    /// The statement a person has confirmed, as [`Response::Confirm`] gave it.
    /// It runs only if the text to run is still exactly this.
    pub confirmed: Option<String>,
    /// The absolute path of the file for a `COPY`, chosen by the person for the
    /// statement in `confirmed`.
    pub copy_file: Option<String>,
    pub parameters: Parameters,
    /// Whether to remember the statement. Agents' statements always are.
    pub record: bool,
    /// Show how the server would run the statement, without running it. Only
    /// with [`AccessMode::ReadOnly`].
    pub explain: bool,
}

/// What to do about placeholders such as `:name` in the statement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Parameters {
    /// Reply with [`Response::NeedsParameters`] if there are any.
    #[default]
    Ask,
    /// Send the statement to the database as written.
    AsWritten,
    /// A person's values for the placeholders of exactly this statement.
    Filled {
        statement: String,
        values: Vec<(String, Secret)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Pong,
    /// The statement reached the database. It may still have failed there.
    Executed(Box<Execution>),
    /// Nothing ran: a person must confirm this statement first.
    Confirm {
        statement: String,
        reason: String,
    },
    /// Nothing ran: these placeholders need values.
    NeedsParameters {
        statement: String,
        names: Vec<String>,
    },
    /// Nothing ran: this `COPY` needs a file on this machine.
    NeedsFile {
        statement: String,
        direction: CopyDirection,
    },
    Sessions(Vec<SessionInfo>),
    Catalog(CatalogReply),
    Results(Vec<ResultInfo>),
    /// `None` once the daemon has dropped that result.
    Rows(Option<RowPage>),
    CatalogRefreshed {
        relations: u64,
    },
    History(Vec<HistoryEntry>),
    ShuttingDown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Seconds since 1970.
    pub at: u64,
    pub source: String,
    /// Who ran it: "you" or "agent NAME".
    pub origin: String,
    pub mode: AccessMode,
    /// As written, before placeholders were filled in.
    pub statement: String,
    pub result: HistoryResult,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryResult {
    /// Rows returned or affected.
    Rows(u64),
    /// The server's error code.
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    VersionMismatch,
    Unauthorized,
    NoStatement,
    Io,
    Protocol,
    /// The read-only guard refused the statement before it reached the server.
    ReadOnly,
    Unsupported,
    /// The values given for placeholders cannot be used.
    Parameters,
    /// The server wants a password and none was sent.
    PasswordRequired,
    PasswordRejected,
    Connect,
    /// The session is still running another statement.
    Busy,
    /// The file has an open read-write transaction, and this run is read-only.
    TransactionOpen,
    /// The connection dropped; any open transaction is gone.
    ConnectionLost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("connection error: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame of {0} bytes exceeds the limit")]
    TooLarge(usize),
    #[error("failed to encode message: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    #[error("failed to decode message: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
}

pub async fn write_frame<W, T>(writer: &mut W, message: &T) -> Result<(), FrameError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = rmp_serde::to_vec(message)?;
    if body.len() > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(body.len()));
    }
    let len = u32::try_from(body.len()).map_err(|_| FrameError::TooLarge(body.len()))?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<T, FrameError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let len = reader.read_u32().await? as usize;
    // Checked before allocating, so a bad peer cannot force a huge allocation.
    if len > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).await?;
    Ok(rmp_serde::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn envelopes_round_trip() {
        let messages = [
            Envelope::Hello {
                protocol: PROTOCOL_VERSION,
                token: "t".into(),
                client: ClientKind::Cli,
            },
            Envelope::Request {
                id: 7,
                body: Request::Execute(Box::new(ExecuteRequest {
                    path: "/a b/q.sql".into(),
                    row: 3,
                    column: 1,
                    selection: None,
                    dialect: Dialect::Oracle,
                    connection: ConnectionSpec {
                        driver: Dialect::Oracle,
                        source: "s".into(),
                        host: "localhost".into(),
                        port: 5432,
                        database: None,
                        user: "u".into(),
                        password: Some(Secret::new("p")),
                        tls: TlsMode::VerifyFull,
                        ca_file: None,
                        connect_timeout_secs: 10,
                        ssh: None,
                        oracle: None,
                    },
                    mode: AccessMode::ReadOnly,
                    max_rows: 10,
                    confirmed: None,
                    copy_file: None,
                    parameters: Parameters::Ask,
                    record: true,
                    explain: false,
                })),
            },
            Envelope::Response {
                id: 7,
                result: Err(RpcError::new(ErrorCode::NoStatement, "none")),
            },
            Envelope::Response {
                id: 8,
                result: Ok(Response::Executed(Box::new(Execution {
                    exec_id: 1,
                    statement: "select 'é'".into(),
                    server: "PostgreSQL 17".into(),
                    outcome: Outcome::Rows(QueryResult {
                        columns: vec![Column {
                            name: "é".into(),
                            type_name: "text".into(),
                        }],
                        rows: vec![vec![None], vec![Some("é".into())]],
                        total_rows: 2,
                        cut_values: 0,
                        affected: None,
                    }),
                    notices: vec![],
                    transaction: TxState::Idle,
                    elapsed_ms: 1,
                }))),
            },
        ];
        block_on(async {
            let mut buffer = Vec::new();
            for message in &messages {
                write_frame(&mut buffer, message).await.unwrap();
            }
            let mut reader = buffer.as_slice();
            for message in &messages {
                assert_eq!(
                    &read_frame::<_, Envelope>(&mut reader).await.unwrap(),
                    message
                );
            }
        });
    }

    #[test]
    fn secrets_are_not_printed() {
        let secret = Secret::new("hunter2");
        assert!(!format!("{secret:?}").contains("hunter2"));
        assert_eq!(secret.expose(), "hunter2");
    }

    #[test]
    fn oversized_frame_is_rejected_before_reading_the_body() {
        let header = u32::MAX.to_be_bytes();
        let result = block_on(read_frame::<_, Envelope>(&mut header.as_slice()));
        assert!(matches!(result, Err(FrameError::TooLarge(_))));
    }

    #[test]
    fn languages_map_to_dialects() {
        assert_eq!(
            Dialect::from_language("PostgreSQL"),
            Some(Dialect::Postgres)
        );
        assert_eq!(Dialect::from_language("oracle sql"), Some(Dialect::Oracle));
        assert_eq!(Dialect::from_language("SQL"), None);
    }
}
