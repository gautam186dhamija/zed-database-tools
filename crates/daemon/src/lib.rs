//! The daemon: the single owner of connections and state, shared by all clients.

mod catalogs;
mod files;
mod history;
mod results;
mod sessions;
mod tunnels;

use std::{
    io::Read as _,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};
use interprocess::local_socket::{
    ListenerOptions,
    tokio::{Listener, Stream, prelude::*},
};
use tokio::{io::AsyncReadExt as _, sync::Notify, time::Instant};
use zed_db_drivers::{Canceller, Statement};
use zed_db_proto::{
    AccessMode, ClientKind, Dialect, Envelope, ErrorCode, ExecuteRequest, Execution, HistoryEntry,
    HistoryResult, Outcome, PROTOCOL_VERSION, Parameters, Request, Response, ResultInfo, RpcError,
    paths::Paths, read_frame, write_frame,
};

use crate::{
    catalogs::Catalogs,
    results::Results,
    sessions::{Sessions, Work, lock},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SQL_FILE_LEN: u64 = 10 * 1024 * 1024;

pub struct Options {
    pub paths: Paths,
    /// Exit after this long with no connected clients.
    pub idle_timeout: Duration,
    /// Leave the starting terminal's session, so closing it does not kill the daemon.
    pub detach: bool,
}

struct State {
    token: String,
    next_exec_id: AtomicU64,
    clients: AtomicUsize,
    shutdown: Notify,
    sessions: Sessions,
    tunnels: Arc<tunnels::Tunnels>,
    catalogs: Arc<Catalogs>,
    results: Results,
    history: history::History,
}

/// Runs until shut down or idle. Returns immediately if another daemon is
/// already running for the same paths.
pub fn run(options: Options) -> Result<()> {
    if options.detach {
        detach();
    }
    let paths = &options.paths;
    files::create_private_dir(&paths.runtime_dir)?;
    files::create_private_dir(&paths.state_dir)?;

    // Holding this lock is what makes this process *the* daemon.
    let Some(_lock) = files::acquire_lock(&paths.lock())? else {
        return Ok(());
    };
    init_logging(paths)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve(&options));
    if let Err(error) = &result {
        tracing::error!("daemon failed: {error:#}");
    }
    result
}

async fn serve(options: &Options) -> Result<()> {
    let paths = &options.paths;
    let token = new_token()?;
    // Written before the socket exists, so any client that can connect reads
    // the token belonging to this daemon.
    files::write_private(&paths.token(), &token)?;

    // We hold the lock, so a leftover socket file belongs to a dead daemon.
    #[cfg(unix)]
    files::remove_if_exists(&paths.socket())?;

    let listener = ListenerOptions::new()
        .name(paths.socket_name()?)
        .create_tokio()
        .with_context(|| format!("cannot listen on {}", paths.socket().display()))?;
    #[cfg(unix)]
    files::restrict_to_owner(&paths.socket(), 0o600)?;

    let tunnels = Arc::new(tunnels::Tunnels::default());
    let state = Arc::new(State {
        token,
        next_exec_id: AtomicU64::new(1),
        clients: AtomicUsize::new(0),
        shutdown: Notify::new(),
        sessions: Sessions::new(Arc::clone(&tunnels)),
        catalogs: Arc::new(Catalogs::new(
            paths.state_dir.join("catalog"),
            Arc::clone(&tunnels),
        )),
        tunnels,
        results: Results::default(),
        history: history::History::new(paths.state_dir.join("history.jsonl")),
    });
    tracing::info!(pid = std::process::id(), "daemon started");

    // Accepting has its own task so that the timer below never cancels an
    // `accept` midway, which is not known to be safe on every platform.
    let accepting = tokio::spawn(accept_clients(listener, Arc::clone(&state)));

    let mut idle_since = Instant::now();
    let mut idle_check = tokio::time::interval(Duration::from_millis(500));
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        tokio::select! {
            _ = idle_check.tick() => {
                // Exiting would silently roll back an open transaction.
                if state.clients.load(Ordering::SeqCst) > 0 || state.sessions.has_open_transaction() {
                    idle_since = Instant::now();
                } else if idle_since.elapsed() >= options.idle_timeout {
                    tracing::info!("idle timeout reached");
                    break;
                }
            }
            () = state.shutdown.notified() => break,
            _ = &mut interrupted => break,
        }
    }
    accepting.abort();
    // `ssh` processes must not outlive the daemon.
    state.tunnels.close_all().await;

    #[cfg(unix)]
    files::remove_if_exists(&paths.socket())?;
    tracing::info!("daemon stopped");
    Ok(())
}

async fn accept_clients(listener: Listener, state: Arc<State>) {
    loop {
        match listener.accept().await {
            Ok(stream) => {
                let state = Arc::clone(&state);
                state.clients.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Err(error) = serve_client(stream, &state).await {
                        tracing::warn!("client connection failed: {error:#}");
                    }
                    state.clients.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(error) => {
                tracing::warn!("accept failed: {error}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn serve_client(mut stream: Stream, state: &State) -> Result<()> {
    let Some(client) = handshake(&mut stream, state).await? else {
        return Ok(());
    };
    // `&Stream` reads and writes, which lets both happen while a statement runs.
    let (mut receive, mut send) = (&stream, &stream);
    loop {
        let envelope = match read_frame(&mut receive).await {
            Ok(envelope) => envelope,
            Err(zed_db_proto::FrameError::Io(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let Envelope::Request { id, body } = envelope else {
            anyhow::bail!("expected a request");
        };
        let shutting_down = body == Request::Shutdown;
        let canceller = std::sync::Mutex::new(None);
        let handling = handle(body, client, state, &canceller);
        tokio::pin!(handling);
        // A client waits for each reply, so anything arriving now, including
        // the end of the stream, means it gave up: for example, a stopped task.
        let mut abandoned = [0_u8; 1];
        let result = tokio::select! {
            result = &mut handling => result,
            _ = receive.read(&mut abandoned) => {
                // Taken out first: the lock must not be held while cancelling.
                let running = lock(&canceller).take();
                if let Some(running) = running {
                    tracing::info!(request = id, "client left; cancelling its statement");
                    running.cancel().await;
                }
                // Finish anyway, so the session is left in a known state.
                let _ = handling.await;
                return Ok(());
            }
        };
        write_frame(&mut send, &Envelope::Response { id, result }).await?;
        if shutting_down {
            state.shutdown.notify_one();
            return Ok(());
        }
    }
}

/// Returns `None` when the client was rejected.
async fn handshake(stream: &mut Stream, state: &State) -> Result<Option<ClientKind>> {
    let hello = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(stream))
        .await
        .context("handshake timed out")??;
    let Envelope::Hello {
        protocol,
        token,
        client,
    } = hello
    else {
        anyhow::bail!("first message was not a handshake");
    };

    // The token is checked first so unauthenticated peers learn nothing else.
    let rejection = if !constant_time_eq(token.as_bytes(), state.token.as_bytes()) {
        Some(RpcError::new(ErrorCode::Unauthorized, "invalid token"))
    } else if protocol != PROTOCOL_VERSION {
        Some(RpcError::new(
            ErrorCode::VersionMismatch,
            format!("daemon speaks protocol {PROTOCOL_VERSION}, client speaks {protocol}"),
        ))
    } else {
        None
    };
    if let Some(error) = rejection {
        tracing::warn!(?client, "rejected client: {error}");
        write_frame(stream, &Envelope::Rejected(error)).await?;
        return Ok(None);
    }

    let ack = Envelope::HelloAck {
        daemon_version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
    };
    write_frame(stream, &ack).await?;
    Ok(Some(client))
}

async fn handle(
    request: Request,
    client: ClientKind,
    state: &State,
    canceller: &std::sync::Mutex<Option<Canceller>>,
) -> Result<Response, RpcError> {
    match request {
        Request::Ping => Ok(Response::Pong),
        Request::Shutdown => Ok(Response::ShuttingDown),
        Request::Sessions => Ok(Response::Sessions(state.sessions.list())),
        Request::Catalog {
            key,
            known_revision,
        } => Ok(Response::Catalog(
            state.catalogs.reply(&key, known_revision),
        )),
        Request::Results => Ok(Response::Results(state.results.list())),
        Request::Rows {
            exec_id,
            offset,
            limit,
        } => Ok(Response::Rows(state.results.page(exec_id, offset, limit))),
        Request::History {
            source,
            search,
            limit,
        } => Ok(Response::History(state.history.find(
            source.as_deref(),
            &search,
            usize::try_from(limit).unwrap_or(usize::MAX),
        ))),
        Request::RefreshCatalog(connection) => state
            .catalogs
            .refresh(&connection)
            .await
            .map(|relations| Response::CatalogRefreshed { relations }),
        Request::Execute(request) => execute(*request, client, state, canceller).await,
    }
}

/// Whether the server answered a request for a plan with one.
fn has_plan(outcome: &Outcome) -> bool {
    match outcome {
        // MySQL says this where it cannot draw a statement's tree.
        Outcome::Rows(result) => !result.rows.iter().flatten().any(|value| {
            value
                .as_deref()
                .is_some_and(|text| text.contains("<not executable by iterator executor>"))
        }),
        Outcome::Failed(_) => false,
    }
}

/// Logs never contain SQL, values or server messages: any of them can hold secrets.
async fn execute(
    request: ExecuteRequest,
    client: ClientKind,
    state: &State,
    canceller: &std::sync::Mutex<Option<Canceller>>,
) -> Result<Response, RpcError> {
    // The guard and the splitter must read the text as the server will.
    if request.dialect != request.connection.driver {
        return Err(RpcError::new(
            ErrorCode::Unsupported,
            "the file's SQL language does not match the data source's database",
        ));
    }
    // The MCP server only ever asks to read; this holds if it ever did not.
    if client == ClientKind::Mcp && request.mode != AccessMode::ReadOnly {
        return Err(RpcError::new(ErrorCode::ReadOnly, "agents may only read"));
    }
    let mut statement = resolve_statement(&request).await?;
    let written = statement.clone();
    // An agent cannot leave its statements unrecorded.
    let record = request.record || client == ClientKind::Mcp;
    let origin = match client {
        ClientKind::Mcp => format!(
            "agent {}",
            request.path.strip_prefix("mcp://").unwrap_or_default()
        ),
        ClientKind::Tui | ClientKind::Cli | ClientKind::Lsp => "you".to_owned(),
    };
    // Filled in first, so everything below judges what will really run.
    if request.parameters != Parameters::AsWritten {
        let names = zed_db_sql_assist::parameter_names(&statement, request.dialect);
        if !names.is_empty() {
            let values = match &request.parameters {
                Parameters::Filled {
                    statement: asked,
                    values,
                } if *asked == statement => values,
                _ => return Ok(Response::NeedsParameters { statement, names }),
            };
            let values: Vec<(String, String)> = values
                .iter()
                .map(|(name, value)| (name.clone(), value.expose().to_owned()))
                .collect();
            statement = zed_db_sql_assist::fill(&statement, request.dialect, &values)
                .map_err(|why| RpcError::new(ErrorCode::Parameters, why))?;
        }
    }
    // What to send: the statement itself, or ways to ask for its plan.
    let mut attempts = if request.explain {
        if request.mode != AccessMode::ReadOnly {
            return Err(RpcError::new(
                ErrorCode::Unsupported,
                "a plan is shown by a read-only run",
            ));
        }
        zed_db_sql_assist::explain_statements(&statement, request.dialect)
            .map_err(|why| RpcError::new(ErrorCode::Unsupported, why))?
    } else {
        vec![statement]
    };
    let mut statement = attempts.remove(0);
    let classification = zed_db_sql_assist::classify(&statement, request.dialect);
    let exec_id = state.next_exec_id.fetch_add(1, Ordering::Relaxed);
    let source = request.connection.source.clone();
    let source_name = source.clone();
    let path = request.path.clone();
    let reply_rows = usize::try_from(request.max_rows).unwrap_or(usize::MAX);
    let mode = request.mode;
    tracing::info!(exec_id, ?client, ?source, ?mode, "execute");

    if mode == AccessMode::ReadOnly
        && let Some(reason) = &classification.read_only_violation
    {
        tracing::info!(exec_id, "refused by the read-only guard");
        return Err(RpcError::new(
            ErrorCode::ReadOnly,
            format!("blocked in a read-only session: {reason}"),
        ));
    }

    // A read-only run has its own session, which would not see the transaction:
    // better to say so than to look as if its work were gone.
    if mode == AccessMode::ReadOnly
        && state
            .sessions
            .has_open_write(&request.connection, &request.path)
    {
        return Err(RpcError::new(
            ErrorCode::TransactionOpen,
            "this file has an open read-write transaction, and this run is read-only. Finish \
             it first: run COMMIT or ROLLBACK with \"Database: run statement (allow writing)\"",
        ));
    }
    // Checked before connecting, so nothing has happened when a person is asked.
    if mode == AccessMode::ReadWrite
        && let Some(reason) = classification.every_row
        && request.confirmed.as_deref() != Some(statement.as_str())
    {
        tracing::info!(exec_id, "waiting for confirmation");
        return Ok(Response::Confirm {
            statement,
            reason: reason.to_owned(),
        });
    }

    // The path was chosen for the statement confirmed with it, and no other.
    let copy = match classification.copy {
        None => None,
        Some(direction) => {
            let file = request
                .copy_file
                .filter(|_| request.confirmed.as_deref() == Some(statement.as_str()));
            let Some(file) = file else {
                return Ok(Response::NeedsFile {
                    statement,
                    direction,
                });
            };
            let file = PathBuf::from(file);
            if !file.is_absolute() {
                return Err(RpcError::new(
                    ErrorCode::Io,
                    "the file for COPY must be an absolute path",
                ));
            }
            Some((direction, file))
        }
    };

    let started = Instant::now();
    let mut connection = request.connection;
    let executed = loop {
        // Only a plan has another way to ask.
        let again = (!attempts.is_empty()).then(|| connection.clone());
        let executed = state
            .sessions
            .execute(
                connection,
                mode,
                path.clone(),
                Work {
                    statement: Statement {
                        sql: &statement,
                        kind: classification.kind,
                        max_rows: results::MAX_ROWS,
                        max_bytes: results::MAX_BYTES,
                    },
                    copy: copy.clone(),
                    changes_schema: matches!(
                        classification.verb.as_str(),
                        "CREATE"
                            | "ALTER"
                            | "DROP"
                            | "RENAME"
                            | "COMMENT"
                            | "GRANT"
                            | "REVOKE"
                            | "DO"
                            | "CALL"
                    ),
                },
                canceller,
            )
            .await
            .inspect_err(|error| tracing::warn!(exec_id, code = ?error.code, "execute failed"))?;
        match again {
            Some(next) if !has_plan(&executed.outcome) => {
                connection = next;
                statement = attempts.remove(0);
            }
            _ => break executed,
        }
    };
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match &executed.outcome {
        Outcome::Rows(rows) => {
            tracing::info!(exec_id, rows = rows.total_rows, elapsed_ms, "succeeded");
        }
        Outcome::Failed(error) => {
            tracing::info!(exec_id, code = ?error.code, elapsed_ms, "statement failed");
        }
    }
    if record {
        let entry = HistoryEntry {
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
            source: source_name.clone(),
            origin,
            mode,
            statement: history::kept(&written),
            result: match &executed.outcome {
                Outcome::Rows(rows) => {
                    HistoryResult::Rows(rows.affected.unwrap_or(rows.total_rows))
                }
                Outcome::Failed(error) => HistoryResult::Failed(error.code.clone()),
            },
            elapsed_ms,
        };
        // A full disk must not make a statement that ran look as if it failed.
        if let Err(error) = state.history.add(&entry) {
            tracing::warn!(exec_id, "cannot record the statement: {error:#}");
        }
    }
    if let Some(due) = executed.catalog_due {
        state
            .catalogs
            .refresh_later(due.connection, due.schema_changed);
    }
    let mut outcome = executed.outcome;
    if let Outcome::Rows(rows) = &mut outcome
        && !rows.columns.is_empty()
    {
        // The reply carries the first rows; the grid reads the rest.
        let replied = results::fitting(&rows.rows, reply_rows, results::MAX_PAGE_BYTES);
        let held = std::mem::take(&mut rows.rows);
        rows.rows = held[..replied].to_vec();
        let info = ResultInfo {
            exec_id,
            source: source_name,
            dialect: request.dialect,
            path,
            statement: statement.clone(),
            columns: rows.columns.clone(),
            held_rows: held.len() as u64,
            total_rows: rows.total_rows,
            cut_values: rows.cut_values,
            elapsed_ms,
        };
        // What an agent reads must not replace what the person is looking at.
        if client != ClientKind::Mcp {
            state.results.add(info, held);
        }
    }
    Ok(Response::Executed(Box::new(Execution {
        exec_id,
        statement,
        server: executed.server,
        outcome,
        notices: executed.notices,
        transaction: executed.transaction,
        elapsed_ms,
    })))
}

async fn resolve_statement(execute: &ExecuteRequest) -> Result<String, RpcError> {
    if let Some(selection) = &execute.selection
        && !selection.trim().is_empty()
    {
        // Oracle's `/` ends a block for SQL*Plus; the server must not see it.
        if execute.dialect == Dialect::Oracle
            && let [only] = &zed_db_sql_assist::split(selection, execute.dialect)[..]
        {
            return Ok(selection[only.clone()].to_owned());
        }
        return Ok(selection.clone());
    }
    let path = execute.path.clone();
    let text = tokio::task::spawn_blocking(move || read_sql_file(&path))
        .await
        .map_err(|error| RpcError::new(ErrorCode::Io, error.to_string()))?
        .map_err(|error| {
            RpcError::new(
                ErrorCode::Io,
                format!("cannot read {}: {error}", execute.path),
            )
        })?;
    zed_db_sql_assist::statement_at(&text, execute.row, execute.column, execute.dialect)
        .map(str::to_owned)
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::NoStatement,
                format!("no statement at line {}", execute.row),
            )
        })
}

fn read_sql_file(path: &str) -> std::io::Result<String> {
    let file = std::fs::File::open(path)?;
    // A FIFO or device could block forever or never end.
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    file.take(MAX_SQL_FILE_LEN + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_SQL_FILE_LEN {
        return Err(std::io::Error::other("file is larger than 10 MB"));
    }
    Ok(text)
}

fn new_token() -> Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no randomness: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn init_logging(paths: &Paths) -> Result<()> {
    let log = files::open_private_append(&paths.daemon_log())?;
    tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(log))
        .with_ansi(false)
        .try_init()
        .map_err(|error| anyhow::anyhow!("cannot start logging: {error}"))
}

#[cfg(unix)]
fn detach() {
    // Fails only if we already lead a process group, which is harmless.
    let _ = rustix::process::setsid();
}

/// On Windows the client detaches the daemon through process creation flags.
#[cfg(not(unix))]
fn detach() {}
