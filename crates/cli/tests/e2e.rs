//! End-to-end tests that drive the real `zed-db` executable.

// Test helpers fail by panicking.
#![allow(clippy::unwrap_used)]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

use interprocess::local_socket::tokio::{Stream, prelude::*};
use serde_json::{Value, json};
use zed_db_proto::{
    ClientKind, Envelope, ErrorCode, PROTOCOL_VERSION, paths::Paths, read_frame, write_frame,
};

const BIN: &str = env!("CARGO_BIN_EXE_zed-db");

/// An isolated `ZED_DB_HOME` whose daemon is stopped on drop.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Kept short: Unix socket paths are limited to about 100 bytes.
        let base =
            std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let root = base.join(format!(
            "zdb-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn paths(&self) -> Paths {
        Paths {
            runtime_dir: self.root.join("run"),
            state_dir: self.root.join("state"),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command.args(args).env("ZED_DB_HOME", &self.root);
        // Tests must not inherit variables when run from a Zed terminal.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("ZED_") && name != "ZED_DB_HOME" {
                command.env_remove(name);
            }
        }
        command
    }

    fn output(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn sql_file(&self, text: &str) -> PathBuf {
        let path = self.root.join("my queries.sql");
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Runs the way a Zed task does: everything comes from the environment.
    fn run_task(&self, file: &PathBuf, row: &str, extra: &[(&str, &str)]) -> Output {
        self.command(&["run"])
            .env("ZED_FILE", file)
            .env("ZED_ROW", row)
            .env("ZED_COLUMN", "1")
            .env("ZED_LANGUAGE", "PostgreSQL")
            .envs(extra.iter().copied())
            .output()
            .unwrap()
    }

    fn daemon_log(&self) -> String {
        std::fs::read_to_string(self.paths().daemon_log()).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.output(&["daemon", "stop"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn task_run_autostarts_daemon_which_logs_the_exact_statement() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1;\n\nselect ';é',\n  \"a b\"\nfrom t;\n");

    let started = std::time::Instant::now();
    let output = sandbox.run_task(&file, "3", &[]);
    // `output` waits for the pipes to close. A daemon that inherited them keeps
    // them open until its idle timeout, as once happened on Windows.
    assert!(
        started.elapsed().as_secs() < 60,
        "the daemon held the caller's output open"
    );
    assert!(output.status.success(), "{}", text(&output.stderr));
    let statement = "select ';é',\n  \"a b\"\nfrom t";
    assert!(text(&output.stdout).ends_with(&format!("{statement}\n")));
    assert!(
        sandbox
            .daemon_log()
            .contains(&format!("statement={statement:?}")),
        "{}",
        sandbox.daemon_log()
    );
}

#[test]
fn selection_wins_over_cursor_and_errors_are_reported() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1;\n\n");

    let selected = sandbox.run_task(&file, "1", &[("ZED_SELECTED_TEXT", "select 2")]);
    assert!(text(&selected.stdout).ends_with("select 2\n"));

    let blank = sandbox.run_task(&file, "2", &[]);
    assert!(!blank.status.success());
    assert!(text(&blank.stderr).contains("no statement at line 2"));

    let missing = sandbox.run_task(&sandbox.root.join("missing.sql"), "1", &[]);
    assert!(text(&missing.stderr).contains("cannot read"));

    let language = sandbox.run_task(&file, "1", &[("ZED_LANGUAGE", "SQL")]);
    assert!(text(&language.stderr).contains("unsupported language"));
}

#[test]
fn concurrent_starts_produce_one_daemon() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1");
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| sandbox.run_task(&file, "1", &[])))
            .collect();
        for run in runs {
            let output = run.join().unwrap();
            assert!(output.status.success(), "{}", text(&output.stderr));
        }
    });
    let log = sandbox.daemon_log();
    assert_eq!(log.matches("daemon started").count(), 1, "{log}");
    assert_eq!(log.matches("execute accepted").count(), 8, "{log}");
}

fn handshake(sandbox: &Sandbox, protocol: u32, token: &str) -> Envelope {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut stream = Stream::connect(sandbox.paths().socket_name().unwrap())
                .await
                .unwrap();
            let hello = Envelope::Hello {
                protocol,
                token: token.into(),
                client: ClientKind::Cli,
            };
            write_frame(&mut stream, &hello).await.unwrap();
            read_frame(&mut stream).await.unwrap()
        })
}

#[test]
fn daemon_checks_token_and_protocol_version() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1");
    assert!(sandbox.run_task(&file, "1", &[]).status.success());
    let token = std::fs::read_to_string(sandbox.paths().token()).unwrap();

    let code = |reply| match reply {
        Envelope::Rejected(error) => Some(error.code),
        _ => None,
    };
    assert_eq!(
        code(handshake(&sandbox, PROTOCOL_VERSION, "wrong")),
        Some(ErrorCode::Unauthorized)
    );
    assert_eq!(
        code(handshake(&sandbox, PROTOCOL_VERSION + 1, &token)),
        Some(ErrorCode::VersionMismatch)
    );
    assert!(matches!(
        handshake(&sandbox, PROTOCOL_VERSION, &token),
        Envelope::HelloAck { .. }
    ));
}

#[cfg(unix)]
#[test]
fn daemon_files_are_private_and_stop_removes_the_socket() {
    use std::os::unix::fs::PermissionsExt as _;

    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1");
    assert!(sandbox.run_task(&file, "1", &[]).status.success());
    let paths = sandbox.paths();
    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(paths.runtime_dir.clone()), 0o700);
    assert_eq!(mode(paths.state_dir.clone()), 0o700);
    assert_eq!(mode(paths.socket()), 0o600);
    assert_eq!(mode(paths.token()), 0o600);
    assert_eq!(mode(paths.daemon_log()), 0o600);

    // The daemon must have its own session, so closing a task terminal spares it.
    #[cfg(target_os = "linux")]
    {
        let pid = std::fs::read_to_string(paths.lock()).unwrap();
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        // After the parenthesised name: state, ppid, pgrp, session.
        let session = stat.rsplit(')').next().unwrap().split_whitespace().nth(3);
        assert_eq!(session, Some(pid.as_str()));
    }

    assert!(text(&sandbox.output(&["daemon", "stop"]).stdout).contains("daemon stopped"));
    for _ in 0..100 {
        if !paths.socket().exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!paths.socket().exists());
    assert!(text(&sandbox.output(&["daemon", "status"]).stdout).contains("not running"));
}

#[test]
fn idle_daemon_exits_by_itself() {
    let sandbox = Sandbox::new();
    let started = std::time::Instant::now();
    let mut daemon = sandbox
        .command(&["daemon", "run", "--idle-timeout-secs", "1"])
        .spawn()
        .unwrap();
    while daemon.try_wait().unwrap().is_none() {
        if started.elapsed().as_secs() >= 10 {
            let _ = daemon.kill();
            panic!("daemon did not exit when idle");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(sandbox.daemon_log().contains("idle timeout reached"));
}

/// A minimal language client speaking JSON-RPC over the server's stdio.
struct LanguageClient {
    server: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: i64,
}

impl LanguageClient {
    fn start(sandbox: &Sandbox) -> Self {
        let mut server = sandbox
            .command(&["lsp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: server.stdin.take().unwrap(),
            output: BufReader::new(server.stdout.take().unwrap()),
            server,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &Value) {
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "server exited"
            );
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.strip_prefix("Content-Length: ") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Reads until `wanted` matches, answering any requests the server makes.
    fn receive_until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.receive();
            let server_request = message.get("method").is_some() && message.get("id").is_some();
            if server_request {
                let id = message["id"].clone();
                self.send(&json!({"jsonrpc": "2.0", "id": id, "result": null}));
            }
            if wanted(&message) {
                return message;
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let reply = self.receive_until(|m| m["id"] == id && m.get("method").is_none());
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }
}

impl Drop for LanguageClient {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[test]
fn language_server_completes_keywords_and_connects_to_daemon() {
    let sandbox = Sandbox::new();
    let mut client = LanguageClient::start(&sandbox);

    let initialized = client.request("initialize", json!({"capabilities": {}}));
    assert!(initialized["capabilities"]["completionProvider"].is_object());
    client.notify("initialized", json!({}));
    // The refresh request arrives only after the daemon connection settles.
    client.receive_until(|m| m["method"] == "workspace/inlayHint/refresh");

    let uri = "file:///tmp/query.pgsql";
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument": {
            "uri": uri, "languageId": "postgresql", "version": 1, "text": "-- é\nSEL"
        }}),
    );
    let completions = client.request(
        "textDocument/completion",
        json!({"textDocument": {"uri": uri}, "position": {"line": 1, "character": 3}}),
    );
    let labels: Vec<_> = completions
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"SELECT") && labels.contains(&"RETURNING"));

    let hints = client.request(
        "textDocument/inlayHint",
        json!({"textDocument": {"uri": uri}, "range": {
            "start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 0}
        }}),
    );
    assert!(
        hints[0]["label"]
            .as_str()
            .unwrap()
            .starts_with("● database daemon")
    );
    assert_eq!(hints[0]["position"], json!({"line": 0, "character": 4}));

    let symbols = client.request("workspace/symbol", json!({"query": "probe"}));
    assert_eq!(symbols[0]["name"], "database_tools_probe");

    client.next_id += 1;
    let id = client.next_id;
    client.send(
        &json!({"jsonrpc": "2.0", "id": id, "method": "workspace/executeCommand",
        "params": {"command": "database-tools.probe.showDocument"}}),
    );
    let shown = client.receive_until(|m| m["method"] == "window/showDocument");
    assert!(
        shown["params"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/probe/probe.sql")
    );
}
