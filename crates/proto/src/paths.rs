//! Per-user file locations. Every process must resolve these identically.
//!
//! `ZED_DB_HOME` overrides everything, which isolates tests and side-by-side installs.

use std::path::PathBuf;

use interprocess::local_socket::Name;

#[derive(Debug, Clone)]
pub struct Paths {
    /// Socket and lock file.
    pub runtime_dir: PathBuf,
    /// Token, logs and generated files.
    pub state_dir: PathBuf,
}

impl Paths {
    /// Returns `None` when no home directory can be determined.
    pub fn from_env() -> Option<Self> {
        if let Some(home) = std::env::var_os("ZED_DB_HOME").filter(|value| !value.is_empty()) {
            let home = PathBuf::from(home);
            return Some(Self {
                runtime_dir: home.join("run"),
                state_dir: home.join("state"),
            });
        }
        let base = directories::BaseDirs::new()?;
        let state_dir = base
            .state_dir()
            .unwrap_or_else(|| base.data_local_dir())
            .join("zed-db");
        let runtime_dir = base
            .runtime_dir()
            .map_or_else(|| state_dir.join("run"), |dir| dir.join("zed-db"));
        Some(Self {
            runtime_dir,
            state_dir,
        })
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime_dir.join("daemon.sock")
    }

    pub fn lock(&self) -> PathBuf {
        self.runtime_dir.join("daemon.lock")
    }

    pub fn token(&self) -> PathBuf {
        self.state_dir.join("token")
    }

    pub fn daemon_log(&self) -> PathBuf {
        self.state_dir.join("daemon.log")
    }

    /// The local socket the daemon listens on: a file on Unix, a named pipe on Windows.
    pub fn socket_name(&self) -> std::io::Result<Name<'static>> {
        #[cfg(unix)]
        {
            use interprocess::local_socket::{GenericFilePath, ToFsName};
            self.socket().to_fs_name::<GenericFilePath>()
        }
        #[cfg(windows)]
        {
            use interprocess::local_socket::{GenericNamespaced, ToNsName};
            self.pipe_name().to_ns_name::<GenericNamespaced>()
        }
    }

    /// Windows named pipes live in a global namespace, so the name is derived
    /// from the runtime directory to keep users and `ZED_DB_HOME`s apart.
    #[cfg(windows)]
    fn pipe_name(&self) -> String {
        // FNV-1a: stable across processes and Rust versions.
        let hash = self
            .runtime_dir
            .to_string_lossy()
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
        format!("zed-db-{hash:016x}")
    }
}
