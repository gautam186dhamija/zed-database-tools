//! Shared by the end-to-end tests.

// Test helpers fail by panicking, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU32, Ordering},
};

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
