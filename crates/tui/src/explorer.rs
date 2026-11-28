//! The tree of data sources and what they contain, built from cached catalogs.

use std::{collections::HashSet, sync::Arc};

use zed_db_client_core::settings::{DataSource, Driver, Origin, Settings};
use zed_db_proto::{
    Catalog, CatalogKey, Dialect, ObjectKind, Relation, RelationKind, TablePart, TablePartKind,
};
use zed_db_sql_assist::quote_identifier as quote;

/// More rows than this are not listed; searching narrows them down.
const MAX_NODES: usize = 20_000;
const SYSTEM_SCHEMAS: [&str; 2] = ["pg_catalog", "information_schema"];

pub struct Source {
    pub name: String,
    pub definition: DataSource,
    pub origin: Origin,
    pub catalog: Option<Arc<Catalog>>,
    pub revision: Option<u64>,
    /// A load or query for this source is running.
    pub busy: bool,
}

impl Source {
    /// `None` for databases that cannot be browsed yet.
    pub fn key(&self) -> Option<CatalogKey> {
        (self.definition.driver != Driver::Oracle)
            .then(|| CatalogKey::from(&self.definition.connection(&self.name, None)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Group,
    Source(usize),
    Schema(String),
    Folder,
    Relation {
        source: usize,
        schema: String,
        name: String,
    },
    /// A column, function or other object, by its qualified name.
    Named(String),
    /// Something whose definition can be read.
    Definition(String),
}

#[derive(Debug, Clone)]
pub struct Node {
    /// Stays the same when the tree is rebuilt.
    pub id: String,
    pub depth: usize,
    pub label: String,
    pub detail: String,
    pub expandable: bool,
    pub expanded: bool,
    pub target: Target,
}

#[derive(Default)]
pub struct Explorer {
    pub sources: Vec<Source>,
    expanded: HashSet<String>,
    pub filter: String,
    pub show_system: bool,
    pub cursor: usize,
    pub top: usize,
    pub nodes: Vec<Node>,
    pub truncated: bool,
}

impl Explorer {
    /// Replaces the list of sources, keeping what is already loaded.
    pub fn set_sources(&mut self, settings: &Settings) {
        let mut old = std::mem::take(&mut self.sources);
        self.sources = settings
            .sources
            .iter()
            .map(|(name, (definition, origin))| {
                let kept = old
                    .iter()
                    .position(|s| s.name == *name && s.definition == *definition)
                    .map(|at| old.swap_remove(at));
                Source {
                    name: name.clone(),
                    definition: definition.clone(),
                    origin: origin.clone(),
                    catalog: kept.as_ref().and_then(|s| s.catalog.clone()),
                    revision: kept.as_ref().and_then(|s| s.revision),
                    busy: kept.is_some_and(|s| s.busy),
                }
            })
            .collect();
        self.rebuild();
    }

    pub fn current(&self) -> Option<&Node> {
        self.nodes.get(self.cursor)
    }

    /// The source the cursor is in.
    pub fn current_source(&self) -> Option<usize> {
        self.nodes[..=self.cursor.min(self.nodes.len().checked_sub(1)?)]
            .iter()
            .rev()
            .find_map(|node| match node.target {
                Target::Source(index) => Some(index),
                _ => None,
            })
    }

    /// The SQL the source's database speaks.
    pub fn dialect(&self, source: usize) -> Dialect {
        self.sources
            .get(source)
            .map_or(Dialect::Postgres, |s| s.definition.driver.dialect())
    }

    pub fn relation(&self, source: usize, schema: &str, name: &str) -> Option<&Relation> {
        self.sources
            .get(source)?
            .catalog
            .as_ref()?
            .relations
            .iter()
            .find(|r| r.schema == schema && r.name == name)
    }

    pub fn move_to(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.nodes.len().saturating_sub(1));
    }

    pub fn expand(&mut self) {
        let Some(node) = self.current() else { return };
        if node.expandable && !node.expanded {
            let id = node.id.clone();
            self.expanded.insert(id);
            self.rebuild();
        } else if node.expandable {
            self.move_to(self.cursor + 1);
        }
    }

    /// Closes the node, or moves to the one containing it.
    pub fn collapse(&mut self) {
        let Some(node) = self.current() else { return };
        if node.expanded && self.filter.is_empty() {
            let id = node.id.clone();
            self.expanded.remove(&id);
            self.rebuild();
        } else {
            let depth = node.depth;
            if let Some(parent) = self.nodes[..self.cursor]
                .iter()
                .rposition(|n| n.depth < depth)
            {
                self.cursor = parent;
            }
        }
    }

    pub fn toggle(&mut self) {
        match self.current() {
            Some(node) if node.expanded => self.collapse(),
            _ => self.expand(),
        }
    }

    /// Builds the visible rows, keeping the cursor on the same node.
    pub fn rebuild(&mut self) {
        let current = self.current().map(|node| node.id.clone());
        let mut tree = Tree {
            expanded: &self.expanded,
            filter: self.filter.to_lowercase(),
            show_system: self.show_system,
            nodes: Vec::new(),
            truncated: false,
            dialect: Dialect::Postgres,
        };
        let mut groups: Vec<&str> = self
            .sources
            .iter()
            .filter_map(|s| s.definition.group.as_deref())
            .collect();
        groups.sort_unstable();
        groups.dedup();
        for group in groups {
            // Groups start open: they only organise the sources.
            let id = format!("group\u{1}{group}");
            let closed = format!("{id}\u{1}closed");
            let open = !self.expanded.contains(&closed) || !tree.filter.is_empty();
            tree.nodes.push(Node {
                id,
                depth: 0,
                label: group.to_owned(),
                detail: String::new(),
                expandable: true,
                expanded: open,
                target: Target::Group,
            });
            if open {
                for (index, source) in self.sources.iter().enumerate() {
                    if source.definition.group.as_deref() == Some(group) {
                        tree.source(1, index, source);
                    }
                }
            }
        }
        for (index, source) in self.sources.iter().enumerate() {
            if source.definition.group.is_none() {
                tree.source(0, index, source);
            }
        }
        self.truncated = tree.truncated;
        self.nodes = tree.nodes;
        let kept = current.and_then(|id| self.nodes.iter().position(|node| node.id == id));
        self.move_to(kept.unwrap_or(self.cursor));
    }

    pub fn toggle_group(&mut self) {
        if let Some(node) = self.current()
            && node.target == Target::Group
        {
            let closed = format!("{}\u{1}closed", node.id);
            if !self.expanded.remove(&closed) {
                self.expanded.insert(closed);
            }
            self.rebuild();
        }
    }
}

struct Tree<'a> {
    expanded: &'a HashSet<String>,
    filter: String,
    show_system: bool,
    nodes: Vec<Node>,
    truncated: bool,
    /// How the source being listed writes names.
    dialect: Dialect,
}

/// A row to add.
struct Row {
    id: String,
    depth: usize,
    label: String,
    detail: String,
    target: Target,
}

impl Tree<'_> {
    fn searching(&self) -> bool {
        !self.filter.is_empty()
    }

    fn matches(&self, name: &str) -> bool {
        !self.searching() || name.to_lowercase().contains(&self.filter)
    }

    /// Adds a row and says whether its children should follow.
    fn push(&mut self, row: Row, expandable: bool, open_when_searching: bool) -> bool {
        if self.nodes.len() >= MAX_NODES {
            self.truncated = true;
            return false;
        }
        let expanded = expandable
            && (self.expanded.contains(&row.id) || (self.searching() && open_when_searching));
        self.nodes.push(Node {
            id: row.id,
            depth: row.depth,
            label: row.label,
            detail: row.detail,
            expandable,
            expanded,
            target: row.target,
        });
        expanded
    }

    fn leaf(&mut self, parent: &str, depth: usize, label: &str, detail: String, target: Target) {
        let row = Row {
            id: format!("{parent}\u{1}{label}\u{1}{}", self.nodes.len()),
            depth,
            label: label.to_owned(),
            detail,
            target,
        };
        self.push(row, false, false);
    }

    fn source(&mut self, depth: usize, index: usize, source: &Source) {
        self.dialect = source.definition.driver.dialect();
        let id = format!("source\u{1}{}", source.name);
        // Only the driver's name: database names can differ by case alone.
        let driver = format!("{:?}", source.definition.driver).to_lowercase();
        let mut detail = format!("{driver} · {}", source.definition.address());
        if source.definition.read_only {
            detail.push_str(" · read-only");
        }
        if source.busy {
            detail.push_str(" · working…");
        } else if source.key().is_none() {
            detail.push_str(" · cannot be browsed yet");
        } else if source.catalog.is_none() {
            detail.push_str(" · press r to load");
        }
        let row = Row {
            id: id.clone(),
            depth,
            label: source.name.clone(),
            detail,
            target: Target::Source(index),
        };
        let open = self.push(row, source.catalog.is_some(), true);
        let Some(catalog) = source.catalog.as_ref().filter(|_| open) else {
            return;
        };
        // Where unqualified names are looked up first, the system's last.
        let mut schemas: Vec<&String> = catalog.schemas.iter().collect();
        schemas.sort_by_key(|schema| {
            (
                SYSTEM_SCHEMAS.contains(&schema.as_str()),
                !catalog.search_path.contains(schema),
            )
        });
        for schema in schemas {
            if SYSTEM_SCHEMAS.contains(&schema.as_str()) && !self.show_system {
                continue;
            }
            self.schema(depth + 1, &id, index, catalog, schema);
        }
    }

    fn schema(
        &mut self,
        depth: usize,
        parent: &str,
        source: usize,
        catalog: &Catalog,
        schema: &str,
    ) {
        let id = format!("{parent}\u{1}{schema}");
        let dialect = self.dialect;
        let before = self.nodes.len();
        let row = Row {
            id: id.clone(),
            depth,
            label: schema.to_owned(),
            detail: String::new(),
            target: Target::Schema(schema.to_owned()),
        };
        let open = self.push(row, true, true);
        if !open {
            return;
        }
        for (kind, title) in [
            (RelationKind::Table, "tables"),
            (RelationKind::View, "views"),
            (RelationKind::MaterializedView, "materialized views"),
            (RelationKind::ForeignTable, "foreign tables"),
        ] {
            let found: Vec<&Relation> = catalog
                .relations
                .iter()
                .filter(|r| r.schema == schema && r.kind == kind && self.matches(&r.name))
                .collect();
            self.folder(depth + 1, &id, title, found.len(), |tree, id| {
                for relation in found {
                    tree.relation(depth + 2, id, source, relation);
                }
            });
        }
        let functions: Vec<_> = catalog
            .functions
            .iter()
            .filter(|f| f.schema == schema && self.matches(&f.name))
            .collect();
        self.folder(depth + 1, &id, "functions", functions.len(), |tree, id| {
            for function in functions {
                let detail = format!("({}) → {}", function.arguments, function.returns);
                let qualified = format!(
                    "{}.{}",
                    quote(schema, dialect),
                    quote(&function.name, dialect)
                );
                tree.leaf(
                    id,
                    depth + 2,
                    &function.name,
                    detail,
                    Target::Named(qualified),
                );
            }
        });
        for (kind, title) in [
            (ObjectKind::Procedure, "procedures"),
            (ObjectKind::Sequence, "sequences"),
            (ObjectKind::Type, "types"),
            (ObjectKind::Extension, "extensions"),
            (ObjectKind::Event, "events"),
        ] {
            let found: Vec<_> = catalog
                .objects
                .iter()
                .filter(|o| o.schema == schema && o.kind == kind && self.matches(&o.name))
                .collect();
            self.folder(depth + 1, &id, title, found.len(), |tree, id| {
                for object in found {
                    let qualified = format!(
                        "{}.{}",
                        quote(schema, dialect),
                        quote(&object.name, dialect)
                    );
                    let detail = object.detail.clone();
                    tree.leaf(
                        id,
                        depth + 2,
                        &object.name,
                        detail,
                        Target::Named(qualified),
                    );
                }
            });
        }
        // While searching, a schema with no match is noise.
        if self.searching() && self.nodes.len() == before + 1 {
            self.nodes.pop();
        }
    }

    /// A counted group, left out when empty.
    fn folder(
        &mut self,
        depth: usize,
        parent: &str,
        title: &str,
        count: usize,
        children: impl FnOnce(&mut Self, &str),
    ) {
        if count == 0 {
            return;
        }
        let id = format!("{parent}\u{1}{title}");
        let row = Row {
            id: id.clone(),
            depth,
            label: title.to_owned(),
            detail: count.to_string(),
            target: Target::Folder,
        };
        if self.push(row, true, true) {
            children(self, &id);
        }
    }

    fn relation(&mut self, depth: usize, parent: &str, source: usize, relation: &Relation) {
        let id = format!("{parent}\u{1}{}", relation.name);
        let row = Row {
            id: id.clone(),
            depth,
            label: relation.name.clone(),
            detail: relation.comment.clone().unwrap_or_default(),
            target: Target::Relation {
                source,
                schema: relation.schema.clone(),
                name: relation.name.clone(),
            },
        };
        // A search matches names of tables, so their contents stay closed.
        if !self.push(row, true, false) {
            return;
        }
        let table = format!(
            "{}.{}",
            quote(&relation.schema, self.dialect),
            quote(&relation.name, self.dialect)
        );
        for column in &relation.columns {
            let mut detail = column.type_name.clone();
            if column.primary_key {
                detail.push_str(" · primary key");
            } else if !column.nullable {
                detail.push_str(" · not null");
            }
            if let Some(comment) = &column.comment {
                detail.push_str(&format!(" · {comment}"));
            }
            let qualified = format!("{table}.{}", quote(&column.name, self.dialect));
            self.leaf(
                &id,
                depth + 1,
                &column.name,
                detail,
                Target::Named(qualified),
            );
        }
        for (kind, title) in [
            (TablePartKind::Constraint, "keys and constraints"),
            (TablePartKind::Index, "indexes"),
            (TablePartKind::Trigger, "triggers"),
        ] {
            let parts: Vec<&TablePart> = relation.parts.iter().filter(|p| p.kind == kind).collect();
            let folder = format!("{id}\u{1}{title}");
            if parts.is_empty() {
                continue;
            }
            let row = Row {
                id: folder.clone(),
                depth: depth + 1,
                label: title.to_owned(),
                detail: parts.len().to_string(),
                target: Target::Folder,
            };
            if self.push(row, true, false) {
                for part in parts {
                    self.leaf(
                        &folder,
                        depth + 2,
                        &part.name,
                        part.definition.clone(),
                        Target::Definition(part.definition.clone()),
                    );
                }
            }
        }
    }
}

/// How a node is written in SQL.
pub fn qualified_name(explorer: &Explorer) -> Option<String> {
    let node = explorer.current()?;
    match &node.target {
        Target::Relation {
            source,
            schema,
            name,
        } => {
            let dialect = explorer.dialect(*source);
            Some(format!(
                "{}.{}",
                quote(schema, dialect),
                quote(name, dialect)
            ))
        }
        Target::Named(qualified) => Some(qualified.clone()),
        Target::Schema(schema) => {
            let dialect = explorer.dialect(explorer.current_source()?);
            Some(quote(schema, dialect))
        }
        Target::Definition(definition) => Some(definition.clone()),
        Target::Source(index) => explorer.sources.get(*index).map(|s| s.name.clone()),
        Target::Group | Target::Folder => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Select,
    Insert,
    Update,
}

/// A starting statement for a table, with `:name` placeholders to fill in.
pub fn template(template: Template, relation: &Relation, dialect: Dialect) -> String {
    let quote = |name: &str| zed_db_sql_assist::quote_identifier(name, dialect);
    let table = format!("{}.{}", quote(&relation.schema), quote(&relation.name));
    let columns: Vec<String> = relation.columns.iter().map(|c| quote(&c.name)).collect();
    let placeholder = |name: &str| format!(":{}", quote(name));
    match template {
        Template::Select => format!("SELECT {}\nFROM {table};\n", columns.join(", ")),
        Template::Insert => {
            let values: Vec<String> = relation
                .columns
                .iter()
                .map(|c| placeholder(&c.name))
                .collect();
            format!(
                "INSERT INTO {table} ({})\nVALUES ({});\n",
                columns.join(", "),
                values.join(", ")
            )
        }
        Template::Update => {
            let assign = |key: bool| -> Vec<String> {
                relation
                    .columns
                    .iter()
                    .filter(|c| c.primary_key == key)
                    .map(|c| format!("{} = {}", quote(&c.name), placeholder(&c.name)))
                    .collect()
            };
            let mut filter = assign(true).join(" AND ");
            // Without a key, the statement must not run as it stands.
            if filter.is_empty() {
                filter = ":condition".into();
            }
            format!(
                "UPDATE {table}\nSET {}\nWHERE {filter};\n",
                assign(false).join(", ")
            )
        }
    }
}
