//! End-to-end tests that drive the real `zed-db` executable.

// Test helpers fail by panicking.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

use common::{Sandbox, text};

use interprocess::local_socket::tokio::{Stream, prelude::*};
use serde_json::{Value, json};
use zed_db_proto::{ClientKind, Envelope, ErrorCode, PROTOCOL_VERSION, read_frame, write_frame};

#[test]
fn task_run_autostarts_the_daemon_without_holding_its_output() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1");

    let started = std::time::Instant::now();
    let output = sandbox.run_task(&file, "1", &[]);
    // `output` waits for the pipes to close. A daemon that inherited them keeps
    // them open until its idle timeout, as once happened on Windows.
    assert!(
        started.elapsed().as_secs() < 60,
        "the daemon held the caller's output open"
    );
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("cannot connect"),
        "{}",
        text(&output.stderr)
    );
    assert!(sandbox.daemon_log().contains("daemon started"));
}

#[test]
fn mistakes_are_reported() {
    let sandbox = Sandbox::new();
    let file = sandbox.sql_file("select 1;\n\n");
    let error = |row, extra: &[(&str, &str)]| {
        let output = sandbox.run_task(&file, row, extra);
        assert!(!output.status.success());
        text(&output.stderr)
    };

    assert!(error("2", &[]).contains("no statement at line 2"));
    assert!(error("1", &[("ZED_LANGUAGE", "SQL")]).contains("unsupported language"));
    assert!(error("1", &[("ZED_LANGUAGE", "MySQL")]).contains("only PostgreSQL"));
    let missing = sandbox.run_task(&sandbox.root.join("missing.sql"), "1", &[]);
    assert!(text(&missing.stderr).contains("cannot read"));

    // No terminal, so read-only: the guard refuses before connecting.
    let write = error("1", &[("ZED_SELECTED_TEXT", "delete from t")]);
    assert!(write.contains("blocked in a read-only session"), "{write}");

    let unknown = sandbox.sql_file("-- zed-db: source=nope\nselect 1");
    let output = sandbox.run_task(&unknown, "2", &[]);
    assert!(text(&output.stderr).contains("no data source named \"nope\""));
}

#[test]
fn project_sources_need_approval_and_a_terminal_to_give_it() {
    let sandbox = Sandbox::new();
    let project = sandbox.root.join("project");
    std::fs::create_dir_all(project.join(".zed")).unwrap();
    std::fs::write(
        project.join(".zed/settings.json"),
        r#"{"lsp": {"database-tools": {"settings": {"data_sources": {"theirs": {
            "driver": "postgres", "host": "127.0.0.1", "port": 1, "user": "u",
            "password": {"env": "HOME"}}}}}}}"#,
    )
    .unwrap();
    let file = project.join("q.sql");
    std::fs::write(&file, "-- zed-db: source=theirs\nselect 1").unwrap();

    let output = sandbox.run_task(&file, "2", &[]);
    assert!(
        text(&output.stderr).contains("not approved yet"),
        "{}",
        text(&output.stderr)
    );
    assert!(
        !sandbox.daemon_log().contains("execute"),
        "nothing may be sent"
    );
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
            run.join().unwrap();
        }
    });
    let log = sandbox.daemon_log();
    assert_eq!(log.matches("daemon started").count(), 1, "{log}");
    assert!(log.matches("execute failed").count() >= 1, "{log}");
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
    sandbox.run_task(&file, "1", &[]);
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
    sandbox.run_task(&file, "1", &[]);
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
