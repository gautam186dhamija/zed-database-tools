//! Schema-aware completion for open documents.
//!
//! The language server never connects to a database or handles a password. It
//! asks the daemon for the catalog it has cached, which is loaded by running a
//! statement or by `zed-db schema`.

use std::{collections::HashMap, path::Path, sync::Arc};

use tokio::sync::Mutex;
use zed_db_client_core::{
    Client,
    access::Header,
    settings::{self, Settings},
};
use zed_db_proto::{
    Catalog, CatalogKey, CatalogReply, ClientKind, Dialect, Request, Response, paths::Paths,
};

#[derive(Default)]
pub struct Catalogs {
    cached: Mutex<HashMap<CatalogKey, (u64, Arc<Catalog>)>>,
}

/// Which catalog a file uses, if its settings say.
pub fn key_for(
    file: &Path,
    text: &str,
    workspace: Option<&Path>,
    dialect: Dialect,
) -> Result<CatalogKey, String> {
    let header = Header::parse(text)?;
    let project = settings::find_project_dir(file, workspace);
    let settings = Settings::load(
        settings::user_settings_path().as_deref(),
        project.as_deref(),
    )
    .map_err(|error| format!("{error:#}"))?;
    let name = header
        .source
        .or(settings.default_source)
        .ok_or("no data source chosen for this file")?;
    let (source, _) = settings
        .sources
        .get(&name)
        .ok_or_else(|| format!("no data source named {name:?}"))?;
    // Another database's names and quoting would mislead.
    if source.driver.dialect() != dialect {
        return Err("the file's SQL language does not match its data source".into());
    }
    Ok(CatalogKey::from(&source.connection(&name, None)))
}

impl Catalogs {
    /// The newest cached catalog. Falls back to this process's copy if the
    /// daemon cannot be asked.
    pub async fn get(&self, paths: &Paths, key: &CatalogKey) -> Option<Arc<Catalog>> {
        let mut cached = self.cached.lock().await;
        let known_revision = cached.get(key).map(|(revision, _)| *revision);
        match request(paths, key.clone(), known_revision).await {
            Ok(CatalogReply::Snapshot(snapshot)) => {
                let catalog = Arc::new(snapshot.catalog);
                cached.insert(key.clone(), (snapshot.revision, Arc::clone(&catalog)));
                Some(catalog)
            }
            Ok(CatalogReply::NotLoaded) => None,
            Ok(CatalogReply::Unchanged) | Err(_) => {
                cached.get(key).map(|(_, catalog)| Arc::clone(catalog))
            }
        }
    }
}

/// Connects for each request: holding a connection open would keep the daemon
/// from ever exiting while the editor runs.
async fn request(
    paths: &Paths,
    key: CatalogKey,
    known_revision: Option<u64>,
) -> anyhow::Result<CatalogReply> {
    let executable = std::env::current_exe()?;
    let mut daemon = Client::connect_or_start(paths, ClientKind::Lsp, &executable).await?;
    let request = Request::Catalog {
        key,
        known_revision,
    };
    match daemon.request(request).await? {
        Response::Catalog(reply) => Ok(reply),
        other => anyhow::bail!("unexpected reply: {other:?}"),
    }
}
