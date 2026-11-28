//! Reads MySQL's and MariaDB's `information_schema`, which shows only what the
//! current user can use. One query per kind of object; the server's own
//! databases are left out.

use std::collections::{BTreeMap, HashMap};

use mysql_async::{Row, Value, prelude::Queryable as _};
use zed_db_proto::{
    Catalog, CatalogColumn, ForeignKey, Function, ObjectKind, Relation, RelationKind, SchemaObject,
    TablePart, TablePartKind,
};

use super::{Session, lost};
use crate::DriverError;

/// Longest trigger or check body kept.
const MAX_DEFINITION_LEN: usize = 4096;
const SYSTEM: &str = "('mysql', 'information_schema', 'performance_schema', 'sys')";
/// The server does not have the table: it is older than check constraints.
const UNKNOWN_TABLE: [u16; 2] = [1109, 1146];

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

/// A relation's place in the catalog, by database and name.
type Places = HashMap<(String, String), usize>;

struct Index {
    unique: bool,
    method: String,
    columns: Vec<String>,
}

impl Session {
    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        let mut catalog = Catalog {
            search_path: self
                .texts("SELECT DATABASE()")
                .await?
                .iter()
                .filter_map(|row| row.get(0).map(str::to_owned))
                .collect(),
            schemas: self
                .texts(&format!(
                    "SELECT schema_name FROM information_schema.schemata \
                     WHERE schema_name NOT IN {SYSTEM} ORDER BY 1"
                ))
                .await?
                .iter()
                .map(|row| row.text(0))
                .collect(),
            ..Catalog::default()
        };
        let places = self.relations(&mut catalog).await?;
        self.columns(&mut catalog, &places).await?;
        self.indexes(&mut catalog, &places).await?;
        self.foreign_keys(&mut catalog, &places).await?;
        self.checks(&mut catalog, &places).await?;
        self.triggers(&mut catalog, &places).await?;
        self.routines(&mut catalog).await?;
        self.events(&mut catalog).await?;
        Ok(catalog)
    }

    async fn relations(&mut self, catalog: &mut Catalog) -> Result<Places, DriverError> {
        let mut places = HashMap::new();
        for row in self
            .texts(&format!(
                "SELECT table_schema, table_name, table_type, table_comment \
                 FROM information_schema.tables \
                 WHERE table_schema NOT IN {SYSTEM} ORDER BY 1, 2"
            ))
            .await?
        {
            let (schema, name) = (row.text(0), row.text(1));
            let kind = match row.get(2) {
                // MariaDB's sequences are listed among the tables.
                Some("SEQUENCE") => {
                    catalog.objects.push(SchemaObject {
                        schema,
                        name,
                        kind: ObjectKind::Sequence,
                        detail: String::new(),
                    });
                    continue;
                }
                Some("VIEW" | "SYSTEM VIEW") => RelationKind::View,
                _ => RelationKind::Table,
            };
            places.insert((schema.clone(), name.clone()), catalog.relations.len());
            catalog.relations.push(Relation {
                schema,
                name,
                kind,
                columns: Vec::new(),
                foreign_keys: Vec::new(),
                parts: Vec::new(),
                // A view's "comment" is only the word `VIEW`.
                comment: row
                    .get(3)
                    .filter(|c| !c.is_empty() && kind != RelationKind::View)
                    .map(str::to_owned),
            });
        }
        Ok(places)
    }

    async fn columns(&mut self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        for row in self
            .texts(&format!(
                "SELECT table_schema, table_name, column_name, column_type, is_nullable, \
                        column_comment \
                 FROM information_schema.columns WHERE table_schema NOT IN {SYSTEM} \
                 ORDER BY table_schema, table_name, ordinal_position"
            ))
            .await?
        {
            if let Some(relation) = place(catalog, places, &row) {
                relation.columns.push(CatalogColumn {
                    name: row.text(2),
                    type_name: row.text(3),
                    nullable: row.get(4) == Some("YES"),
                    // Set from the index named `PRIMARY`.
                    primary_key: false,
                    comment: row.get(5).filter(|c| !c.is_empty()).map(str::to_owned),
                });
            }
        }
        Ok(())
    }

    /// Indexes, and from them the primary and unique keys.
    async fn indexes(&mut self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        let mut indexes: BTreeMap<(String, String, String), Index> = BTreeMap::new();
        for row in self
            .texts(&format!(
                "SELECT table_schema, table_name, index_name, non_unique, column_name, \
                        index_type \
                 FROM information_schema.statistics WHERE table_schema NOT IN {SYSTEM} \
                 ORDER BY table_schema, table_name, index_name, seq_in_index"
            ))
            .await?
        {
            indexes
                .entry((row.text(0), row.text(1), row.text(2)))
                .or_insert_with(|| Index {
                    unique: row.get(3) == Some("0"),
                    method: row.text(5),
                    columns: Vec::new(),
                })
                .columns
                // An index on an expression names no column.
                .push(row.get(4).unwrap_or("(expression)").to_owned());
        }
        for ((schema, table, name), index) in indexes {
            let Some(relation) = places
                .get(&(schema, table))
                .and_then(|at| catalog.relations.get_mut(*at))
            else {
                continue;
            };
            let list = index.columns.join(", ");
            let primary = name == "PRIMARY";
            if primary {
                for column in &mut relation.columns {
                    column.primary_key = index.columns.contains(&column.name);
                }
            }
            if index.unique {
                let kind = if primary { "PRIMARY KEY" } else { "UNIQUE" };
                relation.parts.push(TablePart {
                    kind: TablePartKind::Constraint,
                    name: name.clone(),
                    definition: format!("{kind} ({list})"),
                });
            }
            let unique = if index.unique { "UNIQUE " } else { "" };
            relation.parts.push(TablePart {
                kind: TablePartKind::Index,
                name,
                definition: format!("{unique}INDEX ({list}) USING {}", index.method),
            });
        }
        Ok(())
    }

    async fn foreign_keys(
        &mut self,
        catalog: &mut Catalog,
        places: &Places,
    ) -> Result<(), DriverError> {
        let mut keys: BTreeMap<(String, String, String), ForeignKey> = BTreeMap::new();
        for row in self
            .texts(&format!(
                "SELECT table_schema, table_name, constraint_name, column_name, \
                        referenced_table_schema, referenced_table_name, referenced_column_name \
                 FROM information_schema.key_column_usage \
                 WHERE table_schema NOT IN {SYSTEM} AND referenced_table_name IS NOT NULL \
                 ORDER BY table_schema, table_name, constraint_name, ordinal_position"
            ))
            .await?
        {
            let key = keys
                .entry((row.text(0), row.text(1), row.text(2)))
                .or_insert_with(|| ForeignKey {
                    columns: Vec::new(),
                    target_schema: row.text(4),
                    target_table: row.text(5),
                    target_columns: Vec::new(),
                });
            key.columns.push(row.text(3));
            key.target_columns.push(row.text(6));
        }
        for ((schema, table, name), key) in keys {
            if let Some(relation) = places
                .get(&(schema, table))
                .and_then(|at| catalog.relations.get_mut(*at))
            {
                relation.parts.push(TablePart {
                    kind: TablePartKind::Constraint,
                    name,
                    definition: format!(
                        "FOREIGN KEY ({}) REFERENCES {}.{} ({})",
                        key.columns.join(", "),
                        key.target_schema,
                        key.target_table,
                        key.target_columns.join(", ")
                    ),
                });
                relation.foreign_keys.push(key);
            }
        }
        Ok(())
    }

    async fn checks(&mut self, catalog: &mut Catalog, places: &Places) -> Result<(), DriverError> {
        // MariaDB names the table; MySQL's names are unique in a database.
        let sql = if self.server.starts_with("MariaDB") {
            format!(
                "SELECT constraint_schema, table_name, constraint_name, check_clause \
                 FROM information_schema.check_constraints \
                 WHERE constraint_schema NOT IN {SYSTEM} ORDER BY 1, 2, 3"
            )
        } else {
            format!(
                "SELECT t.table_schema, t.table_name, t.constraint_name, c.check_clause \
                 FROM information_schema.table_constraints t \
                 JOIN information_schema.check_constraints c \
                   ON c.constraint_schema = t.constraint_schema \
                  AND c.constraint_name = t.constraint_name \
                 WHERE t.constraint_type = 'CHECK' AND t.table_schema NOT IN {SYSTEM} \
                 ORDER BY 1, 2, 3"
            )
        };
        let rows = match self.connection.query::<Row, _>(sql).await {
            Ok(rows) => rows.into_iter().map(texts).collect::<Vec<_>>(),
            Err(mysql_async::Error::Server(error)) if UNKNOWN_TABLE.contains(&error.code) => {
                Vec::new()
            }
            Err(error) => return Err(failed(error)),
        };
        for row in rows {
            if let Some(relation) = place(catalog, places, &row) {
                relation.parts.push(TablePart {
                    kind: TablePartKind::Constraint,
                    name: row.text(2),
                    definition: crate::shorten(
                        format!("CHECK ({})", row.text(3)),
                        MAX_DEFINITION_LEN,
                    ),
                });
            }
        }
        Ok(())
    }

    async fn triggers(
        &mut self,
        catalog: &mut Catalog,
        places: &Places,
    ) -> Result<(), DriverError> {
        for row in self
            .texts(&format!(
                "SELECT event_object_schema, event_object_table, trigger_name, action_timing, \
                        event_manipulation, action_statement \
                 FROM information_schema.triggers \
                 WHERE event_object_schema NOT IN {SYSTEM} ORDER BY 1, 2, 3"
            ))
            .await?
        {
            if let Some(relation) = place(catalog, places, &row) {
                relation.parts.push(TablePart {
                    kind: TablePartKind::Trigger,
                    name: row.text(2),
                    definition: crate::shorten(
                        format!("{} {}: {}", row.text(3), row.text(4), row.text(5)),
                        MAX_DEFINITION_LEN,
                    ),
                });
            }
        }
        Ok(())
    }

    /// Functions, which completion offers, and procedures.
    async fn routines(&mut self, catalog: &mut Catalog) -> Result<(), DriverError> {
        let mut arguments: HashMap<(String, String, String), Vec<String>> = HashMap::new();
        for row in self
            .texts(&format!(
                "SELECT specific_schema, specific_name, routine_type, parameter_mode, \
                        parameter_name, dtd_identifier \
                 FROM information_schema.parameters \
                 WHERE specific_schema NOT IN {SYSTEM} AND ordinal_position > 0 \
                 ORDER BY specific_schema, specific_name, routine_type, ordinal_position"
            ))
            .await?
        {
            // Functions take only inputs, so their mode says nothing.
            let mode = row
                .get(3)
                .filter(|mode| *mode != "IN")
                .map(|mode| format!("{mode} "))
                .unwrap_or_default();
            arguments
                .entry((row.text(0), row.text(1), row.text(2)))
                .or_default()
                .push(format!("{mode}{} {}", row.text(4), row.text(5)));
        }
        for row in self
            .texts(&format!(
                "SELECT routine_schema, routine_name, routine_type, dtd_identifier \
                 FROM information_schema.routines \
                 WHERE routine_schema NOT IN {SYSTEM} ORDER BY 1, 2, 3"
            ))
            .await?
        {
            let (schema, name, kind) = (row.text(0), row.text(1), row.text(2));
            let arguments = arguments
                .remove(&(schema.clone(), name.clone(), kind.clone()))
                .unwrap_or_default()
                .join(", ");
            match kind.as_str() {
                "FUNCTION" => catalog.functions.push(Function {
                    schema,
                    name,
                    arguments,
                    returns: row.text(3),
                }),
                "PROCEDURE" => catalog.objects.push(SchemaObject {
                    schema,
                    name,
                    kind: ObjectKind::Procedure,
                    detail: format!("({arguments})"),
                }),
                // MariaDB also has packages.
                _ => {}
            }
        }
        Ok(())
    }

    async fn events(&mut self, catalog: &mut Catalog) -> Result<(), DriverError> {
        for row in self
            .texts(&format!(
                "SELECT event_schema, event_name, event_type, interval_value, interval_field, \
                        status \
                 FROM information_schema.events \
                 WHERE event_schema NOT IN {SYSTEM} ORDER BY 1, 2"
            ))
            .await?
        {
            let schedule = match (row.get(3), row.get(4)) {
                (Some(every), Some(unit)) => {
                    format!("every {every} {}", unit.to_ascii_lowercase())
                }
                _ => "once".into(),
            };
            catalog.objects.push(SchemaObject {
                schema: row.text(0),
                name: row.text(1),
                kind: ObjectKind::Event,
                detail: format!("{schedule}, {}", row.text(5).to_ascii_lowercase()),
            });
        }
        Ok(())
    }

    async fn texts(&mut self, sql: &str) -> Result<Vec<Texts>, DriverError> {
        let rows: Vec<Row> = self.connection.query(sql).await.map_err(failed)?;
        Ok(rows.into_iter().map(texts).collect())
    }
}

/// The relation a row's first two values name.
fn place<'a>(catalog: &'a mut Catalog, places: &Places, row: &Texts) -> Option<&'a mut Relation> {
    let at = places.get(&(row.text(0), row.text(1)))?;
    catalog.relations.get_mut(*at)
}

/// Some columns of `information_schema` arrive as bytes, so all are read as
/// bytes and then as text.
fn texts(row: Row) -> Texts {
    Texts(
        row.unwrap()
            .into_iter()
            .map(|value| match value {
                Value::NULL => None,
                Value::Bytes(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                other => Some(other.as_sql(false)),
            })
            .collect(),
    )
}

fn failed(error: mysql_async::Error) -> DriverError {
    match error {
        mysql_async::Error::Server(error) => DriverError::Catalog(error.message),
        other => lost(other),
    }
}
