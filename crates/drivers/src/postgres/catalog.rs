//! Reads PostgreSQL's catalog: only what the current user can use.

use std::collections::HashMap;

use tokio_postgres::{SimpleQueryMessage, SimpleQueryRow};
use zed_db_proto::{
    Catalog, CatalogColumn, ForeignKey, Function, ObjectKind, Relation, RelationKind, SchemaObject,
    TablePart, TablePartKind,
};

use super::{Session, lost};
use crate::DriverError;

/// Schemas worth listing. Partitions are reached through their parent.
const VISIBLE_SCHEMA: &str = "n.nspname !~ '^pg_(toast|temp)' \
     AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')";
const RELATION: &str = "c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition";

impl Session {
    /// Loads the catalog in one read-only snapshot.
    pub async fn catalog(&mut self) -> Result<Catalog, DriverError> {
        self.client
            .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(lost)?;
        let catalog = self.read_catalog().await;
        self.client.batch_execute("ROLLBACK").await.map_err(lost)?;
        catalog
    }

    async fn read_catalog(&self) -> Result<Catalog, DriverError> {
        let mut catalog = Catalog {
            search_path: self
                .rows("SELECT pg_catalog.unnest(pg_catalog.current_schemas(true))")
                .await?
                .iter()
                .map(|row| text(row, 0))
                .collect(),
            schemas: self
                .rows(&format!(
                    "SELECT n.nspname FROM pg_catalog.pg_namespace n \
                     WHERE {VISIBLE_SCHEMA} ORDER BY 1"
                ))
                .await?
                .iter()
                .map(|row| text(row, 0))
                .collect(),
            ..Catalog::default()
        };

        let mut index = HashMap::new();
        for row in self
            .rows(&format!(
                "SELECT c.oid, n.nspname, c.relname, c.relkind, \
                        pg_catalog.obj_description(c.oid, 'pg_class') \
                 FROM pg_catalog.pg_class c \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE {RELATION} AND {VISIBLE_SCHEMA} ORDER BY 2, 3"
            ))
            .await?
        {
            index.insert(text(&row, 0), catalog.relations.len());
            catalog.relations.push(Relation {
                schema: text(&row, 1),
                name: text(&row, 2),
                kind: match row.get(3) {
                    Some("v") => RelationKind::View,
                    Some("m") => RelationKind::MaterializedView,
                    Some("f") => RelationKind::ForeignTable,
                    _ => RelationKind::Table,
                },
                columns: Vec::new(),
                foreign_keys: Vec::new(),
                parts: Vec::new(),
                comment: row.get(4).map(str::to_owned),
            });
        }

        for row in self
            .rows(&format!(
                "SELECT c.oid, a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), \
                        a.attnotnull, \
                        EXISTS (SELECT 1 FROM pg_catalog.pg_index i \
                                WHERE i.indrelid = c.oid AND i.indisprimary \
                                  AND a.attnum = ANY (i.indkey)), \
                        pg_catalog.col_description(c.oid, a.attnum) \
                 FROM pg_catalog.pg_attribute a \
                 JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE {RELATION} AND {VISIBLE_SCHEMA} AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY c.oid, a.attnum"
            ))
            .await?
        {
            if let Some(&at) = index.get(&text(&row, 0)) {
                catalog.relations[at].columns.push(CatalogColumn {
                    name: text(&row, 1),
                    type_name: text(&row, 2),
                    nullable: row.get(3) != Some("t"),
                    primary_key: row.get(4) == Some("t"),
                    comment: row.get(5).map(str::to_owned),
                });
            }
        }

        // One row per column pair, so no array text needs parsing.
        let mut last_constraint = String::new();
        for row in self
            .rows(
                "SELECT k.oid, k.conrelid, a.attname, fn.nspname, fc.relname, fa.attname \
                 FROM pg_catalog.pg_constraint k \
                 CROSS JOIN LATERAL ROWS FROM (pg_catalog.unnest(k.conkey), \
                     pg_catalog.unnest(k.confkey)) WITH ORDINALITY AS u(source, target, position) \
                 JOIN pg_catalog.pg_attribute a \
                   ON a.attrelid = k.conrelid AND a.attnum = u.source \
                 JOIN pg_catalog.pg_attribute fa \
                   ON fa.attrelid = k.confrelid AND fa.attnum = u.target \
                 JOIN pg_catalog.pg_class fc ON fc.oid = k.confrelid \
                 JOIN pg_catalog.pg_namespace fn ON fn.oid = fc.relnamespace \
                 WHERE k.contype = 'f' \
                 ORDER BY k.oid, u.position",
            )
            .await?
        {
            let Some(&at) = index.get(&text(&row, 1)) else {
                continue;
            };
            let constraint = text(&row, 0);
            let keys = &mut catalog.relations[at].foreign_keys;
            if constraint != last_constraint {
                keys.push(ForeignKey {
                    columns: Vec::new(),
                    target_schema: text(&row, 3),
                    target_table: text(&row, 4),
                    target_columns: Vec::new(),
                });
                last_constraint = constraint;
            }
            if let Some(key) = keys.last_mut() {
                key.columns.push(text(&row, 2));
                key.target_columns.push(text(&row, 5));
            }
        }

        for (kind, sql) in [
            (
                TablePartKind::Index,
                "SELECT i.indrelid, c.relname, pg_catalog.pg_get_indexdef(i.indexrelid) \
                 FROM pg_catalog.pg_index i \
                 JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid ORDER BY 1, 2",
            ),
            (
                TablePartKind::Constraint,
                "SELECT k.conrelid, k.conname, pg_catalog.pg_get_constraintdef(k.oid) \
                 FROM pg_catalog.pg_constraint k \
                 WHERE k.conrelid <> 0 AND k.contype IN ('p', 'u', 'c', 'x', 'f') ORDER BY 1, 2",
            ),
            (
                TablePartKind::Trigger,
                "SELECT t.tgrelid, t.tgname, pg_catalog.pg_get_triggerdef(t.oid) \
                 FROM pg_catalog.pg_trigger t WHERE NOT t.tgisinternal ORDER BY 1, 2",
            ),
        ] {
            for row in self.rows(sql).await? {
                if let Some(&at) = index.get(&text(&row, 0)) {
                    catalog.relations[at].parts.push(TablePart {
                        kind,
                        name: text(&row, 1),
                        definition: text(&row, 2),
                    });
                }
            }
        }

        for (kind, sql) in [
            (
                ObjectKind::Sequence,
                format!(
                    "SELECT n.nspname, c.relname, \
                            pg_catalog.format_type(s.seqtypid, NULL) || ', step ' || s.seqincrement \
                     FROM pg_catalog.pg_sequence s \
                     JOIN pg_catalog.pg_class c ON c.oid = s.seqrelid \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     WHERE {VISIBLE_SCHEMA} ORDER BY 1, 2"
                ),
            ),
            (
                // Every table also has a row type, which is left out.
                ObjectKind::Type,
                format!(
                    "SELECT n.nspname, t.typname, CASE t.typtype \
                       WHEN 'e' THEN 'enum: ' || coalesce((SELECT pg_catalog.string_agg( \
                           e.enumlabel, ', ' ORDER BY e.enumsortorder) \
                           FROM pg_catalog.pg_enum e WHERE e.enumtypid = t.oid), '') \
                       WHEN 'd' THEN 'domain over ' || \
                           pg_catalog.format_type(t.typbasetype, t.typtypmod) \
                       WHEN 'r' THEN 'range type' ELSE 'composite type' END \
                     FROM pg_catalog.pg_type t \
                     JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace \
                     WHERE {VISIBLE_SCHEMA} AND (t.typtype IN ('e', 'd', 'r') \
                       OR (t.typtype = 'c' AND EXISTS (SELECT 1 FROM pg_catalog.pg_class c \
                           WHERE c.oid = t.typrelid AND c.relkind = 'c'))) \
                     ORDER BY 1, 2"
                ),
            ),
            (
                ObjectKind::Procedure,
                format!(
                    "SELECT n.nspname, p.proname, \
                            '(' || pg_catalog.pg_get_function_arguments(p.oid) || ')' \
                     FROM pg_catalog.pg_proc p \
                     JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
                     WHERE {VISIBLE_SCHEMA} AND p.prokind = 'p' ORDER BY 1, 2"
                ),
            ),
            (
                ObjectKind::Extension,
                format!(
                    "SELECT n.nspname, e.extname, 'version ' || e.extversion \
                     FROM pg_catalog.pg_extension e \
                     JOIN pg_catalog.pg_namespace n ON n.oid = e.extnamespace \
                     WHERE {VISIBLE_SCHEMA} ORDER BY 1, 2"
                ),
            ),
        ] {
            catalog
                .objects
                .extend(self.rows(&sql).await?.iter().map(|row| SchemaObject {
                    schema: text(row, 0),
                    name: text(row, 1),
                    kind,
                    detail: text(row, 2),
                }));
        }

        // One signature per name is enough for completion.
        catalog.functions = self
            .rows(&format!(
                "SELECT DISTINCT ON (n.nspname, p.proname) n.nspname, p.proname, \
                        pg_catalog.pg_get_function_arguments(p.oid), \
                        pg_catalog.pg_get_function_result(p.oid) \
                 FROM pg_catalog.pg_proc p \
                 JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
                 WHERE {VISIBLE_SCHEMA} AND p.prokind IN ('f', 'a', 'w') \
                   AND p.prorettype <> 'pg_catalog.trigger'::pg_catalog.regtype \
                   AND p.prorettype <> 'pg_catalog.internal'::pg_catalog.regtype \
                   AND p.proname !~ '^_' \
                 ORDER BY n.nspname, p.proname, p.pronargs"
            ))
            .await?
            .iter()
            .map(|row| Function {
                schema: text(row, 0),
                name: text(row, 1),
                arguments: text(row, 2),
                returns: text(row, 3),
            })
            .collect();
        Ok(catalog)
    }

    async fn rows(&self, sql: &str) -> Result<Vec<SimpleQueryRow>, DriverError> {
        let messages = self.client.simple_query(sql).await.map_err(lost)?;
        Ok(messages
            .into_iter()
            .filter_map(|message| match message {
                SimpleQueryMessage::Row(row) => Some(row),
                _ => None,
            })
            .collect())
    }
}

fn text(row: &SimpleQueryRow, column: usize) -> String {
    row.get(column).unwrap_or_default().to_owned()
}
