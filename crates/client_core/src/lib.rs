//! Connects to the daemon, starting it when necessary.

pub mod access;
pub mod oracle;
pub mod safe_text;
pub mod secrets;
pub mod settings;
pub mod tasks;
pub mod trust;

use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use interprocess::local_socket::tokio::{Stream, prelude::*};
use zed_db_proto::{
    ClientKind, Envelope, ErrorCode, PROTOCOL_VERSION, Request, Response, RpcError, paths::Paths,
    read_frame, write_frame,
};

const START_TIMEOUT: Duration = Duration::from_secs(5);
const RESPAWN_AFTER: Duration = Duration::from_millis(750);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Client {
    stream: Stream,
    next_id: u64,
    pub daemon_version: String,
    pub daemon_pid: u32,
}

impl Client {
    /// Connects to a running daemon. `Ok(None)` means none is listening.
    pub async fn connect(paths: &Paths, kind: ClientKind) -> Result<Option<Self>> {
        Self::connect_as(paths, kind, PROTOCOL_VERSION).await
    }

    /// Connects even to a daemon from an older release, which understands
    /// nothing but [`Request::Shutdown`]. Also returns its protocol version.
    pub async fn connect_to_stop(paths: &Paths) -> Result<Option<(Self, u32)>> {
        let mut protocol = PROTOCOL_VERSION;
        loop {
            match Self::connect_as(paths, ClientKind::Cli, protocol).await {
                Ok(client) => return Ok(client.map(|client| (client, protocol))),
                Err(error) => {
                    let mismatch = error
                        .downcast_ref::<RpcError>()
                        .is_some_and(|error| error.code == ErrorCode::VersionMismatch);
                    if !mismatch || protocol == 1 {
                        return Err(error);
                    }
                    protocol -= 1;
                }
            }
        }
    }

    async fn connect_as(paths: &Paths, kind: ClientKind, protocol: u32) -> Result<Option<Self>> {
        let Ok(mut stream) = Stream::connect(paths.socket_name()?).await else {
            return Ok(None);
        };
        // Read only after connecting: see the ordering note in the daemon.
        let token = std::fs::read_to_string(paths.token()).context("cannot read daemon token")?;
        let hello = Envelope::Hello {
            protocol,
            token,
            client: kind,
        };
        let reply = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            write_frame(&mut stream, &hello).await?;
            read_frame(&mut stream).await
        })
        .await
        .context("daemon did not answer the handshake")??;

        match reply {
            Envelope::HelloAck {
                daemon_version,
                pid,
            } => Ok(Some(Self {
                stream,
                next_id: 1,
                daemon_version,
                daemon_pid: pid,
            })),
            Envelope::Rejected(error) => {
                let advice = if error.code == ErrorCode::VersionMismatch {
                    "the running daemon is from another version: run `zed-db daemon stop`".into()
                } else {
                    format!(
                        "daemon rejected the connection (its process id is in {})",
                        paths.lock().display()
                    )
                };
                Err(anyhow::Error::new(error).context(advice))
            }
            _ => anyhow::bail!("unexpected handshake reply"),
        }
    }

    /// Like [`Client::connect`], launching `executable daemon run` if needed.
    pub async fn connect_or_start(
        paths: &Paths,
        kind: ClientKind,
        executable: &Path,
    ) -> Result<Self> {
        if let Some(client) = Self::connect(paths, kind).await? {
            return Ok(client);
        }
        let started = Instant::now();
        let mut spawned: Option<Instant> = None;
        let mut delay = Duration::from_millis(10);
        while started.elapsed() < START_TIMEOUT {
            // Retried because a daemon that is still exiting holds the lock,
            // making our first replacement give up.
            if spawned.is_none_or(|at| at.elapsed() >= RESPAWN_AFTER) {
                spawn_daemon(executable)?;
                spawned = Some(Instant::now());
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_millis(100));
            if let Some(client) = Self::connect(paths, kind).await? {
                return Ok(client);
            }
        }
        anyhow::bail!(
            "daemon did not start within {START_TIMEOUT:?}; see {}",
            paths.daemon_log().display()
        )
    }

    pub async fn request(&mut self, body: Request) -> Result<Response> {
        let id = self.next_id;
        self.next_id += 1;
        write_frame(&mut self.stream, &Envelope::Request { id, body }).await?;
        match read_frame(&mut self.stream).await? {
            Envelope::Response {
                id: reply_id,
                result,
            } if reply_id == id => result.map_err(|error: RpcError| error.into()),
            _ => anyhow::bail!("unexpected reply from daemon"),
        }
    }
}

fn spawn_daemon(executable: &Path) -> Result<()> {
    let mut command = Command::new(executable);
    command
        .args(["daemon", "run", "--detach"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Do not keep the caller's directory in use.
    command.current_dir(std::env::temp_dir());
    oracle::prepare(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        keep_std_handles_private()?;
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot start {}", executable.display()))?;
    // Reap it if it exits while we are still running.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Windows hands every inheritable handle to a child, even when its stdio is
/// redirected. A daemon holding our output pipes would leave whoever reads them
/// (a Zed task, or the editor talking to the language server) waiting until the
/// daemon exits. Children given `Stdio::inherit` are unaffected: the standard
/// library duplicates the handle for them.
#[cfg(windows)]
#[allow(unsafe_code)]
fn keep_std_handles_private() -> Result<()> {
    use std::os::windows::io::{AsRawHandle as _, RawHandle};
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    let handles: [RawHandle; 3] = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        // A process without a console or redirection has no such handle.
        if handle.is_null() || handle as isize == -1 {
            continue;
        }
        // SAFETY: `handle` is one of this process's standard handles, which stay
        // open for its lifetime. The call only changes the inherit flag.
        let cleared = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        if cleared == 0 {
            return Err(std::io::Error::last_os_error())
                .context("cannot stop the daemon inheriting standard handles");
        }
    }
    Ok(())
}
