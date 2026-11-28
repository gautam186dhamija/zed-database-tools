//! Connections, statements and their results.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A password. It is never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(…)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TlsMode {
    Disable,
    /// Encrypt if the server offers it. The certificate is not checked.
    Prefer,
    /// Always encrypt. The certificate is not checked.
    Require,
    /// Always encrypt, and check the certificate and host name.
    VerifyFull,
}

/// Everything needed to open a connection. Clients build it from settings.
/// An SSH host to tunnel through. The system's `ssh` makes the connection, so
/// `~/.ssh/config`, the agent and `known_hosts` all apply.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshSpec {
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub key_file: Option<String>,
}

impl SshSpec {
    /// `user@host:port`, leaving out what the user's SSH settings decide.
    pub fn address(&self) -> String {
        let user = self.user.as_ref().map(|user| format!("{user}@"));
        let port = self.port.map(|port| format!(":{port}"));
        format!(
            "{}{}{}",
            user.unwrap_or_default(),
            self.host,
            port.unwrap_or_default()
        )
    }
}

/// A `COPY` whose other end is a file on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CopyDirection {
    /// `COPY … TO STDOUT`: the server's data is written to a file.
    ToFile,
    /// `COPY … FROM STDIN`: a file is sent to the server.
    FromFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OracleRole {
    Sysdba,
    Sysoper,
}

/// How to reach an Oracle database, beyond host, port and service name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OracleSpec {
    /// A SID, for databases not reached by service name.
    pub sid: Option<String>,
    /// An alias from `tnsnames.ora`, which then says where to connect.
    pub tns: Option<String>,
    /// The folder holding `tnsnames.ora`, `sqlnet.ora` or a wallet.
    pub tns_admin: Option<String>,
    pub role: Option<OracleRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionSpec {
    /// The data source name, for messages and logs.
    pub source: String,
    /// Which database the server is.
    pub driver: crate::Dialect,
    /// A host name, an IP address, or the directory of a Unix socket.
    pub host: String,
    pub port: u16,
    pub database: Option<String>,
    pub user: String,
    pub password: Option<Secret>,
    pub tls: TlsMode,
    /// Extra PEM certificate authorities for [`TlsMode::VerifyFull`].
    pub ca_file: Option<String>,
    pub connect_timeout_secs: u32,
    /// Reach the server through this SSH host.
    pub ssh: Option<SshSpec>,
    pub oracle: Option<OracleSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AccessMode {
    ReadOnly,
    ReadWrite,
}

/// How a statement affects the session, as far as a driver needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatementKind {
    /// Starts a transaction.
    Begin,
    /// Commits or rolls back.
    EndTransaction,
    Savepoint,
    /// Changes a setting that should outlast the statement, such as `search_path`.
    SessionSetting,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TxState {
    /// No explicit transaction: each statement commits by itself.
    Idle,
    Open,
    /// An error inside a transaction. Only a rollback will be accepted.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    pub type_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryResult {
    /// Empty for statements that return no result set.
    pub columns: Vec<Column>,
    /// Values as the server formats them. `None` is SQL `NULL`.
    pub rows: Vec<Vec<Option<String>>>,
    /// How many rows the server sent, including any not in `rows`.
    pub total_rows: u64,
    /// The row count the server reported for a statement without a result set.
    pub affected: Option<u64>,
    /// Values too long to keep whole. Each ends in `…`.
    pub cut_values: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseError {
    /// SQLSTATE, or the vendor's error code.
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    /// 1-based character offset into the statement.
    pub position: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Rows(QueryResult),
    Failed(DatabaseError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    pub exec_id: u64,
    /// The text that was sent to the server.
    pub statement: String,
    /// Product and version.
    pub server: String,
    pub outcome: Outcome,
    pub notices: Vec<String>,
    pub transaction: TxState,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub source: String,
    /// The SQL file this session belongs to.
    pub path: String,
    pub mode: AccessMode,
    pub transaction: TxState,
}

/// A result set the daemon is holding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultInfo {
    pub exec_id: u64,
    pub source: String,
    /// Which SQL an export of these rows should speak.
    pub dialect: crate::Dialect,
    pub path: String,
    pub statement: String,
    pub columns: Vec<Column>,
    /// Rows that can be read.
    pub held_rows: u64,
    /// Rows the server returned, which may be more.
    pub total_rows: u64,
    pub elapsed_ms: u64,
    pub cut_values: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowPage {
    pub offset: u64,
    /// May hold fewer rows than asked for.
    pub rows: Vec<Vec<Option<String>>>,
}

/// Whether a column of this type holds numbers, which are aligned to the right.
pub fn is_numeric_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "int2" | "int4" | "int8" | "numeric" | "float4" | "float8" | "oid"
            // MySQL and MariaDB.
            | "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "float"
            | "double"
            // Oracle.
            | "number" | "binary_float" | "binary_double"
    )
}
