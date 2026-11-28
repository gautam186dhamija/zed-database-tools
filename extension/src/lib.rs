//! Zed extension: locates or downloads the `zed-db` executable and launches it.

use std::fs;

use zed_extension_api::{
    self as zed, Architecture, LanguageServerId, LanguageServerInstallationStatus as Status, Os,
    Result, settings::LspSettings,
};

const SERVER_ID: &str = "database-tools";
const BINARY_NAME: &str = "zed-db";
/// `owner/name` of the repository publishing releases.
/// While it is private, or has no release, downloading fails.
const RELEASE_REPOSITORY: &str = "gautam186dhamija/zed-database-tools";
const INSTALL_DIR_PREFIX: &str = "zed-db-";

struct DatabaseTools {
    downloaded_binary: Option<String>,
}

impl DatabaseTools {
    /// Order: user setting, then `PATH`, then a downloaded release.
    fn binary(
        &mut self,
        server_id: &LanguageServerId,
        override_path: Option<String>,
        worktree: &zed::Worktree,
    ) -> Result<String> {
        if let Some(path) = override_path.or_else(|| worktree.which(BINARY_NAME)) {
            return Ok(path);
        }
        if let Some(path) = &self.downloaded_binary
            && fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
        {
            return Ok(path.clone());
        }

        let result = download(server_id).map_err(|error| {
            format!(
                "`{BINARY_NAME}` was not found and could not be downloaded ({error}). \
                 Put it on your PATH, or set lsp.{SERVER_ID}.binary.path in Zed's settings."
            )
        });
        let status = match &result {
            Ok(_) => Status::None,
            Err(error) => Status::Failed(error.clone()),
        };
        zed::set_language_server_installation_status(server_id, &status);
        let path = result?;
        self.downloaded_binary = Some(path.clone());
        Ok(path)
    }
}

fn download(server_id: &LanguageServerId) -> Result<String> {
    zed::set_language_server_installation_status(server_id, &Status::CheckingForUpdate);
    let release = zed::latest_github_release(
        RELEASE_REPOSITORY,
        zed::GithubReleaseOptions {
            require_assets: true,
            pre_release: false,
        },
    )?;

    let (os, architecture) = zed::current_platform();
    let (asset_name, file_type, executable) = release_asset(os, architecture)?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == asset_name)
        .ok_or_else(|| format!("release {} has no asset {asset_name}", release.version))?;

    let directory = format!("{INSTALL_DIR_PREFIX}{}", release.version);
    let binary = format!("{directory}/{executable}");
    if !fs::metadata(&binary).is_ok_and(|metadata| metadata.is_file()) {
        zed::set_language_server_installation_status(server_id, &Status::Downloading);
        zed::download_file(&asset.download_url, &directory, file_type)?;
        zed::make_file_executable(&binary)?;
        remove_other_versions(&directory);
    }
    Ok(binary)
}

/// Asset names must match `.github/workflows/release.yml`.
fn release_asset(
    os: Os,
    architecture: Architecture,
) -> Result<(String, zed::DownloadedFileType, &'static str)> {
    let architecture = match architecture {
        Architecture::Aarch64 => "aarch64",
        Architecture::X8664 => "x86_64",
        Architecture::X86 => return Err("32-bit x86 is not supported".into()),
    };
    let (platform, extension, file_type, executable) = match os {
        Os::Linux => (
            "unknown-linux-gnu",
            "tar.gz",
            zed::DownloadedFileType::GzipTar,
            "zed-db",
        ),
        Os::Mac => (
            "apple-darwin",
            "tar.gz",
            zed::DownloadedFileType::GzipTar,
            "zed-db",
        ),
        Os::Windows if architecture == "x86_64" => (
            "pc-windows-msvc",
            "zip",
            zed::DownloadedFileType::Zip,
            "zed-db.exe",
        ),
        Os::Windows => return Err("Windows on ARM is not supported yet".into()),
    };
    Ok((
        format!("{BINARY_NAME}-{architecture}-{platform}.{extension}"),
        file_type,
        executable,
    ))
}

/// Best effort: a leftover old version only wastes disk space.
fn remove_other_versions(keep: &str) {
    let Ok(entries) = fs::read_dir(".") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(INSTALL_DIR_PREFIX) && name != keep {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

impl zed::Extension for DatabaseTools {
    fn new() -> Self {
        Self {
            downloaded_binary: None,
        }
    }

    fn language_server_command(
        &mut self,
        server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let settings = LspSettings::for_worktree(SERVER_ID, worktree)
            .ok()
            .and_then(|settings| settings.binary);
        let (override_path, arguments) = match settings {
            Some(binary) => (binary.path, binary.arguments),
            None => (None, None),
        };
        Ok(zed::Command {
            command: self.binary(server_id, override_path, worktree)?,
            args: arguments.unwrap_or_else(|| vec!["lsp".into()]),
            // Carries variables the Oracle client needs, such as LD_LIBRARY_PATH.
            env: worktree.shell_env(),
        })
    }
}

zed::register_extension!(DatabaseTools);
