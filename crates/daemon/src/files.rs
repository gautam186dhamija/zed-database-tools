//! Files readable only by the current user.
//!
//! On Windows these rely on the profile directory's inherited permissions.

use std::{
    fs::{File, OpenOptions, TryLockError},
    io::Write as _,
    path::Path,
};

use anyhow::{Context as _, Result};

pub fn create_private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    restrict_to_owner(path, 0o700)
}

#[cfg(unix)]
pub fn restrict_to_owner(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .with_context(|| format!("cannot restrict {}", path.display()))
}

#[cfg(not(unix))]
pub fn restrict_to_owner(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

fn private_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
}

/// Takes the single-instance lock and records our pid in it.
/// Returns `None` if another process holds it. The lock lasts as long as the file.
pub fn acquire_lock(path: &Path) -> Result<Option<File>> {
    let mut file = private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    file.set_len(0)?;
    write!(file, "{}", std::process::id())?;
    Ok(Some(file))
}

/// Replaces the file atomically, so readers never see partial contents.
pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    let temporary = path.with_extension("tmp");
    remove_if_exists(&temporary)?;
    private_options()
        .write(true)
        .create_new(true)
        .open(&temporary)?
        .write_all(contents.as_ref())?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

pub fn open_private_append(path: &Path) -> Result<File> {
    let file = private_options().append(true).create(true).open(path)?;
    restrict_to_owner(path, 0o600)?;
    Ok(file)
}

pub fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}
