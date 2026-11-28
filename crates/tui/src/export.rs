//! Writes rows as text for the clipboard or a file.

use std::io::Write as _;

use zed_db_proto::{Column, Dialect};

use zed_db_proto::is_numeric_type;

use crate::grid::Row;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Tsv,
    Csv,
    Json,
    Markdown,
    Insert,
    Html,
}

impl Format {
    pub const ALL: [(char, Self, &'static str); 6] = [
        ('t', Self::Tsv, "TSV"),
        ('c', Self::Csv, "CSV"),
        ('j', Self::Json, "JSON"),
        ('m', Self::Markdown, "Markdown"),
        ('i', Self::Insert, "SQL INSERT"),
        ('h', Self::Html, "HTML"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, format, _)| *format == self)
            .map_or("", |(_, _, name)| name)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Tsv => "tsv",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Markdown => "md",
            Self::Insert => "sql",
            Self::Html => "html",
        }
    }
}

struct Data<'a> {
    columns: Vec<&'a Column>,
    rows: Vec<Vec<Option<&'a str>>>,
}

/// `selected` picks and orders the columns. TSV for the clipboard has no
/// header when `header` is false; other formats always name their columns.
pub fn format(
    format: Format,
    columns: &[Column],
    selected: &[usize],
    rows: &[&Row],
    header: bool,
    dialect: Dialect,
) -> String {
    let data = Data {
        columns: selected.iter().filter_map(|i| columns.get(*i)).collect(),
        rows: rows
            .iter()
            .map(|row| {
                selected
                    .iter()
                    .map(|i| row.get(*i).and_then(Option::as_deref))
                    .collect()
            })
            .collect(),
    };
    match format {
        Format::Tsv => delimited(&data, '\t', header),
        Format::Csv => delimited(&data, ',', true),
        Format::Json => json(&data),
        Format::Markdown => markdown(&data),
        Format::Insert => insert(&data, dialect),
        Format::Html => html(&data),
    }
}

/// RFC 4180 quoting. NULL is empty; an empty string is `""`.
fn delimited(data: &Data, separator: char, header: bool) -> String {
    let cell = |value: Option<&str>| match value {
        None => String::new(),
        Some(value) => {
            let needs_quotes = value.is_empty()
                || value.contains([separator, '"', '\n', '\r'])
                || value.starts_with(' ')
                || value.ends_with(' ');
            if needs_quotes {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value.to_owned()
            }
        }
    };
    let join = |cells: Vec<String>| cells.join(&separator.to_string()) + "\n";
    let mut out = String::new();
    if header {
        out.push_str(&join(
            data.columns.iter().map(|c| cell(Some(&c.name))).collect(),
        ));
    }
    for row in &data.rows {
        out.push_str(&join(row.iter().map(|value| cell(*value)).collect()));
    }
    out
}

fn json_string(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// Numbers and JSON are copied as the server wrote them, so no precision is
/// lost on the way.
fn json_value(column: &Column, value: Option<&str>) -> String {
    let Some(value) = value else {
        return "null".into();
    };
    let embeds = match column.type_name.as_str() {
        "bool" => match value {
            "t" => return "true".into(),
            "f" => return "false".into(),
            _ => false,
        },
        "json" | "jsonb" => true,
        name => is_numeric_type(name),
    };
    // `NaN` and `Infinity` are not JSON, and neither is a value cut short.
    if embeds && serde_json::from_str::<serde::de::IgnoredAny>(value).is_ok() {
        value.to_owned()
    } else {
        json_string(value)
    }
}

fn json(data: &Data) -> String {
    // Repeated names would silently overwrite each other.
    let mut keys: Vec<String> = Vec::new();
    for column in &data.columns {
        let mut key = column.name.clone();
        let mut number = 2;
        while keys.contains(&key) {
            key = format!("{}_{number}", column.name);
            number += 1;
        }
        keys.push(key);
    }
    let objects: Vec<String> = data
        .rows
        .iter()
        .map(|row| {
            let fields: Vec<String> = row
                .iter()
                .zip(&data.columns)
                .zip(&keys)
                .map(|((value, column), key)| {
                    format!("{}: {}", json_string(key), json_value(column, *value))
                })
                .collect();
            format!("  {{{}}}", fields.join(", "))
        })
        .collect();
    format!("[\n{}\n]\n", objects.join(",\n"))
}

fn markdown(data: &Data) -> String {
    let escape = |text: &str| {
        text.replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace('<', "&lt;")
            .replace("\r\n", "<br>")
            .replace(['\n', '\r'], "<br>")
    };
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let mut out = line(data.columns.iter().map(|c| escape(&c.name)).collect());
    out.push_str(&line(data.columns.iter().map(|_| "---".into()).collect()));
    for row in &data.rows {
        out.push_str(&line(
            row.iter()
                .map(|value| value.map_or_else(|| "NULL".into(), escape))
                .collect(),
        ));
    }
    out
}

/// The source table is not known, so the statements name `my_table`.
fn insert(data: &Data, dialect: Dialect) -> String {
    let mysql = dialect == Dialect::MySql;
    let identifier = |name: &str| {
        let mark = if mysql { '`' } else { '"' };
        format!(
            "{mark}{}{mark}",
            name.replace(mark, &format!("{mark}{mark}"))
        )
    };
    let string = |value: &str| {
        // MySQL reads a backslash as an escape: left alone, one at the end
        // would swallow the closing quote and let the value become SQL.
        let value = if mysql {
            value.replace('\\', r"\\")
        } else {
            value.to_owned()
        };
        format!("'{}'", value.replace('\'', "''"))
    };
    let names: Vec<String> = data.columns.iter().map(|c| identifier(&c.name)).collect();
    data.rows
        .iter()
        .map(|row| {
            let values: Vec<String> = row
                .iter()
                .zip(&data.columns)
                .map(|(value, column)| match value {
                    None => "NULL".into(),
                    Some(value)
                        if is_numeric_type(&column.type_name)
                            && value.parse::<f64>().is_ok_and(f64::is_finite) =>
                    {
                        (*value).to_owned()
                    }
                    Some(value) if mysql && is_hex(&column.type_name, value) => (*value).to_owned(),
                    Some(value) => string(value),
                })
                .collect();
            format!(
                "INSERT INTO my_table ({}) VALUES ({});\n",
                names.join(", "),
                values.join(", ")
            )
        })
        .collect()
}

/// MySQL's binary values are shown as `0x…`, which it also reads back. One cut
/// short ends in `…` and is not.
fn is_hex(type_name: &str, value: &str) -> bool {
    matches!(
        type_name,
        "binary" | "varbinary" | "blob" | "bit" | "geometry" | "vector"
    ) && value
        .strip_prefix("0x")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn html(data: &Data) -> String {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut out = String::from("<table>\n<tr>");
    for column in &data.columns {
        out.push_str(&format!("<th>{}</th>", escape(&column.name)));
    }
    out.push_str("</tr>\n");
    for row in &data.rows {
        out.push_str("<tr>");
        for value in row {
            match value {
                Some(value) => out.push_str(&format!("<td>{}</td>", escape(value))),
                None => out.push_str("<td><i>NULL</i></td>"),
            }
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table>\n");
    out
}

/// Never replaces an existing file.
pub fn write_new(path: &str, content: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(content.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(kind: Format) -> String {
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
        };
        let columns = [
            column("id", "numeric"),
            column("a\"b", "text"),
            column("id", "bool"),
        ];
        let rows = [
            vec![
                Some("12345678901234567890.5".into()),
                Some("x,|'<\n".into()),
                Some("t".into()),
            ],
            vec![Some("NaN".into()), Some(String::new()), None],
        ];
        let rows: Vec<&Row> = rows.iter().collect();
        format(kind, &columns, &[0, 1, 2], &rows, true, Dialect::Postgres)
    }

    #[test]
    fn csv_keeps_null_and_empty_apart() {
        assert_eq!(
            sample(Format::Csv),
            "id,\"a\"\"b\",id\n12345678901234567890.5,\"x,|'<\n\",t\nNaN,\"\",\n"
        );
    }

    #[test]
    fn json_keeps_precision_and_every_column() {
        let text = sample(Format::Json);
        assert!(text.contains("\"id\": 12345678901234567890.5"), "{text}");
        assert!(text.contains("\"id\": \"NaN\"") && text.contains("\"id_2\": true"));
        assert!(text.contains("\"id_2\": null"));
        serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    }

    #[test]
    fn markup_and_sql_are_escaped() {
        assert!(sample(Format::Markdown).contains("x,\\|'&lt;<br>"));
        assert!(sample(Format::Html).contains("x,|'&lt;\n"));
        assert!(sample(Format::Insert).starts_with(
            "INSERT INTO my_table (\"id\", \"a\"\"b\", \"id\") VALUES (12345678901234567890.5, 'x,|''<\n', 't');"
        ));
        assert!(sample(Format::Insert).contains("VALUES ('NaN', '', NULL);"));
    }

    #[test]
    fn mysql_inserts_cannot_be_broken_out_of() {
        let column = |name: &str, type_name: &str| Column {
            name: name.into(),
            type_name: type_name.into(),
        };
        let columns = [
            column("a`b", "varchar"),
            column("note", "text"),
            column("data", "blob"),
            column("text", "text"),
        ];
        let rows = [vec![
            Some(r"ends in \".into()),
            Some("'); drop table t; --".into()),
            Some("0x00FF".into()),
            Some("0x00FF".into()),
        ]];
        let rows: Vec<&Row> = rows.iter().collect();
        let copied = format(
            Format::Insert,
            &columns,
            &[0, 1, 2, 3],
            &rows,
            true,
            Dialect::MySql,
        );
        let expected = concat!(
            "INSERT INTO my_table (`a``b`, `note`, `data`, `text`) VALUES ",
            r"('ends in \\', '''); drop table t; --', 0x00FF, '0x00FF');",
            "\n"
        );
        assert_eq!(copied, expected);
    }

    #[test]
    fn existing_files_are_not_replaced() {
        let path = std::env::temp_dir().join(format!("zdb-export-{}", std::process::id()));
        let path = path.display().to_string();
        let _ = std::fs::remove_file(&path);
        assert!(write_new(&path, "first").is_ok());
        assert!(write_new(&path, "second").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), "first");
        let _ = std::fs::remove_file(&path);
    }
}
