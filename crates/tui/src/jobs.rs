//! Database work started from the explorer. The same rules as `zed-db run`
//! apply: unapproved project sources are not used, and tables open read-only.

use tokio::sync::mpsc::UnboundedSender;
use zed_db_client_core::{
    Client,
    safe_text::line,
    settings::{self, Origin, Password, Settings},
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
        Some(Password::Prompt) | None => app.passwords.get(name).cloned(),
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
            selection: Some(format!(
                "SELECT * FROM {}.{} LIMIT {TABLE_ROWS}",
                quote_identifier(schema),
                quote_identifier(table)
            )),
            dialect: Dialect::Postgres,
            connection,
            mode: AccessMode::ReadOnly,
            // The grid reads rows itself.
            max_rows: 1,
        })),
    }
}

fn outcome(reply: anyhow::Result<Response>) -> JobOutcome {
    match reply {
        Ok(Response::CatalogRefreshed { relations }) => JobOutcome::Loaded { relations },
        Ok(Response::Executed(execution)) => match execution.outcome {
            Outcome::Rows(_) => JobOutcome::Opened,
            Outcome::Failed(error) => JobOutcome::Failed(line(&error.message)),
        },
        Ok(_) => JobOutcome::Failed("unexpected reply from the daemon".into()),
        Err(error) => match error.downcast_ref::<RpcError>() {
            Some(rpc) if rpc.code == ErrorCode::PasswordRequired => JobOutcome::PasswordNeeded,
            _ => JobOutcome::Failed(line(&format!("{error:#}"))),
        },
    }
}

pub fn start(app: &App, job: Job, paths: &Paths, finished: &UnboundedSender<(Job, JobOutcome)>) {
    let connection = connection(app, paths, &job.source);
    let (paths, finished) = (paths.clone(), finished.clone());
    // Its own connection, so a slow database does not freeze the screen.
    tokio::spawn(async move {
        let result = match connection {
            Err(why) => JobOutcome::Failed(why),
            Ok(connection) => {
                let reply = async {
                    let mut daemon = connect(&paths).await?;
                    anyhow::Ok(daemon.request(request(&job.kind, connection)).await?)
                };
                outcome(reply.await)
            }
        };
        let _ = finished.send((job, result));
    });
}
