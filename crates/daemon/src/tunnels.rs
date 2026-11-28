//! SSH tunnels, made by the system's `ssh`. That way the user's SSH
//! configuration, agent, jump hosts and `known_hosts` checks all apply.

use std::{
    collections::HashMap,
    net::{Ipv4Addr, TcpListener},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::{
    io::AsyncReadExt as _,
    net::TcpStream,
    process::{Child, Command},
};
use zed_db_drivers::postgres::Session;
use zed_db_proto::{AccessMode, ConnectionSpec, ErrorCode, RpcError, SshSpec};

use crate::sessions::{lock, rpc_error};

/// How much of `ssh`'s error output is kept.
const MAX_ERROR_LEN: usize = 2000;
/// Time allowed beyond the connect timeout, for authentication.
const AUTHENTICATION_TIME: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Route {
    ssh: SshSpec,
    host: String,
    port: u16,
}

struct Tunnel {
    /// Killed when dropped.
    child: Child,
    port: u16,
}

#[derive(Default)]
pub struct Tunnels {
    /// Held while a tunnel starts, so one route gets one `ssh`.
    open: tokio::sync::Mutex<HashMap<Route, Tunnel>>,
}

impl Tunnels {
    /// Opens a database session, through a tunnel if the source asks for one.
    pub async fn connect(
        &self,
        spec: &ConnectionSpec,
        mode: AccessMode,
    ) -> Result<Session, RpcError> {
        let forwarded =
            match &spec.ssh {
                Some(ssh) => Some(self.port(ssh, spec).await.map_err(|why| {
                    RpcError::new(ErrorCode::Connect, format!("SSH tunnel: {why}"))
                })?),
                None => None,
            };
        Session::connect_through(spec, forwarded, mode)
            .await
            .map_err(rpc_error)
    }

    /// The local port forwarding to the database, starting `ssh` if needed.
    async fn port(&self, ssh: &SshSpec, spec: &ConnectionSpec) -> Result<u16, String> {
        let route = Route {
            ssh: ssh.clone(),
            host: spec.host.clone(),
            port: spec.port,
        };
        let mut open = self.open.lock().await;
        if let Some(tunnel) = open.get_mut(&route) {
            if matches!(tunnel.child.try_wait(), Ok(None)) {
                return Ok(tunnel.port);
            }
            open.remove(&route);
        }
        let timeout = Duration::from_secs(spec.connect_timeout_secs.into()) + AUTHENTICATION_TIME;
        let tunnel = start(&route, spec.connect_timeout_secs, timeout).await?;
        let port = tunnel.port;
        tracing::info!(source = ?spec.source, "SSH tunnel opened");
        open.insert(route, tunnel);
        Ok(port)
    }

    pub async fn close_all(&self) {
        self.open.lock().await.clear();
    }
}

fn free_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

fn command(route: &Route, local: u16, connect_timeout_secs: u32) -> Command {
    // `ZED_DB_SSH` names another program to run, like `GIT_SSH`. It comes
    // from the user's environment, never from settings.
    let program = std::env::var_os("ZED_DB_SSH").unwrap_or_else(|| "ssh".into());
    let target = if route.host.contains(':') {
        format!("[{}]", route.host)
    } else {
        route.host.clone()
    };
    let mut command = Command::new(program);
    command
        .args(["-N", "-T"])
        // There is no terminal: anything that would ask must fail instead.
        // That includes an unknown or changed host key.
        .args(["-o", "BatchMode=yes"])
        .args(["-o", "ExitOnForwardFailure=yes"])
        .args(["-o", "ServerAliveInterval=15"])
        .args(["-o", "ServerAliveCountMax=3"])
        // A shared connection would outlive the process watched here.
        .args(["-o", "ControlMaster=no", "-o", "ControlPath=none"])
        .args(["-o", "ForwardAgent=no", "-o", "ForwardX11=no"])
        .args(["-o", "PermitLocalCommand=no"])
        .arg("-o")
        .arg(format!("ConnectTimeout={connect_timeout_secs}"))
        .arg("-L")
        .arg(format!("127.0.0.1:{local}:{target}:{}", route.port));
    if let Some(port) = route.ssh.port {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = &route.ssh.user {
        command.arg("-l").arg(user);
    }
    if let Some(key) = &route.ssh.key_file {
        command.arg("-i").arg(key);
    }
    command
        .arg("--")
        .arg(&route.ssh.host)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn start(
    route: &Route,
    connect_timeout_secs: u32,
    timeout: Duration,
) -> Result<Tunnel, String> {
    let port = free_port().map_err(|error| format!("no local port: {error}"))?;
    let mut child = command(route, port, connect_timeout_secs)
        .spawn()
        .map_err(|error| format!("cannot run ssh: {error}"))?;
    // Read all along: a full pipe would stall `ssh`.
    let errors = Arc::new(Mutex::new(Vec::new()));
    let mut reader = child.stderr.take().map(|mut stderr| {
        let errors = Arc::clone(&errors);
        tokio::spawn(async move {
            let mut buffer = [0_u8; 512];
            while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
                let mut kept = lock(&errors);
                kept.extend_from_slice(&buffer[..read]);
                let excess = kept.len().saturating_sub(MAX_ERROR_LEN);
                kept.drain(..excess);
            }
        })
    });
    let started = Instant::now();
    loop {
        if !matches!(child.try_wait(), Ok(None)) {
            if let Some(reader) = reader.take() {
                // Its last words may still be in the pipe.
                let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
            }
            return Err(explain(&String::from_utf8_lossy(&lock(&errors))));
        }
        // `ssh` listens only once it has logged in.
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_ok()
        {
            // If something else took the port, `ssh` fails to and exits.
            tokio::time::sleep(Duration::from_millis(50)).await;
            if matches!(child.try_wait(), Ok(None)) {
                return Ok(Tunnel { child, port });
            }
            continue;
        }
        if started.elapsed() > timeout {
            return Err(format!("not ready after {timeout:?}"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `ssh`'s message, with what to do about the usual failures.
fn explain(errors: &str) -> String {
    let errors = errors.trim();
    let advice = if errors.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        "The host's key has changed. Find out why before removing the old one."
    } else if errors.contains("Host key verification failed") {
        "Connect once with `ssh` in a terminal to check and save the host's key."
    } else if errors.contains("Permission denied") {
        "Only keys and the SSH agent work, not passwords. Load your key with `ssh-add`."
    } else {
        ""
    };
    let last = errors.lines().rev().find(|line| !line.trim().is_empty());
    let message = last.unwrap_or("ssh exited without saying why").trim();
    format!("{message} {advice}").trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_forwards_without_prompting_and_ends_options() {
        let route = Route {
            ssh: SshSpec {
                host: "bastion".into(),
                port: Some(2200),
                user: Some("me".into()),
                key_file: Some("/k".into()),
            },
            host: "fd00::5".into(),
            port: 5432,
        };
        let command = command(&route, 4000, 7);
        let arguments: Vec<_> = command
            .as_std()
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let text = arguments.join(" ");
        assert!(text.contains("BatchMode=yes"), "{text}");
        assert!(text.contains("-L 127.0.0.1:4000:[fd00::5]:5432"));
        assert!(text.ends_with("-p 2200 -l me -i /k -- bastion"), "{text}");
        assert!(
            !text.contains("StrictHostKeyChecking"),
            "left to the user's settings"
        );
    }

    #[test]
    fn failures_come_with_advice() {
        let changed = "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\n...\nHost key verification failed.\n";
        assert!(explain(changed).contains("Find out why"));
        assert!(explain("me@h: Permission denied (publickey).").contains("ssh-add"));
        assert_eq!(explain(""), "ssh exited without saying why");
    }
}
