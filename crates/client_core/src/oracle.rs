//! Finds Oracle Instant Client, which the daemon loads for Oracle sources.
//!
//! On Linux the client's libraries find each other only through
//! `LD_LIBRARY_PATH`, which a process must have when it starts. So whoever
//! starts the daemon sets it.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

/// Names the client's folder, overriding the places searched.
pub const VARIABLE: &str = "ZED_DB_ORACLE_CLIENT";

const LIBRARY: &str = if cfg!(windows) {
    "oci.dll"
} else if cfg!(target_os = "macos") {
    "libclntsh.dylib"
} else {
    "libclntsh.so"
};

/// The folder holding the client library, if one is found.
pub fn client_directory() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os(VARIABLE) {
        return Some(named.into());
    }
    let home = directories::BaseDirs::new().map(|base| base.home_dir().to_owned());
    let parents = home
        .map(|home| home.join(".local/opt/oracle"))
        .into_iter()
        .chain([PathBuf::from("/opt/oracle")]);
    let unpacked = parents.filter_map(|parent| newest_in(&parent));
    let from_home = std::env::var_os("ORACLE_HOME")
        .map(|home| Path::new(&home).join("lib"))
        .filter(|directory| directory.join(LIBRARY).exists());
    from_home.into_iter().chain(unpacked).next()
}

/// The newest `instantclient…` folder in `parent` that holds the library.
fn newest_in(parent: &Path) -> Option<PathBuf> {
    std::fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("instantclient"))
                && path.join(LIBRARY).exists()
        })
        .max_by_key(|path| version(path))
}

/// `instantclient_23_9` is older than `instantclient_23_26`.
fn version(path: &Path) -> Vec<u32> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// Lets the daemon about to be started load the client.
pub(crate) fn prepare(daemon: &mut Command) {
    let Some(directory) = client_directory() else {
        return;
    };
    daemon.env(VARIABLE, &directory);
    if cfg!(all(unix, not(target_os = "macos"))) {
        let existing = std::env::var_os("LD_LIBRARY_PATH");
        if let Some(value) = library_path(&directory, existing) {
            daemon.env("LD_LIBRARY_PATH", value);
        }
    }
}

/// `directory` first. An empty entry would mean the current folder, so none is
/// made.
fn library_path(directory: &Path, existing: Option<OsString>) -> Option<OsString> {
    let rest = existing.filter(|value| !value.is_empty());
    let paths = std::iter::once(directory.to_owned()).chain(
        rest.iter()
            .flat_map(std::env::split_paths)
            .filter(|path| !path.as_os_str().is_empty() && path != directory),
    );
    // Fails only for a folder whose name holds the separator.
    std::env::join_paths(paths).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_client_wins() {
        let ordered = [
            "instantclient_19_8",
            "instantclient_23_9",
            "instantclient_23_26",
        ];
        let versions: Vec<_> = ordered
            .iter()
            .map(|name| version(Path::new(name)))
            .collect();
        assert!(versions.is_sorted(), "{versions:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_library_path_never_gains_an_empty_entry() {
        let directory = Path::new("/client");
        for (existing, expected) in [
            (None, "/client"),
            (Some(""), "/client"),
            (Some("/a::/client:/b:"), "/client:/a:/b"),
        ] {
            let value = library_path(directory, existing.map(OsString::from)).unwrap();
            assert_eq!(value, OsString::from(expected), "{existing:?}");
        }
    }
}
