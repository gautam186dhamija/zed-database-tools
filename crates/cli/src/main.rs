//! `zed-db`: one executable for every role.

mod render;
mod run;

use std::time::Duration;

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use zed_db_client_core::Client;
use zed_db_proto::{
    AccessMode, ClientKind, PROTOCOL_VERSION, Request, Response, TxState, paths::Paths,
};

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
    /// Serve AI agents over MCP on stdin/stdout, read-only, for the data
    /// sources that allow it.
    Mcp {
        /// The project whose `.zed/settings.json` applies. Default: here.
        #[arg(long)]
        project: Option<std::path::PathBuf>,
    },
    /// Run the statement at the cursor (used by Zed tasks).
    Run(run::RunArgs),
    /// Show results in a grid (run it in a terminal panel).
    Ui,
    /// Load tables and columns for completion.
    Schema(run::SchemaArgs),
    /// Save or remove passwords in the system keyring.
    #[command(subcommand)]
    Password(run::PasswordCommand),
    /// Show statements that have run, newest first.
    History(run::HistoryArgs),
    /// List the data sources visible from the current directory.
    Sources,
    /// Set up Zed for zed-db.
    #[command(subcommand)]
    Setup(run::SetupCommand),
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
        Command::Daemon(DaemonCommand::Stop) => stop(&paths).await,
        Command::Lsp => {
            zed_db_lsp::run(paths).await;
            Ok(())
        }
        Command::Run(args) => {
            if !run::run(&paths, args).await? {
                // The failure was already shown; the task should still be marked failed.
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Mcp { project } => {
            let project = match project {
                Some(project) => std::path::absolute(project)?,
                None => std::env::current_dir()?,
            };
            zed_db_mcp::serve(zed_db_mcp::Context {
                paths,
                project,
                executable: std::env::current_exe()?,
            })
            .await
        }
        Command::History(args) => run::history(&paths, args).await,
        Command::Sources => sources(),
        Command::Setup(command) => run::setup(command),
        Command::Password(command) => run::password(&paths, command),
        Command::Ui => zed_db_tui::run(&paths).await,
        Command::Schema(args) => run::schema(&paths, args).await,
        Command::SelfCheck => {
            println!("zed-db {}", env!("CARGO_PKG_VERSION"));
            println!("executable: {}", std::env::current_exe()?.display());
            println!("socket:     {}", paths.socket().display());
            println!("daemon log: {}", paths.daemon_log().display());
            match zed_db_client_core::oracle::client_directory() {
                Some(directory) => println!("oracle:     client in {}", directory.display()),
                None => println!(
                    "oracle:     Instant Client not found (only Oracle data sources need it)"
                ),
            }
            status(&paths).await
        }
    }
}

async fn status(paths: &Paths) -> Result<()> {
    let Some(mut daemon) = Client::connect(paths, ClientKind::Cli).await? else {
        println!("daemon is not running");
        return Ok(());
    };
    println!(
        "daemon running: version {}, pid {}",
        daemon.daemon_version, daemon.daemon_pid
    );
    if let Response::Sessions(sessions) = daemon.request(Request::Sessions).await? {
        for session in sessions {
            let mode = match session.mode {
                AccessMode::ReadOnly => "read-only",
                AccessMode::ReadWrite => "read-write",
            };
            let transaction = match session.transaction {
                TxState::Idle => "",
                TxState::Open => " · transaction open",
                TxState::Failed => " · transaction failed",
            };
            println!(
                "  {} · {mode}{transaction} · {}",
                render::line(&session.source),
                render::line(&session.path)
            );
        }
    }
    Ok(())
}

async fn stop(paths: &Paths) -> Result<()> {
    let Some((mut daemon, protocol)) = Client::connect_to_stop(paths).await? else {
        println!("daemon is not running");
        return Ok(());
    };
    // An older daemon understands only `Shutdown`.
    if protocol == PROTOCOL_VERSION
        && let Response::Sessions(sessions) = daemon.request(Request::Sessions).await?
    {
        let open = sessions
            .iter()
            .filter(|session| session.transaction != TxState::Idle)
            .count();
        if open > 0 {
            println!("rolling back {open} open transaction(s)");
        }
    }
    daemon.request(Request::Shutdown).await?;
    println!("daemon stopped");
    Ok(())
}

fn sources() -> Result<()> {
    let here = std::env::current_dir()?;
    let settings = run::load_settings(&here.join("-"), None)?;
    if settings.sources.is_empty() {
        println!("no data sources. Define them under lsp.database-tools.settings.data_sources");
    }
    for (name, (source, origin)) in &settings.sources {
        let mode = if source.read_only {
            "read-only"
        } else if source.read_only_by_default() {
            "read-only by default"
        } else {
            "read-write"
        };
        let origin = match origin {
            zed_db_client_core::settings::Origin::User => "your settings",
            zed_db_client_core::settings::Origin::Project(_) => "project",
        };
        println!(
            "{}  {:?}  {}  {mode}  ({origin})",
            render::line(name),
            source.driver,
            render::line(&source.address())
        );
    }
    Ok(())
}
