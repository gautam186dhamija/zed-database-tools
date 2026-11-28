//! Database drivers. Only PostgreSQL exists so far.

pub mod postgres;
mod tls;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("the server requires a password")]
    PasswordRequired,
    /// Wrong password, or wrong user.
    #[error("cannot connect: {0}")]
    PasswordRejected(String),
    #[error("cannot connect: {0}")]
    Connect(String),
    #[error("cannot read the schema: {0}")]
    Catalog(String),
    /// The session can no longer be used and must be discarded.
    #[error("the database connection was lost: {0}")]
    ConnectionLost(String),
}
