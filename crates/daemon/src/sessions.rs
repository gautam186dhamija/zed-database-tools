//! Open database sessions. Each SQL file has its own, per data source and
//! access mode, so a transaction can span several runs from one file.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::tunnels::Tunnels;
use zed_db_drivers::{Canceller, DriverError, Session, Statement};
use zed_db_proto::{
    AccessMode, ConnectionSpec, CopyDirection, ErrorCode, Outcome, RpcError, SessionInfo, TxState,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub connection: ConnectionSpec,
    pub mode: AccessMode,
    pub path: String,
}

impl Key {
    /// The password is left out, so a session opened after a password prompt is
    /// found again by the next run, which sends none.
    fn new(mut connection: ConnectionSpec, mode: AccessMode, path: String) -> Self {
        connection.password = None;
        Self {
            connection,
            mode,
            path,
        }
    }
}

/// One session and what can be known about it while it is busy.
struct Slot {
    key: Key,
    /// `None` until connected. Held for the whole of a statement.
    session: tokio::sync::Mutex<Option<Session>>,
    transaction: Mutex<Option<TxState>>,
    /// What the session connected with, including any password. Kept in memory
    /// so the catalog can be loaded later over a second connection.
    connected_with: Mutex<Option<ConnectionSpec>>,
    /// A statement changed the schema and the catalog has not caught up.
    schema_changed: AtomicBool,
}

/// What one run asks of a session.
pub struct Work<'a> {
    pub statement: Statement<'a>,
    /// The statement is a `COPY` using this file here.
    pub copy: Option<(CopyDirection, PathBuf)>,
    pub changes_schema: bool,
}

#[derive(Default)]
pub struct Sessions {
    tunnels: Arc<Tunnels>,
    slots: Mutex<Vec<Arc<Slot>>>,
}

pub struct Executed {
    pub server: String,
    pub outcome: Outcome,
    pub notices: Vec<String>,
    pub transaction: TxState,
    /// Set when the catalog may be loaded now: no transaction is open.
    pub catalog_due: Option<CatalogDue>,
}

pub struct CatalogDue {
    pub connection: ConnectionSpec,
    pub schema_changed: bool,
}

impl Sessions {
    pub fn new(tunnels: Arc<Tunnels>) -> Self {
        Self {
            tunnels,
            slots: Mutex::default(),
        }
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        lock(&self.slots)
            .iter()
            .filter_map(|slot| {
                lock(&slot.transaction).map(|transaction| SessionInfo {
                    source: slot.key.connection.source.clone(),
                    path: slot.key.path.clone(),
                    mode: slot.key.mode,
                    transaction,
                })
            })
            .collect()
    }

    /// Whether this file has uncommitted work in a read-write session on this
    /// database.
    pub fn has_open_write(&self, connection: &ConnectionSpec, path: &str) -> bool {
        let wanted = Key::new(connection.clone(), AccessMode::ReadWrite, path.to_owned());
        lock(&self.slots).iter().any(|slot| {
            slot.key == wanted
                && lock(&slot.transaction).is_some_and(|state| state != TxState::Idle)
        })
    }

    /// Whether stopping now would roll something back.
    pub fn has_open_transaction(&self) -> bool {
        self.list()
            .iter()
            .any(|session| session.transaction != TxState::Idle)
    }

    fn slot(&self, key: Key) -> Arc<Slot> {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.iter().find(|slot| slot.key == key) {
            return Arc::clone(slot);
        }
        let slot = Arc::new(Slot {
            key,
            session: tokio::sync::Mutex::new(None),
            transaction: Mutex::new(None),
            connected_with: Mutex::new(None),
            schema_changed: AtomicBool::new(false),
        });
        slots.push(Arc::clone(&slot));
        slot
    }

    /// Runs one statement. `canceller` receives a handle once the statement can
    /// be cancelled.
    pub async fn execute(
        &self,
        connection: ConnectionSpec,
        mode: AccessMode,
        path: String,
        work: Work<'_>,
        canceller: &Mutex<Option<Canceller>>,
    ) -> Result<Executed, RpcError> {
        let slot = self.slot(Key::new(connection.clone(), mode, path));
        let Ok(mut guard) = slot.session.try_lock() else {
            return Err(RpcError::new(
                ErrorCode::Busy,
                "this file's session is still running another statement",
            ));
        };

        let closed = match &mut *guard {
            Some(session) => session.is_closed().await,
            None => false,
        };
        if closed {
            *guard = None;
            let had_transaction = lock(&slot.transaction)
                .take()
                .is_some_and(|state| state != TxState::Idle);
            // Reconnecting silently could run a COMMIT, or the rest of a
            // transaction, in a new session.
            if had_transaction {
                return Err(RpcError::new(
                    ErrorCode::ConnectionLost,
                    "the connection was lost and the open transaction was rolled back; \
                     nothing was run",
                ));
            }
        }
        let session = match &mut *guard {
            Some(session) => session,
            empty => {
                let session = self.tunnels.connect(&connection, mode).await?;
                tracing::info!(source = ?connection.source, ?mode, "connected");
                *lock(&slot.transaction) = Some(TxState::Idle);
                *lock(&slot.connected_with) = Some(connection.clone());
                empty.insert(session)
            }
        };

        *lock(canceller) = Some(session.canceller());
        let Work {
            statement,
            copy,
            changes_schema,
        } = work;
        let result = match &copy {
            Some((direction, file)) => session.copy(statement.sql, *direction, file).await,
            None => session.execute(statement).await,
        };
        *lock(canceller) = None;
        match result {
            Ok(outcome) => {
                *lock(&slot.transaction) = Some(session.transaction());
                let succeeded = matches!(outcome, Outcome::Rows(_));
                if changes_schema && succeeded {
                    slot.schema_changed.store(true, Ordering::SeqCst);
                }
                // Uncommitted changes are invisible to another connection.
                let catalog_due = (session.transaction() == TxState::Idle)
                    .then(|| lock(&slot.connected_with).clone())
                    .flatten()
                    .map(|connection| CatalogDue {
                        connection,
                        schema_changed: slot.schema_changed.swap(false, Ordering::SeqCst),
                    });
                Ok(Executed {
                    catalog_due,
                    server: session.server().to_owned(),
                    outcome,
                    notices: session.take_notices(),
                    transaction: session.transaction(),
                })
            }
            Err(error) => {
                *guard = None;
                *lock(&slot.transaction) = None;
                Err(rpc_error(error))
            }
        }
    }
}

pub fn rpc_error(error: DriverError) -> RpcError {
    let code = match &error {
        DriverError::PasswordRequired => ErrorCode::PasswordRequired,
        DriverError::PasswordRejected(_) => ErrorCode::PasswordRejected,
        DriverError::Catalog(_) => ErrorCode::Io,
        DriverError::Connect(_) => ErrorCode::Connect,
        DriverError::ConnectionLost(_) => ErrorCode::ConnectionLost,
    };
    RpcError::new(code, error.to_string())
}

/// The data behind these locks stays valid even if a holder panicked.
pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
