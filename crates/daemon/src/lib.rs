//! The daemon: the single owner of connections and state, shared by all clients.

mod files;

use std::{
    io::Read as _,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result};
use interprocess::local_socket::{
    ListenerOptions,
    tokio::{Listener, Stream, prelude::*},
};
use tokio::{sync::Notify, time::Instant};
use zed_db_proto::{
    ClientKind, Envelope, ErrorCode, ExecuteRequest, PROTOCOL_VERSION, Request, Response, RpcError,
    paths::Paths, read_frame, write_frame,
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

    let state = Arc::new(State {
        token,
        next_exec_id: AtomicU64::new(1),
        clients: AtomicUsize::new(0),
        shutdown: Notify::new(),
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
                if state.clients.load(Ordering::SeqCst) > 0 {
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
    loop {
        let envelope = match read_frame(&mut stream).await {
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
        let result = handle(body, client, state).await;
        write_frame(&mut stream, &Envelope::Response { id, result }).await?;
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

async fn handle(request: Request, client: ClientKind, state: &State) -> Result<Response, RpcError> {
    match request {
        Request::Ping => Ok(Response::Pong),
        Request::Shutdown => Ok(Response::ShuttingDown),
        Request::Execute(execute) => {
            let statement = resolve_statement(&execute).await?;
            let exec_id = state.next_exec_id.fetch_add(1, Ordering::Relaxed);
            // Debug formatting keeps the exact text on one unambiguous line.
            // Phase 1 (E1-07) must redact this: SQL can contain secrets.
            tracing::info!(
                exec_id,
                ?client,
                dialect = ?execute.dialect,
                path = ?execute.path,
                statement = ?statement,
                "execute accepted"
            );
            Ok(Response::Accepted { exec_id, statement })
        }
    }
}

async fn resolve_statement(execute: &ExecuteRequest) -> Result<String, RpcError> {
    if let Some(selection) = &execute.selection
        && !selection.trim().is_empty()
    {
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
