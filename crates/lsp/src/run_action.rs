//! Run or explain a statement from the code-actions menu.
//!
//! Zed's code actions cannot start a task, so the server runs `zed-db run`
//! itself and opens the output as a file. It always reads only: writing needs
//! you to type the source name in a terminal, and the grid is a terminal
//! program, so use the **Database** tasks for those.

use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tower_lsp_server::ls_types::{
    CodeActionOrCommand, Command as LspCommand, MessageType, ShowDocumentParams, Uri,
};
use zed_db_proto::{Dialect, paths::Paths};

pub const COMMAND: &str = "database-tools.run";

/// What to do with the statement.
#[derive(Clone, Copy)]
pub enum Mode {
    Run,
    Explain,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::Run => "run",
            Mode::Explain => "explain",
        }
    }
}

pub fn action(
    title: &str,
    uri: &Uri,
    row: u32,
    column: u32,
    selection: Option<&str>,
    mode: Mode,
) -> CodeActionOrCommand {
    CodeActionOrCommand::Command(LspCommand {
        title: title.into(),
        command: COMMAND.into(),
        arguments: Some(vec![json!([
            uri.as_str(),
            row,
            column,
            selection,
            mode.word()
        ])]),
    })
}

fn language(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Postgres => "PostgreSQL",
        Dialect::MySql => "MySQL",
        Dialect::Oracle => "Oracle SQL",
    }
}

/// Runs the command in `arguments`, returning the file with the output.
pub fn execute(paths: &Paths, dialect: Dialect, arguments: &[Value]) -> Result<Uri, String> {
    let [Value::Array(args)] = arguments else {
        return Err("unexpected arguments".into());
    };
    let uri: Uri = args
        .first()
        .and_then(Value::as_str)
        .and_then(|uri| uri.parse().ok())
        .ok_or("no file")?;
    let file = uri.to_file_path().ok_or("not a file on this machine")?;
    let number = |index: usize| {
        args.get(index)
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .to_string()
    };
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("run")
        .arg("--file")
        .arg(&*file)
        .args(["--language", language(dialect)])
        .args(["--row", &number(1), "--column", &number(2)])
        .arg(if args.get(4).and_then(Value::as_str) == Some("explain") {
            "--explain"
        } else {
            "--read-only"
        })
        .stdin(Stdio::null());
    if let Some(selection) = args.get(3).and_then(Value::as_str) {
        command.args(["--selection", selection]);
    }
    let output = command.output().map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let directory = paths.state_dir.join("results");
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let result = directory.join("last-run.txt");
    std::fs::write(&result, text).map_err(|e| e.to_string())?;
    Uri::from_file_path(result).ok_or_else(|| "cannot open the result".into())
}

pub async fn show(client: &tower_lsp_server::Client, uri: Uri) {
    let result = client
        .show_document(ShowDocumentParams {
            uri,
            external: Some(false),
            take_focus: Some(true),
            selection: None,
        })
        .await;
    if let Err(error) = result {
        client
            .log_message(
                MessageType::ERROR,
                format!("cannot open the result: {error}"),
            )
            .await;
    }
}
