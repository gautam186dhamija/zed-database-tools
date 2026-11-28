//! Database drivers. Only PostgreSQL exists so far.

pub mod postgres;
mod tls;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("the server requires a password")]
    PasswordRequired,
    #[error("cannot connect: {0}")]
    Connect(String),
    /// The session can no longer be used and must be discarded.
    #[error("the database connection was lost: {0}")]
    ConnectionLost(String),
}
