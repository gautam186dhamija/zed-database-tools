//! Open database sessions. Each SQL file has its own, per data source and
//! access mode, so a transaction can span several runs from one file.

use std::sync::{Arc, Mutex, PoisonError};

use zed_db_drivers::{
    DriverError,
    postgres::{Canceller, Session, Statement},
};
use zed_db_proto::{
    AccessMode, ConnectionSpec, ErrorCode, Outcome, RpcError, SessionInfo, TxState,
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
}

#[derive(Default)]
pub struct Sessions {
    slots: Mutex<Vec<Arc<Slot>>>,
}

pub struct Executed {
    pub server: String,
    pub outcome: Outcome,
    pub notices: Vec<String>,
    pub transaction: TxState,
}

impl Sessions {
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
        statement: Statement<'_>,
        canceller: &Mutex<Option<Canceller>>,
    ) -> Result<Executed, RpcError> {
        let slot = self.slot(Key::new(connection.clone(), mode, path));
        let Ok(mut guard) = slot.session.try_lock() else {
            return Err(RpcError::new(
                ErrorCode::Busy,
                "this file's session is still running another statement",
            ));
        };

        if guard.as_ref().is_some_and(Session::is_closed) {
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
                let session = Session::connect(&connection, mode)
                    .await
                    .map_err(rpc_error)?;
                tracing::info!(source = ?connection.source, ?mode, "connected");
                *lock(&slot.transaction) = Some(TxState::Idle);
                empty.insert(session)
            }
        };

        *lock(canceller) = Some(session.canceller());
        let result = session.execute(statement).await;
        *lock(canceller) = None;
        match result {
            Ok(outcome) => {
                *lock(&slot.transaction) = Some(session.transaction());
                Ok(Executed {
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

fn rpc_error(error: DriverError) -> RpcError {
    let code = match &error {
        DriverError::PasswordRequired => ErrorCode::PasswordRequired,
        DriverError::Connect(_) => ErrorCode::Connect,
        DriverError::ConnectionLost(_) => ErrorCode::ConnectionLost,
    };
    RpcError::new(code, error.to_string())
}

/// The data behind these locks stays valid even if a holder panicked.
pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
