//! Approval of data sources that come from a project's settings. Without it, a
//! cloned repository could send an environment variable to its own server as a
//! "password".

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};
use zed_db_proto::paths::Paths;

use crate::settings::DataSource;

fn store(paths: &Paths) -> PathBuf {
    paths.state_dir.join("trusted-sources")
}

/// Covers the project and the whole definition, so any change asks again.
fn fingerprint(project: &Path, name: &str, source: &DataSource) -> std::io::Result<String> {
    let project = project.canonicalize()?;
    let definition = serde_json::to_vec(&(project.to_string_lossy(), name, source))?;
    Ok(Sha256::digest(definition)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn is_trusted(
    paths: &Paths,
    project: &Path,
    name: &str,
    source: &DataSource,
) -> std::io::Result<bool> {
    let wanted = fingerprint(project, name, source)?;
    match std::fs::read_to_string(store(paths)) {
        Ok(text) => Ok(text.lines().any(|line| line == wanted)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn trust(
    paths: &Paths,
    project: &Path,
    name: &str,
    source: &DataSource,
) -> std::io::Result<()> {
    let line = fingerprint(project, name, source)?;
    let mut directory = std::fs::DirBuilder::new();
    directory.recursive(true);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        directory.mode(0o700);
        options.mode(0o600);
    }
    directory.create(&paths.state_dir)?;
    writeln!(options.open(store(paths))?, "{line}")
}
