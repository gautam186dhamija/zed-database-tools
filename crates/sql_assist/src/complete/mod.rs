//! Schema-aware completion. Without a catalog there are only keywords.

mod context;
mod names;
#[cfg(test)]
mod tests;

pub use names::quote as quote_identifier;
use std::{borrow::Cow, collections::HashMap, ops::Range};

use zed_db_proto::{Catalog, Dialect, ForeignKey, Relation, RelationKind};

use self::{
    context::{Context, Part, TableRef},
    names::{alias_for, is_bare, quote},
};

/// More than this and the editor is told to ask again as typing continues.
const MAX_ITEMS: usize = 200;

/// Listed in the order they should appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Join,
    Column,
    Alias,
    With,
    Table,
    View,
    Schema,
    Function,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    /// The text to put in place of [`Completion::replace`].
    pub insert: String,
    pub kind: Kind,
    pub detail: String,
    pub documentation: Option<String>,
    /// Ranks items before their kind and label do. Lower comes first.
    pub rank: u8,
}

#[derive(Debug, Default)]
pub struct Completion {
    /// The byte range each item replaces.
    pub replace: Range<usize>,
    pub items: Vec<Item>,
    /// Some matches were left out.
    pub incomplete: bool,
}

/// `offset` is the cursor's byte position in `text`.
pub fn complete(
    text: &str,
    offset: usize,
    dialect: Dialect,
    catalog: Option<&Catalog>,
) -> Completion {
    let Some(context) = context::analyze(text, offset, dialect) else {
        return Completion::default();
    };
    let mut found = Candidates {
        prefix: context.prefix.to_lowercase(),
        items: Vec::new(),
    };
    match catalog {
        Some(catalog) => Completer::new(catalog, &context, dialect).collect(&mut found),
        None => found.keywords(dialect, &context.prefix),
    }

    let mut items = found.items;
    items.sort_by(|a, b| (a.rank, a.kind, &a.label).cmp(&(b.rank, b.kind, &b.label)));
    items.dedup_by(|a, b| a.insert == b.insert && a.kind == b.kind);
    let incomplete = items.len() > MAX_ITEMS;
    items.truncate(MAX_ITEMS);
    Completion {
        replace: context.replace,
        items,
        incomplete,
    }
}

/// Collects the items matching what has been typed.
struct Candidates {
    prefix: String,
    items: Vec<Item>,
}

impl Candidates {
    /// 0 for a prefix match, 1 for letters found in order, `None` otherwise.
    fn score(&self, name: &str) -> Option<u8> {
        let name = name.to_lowercase();
        if name.starts_with(&self.prefix) {
            return Some(0);
        }
        let mut letters = name.chars();
        self.prefix
            .chars()
            .all(|wanted| letters.any(|letter| letter == wanted))
            .then_some(1)
    }

    /// `build` runs only for names that match, which matters with large catalogs.
    fn add(&mut self, name: &str, rank: u8, build: impl FnOnce() -> (String, Kind, String)) {
        if let Some(score) = self.score(name) {
            let (insert, kind, detail) = build();
            self.items.push(Item {
                label: name.to_owned(),
                insert,
                kind,
                detail,
                documentation: None,
                rank: rank + score,
            });
        }
    }

    /// Keywords follow the case being typed.
    fn keywords(&mut self, dialect: Dialect, typed: &str) {
        let lower = !typed.is_empty() && !typed.chars().any(char::is_uppercase);
        for keyword in crate::keywords(dialect) {
            if keyword.to_lowercase().starts_with(&self.prefix) {
                let text = if lower {
                    keyword.to_lowercase()
                } else {
                    keyword.to_owned()
                };
                self.items.push(Item {
                    label: text.clone(),
                    insert: text,
                    kind: Kind::Keyword,
                    detail: "keyword".into(),
                    documentation: None,
                    rank: 4,
                });
            }
        }
    }
}

/// The clause the cursor is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clause {
    None,
    /// Where a table name is expected.
    Table,
    /// A table has just been named.
    AfterTable,
    /// The condition of a join.
    On,
    /// Column names only, never qualified: `SET` targets and insert lists.
    TargetColumns,
    Expression,
}

fn clause(before: &[Part]) -> Clause {
    const MARKERS: &[&str] = &[
        "select",
        "from",
        "join",
        "on",
        "where",
        "by",
        "having",
        "set",
        "update",
        "into",
        "values",
        "returning",
        "table",
        "truncate",
        "limit",
        "offset",
        "using",
    ];
    let mut depth = 0_usize;
    let mut inside_parentheses = false;
    for (index, part) in before.iter().enumerate().rev() {
        match part {
            Part::Symbol(')') => depth += 1,
            Part::Symbol('(') if depth > 0 => depth -= 1,
            // Leaving the parentheses that hold the cursor.
            Part::Symbol('(') => inside_parentheses = true,
            Part::Word(word) if depth == 0 && MARKERS.contains(&word.as_str()) => {
                let last = index + 1 == before.len();
                let after_comma = before.last() == Some(&Part::Symbol(','));
                return match word.as_str() {
                    "from" | "join" | "update" | "table" | "truncate" if last => Clause::Table,
                    "from" if after_comma && !inside_parentheses => Clause::Table,
                    "into" if last => Clause::Table,
                    "into" if inside_parentheses => Clause::TargetColumns,
                    "from" | "join" | "update" | "into" | "table" | "truncate" => {
                        if inside_parentheses {
                            Clause::Expression
                        } else {
                            Clause::AfterTable
                        }
                    }
                    "on" => Clause::On,
                    // `SET a = |` wants a value; `SET |` and `, |` want a column.
                    "set" if last || after_comma => Clause::TargetColumns,
                    "limit" | "offset" | "values" => Clause::None,
                    _ => Clause::Expression,
                };
            }
            _ => {}
        }
    }
    Clause::None
}

/// The names before a `.` at the cursor, outermost first.
fn qualifier(before: &[Part]) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = before;
    while let [head @ .., name, Part::Symbol('.')] = rest {
        let Some(name) = name.name() else { break };
        names.insert(0, name);
        rest = head;
    }
    names
}

struct Completer<'a> {
    catalog: &'a Catalog,
    context: &'a Context,
    dialect: Dialect,
    /// Relations by name. Without it, listing tables is quadratic.
    by_name: HashMap<Cow<'a, str>, Vec<&'a Relation>>,
}

impl<'a> Completer<'a> {
    fn new(catalog: &'a Catalog, context: &'a Context, dialect: Dialect) -> Self {
        let mut by_name: HashMap<Cow<'a, str>, Vec<&'a Relation>> = HashMap::new();
        for relation in &catalog.relations {
            by_name
                .entry(fold(&relation.name, dialect))
                .or_default()
                .push(relation);
        }
        Self {
            catalog,
            context,
            dialect,
            by_name,
        }
    }

    fn quote(&self, name: &str) -> String {
        quote(name, self.dialect)
    }

    /// Writes an alias or table name taken from the statement.
    fn reference(&self, name: &str) -> String {
        // An Oracle name written bare was lowercased when read, and quoted
        // like that it would no longer mean the same.
        if self.dialect == Dialect::Oracle
            && is_bare(name)
            && !self.catalog.relations.iter().any(|r| r.name == name)
        {
            name.to_owned()
        } else {
            self.quote(name)
        }
    }

    /// Whether a name as read from the statement means a name in the catalog.
    fn same(&self, written: &str, name: &str) -> bool {
        fold(written, self.dialect) == fold(name, self.dialect)
    }

    fn collect(&self, found: &mut Candidates) {
        let qualifier = qualifier(&self.context.before);
        if !qualifier.is_empty() {
            return self.qualified(&qualifier, found);
        }
        match clause(&self.context.before) {
            Clause::Table => {
                if self.context.before.last().and_then(Part::word) == Some("join") {
                    self.joins(found);
                }
                self.relations(found);
            }
            Clause::AfterTable | Clause::None => {
                found.keywords(self.dialect, &self.context.prefix);
            }
            Clause::TargetColumns => {
                // The target is the first table of an `UPDATE` or `INSERT`.
                if let Some(relation) = self.context.tables.first().and_then(|t| self.resolve(t)) {
                    self.columns(relation, found);
                }
            }
            Clause::On => {
                self.conditions(found);
                self.expression(found);
            }
            Clause::Expression => self.expression(found),
        }
    }

    /// The table a reference means, following the search path.
    fn resolve(&self, table: &TableRef) -> Option<&'a Relation> {
        self.lookup(table.schema.as_deref(), &table.name)
    }

    fn lookup(&self, schema: Option<&str>, name: &str) -> Option<&'a Relation> {
        let candidates = self.by_name.get(&fold(name, self.dialect))?;
        let named = |wanted: &str| {
            candidates
                .iter()
                .copied()
                .find(|r| self.same(wanted, &r.schema))
        };
        match schema {
            Some(schema) => named(schema),
            None => self.catalog.search_path.iter().find_map(|s| named(s)),
        }
    }

    /// How to write a table here: bare if that finds it, otherwise qualified.
    fn written(&self, relation: &Relation) -> String {
        let bare = self
            .lookup(None, &relation.name)
            .is_some_and(|found| found.schema == relation.schema);
        if bare {
            self.quote(&relation.name)
        } else {
            format!(
                "{}.{}",
                self.quote(&relation.schema),
                self.quote(&relation.name)
            )
        }
    }

    fn qualified(&self, qualifier: &[&str], found: &mut Candidates) {
        match qualifier {
            [name] => {
                // A table in the statement wins over a schema of the same name.
                if let Some(table) = self
                    .context
                    .tables
                    .iter()
                    .find(|t| self.same(t.qualifier(), name))
                {
                    if let Some(relation) = self.resolve(table) {
                        self.columns(relation, found);
                    }
                } else if self.catalog.schemas.iter().any(|s| self.same(name, s)) {
                    for relation in self
                        .catalog
                        .relations
                        .iter()
                        .filter(|r| self.same(name, &r.schema))
                    {
                        add_relation(relation, self.quote(&relation.name), 0, found);
                    }
                    for function in self
                        .catalog
                        .functions
                        .iter()
                        .filter(|f| self.same(name, &f.schema))
                    {
                        found.add(&function.name, 2, || {
                            (
                                format!("{}(", self.quote(&function.name)),
                                Kind::Function,
                                format!("({}) → {}", function.arguments, function.returns),
                            )
                        });
                    }
                } else if let Some(relation) = self.lookup(None, name) {
                    self.columns(relation, found);
                }
            }
            [schema, table] => {
                if let Some(relation) = self.lookup(Some(schema), table) {
                    self.columns(relation, found);
                }
            }
            _ => {}
        }
    }

    fn relations(&self, found: &mut Candidates) {
        for name in &self.context.with_names {
            found.add(name, 0, || {
                (self.quote(name), Kind::With, "WITH query".into())
            });
        }
        // System catalogs only when asked for.
        let system_wanted = self.context.prefix.starts_with("pg_");
        for relation in &self.catalog.relations {
            let system = matches!(
                relation.schema.as_str(),
                "pg_catalog" | "information_schema"
            );
            if system && !system_wanted {
                continue;
            }
            let reachable = self.catalog.search_path.contains(&relation.schema);
            let rank = if reachable { 0 } else { 2 };
            if found.score(&relation.name).is_some() {
                add_relation(relation, self.written(relation), rank, found);
            }
        }
        for schema in &self.catalog.schemas {
            found.add(schema, 2, || {
                (self.quote(schema), Kind::Schema, "schema".into())
            });
        }
    }

    fn expression(&self, found: &mut Candidates) {
        let tables: Vec<(&TableRef, &Relation)> = self
            .context
            .tables
            .iter()
            .filter_map(|table| Some((table, self.resolve(table)?)))
            .collect();
        for (table, relation) in &tables {
            // A name in two tables must say which one it means.
            let ambiguous = |column: &str| {
                tables
                    .iter()
                    .filter(|(_, r)| r.columns.iter().any(|c| c.name == column))
                    .count()
                    > 1
            };
            for column in &relation.columns {
                let qualify = ambiguous(&column.name).then(|| table.qualifier());
                self.add_column(relation, column, qualify, found);
            }
        }
        if tables.len() > 1 {
            for (table, relation) in &tables {
                let name = table.qualifier();
                found.add(name, 0, || {
                    (self.reference(name), Kind::Alias, relation.name.clone())
                });
            }
        }
        // Functions only once something is typed: there are thousands.
        if !self.context.prefix.is_empty() {
            for function in &self.catalog.functions {
                if function.name.to_lowercase().starts_with(&found.prefix) {
                    found.add(&function.name, 2, || {
                        (
                            format!("{}(", self.quote(&function.name)),
                            Kind::Function,
                            format!("({}) → {}", function.arguments, function.returns),
                        )
                    });
                }
            }
        }
        found.keywords(self.dialect, &self.context.prefix);
    }

    /// After `JOIN`: tables linked by a foreign key, with the condition.
    fn joins(&self, found: &mut Candidates) {
        let taken: Vec<String> = self
            .context
            .tables
            .iter()
            .map(|t| t.qualifier().to_owned())
            .collect();
        for table in &self.context.tables {
            let Some(relation) = self.resolve(table) else {
                continue;
            };
            // From this table to the ones it references.
            for key in &relation.foreign_keys {
                if let Some(target) = self.lookup(Some(&key.target_schema), &key.target_table) {
                    let alias = alias_for(&target.name, &taken, self.dialect);
                    let condition = self.condition(
                        &alias,
                        &key.target_columns,
                        table.qualifier(),
                        &key.columns,
                    );
                    self.add_join(target, &alias, &condition, found);
                }
            }
            // And from the tables that reference this one.
            for other in &self.catalog.relations {
                for key in other.foreign_keys.iter().filter(|k| targets(k, relation)) {
                    let alias = alias_for(&other.name, &taken, self.dialect);
                    let condition = self.condition(
                        &alias,
                        &key.columns,
                        table.qualifier(),
                        &key.target_columns,
                    );
                    self.add_join(other, &alias, &condition, found);
                }
            }
        }
    }

    fn add_join(&self, table: &Relation, alias: &str, condition: &str, found: &mut Candidates) {
        if found.score(&table.name).is_some() {
            let insert = format!("{} {alias} ON {condition}", self.written(table));
            found.items.push(Item {
                label: format!("{} {alias} ON {condition}", table.name),
                insert,
                kind: Kind::Join,
                detail: "foreign key".into(),
                documentation: None,
                rank: 0,
            });
        }
    }

    /// After `ON`: conditions linking the newest table to earlier ones.
    fn conditions(&self, found: &mut Candidates) {
        if self.context.before.last().and_then(Part::word) != Some("on") {
            return;
        }
        let Some((joined, earlier)) = self.joined_tables() else {
            return;
        };
        let Some(new) = self.resolve(joined) else {
            return;
        };
        for table in earlier {
            let Some(old) = self.resolve(table) else {
                continue;
            };
            let forward = new
                .foreign_keys
                .iter()
                .filter(|k| targets(k, old))
                .map(|k| {
                    self.condition(
                        joined.qualifier(),
                        &k.columns,
                        table.qualifier(),
                        &k.target_columns,
                    )
                });
            let backward = old
                .foreign_keys
                .iter()
                .filter(|k| targets(k, new))
                .map(|k| {
                    self.condition(
                        joined.qualifier(),
                        &k.target_columns,
                        table.qualifier(),
                        &k.columns,
                    )
                });
            for condition in forward.chain(backward) {
                if found.score(&condition).is_some() {
                    found.items.push(Item {
                        label: condition.clone(),
                        insert: condition,
                        kind: Kind::Join,
                        detail: "foreign key".into(),
                        documentation: None,
                        rank: 0,
                    });
                }
            }
        }
    }

    /// The table whose `ON` is being written, and those before it. Tables are
    /// listed in order, so count the joins before the cursor.
    fn joined_tables(&self) -> Option<(&'a TableRef, &'a [TableRef])> {
        let context: &'a Context = self.context;
        let named_before = context
            .before
            .iter()
            .filter(|part| matches!(part.word(), Some("from" | "join")))
            .count();
        let (joined, earlier) = context.tables.get(..named_before)?.split_last()?;
        Some((joined, earlier))
    }

    fn condition(
        &self,
        left: &str,
        left_columns: &[String],
        right: &str,
        right_columns: &[String],
    ) -> String {
        left_columns
            .iter()
            .zip(right_columns)
            .map(|(a, b)| {
                format!(
                    "{}.{} = {}.{}",
                    self.reference(left),
                    self.quote(a),
                    self.reference(right),
                    self.quote(b)
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    fn columns(&self, relation: &Relation, found: &mut Candidates) {
        for column in &relation.columns {
            self.add_column(relation, column, None, found);
        }
    }

    fn add_column(
        &self,
        relation: &Relation,
        column: &zed_db_proto::CatalogColumn,
        qualify: Option<&str>,
        found: &mut Candidates,
    ) {
        let Some(score) = found.score(&column.name) else {
            return;
        };
        let mut detail = column.type_name.clone();
        if column.primary_key {
            detail.push_str(" · primary key");
        } else if !column.nullable {
            detail.push_str(" · not null");
        }
        let insert = match qualify {
            Some(table) => format!("{}.{}", self.reference(table), self.quote(&column.name)),
            None => self.quote(&column.name),
        };
        found.items.push(Item {
            label: match qualify {
                Some(table) => format!("{table}.{}", column.name),
                None => column.name.clone(),
            },
            insert,
            kind: Kind::Column,
            detail: format!("{detail} · {}", relation.name),
            documentation: column.comment.clone(),
            rank: score,
        });
    }
}

/// A name as compared. MySQL's column and alias names ignore case. Oracle reads
/// a bare name as upper case, and names differing only by case are rare.
fn fold(name: &str, dialect: Dialect) -> Cow<'_, str> {
    if dialect == Dialect::Postgres {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.to_lowercase())
    }
}

fn targets(key: &ForeignKey, relation: &Relation) -> bool {
    key.target_schema == relation.schema && key.target_table == relation.name
}

fn add_relation(relation: &Relation, insert: String, rank: u8, found: &mut Candidates) {
    let Some(score) = found.score(&relation.name) else {
        return;
    };
    let (kind, noun) = match relation.kind {
        RelationKind::Table => (Kind::Table, "table"),
        RelationKind::ForeignTable => (Kind::Table, "foreign table"),
        RelationKind::View => (Kind::View, "view"),
        RelationKind::MaterializedView => (Kind::View, "materialized view"),
    };
    found.items.push(Item {
        label: relation.name.clone(),
        insert,
        kind,
        detail: format!("{noun} · {}", relation.schema),
        documentation: relation.comment.clone(),
        rank: rank + score,
    });
}
