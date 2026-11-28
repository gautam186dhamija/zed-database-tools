//! Reads Oracle's `ALL_` views, which show only what the current user can use.
//! One query per kind of object, over the schemas Oracle does not maintain
//! itself, and the current one.
//!
//! Definitions are built from these views: `DBMS_METADATA` does not work in a
//! read-only session.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use ::oracle as oci;
use zed_db_proto::{
    Catalog, CatalogColumn, ForeignKey, Function, ObjectKind, Relation, RelationKind, SchemaObject,
    TablePart, TablePartKind,
};

use super::{Session, database_error, lost, stopped};
use crate::DriverError;

/// Rows fetched per round trip: catalogs run to many thousands.
const FETCH_ROWS: u32 = 2000;
/// Longest check condition kept.
const MAX_DEFINITION_LEN: usize = 4096;
/// The server has no such column: it is older than `SEARCH_CONDITION_VC`.
const NO_SUCH_COLUMN: i32 = 904;
/// Replaced in each query by the schemas to read.
const OWNERS: &str = "{owners}";
const OWNER_QUERY: &str = "SELECT username FROM all_users WHERE oracle_maintained = 'N' \
     UNION SELECT sys_context('userenv', 'current_schema') FROM dual \
     WHERE sys_context('userenv', 'current_schema') NOT IN ('SYS', 'SYSTEM')";

/// One row, every value as text.
struct Texts(Vec<Option<String>>);

impl Texts {
    fn get(&self, index: usize) -> Option<&str> {
        self.0.get(index)?.as_deref()
    }

    fn text(&self, index: usize) -> String {
        self.get(index).unwrap_or_default().to_owned()
    }
}

/// A relation's place in the catalog, by schema and name.
type Places = HashMap<(String, String), usize>;
type Name = (String, String, String);

impl Session {
    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        let connection = Arc::clone(&self.connection);
        let catalog = tokio::task::spawn_blocking(move || load(&connection))
            .await
            .map_err(stopped)?;
        self.broken |= matches!(catalog, Err(DriverError::ConnectionLost(_)));
        catalog
    }
}

fn load(connection: &oci::Connection) -> Result<Catalog, DriverError> {
    let mut reader = Reader {
        connection,
        owners: String::new(),
    };
    // Looked up once: as a subquery in every query, this takes many times
    // longer.
    let owners: Vec<String> = reader
        .texts(OWNER_QUERY)?
        .iter()
        .map(|row| literal(&row.text(0)))
        .collect();
    reader.owners = if owners.is_empty() {
        "(NULL)".into()
    } else {
        format!("({})", owners.join(", "))
    };
    let current: Vec<String> = reader
        .texts("SELECT sys_context('userenv', 'current_schema') FROM dual")?
        .iter()
        .map(|row| row.text(0))
        .collect();
    let mut catalog = Catalog {
        search_path: current,
        ..Catalog::default()
    };
    let places = reader.relations(&mut catalog)?;
    reader.columns(&mut catalog, &places)?;
    reader.comments(&mut catalog, &places)?;
    reader.keys(&mut catalog, &places)?;
    reader.checks(&mut catalog, &places)?;
    reader.indexes(&mut catalog, &places)?;
    reader.triggers(&mut catalog, &places)?;
    reader.routines(&mut catalog)?;
    reader.packages(&mut catalog)?;
    reader.synonyms(&mut catalog)?;
    reader.sequences_and_types(&mut catalog)?;
    // Only schemas with something in them, and the current one.
    let mut schemas: Vec<String> = catalog
        .relations
        .iter()
        .map(|r| &r.schema)
        .chain(catalog.functions.iter().map(|f| &f.schema))
        .chain(catalog.objects.iter().map(|o| &o.schema))
        .chain(&catalog.search_path)
        .cloned()
        .collect();
    schemas.sort_unstable();
    schemas.dedup();
    catalog.schemas = schemas;
    Ok(catalog)
}

struct Reader<'a> {
    connection: &'a oci::Connection,
    /// The schemas to read, as a list for `IN`.
    owners: String,
}

impl Reader<'_> {
    fn query(&self, sql: &str) -> oci::Result<Vec<Texts>> {
        let sql = sql.replace(OWNERS, &self.owners);
        let mut statement = self
            .connection
            .statement(&sql)
            .fetch_array_size(FETCH_ROWS)
            .prefetch_rows(FETCH_ROWS)
            .build()?;
        statement
            .query(&[])?
            .map(|row| {
                row?.sql_values()
                    .iter()
                    .map(oci::SqlValue::get::<Option<String>>)
                    .collect::<oci::Result<_>>()
                    .map(Texts)
            })
            .collect()
    }

    fn texts(&self, sql: &str) -> Result<Vec<Texts>, DriverError> {
        self.query(sql).map_err(failed)
    }

    fn relations(&self, catalog: &mut Catalog) -> Result<Places, DriverError> {
        // A materialized view is listed as a table too.
        let mut kinds: BTreeMap<(String, String), RelationKind> = BTreeMap::new();
        for row in self.texts(
            "SELECT owner, object_name, object_type FROM all_objects \
             WHERE object_type IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW') \
               AND secondary = 'N' AND object_name NOT LIKE 'BIN$%' \
               AND owner IN {owners}",
        )? {
            let kind = match row.get(2) {
                Some("VIEW") => RelationKind::View,
                Some("MATERIALIZED VIEW") => RelationKind::MaterializedView,
                _ => RelationKind::Table,
            };
            let known = kinds.entry((row.text(0), row.text(1))).or_insert(kind);
            if kind == RelationKind::MaterializedView {
                *known = kind;
            }
        }
        let mut places = HashMap::new();
        for ((schema, name), kind) in kinds {
            places.insert((schema.clone(), name.clone()), catalog.relations.len());
            catalog.relations.push(Relation {
                schema,
                name,
                kind,
                columns: Vec::new(),
                foreign_keys: Vec::new(),
                parts: Vec::new(),
                comment: None,
            });
        }
        Ok(places)
    }

    fn columns(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        for row in self.texts(
            "SELECT owner, table_name, column_name, data_type, nullable, char_length, \
                    char_used, data_precision, data_scale, data_length \
             FROM all_tab_columns WHERE owner IN {owners} \
             ORDER BY owner, table_name, column_id",
        )? {
            if let Some(relation) = place(catalog, places, &row) {
                relation.columns.push(CatalogColumn {
                    name: row.text(2),
                    type_name: column_type(
                        &row.text(3),
                        [row.get(5), row.get(6), row.get(7), row.get(8), row.get(9)],
                    ),
                    nullable: row.get(4) == Some("Y"),
                    // Set from the primary key constraint.
                    primary_key: false,
                    comment: None,
                });
            }
        }
        Ok(())
    }

    fn comments(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        for row in self.texts(
            "SELECT owner, table_name, comments FROM all_tab_comments \
             WHERE comments IS NOT NULL AND owner IN {owners}",
        )? {
            if let Some(relation) = place(catalog, places, &row) {
                relation.comment = row.get(2).map(str::to_owned);
            }
        }
        for row in self.texts(
            "SELECT owner, table_name, column_name, comments FROM all_col_comments \
             WHERE comments IS NOT NULL AND owner IN {owners}",
        )? {
            let name = row.text(2);
            if let Some(column) = place(catalog, places, &row)
                .and_then(|r| r.columns.iter_mut().find(|c| c.name == name))
            {
                column.comment = row.get(3).map(str::to_owned);
            }
        }
        Ok(())
    }

    /// Primary, unique and foreign keys.
    fn keys(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        struct Key {
            kind: String,
            columns: Vec<String>,
            target: Option<(String, String)>,
            target_columns: Vec<String>,
        }
        let mut keys: BTreeMap<Name, Key> = BTreeMap::new();
        for row in self.texts(
            "SELECT c.owner, c.table_name, c.constraint_name, c.constraint_type, \
                    cc.column_name, rc.owner, rc.table_name, rc.column_name \
             FROM all_constraints c \
             JOIN all_cons_columns cc \
               ON cc.owner = c.owner AND cc.constraint_name = c.constraint_name \
             LEFT JOIN all_cons_columns rc \
               ON rc.owner = c.r_owner AND rc.constraint_name = c.r_constraint_name \
              AND rc.position = cc.position \
             WHERE c.constraint_type IN ('P', 'U', 'R') AND c.owner IN {owners} \
             ORDER BY c.owner, c.table_name, c.constraint_name, cc.position",
        )? {
            let key = keys
                .entry((row.text(0), row.text(1), row.text(2)))
                .or_insert_with(|| Key {
                    kind: row.text(3),
                    columns: Vec::new(),
                    target: row
                        .get(5)
                        .zip(row.get(6))
                        .map(|(owner, table)| (owner.to_owned(), table.to_owned())),
                    target_columns: Vec::new(),
                });
            key.columns.push(row.text(4));
            key.target_columns.extend(row.get(7).map(str::to_owned));
        }
        for ((schema, table, name), key) in keys {
            let Some(relation) = places
                .get(&(schema, table))
                .and_then(|at| catalog.relations.get_mut(*at))
            else {
                continue;
            };
            let columns = key.columns.join(", ");
            let definition = match (key.kind.as_str(), key.target) {
                ("P", _) => {
                    for column in &mut relation.columns {
                        column.primary_key = key.columns.contains(&column.name);
                    }
                    format!("PRIMARY KEY ({columns})")
                }
                ("U", _) => format!("UNIQUE ({columns})"),
                (_, Some((target_schema, target_table))) => {
                    let definition = format!(
                        "FOREIGN KEY ({columns}) REFERENCES {target_schema}.{target_table} ({})",
                        key.target_columns.join(", ")
                    );
                    relation.foreign_keys.push(ForeignKey {
                        columns: key.columns,
                        target_schema,
                        target_table,
                        target_columns: key.target_columns,
                    });
                    definition
                }
                // The referenced table cannot be seen.
                _ => format!("FOREIGN KEY ({columns})"),
            };
            relation.parts.push(TablePart {
                kind: TablePartKind::Constraint,
                name,
                definition,
            });
        }
        Ok(())
    }

    fn checks(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        let rows = match self.query(
            "SELECT owner, table_name, constraint_name, search_condition_vc, generated \
             FROM all_constraints WHERE constraint_type = 'C' AND owner IN {owners} \
             ORDER BY 1, 2, 3",
        ) {
            Ok(rows) => rows,
            Err(error) if error.db_error().is_some_and(|e| e.code() == NO_SUCH_COLUMN) => {
                return Ok(());
            }
            Err(error) => return Err(failed(error)),
        };
        for row in rows {
            let condition = row.text(3);
            // `NOT NULL` is kept as a check too, and already shown on the column.
            let not_null = row.get(4) == Some("GENERATED NAME")
                && condition.trim_end().ends_with("IS NOT NULL");
            if not_null {
                continue;
            }
            if let Some(relation) = place(catalog, places, &row) {
                relation.parts.push(TablePart {
                    kind: TablePartKind::Constraint,
                    name: row.text(2),
                    definition: crate::shorten(format!("CHECK ({condition})"), MAX_DEFINITION_LEN),
                });
            }
        }
        Ok(())
    }

    fn indexes(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        struct Index {
            unique: bool,
            kind: String,
            columns: Vec<String>,
        }
        let mut indexes: BTreeMap<Name, Index> = BTreeMap::new();
        for row in self.texts(
            "SELECT i.table_owner, i.table_name, i.index_name, i.uniqueness, i.index_type, \
                    c.column_name \
             FROM all_indexes i \
             JOIN all_ind_columns c \
               ON c.index_owner = i.owner AND c.index_name = i.index_name \
             WHERE i.table_owner IN {owners} AND i.index_type <> 'LOB' \
             ORDER BY i.table_owner, i.table_name, i.index_name, c.column_position",
        )? {
            let column = row.text(5);
            indexes
                .entry((row.text(0), row.text(1), row.text(2)))
                .or_insert_with(|| Index {
                    unique: row.get(3) == Some("UNIQUE"),
                    kind: row.text(4),
                    columns: Vec::new(),
                })
                .columns
                // An indexed expression has a made-up column name.
                .push(if column.starts_with("SYS_NC") {
                    "(expression)".into()
                } else {
                    column
                });
        }
        for ((schema, table, name), index) in indexes {
            if let Some(relation) = places
                .get(&(schema, table))
                .and_then(|at| catalog.relations.get_mut(*at))
            {
                let unique = if index.unique { "UNIQUE " } else { "" };
                relation.parts.push(TablePart {
                    kind: TablePartKind::Index,
                    name,
                    definition: format!(
                        "{unique}INDEX ({}) {}",
                        index.columns.join(", "),
                        index.kind
                    ),
                });
            }
        }
        Ok(())
    }

    fn triggers(&self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        for row in self.texts(
            "SELECT table_owner, table_name, trigger_name, trigger_type, triggering_event, \
                    status \
             FROM all_triggers \
             WHERE base_object_type IN ('TABLE', 'VIEW') AND table_owner IN {owners} \
             ORDER BY 1, 2, 3",
        )? {
            if let Some(relation) = place(catalog, places, &row) {
                relation.parts.push(TablePart {
                    kind: TablePartKind::Trigger,
                    name: row.text(2),
                    definition: format!(
                        "{} {}, {}",
                        row.text(3),
                        row.text(4).trim_end(),
                        row.text(5).to_ascii_lowercase()
                    ),
                });
            }
        }
        Ok(())
    }

    /// Functions and procedures of their own, with their arguments. Those in
    /// packages are listed under the package.
    fn routines(&self, catalog: &mut Catalog) -> Result<(), DriverError> {
        let mut arguments: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut returns: HashMap<(String, String), String> = HashMap::new();
        for row in self.texts(
            "SELECT owner, object_name, position, argument_name, data_type, in_out \
             FROM all_arguments \
             WHERE package_name IS NULL AND data_level = 0 AND data_type IS NOT NULL \
               AND owner IN {owners} \
             ORDER BY owner, object_name, position",
        )? {
            let routine = (row.text(0), row.text(1));
            if row.get(2) == Some("0") {
                returns.insert(routine, row.text(4));
                continue;
            }
            let mode = row
                .get(5)
                .filter(|mode| *mode != "IN")
                .map(|mode| format!("{mode} "))
                .unwrap_or_default();
            arguments.entry(routine).or_default().push(format!(
                "{} {mode}{}",
                row.text(3),
                row.text(4)
            ));
        }
        for row in self.texts(
            "SELECT owner, object_name, object_type, status FROM all_objects \
             WHERE object_type IN ('FUNCTION', 'PROCEDURE') \
               AND object_name NOT LIKE 'BIN$%' AND owner IN {owners} \
             ORDER BY 1, 2",
        )? {
            let routine = (row.text(0), row.text(1));
            let arguments = arguments.remove(&routine).unwrap_or_default().join(", ");
            let returns = returns.remove(&routine).unwrap_or_default();
            let (schema, name) = routine;
            if row.get(2) == Some("FUNCTION") {
                catalog.functions.push(Function {
                    schema,
                    name,
                    arguments,
                    returns,
                });
            } else {
                catalog.objects.push(SchemaObject {
                    schema,
                    name,
                    kind: ObjectKind::Procedure,
                    detail: format!("({arguments}){}", invalid(row.get(3))),
                });
            }
        }
        Ok(())
    }

    fn packages(&self, catalog: &mut Catalog) -> Result<(), DriverError> {
        let mut members: HashMap<(String, String), Vec<String>> = HashMap::new();
        for row in self.texts(
            "SELECT owner, object_name, procedure_name FROM all_procedures \
             WHERE object_type = 'PACKAGE' AND procedure_name IS NOT NULL \
               AND owner IN {owners} \
             ORDER BY owner, object_name, subprogram_id",
        )? {
            members
                .entry((row.text(0), row.text(1)))
                .or_default()
                .push(row.text(2));
        }
        // A body with errors leaves the package unusable too.
        for row in self.texts(
            "SELECT owner, object_name, MIN(status) FROM all_objects \
             WHERE object_type IN ('PACKAGE', 'PACKAGE BODY') AND owner IN {owners} \
             GROUP BY owner, object_name ORDER BY 1, 2",
        )? {
            let package = (row.text(0), row.text(1));
            let list = members.remove(&package).unwrap_or_default().join(", ");
            let (schema, name) = package;
            catalog.objects.push(SchemaObject {
                schema,
                name,
                kind: ObjectKind::Package,
                detail: crate::shorten(
                    format!("{list}{}", invalid(row.get(2))),
                    MAX_DEFINITION_LEN,
                ),
            });
        }
        Ok(())
    }

    /// Private synonyms, and public ones for the schemas read.
    fn synonyms(&self, catalog: &mut Catalog) -> Result<(), DriverError> {
        for row in self.texts(
            "SELECT owner, synonym_name, table_owner, table_name, db_link FROM all_synonyms \
             WHERE owner IN {owners} OR (owner = 'PUBLIC' AND table_owner IN {owners}) \
             ORDER BY 1, 2",
        )? {
            let mut detail = format!("→ {}", row.text(3));
            if let Some(owner) = row.get(2) {
                detail = format!("→ {owner}.{}", row.text(3));
            }
            if let Some(link) = row.get(4) {
                detail.push_str(&format!("@{link}"));
            }
            catalog.objects.push(SchemaObject {
                schema: row.text(0),
                name: row.text(1),
                kind: ObjectKind::Synonym,
                detail,
            });
        }
        Ok(())
    }

    fn sequences_and_types(&self, catalog: &mut Catalog) -> Result<(), DriverError> {
        for row in self.texts(
            // Not those behind identity columns.
            "SELECT sequence_owner, sequence_name, increment_by FROM all_sequences \
             WHERE sequence_name NOT LIKE 'ISEQ$$%' AND sequence_owner IN {owners} \
             ORDER BY 1, 2",
        )? {
            catalog.objects.push(SchemaObject {
                schema: row.text(0),
                name: row.text(1),
                kind: ObjectKind::Sequence,
                detail: format!("increment {}", row.text(2)),
            });
        }
        for row in self.texts(
            // Not those Oracle makes up for PL/SQL's own types.
            "SELECT owner, type_name, typecode FROM all_types \
             WHERE type_name NOT LIKE 'SYS\\_%' ESCAPE '\\' AND owner IN {owners} \
             ORDER BY 1, 2",
        )? {
            catalog.objects.push(SchemaObject {
                schema: row.text(0),
                name: row.text(1),
                kind: ObjectKind::Type,
                detail: row.text(2).to_ascii_lowercase(),
            });
        }
        Ok(())
    }
}

/// A string literal. A quoted user name may hold any character.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn invalid(status: Option<&str>) -> &'static str {
    if status == Some("INVALID") {
        " (invalid)"
    } else {
        ""
    }
}

/// The type as it would be declared. `sizes` are the character length, whether
/// it counts characters, the precision, the scale and the byte length.
fn column_type(data_type: &str, sizes: [Option<&str>; 5]) -> String {
    let [characters, used, precision, scale, bytes] = sizes;
    match data_type {
        "VARCHAR2" | "CHAR" => {
            let unit = if used == Some("C") { " CHAR" } else { "" };
            format!("{data_type}({}{unit})", characters.unwrap_or_default())
        }
        "NVARCHAR2" | "NCHAR" => format!("{data_type}({})", characters.unwrap_or_default()),
        "RAW" => format!("RAW({})", bytes.unwrap_or_default()),
        "NUMBER" => match (precision, scale) {
            (Some(precision), Some("0") | None) => format!("NUMBER({precision})"),
            (Some(precision), Some(scale)) => format!("NUMBER({precision},{scale})"),
            (None, Some("0")) => "INTEGER".into(),
            _ => "NUMBER".into(),
        },
        other => other.to_owned(),
    }
}

/// The relation a row's first two values name.
fn place<'a>(catalog: &'a mut Catalog, places: &Places, row: &Texts) -> Option<&'a mut Relation> {
    let at = places.get(&(row.text(0), row.text(1)))?;
    catalog.relations.get_mut(*at)
}

fn failed(error: oci::Error) -> DriverError {
    match database_error(&error) {
        Some(database) => DriverError::Catalog(format!("{}: {}", database.code, database.message)),
        None => lost(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{column_type, literal};

    #[test]
    fn schema_names_cannot_leave_their_literal() {
        assert_eq!(literal("a') OR ('1'='1"), "'a'') OR (''1''=''1'");
    }

    #[test]
    fn types_read_as_declared() {
        let none = [None; 5];
        assert_eq!(column_type("DATE", none), "DATE");
        assert_eq!(column_type("NUMBER", none), "NUMBER");
        for (data_type, sizes, expected) in [
            (
                "VARCHAR2",
                [Some("10"), Some("B"), None, None, Some("10")],
                "VARCHAR2(10)",
            ),
            (
                "CHAR",
                [Some("2"), Some("C"), None, None, Some("8")],
                "CHAR(2 CHAR)",
            ),
            (
                "NUMBER",
                [None, None, Some("10"), Some("2"), None],
                "NUMBER(10,2)",
            ),
            (
                "NUMBER",
                [None, None, Some("5"), Some("0"), None],
                "NUMBER(5)",
            ),
            ("NUMBER", [None, None, None, Some("0"), None], "INTEGER"),
            ("RAW", [Some("0"), None, None, None, Some("16")], "RAW(16)"),
        ] {
            assert_eq!(column_type(data_type, sizes), expected);
        }
    }
}
