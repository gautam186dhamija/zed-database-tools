//! Database work started from the explorer. The same rules as `zed-db run`
//! apply: unapproved project sources are not used, and tables open read-only.

use tokio::sync::mpsc::UnboundedSender;
use zed_db_client_core::{
    Client,
    safe_text::line,
    secrets,
    settings::{self, DataSource, Origin, Password, Settings},
    trust,
};
use zed_db_proto::{
    AccessMode, ClientKind, ConnectionSpec, Dialect, ErrorCode, ExecuteRequest, Outcome, Request,
    Response, RpcError, Secret, paths::Paths,
};
use zed_db_sql_assist::quote_identifier;

use crate::{
    EXPLORER_PATH,
    app::{App, Job, JobKind, JobOutcome},
};

/// Rows read when a table is opened.
const TABLE_ROWS: u32 = 500;

/// Settings as seen from the folder the grid was started in.
pub fn settings() -> anyhow::Result<Settings> {
    let here = std::env::current_dir()?;
    let project = settings::find_project_dir(&here.join("-"), None);
    Settings::load(
        settings::user_settings_path().as_deref(),
        project.as_deref(),
    )
}

pub async fn connect(paths: &Paths) -> anyhow::Result<Client> {
    let executable = std::env::current_exe()?;
    Client::connect_or_start(paths, ClientKind::Tui, &executable).await
}

/// Everything needed to connect, or why that is not allowed.
fn connection(app: &App, paths: &Paths, name: &str) -> Result<ConnectionSpec, String> {
    let source = app
        .explorer
        .sources
        .iter()
        .find(|s| s.name == name)
        .ok_or("that data source is gone")?;
    if let Origin::Project(project) = &source.origin {
        let trusted = trust::is_trusted(paths, project, name, &source.definition)
            .map_err(|error| error.to_string())?;
        if !trusted {
            return Err(format!(
                "{name} comes from this project and is not approved: \
                 run `zed-db schema --source {name}` in a terminal to review it"
            ));
        }
    }
    let password = match &source.definition.password {
        Some(Password::Env(variable)) => Some(Secret::new(
            std::env::var(variable).map_err(|_| format!("{variable} is not set"))?,
        )),
        Some(Password::Prompt | Password::Keychain) | None => app.passwords.get(name).cloned(),
    };
    Ok(source.definition.connection(name, password))
}

fn request(kind: &JobKind, connection: ConnectionSpec) -> Request {
    match kind {
        JobKind::Load => Request::RefreshCatalog(Box::new(connection)),
        JobKind::Open { schema, table } => Request::Execute(Box::new(ExecuteRequest {
            path: EXPLORER_PATH.into(),
            row: 1,
            column: 1,
            selection: Some(first_rows(schema, table, connection.driver)),
            dialect: connection.driver,
            connection,
            mode: AccessMode::ReadOnly,
            // The grid reads rows itself.
            max_rows: 1,
            confirmed: None,
            copy_file: None,
            parameters: zed_db_proto::Parameters::AsWritten,
            // Opening a table is browsing, not something to find again.
            record: false,
            explain: false,
        })),
    }
}

/// The query behind opening a table.
fn first_rows(schema: &str, table: &str, dialect: Dialect) -> String {
    let limit = if dialect == Dialect::Oracle {
        format!("FETCH FIRST {TABLE_ROWS} ROWS ONLY")
    } else {
        format!("LIMIT {TABLE_ROWS}")
    };
    format!(
        "SELECT * FROM {}.{} {limit}",
        quote_identifier(schema, dialect),
        quote_identifier(table, dialect)
    )
}

fn outcome(reply: anyhow::Result<Response>, from_environment: bool) -> JobOutcome {
    match reply {
        Ok(Response::CatalogRefreshed { relations }) => JobOutcome::Loaded { relations },
        Ok(Response::Executed(execution)) => match execution.outcome {
            Outcome::Rows(_) => JobOutcome::Opened,
            Outcome::Failed(error) => JobOutcome::Failed(line(&error.message)),
        },
        Ok(_) => JobOutcome::Failed("unexpected reply from the daemon".into()),
        Err(error) => match error.downcast_ref::<RpcError>() {
            Some(rpc) if rpc.code == ErrorCode::PasswordRequired => JobOutcome::PasswordNeeded,
            Some(rpc) if rpc.code == ErrorCode::PasswordRejected && !from_environment => {
                JobOutcome::PasswordNeeded
            }
            _ => JobOutcome::Failed(line(&format!("{error:#}"))),
        },
    }
}

pub fn start(app: &App, job: Job, paths: &Paths, finished: &UnboundedSender<(Job, JobOutcome)>) {
    let connection = connection(app, paths, &job.source);
    let definition = app
        .explorer
        .sources
        .iter()
        .find(|s| s.name == job.source)
        .map(|s| s.definition.clone());
    let (paths, finished) = (paths.clone(), finished.clone());
    // Its own connection, so a slow database does not freeze the screen.
    tokio::spawn(async move {
        let result = match (connection, definition) {
            (Err(why), _) => JobOutcome::Failed(why),
            (Ok(_), None) => JobOutcome::Failed("that data source is gone".into()),
            (Ok(connection), Some(definition)) => {
                run(&paths, &job.kind, connection, definition).await
            }
        };
        let _ = finished.send((job, result));
    });
}

async fn run(
    paths: &Paths,
    kind: &JobKind,
    mut connection: ConnectionSpec,
    definition: DataSource,
) -> JobOutcome {
    let keychain = definition.password == Some(Password::Keychain);
    let typed = connection.password.clone().filter(|_| keychain);
    if keychain && connection.password.is_none() {
        let wanted = definition.clone();
        // An unusable keyring just means the password has to be typed.
        connection.password = tokio::task::spawn_blocking(move || secrets::load(&wanted))
            .await
            .ok()
            .and_then(|loaded| loaded.ok().flatten());
    }
    let reply = async {
        let mut daemon = connect(paths).await?;
        anyhow::Ok(daemon.request(request(kind, connection)).await?)
    };
    let reply = reply.await;
    // Saved only once it has worked.
    if reply.is_ok()
        && let Some(typed) = typed
    {
        let saved = tokio::task::spawn_blocking(move || secrets::save(&definition, &typed)).await;
        if let Ok(Err(error)) = saved {
            return JobOutcome::Failed(line(&error.to_string()));
        }
        return outcome(reply, false);
    }
    let from_environment = matches!(definition.password, Some(Password::Env(_)));
    outcome(reply, from_environment)
}
