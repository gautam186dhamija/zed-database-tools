//! Dialect-aware SQL analysis.
//!
//! Phase 0 contains only a minimal statement splitter and a keyword list. It does
//! **not** yet understand MySQL `DELIMITER`, routine bodies, or Oracle PL/SQL
//! blocks ending in `/`; those arrive with task E4-03.

mod classify;
mod complete;
mod explain;
mod keywords;
mod lexer;
mod parameters;
mod splitter;

pub use classify::{Classification, classify};
pub use complete::{Completion, Item, Kind, complete, quote_identifier};
pub use explain::explain_statements;
pub use keywords::keywords;
pub use parameters::{Placeholder, fill, parameter_names, placeholders};
pub use splitter::{split, statement_at};
