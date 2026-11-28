//! `zed-db`: one executable for every role.

use std::{path::PathBuf, time::Duration};

use anyhow::{Context as _, Result};
use clap::{Args, Parser, Subcommand};
use zed_db_client_core::Client;
use zed_db_proto::{ClientKind, Dialect, ExecuteRequest, Request, Response, paths::Paths};

#[derive(Parser)]
#[command(name = "zed-db", version, about = "Database tools for the Zed editor")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage the background process that owns database state.
    #[command(subcommand)]
    Daemon(DaemonCommand),
    /// Run the language server on stdin/stdout.
    Lsp,
    /// Run the statement at the cursor (used by Zed tasks).
    Run(RunArgs),
    /// Report where files live and whether the daemon is reachable.
    SelfCheck,
}

#[derive(Subcommand)]
enum DaemonCommand {
    /// Run the daemon in the foreground.
    Run {
        #[arg(long)]
        detach: bool,
        #[arg(long, default_value_t = 600)]
        idle_timeout_secs: u64,
    },
    Status,
    Stop,
}

/// Zed exports each of these variables to every task it spawns.
#[derive(Args)]
struct RunArgs {
    #[arg(long, env = "ZED_FILE")]
    file: PathBuf,
    #[arg(long, env = "ZED_ROW", default_value_t = 1)]
    row: u32,
    #[arg(long, env = "ZED_COLUMN", default_value_t = 1)]
    column: u32,
    /// Set by Zed only when text is selected.
    #[arg(long, env = "ZED_SELECTED_TEXT")]
    selection: Option<String>,
    #[arg(long, env = "ZED_LANGUAGE")]
    language: String,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = Paths::from_env().context("cannot determine the home directory")?;
    match cli.command {
        Command::Daemon(DaemonCommand::Run {
            detach,
            idle_timeout_secs,
        }) => zed_db_daemon::run(zed_db_daemon::Options {
            paths,
            idle_timeout: Duration::from_secs(idle_timeout_secs),
            detach,
        }),
        command => tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?
            .block_on(run_client(command, paths)),
    }
}

async fn run_client(command: Command, paths: Paths) -> Result<()> {
    match command {
        Command::Daemon(DaemonCommand::Run { .. }) => unreachable!("handled in main"),
        Command::Daemon(DaemonCommand::Status) => status(&paths).await,
        Command::Daemon(DaemonCommand::Stop) => {
            match Client::connect(&paths, ClientKind::Cli).await? {
                Some(mut daemon) => {
                    daemon.request(Request::Shutdown).await?;
                    println!("daemon stopped");
                }
                None => println!("daemon is not running"),
            }
            Ok(())
        }
        Command::Lsp => {
            zed_db_lsp::run(paths).await;
            Ok(())
        }
        Command::Run(args) => execute(&paths, args).await,
        Command::SelfCheck => {
            println!("zed-db {}", env!("CARGO_PKG_VERSION"));
            println!("executable: {}", std::env::current_exe()?.display());
            println!("socket:     {}", paths.socket().display());
            println!("daemon log: {}", paths.daemon_log().display());
            status(&paths).await
        }
    }
}

async fn status(paths: &Paths) -> Result<()> {
    match Client::connect(paths, ClientKind::Cli).await? {
        Some(daemon) => println!(
            "daemon running: version {}, pid {}",
            daemon.daemon_version, daemon.daemon_pid
        ),
        None => println!("daemon is not running"),
    }
    Ok(())
}

async fn execute(paths: &Paths, args: RunArgs) -> Result<()> {
    let dialect = Dialect::from_language(&args.language).with_context(|| {
        format!(
            "unsupported language {:?}: set the file's language to PostgreSQL, MySQL or Oracle SQL",
            args.language
        )
    })?;
    // The daemon runs in another directory, so it needs an absolute path.
    let file = std::path::absolute(&args.file)?;
    let request = Request::Execute(ExecuteRequest {
        path: file
            .into_os_string()
            .into_string()
            .map_err(|path| anyhow::anyhow!("path is not valid UTF-8: {path:?}"))?,
        row: args.row,
        column: args.column,
        selection: args.selection,
        dialect,
    });
    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    match daemon.request(request).await? {
        Response::Accepted { exec_id, statement } => {
            println!("#{exec_id} received by the daemon. Execution is not implemented yet.\n");
            println!("{statement}");
            Ok(())
        }
        other => anyhow::bail!("unexpected reply: {other:?}"),
    }
}
