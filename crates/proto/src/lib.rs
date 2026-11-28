//! Messages and framing shared by the daemon and its clients.
//!
//! A frame is a big-endian `u32` length followed by a MessagePack [`Envelope`].

pub mod paths;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Bump on any incompatible change to the messages below.
pub const PROTOCOL_VERSION: u32 = 1;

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
    Execute(ExecuteRequest),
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Pong,
    /// The daemon resolved the text to run. Phase 0 records it without executing it.
    Accepted {
        exec_id: u64,
        statement: String,
    },
    ShuttingDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    VersionMismatch,
    Unauthorized,
    NoStatement,
    Io,
    Protocol,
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
                body: Request::Execute(ExecuteRequest {
                    path: "/a b/q.sql".into(),
                    row: 3,
                    column: 1,
                    selection: None,
                    dialect: Dialect::Oracle,
                }),
            },
            Envelope::Response {
                id: 7,
                result: Err(RpcError::new(ErrorCode::NoStatement, "none")),
            },
            Envelope::Response {
                id: 8,
                result: Ok(Response::Accepted {
                    exec_id: 1,
                    statement: "select 'é'".into(),
                }),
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
