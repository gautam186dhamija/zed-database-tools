//! `zed-db run`: what a ▶ click does.

use std::{
    io::{BufRead as _, IsTerminal as _, Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use clap::Args;
use zed_db_client_core::{
    Client,
    access::{self, Header, Requested},
    settings::{self, DEFAULT_MAX_ROWS, DataSource, Driver, Origin, Password, Settings},
    trust,
};
use zed_db_proto::{
    AccessMode, ClientKind, Dialect, ErrorCode, ExecuteRequest, Outcome, Request, Response,
    RpcError, Secret, paths::Paths,
};

use crate::render;

const MAX_SQL_FILE_LEN: u64 = 10 * 1024 * 1024;

/// Zed exports each of these `ZED_*` variables to every task it spawns.
#[derive(Args)]
pub struct RunArgs {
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
    #[arg(long, env = "ZED_WORKTREE_ROOT")]
    worktree: Option<PathBuf>,
    /// Data source to use, overriding the file's header and the default.
    #[arg(long)]
    source: Option<String>,
    #[arg(long, conflicts_with = "read_write")]
    read_only: bool,
    /// Allow writing where read-only is the default.
    #[arg(long)]
    read_write: bool,
}

/// Returns whether the statement succeeded.
pub async fn run(paths: &Paths, args: RunArgs) -> Result<bool> {
    let dialect = Dialect::from_language(&args.language).with_context(|| {
        format!(
            "unsupported language {:?}: set the file's language to PostgreSQL, MySQL or Oracle SQL",
            args.language
        )
    })?;
    // The daemon runs in another directory, so it needs an absolute path.
    let file = std::path::absolute(&args.file)?;
    let header = Header::parse(&read_start(&file)?).map_err(anyhow::Error::msg)?;

    let settings = load_settings(&file, args.worktree.as_deref())?;
    let name = args
        .source
        .or(header.source)
        .or_else(|| settings.default_source.clone())
        .context(
            "no data source chosen. Add \"-- zed-db: source=NAME\" at the top of the file, \
             or set \"default_source\" in lsp.database-tools.settings",
        )?;
    let (source, origin) = settings.sources.get(&name).with_context(|| {
        let known: Vec<_> = settings.sources.keys().map(String::as_str).collect();
        format!(
            "no data source named {name:?}. Defined: {}",
            if known.is_empty() {
                "none".into()
            } else {
                known.join(", ")
            }
        )
    })?;
    if source.driver != Driver::Postgres || dialect != Dialect::Postgres {
        anyhow::bail!("only PostgreSQL files and data sources can run statements so far");
    }

    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if let Origin::Project(project) = origin {
        approve(paths, project, &name, source, interactive)?;
    }
    let access = access::decide(
        source,
        Requested {
            read_only: args.read_only,
            read_write: args.read_write,
            header: header.mode,
            interactive,
        },
    )
    .map_err(anyhow::Error::msg)?;
    if access.needs_confirmation {
        let typed = ask(&format!(
            "Writing to {name:?} ({}) is off by default.\nType the data source name to allow it: ",
            render::line(&source.address())
        ))?;
        anyhow::ensure!(typed == name, "not confirmed; nothing was run");
    } else if header.mode == Some(AccessMode::ReadWrite) && access.mode == AccessMode::ReadOnly {
        eprintln!("note: a file header cannot allow writing; use --read-write");
    }

    let password = configured_password(&name, source)?;
    let path = file
        .into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("path is not valid UTF-8: {path:?}"))?;
    let mut request = ExecuteRequest {
        path,
        row: args.row,
        column: args.column,
        selection: args.selection,
        dialect,
        connection: source.connection(&name, password),
        mode: access.mode,
        max_rows: settings.max_rows.unwrap_or(DEFAULT_MAX_ROWS),
    };

    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    let mut reply = daemon
        .request(Request::Execute(Box::new(request.clone())))
        .await;
    // Asked only when needed: an open session needs no password.
    if wants_password(&reply) && interactive {
        request.connection.password = Some(ask_password(source)?);
        reply = daemon.request(Request::Execute(Box::new(request))).await;
    }
    let execution = match reply {
        Ok(Response::Executed(execution)) => execution,
        Ok(other) => anyhow::bail!("unexpected reply: {other:?}"),
        // Server text can reach these messages.
        Err(error) => anyhow::bail!("{}", render::block(&format!("{error:#}"))),
    };

    let mode = match access.mode {
        AccessMode::ReadOnly => format!("read-only ({})", access.reason.unwrap_or("requested")),
        AccessMode::ReadWrite => "read-write".into(),
    };
    println!(
        "{} · {} · {mode}\n",
        render::line(&name),
        render::line(&execution.server)
    );
    println!("{}\n", render::block(&execution.statement));
    print!("{}", render::execution(&execution));
    Ok(matches!(execution.outcome, Outcome::Rows(_)))
}

/// The header sits at the top, so the daemon alone reads whole large files.
fn read_start(file: &Path) -> Result<String> {
    let context = || format!("cannot read {}", file.display());
    let handle = std::fs::File::open(file).with_context(context)?;
    anyhow::ensure!(
        handle.metadata()?.is_file(),
        "{}: not a regular file",
        context()
    );
    let mut bytes = Vec::new();
    handle
        .take(MAX_SQL_FILE_LEN)
        .read_to_end(&mut bytes)
        .with_context(context)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn load_settings(file: &Path, worktree: Option<&Path>) -> Result<Settings> {
    let project = settings::find_project_dir(file, worktree);
    let settings = Settings::load(
        settings::user_settings_path().as_deref(),
        project.as_deref(),
    )?;
    for warning in &settings.warnings {
        eprintln!("warning: {}", render::line(warning));
    }
    Ok(settings)
}

fn configured_password(name: &str, source: &DataSource) -> Result<Option<Secret>> {
    Ok(match &source.password {
        Some(Password::Env(variable)) => {
            Some(Secret::new(std::env::var(variable).with_context(|| {
                format!("data source {name:?} reads its password from {variable}, which is not set")
            })?))
        }
        Some(Password::Prompt) | None => None,
    })
}

fn wants_password(reply: &Result<Response>) -> bool {
    reply.as_ref().is_err_and(|error| {
        error
            .downcast_ref::<RpcError>()
            .is_some_and(|error| error.code == ErrorCode::PasswordRequired)
    })
}

fn ask_password(source: &DataSource) -> Result<Secret> {
    Ok(Secret::new(rpassword::prompt_password(format!(
        "Password for {}: ",
        render::line(&source.address())
    ))?))
}

#[derive(Args)]
pub struct SchemaArgs {
    /// Data source to load. Defaults to `default_source`.
    #[arg(long)]
    source: Option<String>,
}

/// Loads a source's tables and columns, which completion reads.
pub async fn schema(paths: &Paths, args: SchemaArgs) -> Result<()> {
    let here = std::env::current_dir()?;
    let settings = load_settings(&here.join("-"), None)?;
    let name = args
        .source
        .or_else(|| settings.default_source.clone())
        .context("no data source chosen: use --source or set \"default_source\"")?;
    let (source, origin) = settings
        .sources
        .get(&name)
        .with_context(|| format!("no data source named {name:?}"))?;
    anyhow::ensure!(
        source.driver == Driver::Postgres,
        "only PostgreSQL schemas can be loaded so far"
    );
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if let Origin::Project(project) = origin {
        approve(paths, project, &name, source, interactive)?;
    }
    let mut connection = source.connection(&name, configured_password(&name, source)?);
    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    let mut reply = daemon
        .request(Request::RefreshCatalog(Box::new(connection.clone())))
        .await;
    if wants_password(&reply) && interactive {
        connection.password = Some(ask_password(source)?);
        reply = daemon
            .request(Request::RefreshCatalog(Box::new(connection)))
            .await;
    }
    match reply {
        Ok(Response::CatalogRefreshed { relations }) => {
            println!(
                "{}: loaded {relations} tables and views",
                render::line(&name)
            );
            Ok(())
        }
        Ok(other) => anyhow::bail!("unexpected reply: {other:?}"),
        Err(error) => anyhow::bail!("{}", render::block(&format!("{error:#}"))),
    }
}

fn approve(
    paths: &Paths,
    project: &Path,
    name: &str,
    source: &DataSource,
    interactive: bool,
) -> Result<()> {
    if trust::is_trusted(paths, project, name, source)? {
        return Ok(());
    }
    anyhow::ensure!(
        interactive,
        "data source {name:?} comes from this project's settings and is not approved yet; \
         run a statement from a terminal to review it"
    );
    let password = match &source.password {
        Some(Password::Env(variable)) => {
            format!("the value of your environment variable {variable}")
        }
        Some(Password::Prompt) | None => "a password you type, if the server asks".into(),
    };
    let answer = ask(&format!(
        "This project defines the data source {}:\n  connects to: {}\n  sends:       {}\n  \
         defined in:  {}\nOnly continue if you trust this project. Allow it? [y/N] ",
        render::line(name),
        render::line(&source.address()),
        render::line(&password),
        render::line(&project.join(".zed/settings.json").display().to_string()),
    ))?;
    anyhow::ensure!(
        matches!(answer.as_str(), "y" | "Y" | "yes"),
        "not approved; nothing was run"
    );
    trust::trust(paths, project, name, source)?;
    Ok(())
}

fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}
