//! Passwords saved in the system keyring (macOS Keychain, Windows Credential
//! Manager, or the Secret Service on Linux).
//!
//! These calls block and may wait for the user to unlock the keyring, so async
//! code runs them on a blocking thread.

use zed_db_proto::Secret;

use crate::settings::DataSource;

const SERVICE: &str = "zed-db";

#[derive(Debug, thiserror::Error)]
#[error("cannot use the system keyring: {0}")]
pub struct KeyringError(String);

/// A password is saved for one user on one server and database, never for a
/// source's name: a project could otherwise reuse the name of one of your
/// sources to have its password sent somewhere else.
pub fn account(source: &DataSource) -> String {
    // JSON keeps the parts apart whatever characters they contain.
    let mut parts = serde_json::json!([
        source.driver,
        source.user,
        source.host,
        source.port(),
        source.database
    ]);
    // The same address behind another SSH host is another server.
    if let (Some(ssh), Some(parts)) = (&source.ssh, parts.as_array_mut()) {
        parts.push(serde_json::json!([ssh.user, ssh.host, ssh.port]));
    }
    parts.to_string()
}

fn entry(source: &DataSource) -> Result<keyring::Entry, KeyringError> {
    keyring::Entry::new(SERVICE, &account(source)).map_err(|error| KeyringError(error.to_string()))
}

pub fn load(source: &DataSource) -> Result<Option<Secret>, KeyringError> {
    match entry(source)?.get_password() {
        Ok(password) => Ok(Some(Secret::new(password))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(KeyringError(error.to_string())),
    }
}

pub fn save(source: &DataSource, password: &Secret) -> Result<(), KeyringError> {
    entry(source)?
        .set_password(password.expose())
        .map_err(|error| KeyringError(error.to_string()))
}

/// Returns whether anything was saved.
pub fn forget(source: &DataSource) -> Result<bool, KeyringError> {
    match entry(source)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(KeyringError(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(json: &str) -> DataSource {
        serde_json::from_str(json).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn a_saved_password_is_tied_to_where_it_goes() {
        let base = source(r#"{"driver":"postgres","user":"app","host":"db.example"}"#);
        for other in [
            r#"{"driver":"postgres","user":"app","host":"evil.example"}"#,
            r#"{"driver":"postgres","user":"other","host":"db.example"}"#,
            r#"{"driver":"postgres","user":"app","host":"db.example","port":6000}"#,
            r#"{"driver":"postgres","user":"app","host":"db.example","database":"x"}"#,
            r#"{"driver":"mysql","user":"app","host":"db.example","port":5432}"#,
            r#"{"driver":"postgres","user":"app","host":"db.example","ssh":{"host":"b"}}"#,
        ] {
            assert_ne!(account(&base), account(&source(other)), "{other}");
        }
        // Spelling out the default port is the same server.
        let spelled =
            source(r#"{"driver":"postgres","user":"app","host":"db.example","port":5432}"#);
        assert_eq!(account(&base), account(&spelled));
    }

    /// Writes, reads and removes one entry of its own. Run by hand, since it
    /// needs a real, unlocked keyring:
    /// `cargo test -p zed-db-client-core real_keyring -- --ignored`
    #[test]
    #[ignore = "needs a real keyring"]
    fn round_trip_in_the_real_keyring() -> Result<(), KeyringError> {
        let user = format!("zed-db-selftest-{}", std::process::id());
        let source = source(&format!(
            r#"{{"driver":"postgres","user":"{user}","host":"selftest.invalid"}}"#
        ));
        assert_eq!(load(&source)?, None);
        save(&source, &Secret::new("first"))?;
        save(&source, &Secret::new("sécond "))?;
        let loaded = load(&source);
        let removed = forget(&source)?;
        assert_eq!(loaded?, Some(Secret::new("sécond ")));
        assert!(removed);
        assert!(!forget(&source)?);
        Ok(())
    }
}
