//! Shared by the end-to-end tests.

// Test helpers fail by panicking, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

use serde_json::{Value, json};

use zed_db_proto::paths::Paths;

const BIN: &str = env!("CARGO_BIN_EXE_zed-db");

/// An isolated `ZED_DB_HOME` whose daemon is stopped on drop.
pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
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
        let sandbox = Self { root };
        // A port nothing listens on: enough for tests that need no database.
        sandbox.settings(
            r#"{"default_source": "offline", "data_sources": {
                "offline": {"driver": "postgres", "host": "127.0.0.1", "port": 1, "user": "u"}}}"#,
        );
        sandbox
    }

    /// Replaces the user's settings.
    pub fn settings(&self, ours: &str) {
        std::fs::write(
            self.root.join("settings.json"),
            format!(r#"{{"lsp": {{"database-tools": {{"settings": {ours}}}}}}}"#),
        )
        .unwrap();
    }

    pub fn paths(&self) -> Paths {
        Paths {
            runtime_dir: self.root.join("run"),
            state_dir: self.root.join("state"),
        }
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command.args(args).env("ZED_DB_HOME", &self.root);
        // Keeps the developer's own Zed settings out of the tests.
        command.env("ZED_DB_USER_SETTINGS", self.root.join("settings.json"));
        // Tests must not inherit variables when run from a Zed terminal.
        for (name, _) in std::env::vars_os() {
            let name_text = name.to_string_lossy();
            if name_text.starts_with("ZED_") && !name_text.starts_with("ZED_DB_") {
                command.env_remove(name);
            }
        }
        command
    }

    pub fn output(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    pub fn sql_file(&self, text: &str) -> PathBuf {
        let path = self.root.join("my queries.sql");
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Runs the way a Zed task does: everything comes from the environment.
    pub fn run_task(&self, file: &PathBuf, row: &str, extra: &[(&str, &str)]) -> Output {
        self.command(&["run"])
            .env("ZED_FILE", file)
            .env("ZED_ROW", row)
            .env("ZED_COLUMN", "1")
            .env("ZED_LANGUAGE", "PostgreSQL")
            .envs(extra.iter().copied())
            .output()
            .unwrap()
    }

    pub fn daemon_log(&self) -> String {
        std::fs::read_to_string(self.paths().daemon_log()).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.output(&["daemon", "stop"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A minimal language client speaking JSON-RPC over the server's stdio.
pub struct LanguageClient {
    server: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pub next_id: i64,
}

impl LanguageClient {
    pub fn start(sandbox: &Sandbox) -> Self {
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

    pub fn send(&mut self, message: &Value) {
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
    pub fn receive_until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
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

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let reply = self.receive_until(|m| m["id"] == id && m.get("method").is_none());
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }
}

impl Drop for LanguageClient {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}
