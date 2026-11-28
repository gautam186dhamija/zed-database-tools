//! Database drivers: PostgreSQL, MySQL or MariaDB, and Oracle.

pub mod mysql;
pub mod oracle;
pub mod postgres;
mod session;
mod tls;

pub use session::{Canceller, Session};
use zed_db_proto::StatementKind;

/// Longest value kept, in bytes.
const MAX_VALUE_LEN: usize = 1024 * 1024;
/// Once a row's values add up to this, the rest are cut short, so that any one
/// row fits in a reply.
const MAX_ROW_BYTES: usize = 8 * 1024 * 1024;
const SHORT_VALUE_LEN: usize = 4096;
const MAX_NOTICES: usize = 100;

pub struct Statement<'a> {
    pub sql: &'a str,
    pub kind: StatementKind,
    pub max_rows: usize,
    /// Stop keeping rows once their values add up to this.
    pub max_bytes: usize,
}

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

/// Collects the rows to keep, within the statement's limits.
struct Kept<'a> {
    statement: &'a Statement<'a>,
    bytes: usize,
}

impl<'a> Kept<'a> {
    fn new(statement: &'a Statement<'a>) -> Self {
        Self {
            statement,
            bytes: 0,
        }
    }

    /// Counts a row the server sent, and keeps it if there is room. `value`
    /// reads the value in one column.
    fn row<E>(
        &mut self,
        result: &mut zed_db_proto::QueryResult,
        columns: usize,
        mut value: impl FnMut(usize) -> Result<Option<String>, E>,
    ) -> Result<(), E> {
        result.total_rows += 1;
        // Excess rows are still read, to keep the connection usable.
        if result.rows.len() >= self.statement.max_rows || self.bytes >= self.statement.max_bytes {
            return Ok(());
        }
        let mut values = Vec::with_capacity(columns);
        let mut row_bytes = 0;
        for index in 0..columns {
            let limit = if row_bytes < MAX_ROW_BYTES {
                MAX_VALUE_LEN
            } else {
                SHORT_VALUE_LEN
            };
            let value = value(index)?.map(|value| {
                result.cut_values += u64::from(value.len() > limit);
                shorten(value, limit)
            });
            let size = value.as_ref().map_or(1, String::len);
            row_bytes += size;
            self.bytes += size;
            values.push(value);
        }
        result.rows.push(values);
        Ok(())
    }
}

fn shorten(mut value: String, limit: usize) -> String {
    if value.len() > limit {
        let mut end = limit;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
        value.push('…');
        value.shrink_to_fit();
    }
    value
}
