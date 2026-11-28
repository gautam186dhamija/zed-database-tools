//! A session on any supported database.

use std::path::Path;

use zed_db_proto::{
    AccessMode, Catalog, ConnectionSpec, CopyDirection, DatabaseError, Dialect, Outcome, TxState,
};

use crate::{DriverError, Statement, mysql, oracle, postgres};

pub enum Session {
    Postgres(Box<postgres::Session>),
    MySql(Box<mysql::Session>),
    Oracle(Box<oracle::Session>),
}

/// Cancels the running statement from another task.
#[derive(Clone)]
pub enum Canceller {
    Postgres(postgres::Canceller),
    MySql(mysql::Canceller),
    Oracle(oracle::Canceller),
}

impl Canceller {
    pub async fn cancel(&self) {
        match self {
            Self::Postgres(canceller) => canceller.cancel().await,
            Self::MySql(canceller) => canceller.cancel().await,
            Self::Oracle(canceller) => canceller.cancel().await,
        }
    }
}

/// Calls the same method on whichever driver the session uses.
macro_rules! each {
    ($session:expr, $driver:ident => $call:expr) => {
        match $session {
            Session::Postgres($driver) => $call,
            Session::MySql($driver) => $call,
            Session::Oracle($driver) => $call,
        }
    };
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
        match spec.driver {
            Dialect::Postgres => postgres::Session::connect_through(spec, forwarded, mode)
                .await
                .map(|session| Self::Postgres(Box::new(session))),
            Dialect::MySql => mysql::Session::connect_through(spec, forwarded, mode)
                .await
                .map(|session| Self::MySql(Box::new(session))),
            Dialect::Oracle => oracle::Session::connect_through(spec, forwarded, mode)
                .await
                .map(|session| Self::Oracle(Box::new(session))),
        }
    }

    pub fn server(&self) -> &str {
        each!(self, session => session.server())
    }

    pub fn transaction(&self) -> TxState {
        each!(self, session => session.transaction())
    }

    /// Whether the connection is known to be gone.
    pub async fn is_closed(&mut self) -> bool {
        match self {
            Self::Postgres(session) => session.is_closed(),
            Self::MySql(session) => session.is_closed().await,
            Self::Oracle(session) => session.is_closed().await,
        }
    }

    pub fn canceller(&self) -> Canceller {
        match self {
            Self::Postgres(session) => Canceller::Postgres(session.canceller()),
            Self::MySql(session) => Canceller::MySql(session.canceller()),
            Self::Oracle(session) => Canceller::Oracle(session.canceller()),
        }
    }

    /// Messages the server sent while the last statement ran.
    pub fn take_notices(&mut self) -> Vec<String> {
        each!(self, session => session.take_notices())
    }

    /// Runs one statement. An `Err` means the session is unusable; a statement
    /// the server rejected is an [`Outcome::Failed`].
    pub async fn execute(&mut self, statement: Statement<'_>) -> Result<Outcome, DriverError> {
        each!(self, session => session.execute(statement).await)
    }

    /// A `COPY` between the database and a file here. Only PostgreSQL has it.
    pub async fn copy(
        &mut self,
        sql: &str,
        direction: CopyDirection,
        file: &Path,
    ) -> Result<Outcome, DriverError> {
        match self {
            Self::Postgres(session) => session.copy(sql, direction, file).await,
            Self::MySql(_) | Self::Oracle(_) => Ok(Outcome::Failed(DatabaseError {
                code: "client".into(),
                message: "COPY works only with PostgreSQL".into(),
                detail: None,
                hint: None,
                position: None,
            })),
        }
    }

    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        each!(self, session => session.catalog().await)
    }
}
