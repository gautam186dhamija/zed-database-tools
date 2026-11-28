//! Which source a file uses, and whether it may write.

use zed_db_proto::AccessMode;

use crate::settings::DataSource;

/// The `-- zed-db: source=name mode=ro` comment at the top of a file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub source: Option<String>,
    pub mode: Option<AccessMode>,
}

impl Header {
    /// Looks only at the comments and blank lines before the first statement.
    /// Anything unclear is an error, so a mistyped `mode` is never ignored.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut header = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some(comment) = line.strip_prefix("--").or_else(|| line.strip_prefix('#')) else {
                break;
            };
            let Some(settings) = comment.trim().strip_prefix("zed-db:") else {
                continue;
            };
            for pair in settings.split_whitespace() {
                match pair.split_once('=') {
                    Some(("source", name)) => header.source = Some(name.to_owned()),
                    Some(("mode", "ro" | "read-only")) => {
                        header.mode = Some(AccessMode::ReadOnly);
                    }
                    // `ro` wins if a file asks for both.
                    Some(("mode", "rw" | "read-write")) => {
                        header.mode.get_or_insert(AccessMode::ReadWrite);
                    }
                    _ => return Err(format!("unknown setting {pair:?} in the zed-db header")),
                }
            }
        }
        Ok(header)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Requested {
    pub read_only: bool,
    pub read_write: bool,
    pub header: Option<AccessMode>,
    /// A person is at a terminal and can answer questions.
    pub interactive: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Access {
    pub mode: AccessMode,
    /// Why, in words that follow "read-only: ".
    pub reason: Option<&'static str>,
    /// The person must confirm before this is used.
    pub needs_confirmation: bool,
}

/// A file can only make access stricter. Lifting a read-only default takes a
/// command-line flag and a person to confirm it.
pub fn decide(source: &DataSource, requested: Requested) -> Result<Access, &'static str> {
    let read_only = |reason| {
        Ok(Access {
            mode: AccessMode::ReadOnly,
            reason: Some(reason),
            needs_confirmation: false,
        })
    };
    let read_write = |needs_confirmation| {
        Ok(Access {
            mode: AccessMode::ReadWrite,
            reason: None,
            needs_confirmation,
        })
    };
    if source.read_only {
        if requested.read_write {
            return Err("this data source is read_only in settings, so --read-write is refused");
        }
        return read_only("the data source is read_only");
    }
    if requested.read_only {
        return read_only("--read-only");
    }
    if requested.header == Some(AccessMode::ReadOnly) {
        return read_only("the file's header");
    }
    if requested.read_write {
        if !source.read_only_by_default() {
            return read_write(false);
        }
        if !requested.interactive {
            return Err("writing to this data source must be confirmed in a terminal");
        }
        return read_write(true);
    }
    if !requested.interactive {
        return read_only("not run from a terminal");
    }
    if source.read_only_by_default() {
        return read_only("the data source's default");
    }
    read_write(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AccessMode::{ReadOnly, ReadWrite};

    fn source(json: &str) -> DataSource {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn header_is_read_from_leading_comments_only() {
        let header = Header::parse("-- notes\n\n-- zed-db: source=pg mode=ro\nselect 1;").unwrap();
        assert_eq!(header.source.as_deref(), Some("pg"));
        assert_eq!(header.mode, Some(ReadOnly));
        assert_eq!(
            Header::parse("select 1;\n-- zed-db: source=x").unwrap(),
            Header::default()
        );
        assert_eq!(
            Header::parse("-- zed-db: mode=ro\n-- zed-db: mode=rw")
                .unwrap()
                .mode,
            Some(ReadOnly)
        );
        assert!(Header::parse("-- zed-db: mode=readonly").is_err());
        assert!(Header::parse("-- zed-db: sourse=x").is_err());
    }

    #[test]
    fn access_rules() {
        let plain = source(r#"{"driver": "postgres", "user": "u"}"#);
        let prod = source(r#"{"driver": "postgres", "user": "u", "color": "prod"}"#);
        let forced = source(r#"{"driver": "postgres", "user": "u", "read_only": true}"#);
        let person = Requested {
            interactive: true,
            ..Requested::default()
        };
        let mode = |source, requested| decide(source, requested).map(|access| access.mode);

        assert_eq!(mode(&plain, person), Ok(ReadWrite));
        assert_eq!(
            mode(&plain, Requested::default()),
            Ok(ReadOnly),
            "no terminal"
        );
        assert_eq!(mode(&prod, person), Ok(ReadOnly));
        assert_eq!(mode(&forced, person), Ok(ReadOnly));

        let header_rw = Requested {
            header: Some(ReadWrite),
            ..person
        };
        assert_eq!(mode(&prod, header_rw), Ok(ReadOnly), "a file cannot lift");

        let flag_rw = Requested {
            read_write: true,
            ..person
        };
        assert!(decide(&prod, flag_rw).unwrap().needs_confirmation);
        assert!(!decide(&plain, flag_rw).unwrap().needs_confirmation);
        assert!(decide(&forced, flag_rw).is_err());
        assert!(
            decide(
                &prod,
                Requested {
                    interactive: false,
                    ..flag_rw
                }
            )
            .is_err()
        );

        let header_ro = Requested {
            header: Some(ReadOnly),
            ..flag_rw
        };
        assert_eq!(mode(&plain, header_ro), Ok(ReadOnly), "the stricter wins");
    }
}
