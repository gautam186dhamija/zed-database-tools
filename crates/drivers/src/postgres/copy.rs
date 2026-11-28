//! `COPY` between a table and a file on this machine. The file's path comes
//! from the person running the statement, never from the SQL.

use std::{
    path::{Path, PathBuf},
    pin::pin,
};

use bytes::{Bytes, BytesMut};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncReadExt as _, AsyncWriteExt as _},
};
use zed_db_proto::{CopyDirection, DatabaseError, Outcome, QueryResult, StatementKind};

use super::{Session, database_error, lost};
use crate::DriverError;

const CHUNK: usize = 64 * 1024;

/// What can go wrong while the statement itself is running.
enum Failure {
    /// The local file; the server's side is abandoned.
    File(String),
    Server(tokio_postgres::Error),
}

impl From<tokio_postgres::Error> for Failure {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Server(error)
    }
}

/// An export in progress, removed unless it is renamed into place.
struct Partial(Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Err(error) = std::fs::remove_file(path)
        {
            tracing::warn!("cannot remove an unfinished export: {error}");
        }
    }
}

impl Session {
    /// Runs `COPY … TO STDOUT` into `file`, or `COPY … FROM STDIN` out of it.
    /// An export replaces `file` only once all of it has arrived.
    pub async fn copy(
        &mut self,
        sql: &str,
        direction: CopyDirection,
        file: &Path,
    ) -> Result<Outcome, DriverError> {
        self.take_notices();
        let wrapped = self.guard(StatementKind::Other).await?;
        let copied = match direction {
            CopyDirection::ToFile => self.export(sql, file).await,
            CopyDirection::FromFile => self.import(sql, file).await,
        };
        self.release(wrapped).await?;
        let outcome = match copied {
            Ok((affected, note)) => {
                // The session holds the receiver.
                let _ = self.notify.send(note);
                Outcome::Rows(QueryResult {
                    columns: Vec::new(),
                    rows: Vec::new(),
                    total_rows: 0,
                    affected,
                    cut_values: 0,
                })
            }
            Err(Failure::File(message)) => Outcome::Failed(DatabaseError {
                code: "file".into(),
                message,
                detail: None,
                hint: None,
                position: None,
            }),
            Err(Failure::Server(error)) => match database_error(&error) {
                Some(error) if !self.client.is_closed() => Outcome::Failed(error),
                _ => return Err(lost(error)),
            },
        };
        self.transaction = self.probe_transaction().await?;
        Ok(outcome)
    }

    async fn export(&self, sql: &str, file: &Path) -> Result<(Option<u64>, String), Failure> {
        let failed = |error: std::io::Error| {
            Failure::File(format!("cannot write {}: {error}", file.display()))
        };
        if file.exists() && !file.is_file() {
            return Err(Failure::File(format!(
                "{} is not a regular file",
                file.display()
            )));
        }
        let mut name = file.as_os_str().to_owned();
        name.push(format!(".zed-db-{}.part", std::process::id()));
        let partial = PathBuf::from(name);
        let mut options = OpenOptions::new();
        // Never through a file or link already there, and private: it is data.
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut output = options.open(&partial).await.map_err(failed)?;
        let mut guard = Partial(Some(partial.clone()));

        let mut stream = pin!(self.client.copy_out(sql).await?);
        let mut bytes = 0_u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            bytes += chunk.len() as u64;
            output.write_all(&chunk).await.map_err(failed)?;
        }
        output.flush().await.map_err(failed)?;
        drop(output);
        tokio::fs::rename(&partial, file).await.map_err(failed)?;
        guard.0 = None;
        Ok((None, format!("Wrote {bytes} bytes to {}", file.display())))
    }

    async fn import(&self, sql: &str, file: &Path) -> Result<(Option<u64>, String), Failure> {
        let failed = |error: std::io::Error| {
            Failure::File(format!("cannot read {}: {error}", file.display()))
        };
        let mut input = File::open(file).await.map_err(failed)?;
        if !input.metadata().await.map_err(failed)?.is_file() {
            return Err(Failure::File(format!(
                "{} is not a regular file",
                file.display()
            )));
        }
        // Dropped without `finish`, the server abandons the whole `COPY`.
        let mut sink = pin!(self.client.copy_in::<_, Bytes>(sql).await?);
        loop {
            let mut chunk = BytesMut::with_capacity(CHUNK);
            if input.read_buf(&mut chunk).await.map_err(failed)? == 0 {
                break;
            }
            sink.send(chunk.freeze()).await?;
        }
        let rows = sink.finish().await?;
        Ok((Some(rows), format!("Read {}", file.display())))
    }
}
