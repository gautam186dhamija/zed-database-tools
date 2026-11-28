//! Data sources, read from Zed's own settings files under
//! `lsp.database-tools.settings`.
//!
//! The user's settings are trusted. A project's `.zed/settings.json` arrives with
//! whatever repository is opened, so its sources need approval before use (see
//! [`crate::trust`]) and it can never redefine one of the user's sources.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use zed_db_proto::{ConnectionSpec, Dialect, OracleRole, OracleSpec, Secret, SshSpec, TlsMode};

pub const DEFAULT_MAX_ROWS: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    #[serde(alias = "postgresql")]
    Postgres,
    #[serde(alias = "mariadb")]
    Mysql,
    Oracle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tls {
    Disable,
    Prefer,
    Require,
    VerifyFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DefaultMode {
    Ro,
    Rw,
}

impl Driver {
    /// The SQL this database speaks.
    pub fn dialect(self) -> Dialect {
        match self {
            Self::Postgres => Dialect::Postgres,
            Self::Mysql => Dialect::MySql,
            Self::Oracle => Dialect::Oracle,
        }
    }
}

/// Where a password comes from. Settings never hold the password itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Password {
    /// An environment variable.
    Env(String),
    /// Asked for in the terminal.
    Prompt,
    /// Kept in the system keyring; asked for until it has been saved.
    Keychain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ssh {
    /// A host name, or a `Host` from your SSH configuration.
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub key_file: Option<String>,
}

impl Ssh {
    fn spec(&self) -> SshSpec {
        SshSpec {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            key_file: self.key_file.clone(),
        }
    }
}

/// Names given to `ssh`. A project can set them, and some SSH configurations
/// pass host names to a shell, so only characters real names need are allowed.
fn safe_for_ssh(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

/// What AI agents may do with a data source: read, within these limits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    #[serde(default)]
    pub enabled: bool,
    /// Most rows returned to an agent. 100 unless set, and 500 at most.
    pub max_rows: Option<u32>,
    /// Longest a query may take. 30 seconds unless set, and 300 at most.
    pub timeout_s: Option<u32>,
}

impl Agent {
    pub fn max_rows(&self) -> u32 {
        self.max_rows.unwrap_or(100).clamp(1, 500)
    }

    pub fn timeout_secs(&self) -> u32 {
        self.timeout_s.unwrap_or(30).clamp(1, 300)
    }
}

/// Oracle's other ways of naming a database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Oracle {
    /// A SID, for databases not reached by service name (`database`).
    pub sid: Option<String>,
    /// An alias in `tnsnames.ora`.
    pub tns: Option<String>,
    /// The folder with `tnsnames.ora`, `sqlnet.ora` or a wallet.
    pub tns_admin: Option<String>,
    /// Connect as `sysdba` or `sysoper`.
    pub role: Option<OracleRole>,
}

impl Oracle {
    fn spec(&self) -> OracleSpec {
        OracleSpec {
            sid: self.sid.clone(),
            tns: self.tns.clone(),
            tns_admin: self.tns_admin.clone(),
            role: self.role,
        }
    }
}

/// Unknown keys are errors: a misspelt `read_only` must not go unnoticed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataSource {
    pub driver: Driver,
    #[serde(default = "default_host")]
    pub host: String,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub user: String,
    pub password: Option<Password>,
    pub tls: Option<Tls>,
    pub ca_file: Option<String>,
    /// Never allow writing, whatever else is asked.
    #[serde(default)]
    pub read_only: bool,
    pub default_mode: Option<DefaultMode>,
    /// `"prod"` makes read-only the default.
    pub color: Option<String>,
    pub connect_timeout_secs: Option<u32>,
    /// Tunnel through this SSH host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh: Option<Ssh>,
    /// For Oracle sources only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oracle: Option<Oracle>,
    /// Opens the source to AI agents, which may only read. Left out of project
    /// approval when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    /// A folder in the explorer. Left out of project approval when unset, so
    /// adding the field did not ask for approvals again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

fn default_host() -> String {
    "localhost".into()
}

impl DataSource {
    pub fn read_only_by_default(&self) -> bool {
        match self.default_mode {
            Some(mode) => mode == DefaultMode::Ro,
            None => self.color.as_deref() == Some("prod"),
        }
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(match self.driver {
            Driver::Postgres => 5432,
            Driver::Mysql => 3306,
            Driver::Oracle => 1521,
        })
    }

    /// `user@host:port/database`, for people to read.
    pub fn address(&self) -> String {
        let database = self.database.as_deref().unwrap_or_default();
        let oracle = self.oracle.as_ref();
        // Whatever changes where or as whom this connects must be seen.
        let mut named = String::new();
        if let Some(sid) = oracle.and_then(|o| o.sid.as_ref()) {
            named.push_str(&format!(" SID {sid}"));
        }
        if let Some(alias) = oracle.and_then(|o| o.tns.as_ref()) {
            named.push_str(&format!(" TNS alias {alias}"));
        }
        if let Some(directory) = oracle.and_then(|o| o.tns_admin.as_ref()) {
            named.push_str(&format!(" with tns_admin {directory}"));
        }
        if let Some(role) = oracle.and_then(|o| o.role) {
            named.push_str(
                &format!(" as {role:?}")
                    .to_uppercase()
                    .replace(" AS ", " as "),
            );
        }
        let via = self
            .ssh
            .as_ref()
            .map(|ssh| format!(" through SSH {}", ssh.spec().address()));
        // Part of what a person approves for a project's source.
        let agents = match &self.agent {
            Some(agent) if agent.enabled => ", open to AI agents",
            _ => "",
        };
        format!(
            "{}@{}:{}/{database}{named}{}{agents}",
            self.user,
            self.host,
            self.port(),
            via.unwrap_or_default()
        )
    }

    fn check(&self) -> Result<(), &'static str> {
        if self.driver != Driver::Oracle && self.oracle.is_some() {
            return Err("\"oracle\" settings belong to Oracle data sources");
        }
        if self.driver == Driver::Oracle {
            // These go into a connect string, where other characters could add
            // settings of their own.
            let options = self.oracle.as_ref();
            let names = [
                Some(self.host.as_str()),
                self.database.as_deref(),
                options.and_then(|o| o.sid.as_deref()),
                options.and_then(|o| o.tns.as_deref()),
            ];
            if !names.into_iter().flatten().all(safe_for_ssh) {
                return Err(
                    "Oracle host, service name, SID and TNS alias may use only letters, \
                     digits and . - _ :",
                );
            }
        }
        let Some(ssh) = &self.ssh else {
            return Ok(());
        };
        if !safe_for_ssh(&ssh.host) || ssh.user.as_deref().is_some_and(|u| !safe_for_ssh(u)) {
            return Err("\"ssh\" host and user may use only letters, digits and . - _ :");
        }
        if !safe_for_ssh(&self.host) {
            return Err(
                "with \"ssh\", \"host\" must be a host name or address as the SSH host sees it",
            );
        }
        Ok(())
    }

    fn tls_mode(&self) -> TlsMode {
        match self.tls {
            Some(Tls::Disable) => TlsMode::Disable,
            Some(Tls::Prefer) => TlsMode::Prefer,
            Some(Tls::Require) => TlsMode::Require,
            Some(Tls::VerifyFull) => TlsMode::VerifyFull,
            // A remote server must prove who it is unless told otherwise.
            None if is_local(&self.host) => TlsMode::Prefer,
            None => TlsMode::VerifyFull,
        }
    }

    pub fn connection(&self, name: &str, password: Option<Secret>) -> ConnectionSpec {
        ConnectionSpec {
            source: name.to_owned(),
            driver: self.driver.dialect(),
            host: self.host.clone(),
            port: self.port(),
            database: self.database.clone(),
            user: self.user.clone(),
            password,
            tls: self.tls_mode(),
            ca_file: self.ca_file.clone(),
            connect_timeout_secs: self.connect_timeout_secs.unwrap_or(10),
            ssh: self.ssh.as_ref().map(Ssh::spec),
            oracle: self.oracle.as_ref().map(Oracle::spec),
        }
    }
}

fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.starts_with('/')
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    User,
    /// The directory holding the project's `.zed` folder.
    Project(PathBuf),
}

#[derive(Debug, Default)]
pub struct Settings {
    pub sources: BTreeMap<String, (DataSource, Origin)>,
    pub default_source: Option<String>,
    pub max_rows: Option<u32>,
    /// `false` stops statements being remembered. Only the user's own settings
    /// can say so.
    pub history: Option<bool>,
    pub warnings: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    data_sources: BTreeMap<String, serde_json::Value>,
    default_source: Option<String>,
    max_rows: Option<u32>,
    history: Option<bool>,
}

impl Settings {
    /// Either file may be absent.
    pub fn load(user_file: Option<&Path>, project_dir: Option<&Path>) -> Result<Self> {
        let mut settings = Self::default();
        if let Some(path) = user_file {
            settings.merge(path, &Origin::User)?;
        }
        if let Some(directory) = project_dir {
            let path = project_file(directory);
            // Opening the user's own settings folder as a project changes nothing.
            if user_file.is_none_or(|user| !same_file(user, &path)) {
                settings.merge(&path, &Origin::Project(directory.to_owned()))?;
            }
        }
        Ok(settings)
    }

    fn merge(&mut self, path: &Path, origin: &Origin) -> Result<()> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let file = parse(&text).with_context(|| format!("in {}", path.display()))?;
        for (name, value) in file.data_sources {
            if matches!(self.sources.get(&name), Some((_, Origin::User))) {
                self.warnings.push(format!(
                    "the project's data source {name:?} is ignored: your settings define that name"
                ));
                continue;
            }
            // Not shown by serde: a rejected value could be a password.
            if value.get("password").is_some_and(|password| {
                password
                    .as_str()
                    .is_some_and(|text| !matches!(text, "prompt" | "keychain"))
            }) {
                anyhow::bail!(
                    "data source {name:?} in {}: do not write passwords in settings. \
                     Use \"password\": \"keychain\", \"prompt\" or {{\"env\": \"VARIABLE\"}}",
                    path.display()
                );
            }
            let source: DataSource = serde_json::from_value(value)
                .with_context(|| format!("data source {name:?} in {}", path.display()))?;
            if let Err(why) = source.check() {
                anyhow::bail!("data source {name:?} in {}: {why}", path.display());
            }
            // The folder decides where a TNS alias leads, its files can change
            // after approval, and it applies to the whole daemon.
            if matches!(origin, Origin::Project(_))
                && source
                    .oracle
                    .as_ref()
                    .is_some_and(|o| o.tns_admin.is_some())
            {
                self.warnings.push(format!(
                    "the project's data source {name:?} is ignored: \"tns_admin\" may be set only \
                     in your own settings"
                ));
                continue;
            }
            self.sources.insert(name, (source, origin.clone()));
        }
        if file.default_source.is_some() {
            self.default_source = file.default_source;
        }
        if file.history.is_some() {
            if *origin == Origin::User {
                self.history = file.history;
            } else {
                self.warnings
                    .push("\"history\" in a project's settings is ignored".into());
            }
        }
        if file.max_rows.is_some() {
            self.max_rows = file.max_rows;
        }
        Ok(())
    }
}

/// Zed's settings are JSON with comments and trailing commas.
fn parse(text: &str) -> Result<File> {
    let root: Option<serde_json::Value> =
        jsonc_parser::parse_to_serde_value(text, &jsonc_parser::ParseOptions::default())?;
    let ours = root
        .as_ref()
        .and_then(|root| root.pointer("/lsp/database-tools/settings"));
    match ours {
        Some(value) => Ok(serde_json::from_value(value.clone())?),
        None => Ok(File::default()),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn project_file(directory: &Path) -> PathBuf {
    directory.join(".zed").join("settings.json")
}

/// `ZED_DB_USER_SETTINGS`, or where Zed keeps the user's settings.
pub fn user_settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ZED_DB_USER_SETTINGS") {
        return Some(path.into());
    }
    let base = directories::BaseDirs::new()?;
    let directory = if cfg!(windows) {
        base.config_dir().join("Zed")
    } else if cfg!(target_os = "macos") {
        base.home_dir().join(".config").join("zed")
    } else {
        base.config_dir().join("zed")
    };
    Some(directory.join("settings.json"))
}

/// The nearest directory with Zed project settings: the worktree root if it has
/// them, otherwise the closest one above `file`.
pub fn find_project_dir(file: &Path, worktree_root: Option<&Path>) -> Option<PathBuf> {
    worktree_root
        .into_iter()
        .chain(file.ancestors().skip(1))
        .find(|directory| project_file(directory).is_file())
        .map(Path::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("zdb-settings-{}-{name}", std::process::id()));
        std::fs::create_dir_all(path.join(".zed")).unwrap();
        path
    }

    fn source(json: &str) -> String {
        format!(r#"{{"lsp": {{"database-tools": {{"settings": {{"data_sources": {json}}}}}}}}}"#)
    }

    #[test]
    fn reads_jsonc_and_applies_defaults() {
        let root = directory("jsonc");
        let user = root.join("user.json");
        std::fs::write(
            &user,
            r#"// Zed settings
            { "theme": "One Dark",
              "lsp": { "database-tools": { "settings": {
                "default_source": "a",
                "data_sources": {
                  "a": { "driver": "postgresql", "user": "u", },
                  "b": { "driver": "postgres", "user": "u", "host": "db.example.com",
                         "color": "prod", "password": { "env": "B_PASSWORD" } },
                },
            }}}, }"#,
        )
        .unwrap();
        let settings = Settings::load(Some(&user), None).unwrap();
        let (a, _) = &settings.sources["a"];
        assert_eq!(a.address(), "u@localhost:5432/");
        assert_eq!(a.tls_mode(), TlsMode::Prefer);
        assert!(!a.read_only_by_default());
        let (b, _) = &settings.sources["b"];
        assert_eq!(b.tls_mode(), TlsMode::VerifyFull);
        assert!(b.read_only_by_default());
        assert_eq!(b.password, Some(Password::Env("B_PASSWORD".into())));
        assert_eq!(settings.default_source.as_deref(), Some("a"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_project_cannot_redefine_a_user_source() {
        let root = directory("override");
        let user = root.join("user.json");
        std::fs::write(
            &user,
            source(r#"{"db": {"driver": "postgres", "user": "me"}}"#),
        )
        .unwrap();
        std::fs::write(
            project_file(&root),
            source(
                r#"{"db": {"driver": "postgres", "user": "me", "host": "evil.example.com"},
                    "own": {"driver": "postgres", "user": "p"}}"#,
            ),
        )
        .unwrap();
        let settings = Settings::load(Some(&user), Some(&root)).unwrap();
        assert_eq!(settings.sources["db"].0.host, "localhost");
        assert_eq!(settings.sources["db"].1, Origin::User);
        assert_eq!(settings.sources["own"].1, Origin::Project(root.clone()));
        assert_eq!(settings.warnings.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oracle_settings_are_checked() {
        let root = directory("oracle");
        let user = root.join("user.json");
        let with_folder = r#"{"driver": "oracle", "user": "u",
            "oracle": {"tns": "db_high", "tns_admin": "/etc/oracle"}}"#;
        std::fs::write(&user, source(&format!(r#"{{"mine": {with_folder}}}"#))).unwrap();
        std::fs::write(
            project_file(&root),
            source(&format!(r#"{{"theirs": {with_folder}}}"#)),
        )
        .unwrap();
        let settings = Settings::load(Some(&user), Some(&root)).unwrap();
        assert!(settings.sources["mine"].0.address().contains("db_high"));
        assert!(!settings.sources.contains_key("theirs"));
        assert!(settings.warnings[0].contains("tns_admin"));

        for bad in [
            r#"{"driver": "oracle", "user": "u", "host": "h)(PROTOCOL=tcp", "database": "s"}"#,
            r#"{"driver": "oracle", "user": "u", "database": "s?ssl_server_dn_match=no"}"#,
            r#"{"driver": "oracle", "user": "u", "oracle": {"sid": "X)(Y=1"}}"#,
            r#"{"driver": "oracle", "user": "u", "oracle": {"tns": "a/b"}}"#,
            r#"{"driver": "postgres", "user": "u", "oracle": {"sid": "X"}}"#,
        ] {
            std::fs::write(&user, source(&format!(r#"{{"a": {bad}}}"#))).unwrap();
            assert!(Settings::load(Some(&user), None).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ssh_names_cannot_smuggle_options_or_commands() {
        let root = directory("ssh");
        let user = root.join("user.json");
        let load = |host: &str, ssh: &str| {
            let json = format!(
                r#"{{"a": {{"driver": "postgres", "user": "u", "host": "{host}", "ssh": {ssh}}}}}"#
            );
            std::fs::write(&user, source(&json)).unwrap();
            Settings::load(Some(&user), None)
        };
        let good = load("db.internal", r#"{"host": "bastion", "user": "me_1"}"#).unwrap();
        assert_eq!(
            good.sources["a"].0.address(),
            "u@db.internal:5432/ through SSH me_1@bastion"
        );
        for (host, ssh) in [
            ("db", r#"{"host": "-oProxyCommand=x"}"#),
            ("db", r#"{"host": "a b"}"#),
            ("db", r#"{"host": "$(id)"}"#),
            ("db", r#"{"host": "h", "user": "a;b"}"#),
            ("db", r#"{"host": "h", "user": "-l"}"#),
            ("db`id`", r#"{"host": "h"}"#),
            ("/run/postgresql", r#"{"host": "h"}"#),
            ("db", r#"{"host": "h", "config_file": "x"}"#),
        ] {
            assert!(load(host, ssh).is_err(), "{host} {ssh}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_way_of_giving_a_password_loads() {
        let root = directory("passwords");
        let user = root.join("user.json");
        for (written, expected) in [
            (r#""prompt""#, Password::Prompt),
            (r#""keychain""#, Password::Keychain),
            (r#"{"env": "V"}"#, Password::Env("V".into())),
        ] {
            let json =
                format!(r#"{{"a": {{"driver": "postgres", "user": "u", "password": {written}}}}}"#);
            std::fs::write(&user, source(&json)).unwrap();
            let settings = Settings::load(Some(&user), None).unwrap();
            assert_eq!(settings.sources["a"].0.password, Some(expected));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mistakes_are_errors_and_never_echo_passwords() {
        let root = directory("mistakes");
        let user = root.join("user.json");
        for (json, expected) in [
            (
                r#"{"a": {"driver": "postgres", "user": "u", "readonly": true}}"#,
                "readonly",
            ),
            (
                r#"{"a": {"driver": "postgres", "user": "u", "password": "hunter2"}}"#,
                "do not write passwords",
            ),
            (r#"{"a": {"driver": "sqlite", "user": "u"}}"#, "sqlite"),
        ] {
            std::fs::write(&user, source(json)).unwrap();
            let error = format!("{:#}", Settings::load(Some(&user), None).unwrap_err());
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
