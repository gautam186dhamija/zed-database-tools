//! `zed-db run`: what a ▶ click does.

use std::{
    io::{BufRead as _, IsTerminal as _, Read as _, Write as _},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};
use clap::{Args, Subcommand};
use zed_db_client_core::{
    Client,
    access::{self, Header, Requested},
    secrets,
    settings::{self, DEFAULT_MAX_ROWS, DataSource, Origin, Password, Settings},
    trust,
};
use zed_db_proto::{
    AccessMode, ClientKind, CopyDirection, Dialect, ErrorCode, ExecuteRequest, Outcome, Parameters,
    Request, Response, RpcError, Secret, paths::Paths,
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
    /// Show how the server would run the statement, without running it.
    #[arg(long, conflicts_with = "read_write")]
    explain: bool,
    /// Allow writing where read-only is the default.
    #[arg(long)]
    read_write: bool,
    /// A value for a placeholder, as `name=value`, with quotes where SQL needs
    /// them. Repeat for several. Without it, you are asked.
    #[arg(
        long = "param",
        value_name = "NAME=VALUE",
        conflicts_with = "no_params"
    )]
    params: Vec<String>,
    /// Send `:name` and `${name}` to the database as written.
    #[arg(long)]
    no_params: bool,
    /// The file for `COPY … TO STDOUT` or `FROM STDIN`. Without it, you are
    /// asked.
    #[arg(long)]
    copy_file: Option<PathBuf>,
}

fn language(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Postgres => "PostgreSQL",
        Dialect::MySql => "MySQL",
        Dialect::Oracle => "Oracle SQL",
    }
}

/// A value for every name, from `--param` or else typed.
fn parameter_values(
    given: &[String],
    statement: &str,
    names: &[String],
    interactive: bool,
) -> Result<Vec<(String, Secret)>> {
    let mut values = Vec::new();
    for pair in given {
        let (name, value) = pair.split_once('=').context("--param takes name=value")?;
        anyhow::ensure!(
            names.iter().any(|n| n == name),
            "the statement has no placeholder {:?}",
            render::line(name)
        );
        values.push((name.to_owned(), Secret::new(value)));
    }
    let missing: Vec<&String> = names
        .iter()
        .filter(|name| !values.iter().any(|(given, _)| given == *name))
        .collect();
    if missing.is_empty() {
        return Ok(values);
    }
    anyhow::ensure!(
        interactive,
        "the statement needs values for {}: pass --param name=value, or --no-params to send it \
         as written",
        render::line(
            &missing
                .iter()
                .map(|n| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    );
    eprintln!(
        "{}\n\nValues are put in as typed: write text with quotes, as in 'Ann'. Empty cancels.",
        render::block(statement)
    );
    for name in missing {
        let value = ask(&format!("{} = ", render::line(name)))?;
        anyhow::ensure!(!value.is_empty(), "no value given; nothing was run");
        values.push((name.clone(), Secret::new(value)));
    }
    Ok(values)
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
    anyhow::ensure!(
        source.driver.dialect() == dialect,
        "this file is {} but the data source {name:?} is {}: change the file's language or \
         choose another source",
        language(dialect),
        language(source.driver.dialect()),
    );

    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if let Origin::Project(project) = origin {
        approve(paths, project, &name, source, interactive)?;
    }
    let access = access::decide(
        source,
        Requested {
            // A plan never needs to write.
            read_only: args.read_only || args.explain,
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

    let path = file
        .into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("path is not valid UTF-8: {path:?}"))?;
    let request = ExecuteRequest {
        path,
        row: args.row,
        column: args.column,
        selection: args.selection,
        dialect,
        connection: source.connection(&name, None),
        mode: access.mode,
        max_rows: settings.max_rows.unwrap_or(DEFAULT_MAX_ROWS),
        confirmed: None,
        copy_file: None,
        parameters: if args.no_params {
            Parameters::AsWritten
        } else {
            Parameters::Ask
        },
        // A plan runs nothing worth finding again.
        record: settings.history.unwrap_or(true) && !args.explain,
        explain: args.explain,
    };

    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    let mut confirmed = None;
    let mut copy_file = None;
    let mut parameters = request.parameters.clone();
    let execution = loop {
        let reply = request_with_password(&mut daemon, &name, source, interactive, |password| {
            let mut request = request.clone();
            request.connection.password = password;
            request.confirmed.clone_from(&confirmed);
            request.copy_file.clone_from(&copy_file);
            request.parameters.clone_from(&parameters);
            Request::Execute(Box::new(request))
        })
        .await;
        match reply {
            Ok(Response::Executed(execution)) => break execution,
            Ok(Response::Confirm { statement, reason }) => {
                anyhow::ensure!(
                    confirmed.as_ref().is_none_or(|before| *before == statement)
                        && copy_file.is_none(),
                    "the statement changed while you were confirming it; nothing was run"
                );
                anyhow::ensure!(
                    interactive,
                    "{reason}. That must be confirmed in a terminal; nothing was run"
                );
                let typed = ask(&format!(
                    "{}\n\nOn {name:?}: {reason}.\nType the data source name to run it: ",
                    render::block(&statement)
                ))?;
                anyhow::ensure!(typed == name, "not confirmed; nothing was run");
                confirmed = Some(statement);
            }
            Ok(Response::NeedsParameters { statement, names }) => {
                anyhow::ensure!(
                    parameters == Parameters::Ask && confirmed.is_none(),
                    "the statement changed while you were answering; nothing was run"
                );
                let values = parameter_values(&args.params, &statement, &names, interactive)?;
                parameters = Parameters::Filled { statement, values };
            }
            Ok(Response::NeedsFile {
                statement,
                direction,
            }) => {
                anyhow::ensure!(
                    confirmed.as_ref().is_none_or(|before| *before == statement)
                        && copy_file.is_none(),
                    "the statement changed while you were answering; nothing was run"
                );
                let file = copy_target(
                    args.copy_file.as_deref(),
                    &statement,
                    direction,
                    interactive,
                )?;
                copy_file = Some(file);
                confirmed = Some(statement);
            }
            Ok(other) => anyhow::bail!("unexpected reply: {other:?}"),
            // Server text can reach these messages.
            Err(error) => anyhow::bail!("{}", render::block(&format!("{error:#}"))),
        }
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

/// The file a `COPY` reads or writes: given as a flag, or asked for. Never
/// taken from the SQL, which may come from someone else.
fn copy_target(
    flag: Option<&Path>,
    statement: &str,
    direction: CopyDirection,
    interactive: bool,
) -> Result<String> {
    let given = match flag {
        Some(path) => path.to_owned(),
        None => {
            anyhow::ensure!(
                interactive,
                "this COPY needs a file: pass --copy-file; nothing was run"
            );
            let question = match direction {
                CopyDirection::ToFile => "Save the data to file",
                CopyDirection::FromFile => "Send the data from file",
            };
            let typed = ask(&format!(
                "{}\n\n{question} (empty cancels): ",
                render::block(statement)
            ))?;
            anyhow::ensure!(!typed.is_empty(), "no file given; nothing was run");
            expand_home(&typed)
        }
    };
    let file = std::path::absolute(given)?;
    if direction == CopyDirection::ToFile && file.exists() {
        anyhow::ensure!(
            interactive,
            "{} already exists; nothing was run",
            file.display()
        );
        let answer = ask(&format!("Replace {}? [y/N] ", file.display()))?;
        anyhow::ensure!(
            matches!(answer.as_str(), "y" | "Y" | "yes"),
            "kept the file; nothing was run"
        );
    }
    file.into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("path is not valid UTF-8: {path:?}"))
}

/// A shell would expand `~`, but this is typed at our own prompt.
fn expand_home(typed: &str) -> PathBuf {
    match (typed.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(typed),
    }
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

/// Times a typed password may be wrong before giving up.
const PROMPTS: u32 = 2;

fn configured_password(name: &str, source: &DataSource) -> Result<Option<Secret>> {
    Ok(match &source.password {
        Some(Password::Env(variable)) => {
            Some(Secret::new(std::env::var(variable).with_context(|| {
                format!("data source {name:?} reads its password from {variable}, which is not set")
            })?))
        }
        Some(Password::Keychain) => secrets::load(source).unwrap_or_else(|error| {
            eprintln!("warning: {}", render::line(&error.to_string()));
            None
        }),
        Some(Password::Prompt) | None => None,
    })
}

/// Sends a request, asking for a password only when the server wants one: an
/// open session needs none. A typed password is saved once it has worked, for
/// sources that use the keyring.
async fn request_with_password(
    daemon: &mut Client,
    name: &str,
    source: &DataSource,
    interactive: bool,
    request: impl Fn(Option<Secret>) -> Request,
) -> Result<Response> {
    let configured = configured_password(name, source)?;
    let mut reply = daemon.request(request(configured)).await;
    let from_environment = matches!(source.password, Some(Password::Env(_)));
    for _ in 0..PROMPTS {
        let code = reply
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<RpcError>())
            .map(|error| error.code);
        match code {
            Some(ErrorCode::PasswordRequired) => {}
            // A wrong variable cannot be fixed by typing.
            Some(ErrorCode::PasswordRejected) if !from_environment => {
                eprintln!("The server rejected that password.");
            }
            _ => break,
        }
        if !interactive {
            break;
        }
        let typed = Secret::new(rpassword::prompt_password(format!(
            "Password for {}: ",
            render::line(&source.address())
        ))?);
        reply = daemon.request(request(Some(typed.clone()))).await;
        if reply.is_ok() && source.password == Some(Password::Keychain) {
            match secrets::save(source, &typed) {
                Ok(()) => eprintln!("Password saved in your system keyring."),
                Err(error) => eprintln!("warning: {}", render::line(&error.to_string())),
            }
        }
    }
    reply
}

#[derive(clap::Args)]
pub struct HistoryArgs {
    /// Only this data source.
    #[arg(long)]
    source: Option<String>,
    /// Only statements holding all these words.
    #[arg(long, default_value = "")]
    search: String,
    #[arg(long, default_value_t = 20)]
    limit: u32,
}

/// Prints the oldest first, so the newest ends up by the prompt.
pub async fn history(paths: &Paths, args: HistoryArgs) -> Result<()> {
    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    let reply = daemon
        .request(Request::History {
            source: args.source,
            search: args.search,
            limit: args.limit,
        })
        .await?;
    let Response::History(entries) = reply else {
        anyhow::bail!("unexpected reply: {reply:?}");
    };
    if entries.is_empty() {
        println!("No statements found.");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    for entry in entries.iter().rev() {
        let (about, _) = zed_db_tui::history_summary(entry, now);
        println!("-- {about}\n{}\n", render::block(&entry.statement));
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum PasswordCommand {
    /// Save a data source's password in the system keyring.
    Set {
        #[arg(long)]
        source: String,
    },
    /// Remove it from the keyring.
    Forget {
        #[arg(long)]
        source: String,
    },
}

pub fn password(paths: &Paths, command: PasswordCommand) -> Result<()> {
    let here = std::env::current_dir()?;
    let settings = load_settings(&here.join("-"), None)?;
    let (PasswordCommand::Set { source: name } | PasswordCommand::Forget { source: name }) =
        &command;
    let (source, origin) = settings
        .sources
        .get(name)
        .with_context(|| format!("no data source named {name:?}"))?;
    if matches!(command, PasswordCommand::Forget { .. }) {
        let removed = secrets::forget(source)?;
        println!(
            "{}",
            if removed {
                "removed"
            } else {
                "nothing was saved"
            }
        );
        return Ok(());
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    anyhow::ensure!(interactive, "saving a password needs a terminal");
    if let Origin::Project(project) = origin {
        approve(paths, project, name, source, interactive)?;
    }
    let typed = rpassword::prompt_password(format!(
        "Password for {}: ",
        render::line(&source.address())
    ))?;
    secrets::save(source, &Secret::new(typed))?;
    println!("saved in your system keyring");
    if source.password != Some(Password::Keychain) {
        println!(
            "note: set \"password\": \"keychain\" on {:?} so that it is used",
            render::line(name)
        );
    }
    Ok(())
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
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if let Origin::Project(project) = origin {
        approve(paths, project, &name, source, interactive)?;
    }
    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Cli, &executable).await?;
    let reply = request_with_password(&mut daemon, &name, source, interactive, |password| {
        Request::RefreshCatalog(Box::new(source.connection(&name, password)))
    })
    .await;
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
        Some(Password::Keychain) => {
            "the password saved in your keyring for this address, or one you type".into()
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

#[derive(clap::Subcommand)]
pub enum SetupCommand {
    /// Add the Database tasks to Zed's own tasks.json, so they work in every file.
    Tasks {
        /// Show what would change and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

pub fn setup(command: SetupCommand) -> Result<()> {
    let SetupCommand::Tasks { dry_run } = command;
    let path =
        zed_db_client_core::tasks::user_tasks_path().context("cannot find Zed's config folder")?;
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let plan = zed_db_client_core::tasks::plan(existing.as_deref())
        .with_context(|| format!("{}", path.display()))?;
    println!("{}", path.display());
    for label in &plan.present {
        println!("  already there, left as it is: {label}");
    }
    for label in &plan.added {
        println!("  would add: {label}");
    }
    if plan.added.is_empty() {
        println!("Nothing to do.");
        return Ok(());
    }
    if dry_run {
        println!("\nDry run: nothing was written. Everything else in the file stays as it is.");
        return Ok(());
    }
    anyhow::ensure!(
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        "this asks for your approval, so run it in a terminal (or use --dry-run to see the change)"
    );
    anyhow::ensure!(
        matches!(
            ask("Add these to the file? [y/N] ")?.as_str(),
            "y" | "Y" | "yes"
        ),
        "not approved; nothing was written"
    );
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("json.zed-db-tmp");
    std::fs::write(&temporary, &plan.text)?;
    std::fs::rename(&temporary, &path)?;
    println!("Done. Zed picks it up by itself; the tasks are under `task: spawn`.");
    Ok(())
}

fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}
