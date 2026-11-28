//! What a database contains, for completion and browsing.

use serde::{Deserialize, Serialize};

use crate::{ConnectionSpec, OracleSpec, SshSpec};

/// What decides which catalog applies: where a connection goes and who it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CatalogKey {
    pub host: String,
    pub port: u16,
    pub database: Option<String>,
    pub user: String,
    /// The same address means a different server behind another SSH host.
    pub via: Option<String>,
    /// Oracle's other settings that decide the database or what is seen.
    pub oracle: Option<OracleSpec>,
}

impl From<&ConnectionSpec> for CatalogKey {
    fn from(spec: &ConnectionSpec) -> Self {
        Self {
            host: spec.host.clone(),
            port: spec.port,
            database: spec.database.clone(),
            user: spec.user.clone(),
            via: spec.ssh.as_ref().map(SshSpec::address),
            oracle: spec.oracle.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Schemas searched for unqualified names, in order.
    pub search_path: Vec<String>,
    pub schemas: Vec<String>,
    pub relations: Vec<Relation>,
    pub functions: Vec<Function>,
    /// Everything else worth browsing.
    pub objects: Vec<SchemaObject>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectKind {
    Sequence,
    Type,
    Procedure,
    Extension,
    /// A MySQL scheduled event.
    Event,
    /// An Oracle package, whose members are its detail.
    Package,
    /// Another name for an Oracle object.
    Synonym,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaObject {
    pub schema: String,
    pub name: String,
    pub kind: ObjectKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TablePartKind {
    Index,
    Constraint,
    Trigger,
}

/// An index, constraint or trigger, with the server's own definition of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePart {
    pub kind: TablePartKind,
    pub name: String,
    pub definition: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelationKind {
    Table,
    View,
    MaterializedView,
    ForeignTable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub schema: String,
    pub name: String,
    pub kind: RelationKind,
    pub columns: Vec<CatalogColumn>,
    pub foreign_keys: Vec<ForeignKey>,
    pub parts: Vec<TablePart>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogColumn {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKey {
    pub columns: Vec<String>,
    pub target_schema: String,
    pub target_table: String,
    pub target_columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Function {
    pub schema: String,
    pub name: String,
    pub arguments: String,
    pub returns: String,
}

/// A catalog with the number that changes whenever it is reloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub revision: u64,
    pub catalog: Catalog,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogReply {
    /// Nothing has been loaded for this key yet.
    NotLoaded,
    /// The caller's revision is current.
    Unchanged,
    Snapshot(Box<CatalogSnapshot>),
}
