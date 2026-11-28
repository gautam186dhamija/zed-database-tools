//! A database's structure, written for an agent: compact, within a budget, and
//! with the names a query needs. Names and comments come from the database, so
//! they are made safe like any other text from it.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
};

use zed_db_client_core::safe_text::line;
use zed_db_proto::{Catalog, Dialect, Relation, RelationKind, TablePartKind};
use zed_db_sql_assist::quote_identifier;

/// A token is about four characters of SQL and English.
const CHARS_PER_TOKEN: usize = 4;
const MAX_COMMENT: usize = 160;
const MAX_DEFINITION: usize = 500;
/// Largest answer of any tool but the summary, which has its own budget.
const MAX_ANSWER: usize = 40_000;

fn short(text: &str, most: usize) -> String {
    let mut safe = line(text);
    if let Some((end, _)) = safe.char_indices().nth(most) {
        safe.truncate(end);
        safe.push('…');
    }
    safe
}

/// `schema.name` as a query would write it.
fn qualified(schema: &str, name: &str, dialect: Dialect) -> String {
    line(&format!(
        "{}.{}",
        quote_identifier(schema, dialect),
        quote_identifier(name, dialect)
    ))
}

fn column_name(name: &str, dialect: Dialect) -> String {
    line(&quote_identifier(name, dialect))
}

fn columns_list(names: &[String], dialect: Dialect) -> String {
    let names: Vec<String> = names.iter().map(|n| column_name(n, dialect)).collect();
    names.join(", ")
}

fn noun(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Table => "table",
        RelationKind::View => "view",
        RelationKind::MaterializedView => "materialized view",
        RelationKind::ForeignTable => "foreign table",
    }
}

/// One relation of a summary: a line for itself and one per column.
fn entry(relation: &Relation, dialect: Dialect) -> String {
    let mut out = format!(
        "{} ({})",
        qualified(&relation.schema, &relation.name, dialect),
        noun(relation.kind)
    );
    if let Some(comment) = &relation.comment {
        let _ = write!(out, " -- {}", short(comment, MAX_COMMENT));
    }
    out.push('\n');
    for column in &relation.columns {
        let _ = write!(
            out,
            "  {} {}",
            column_name(&column.name, dialect),
            line(&column.type_name)
        );
        if column.primary_key {
            out.push_str(" pk");
        } else if !column.nullable {
            out.push_str(" not null");
        }
        for key in &relation.foreign_keys {
            let position = key.columns.iter().position(|c| *c == column.name);
            if let Some(target) = position.and_then(|i| key.target_columns.get(i)) {
                let _ = write!(
                    out,
                    " -> {}.{}",
                    qualified(&key.target_schema, &key.target_table, dialect),
                    column_name(target, dialect)
                );
            }
        }
        if let Some(comment) = &column.comment {
            let _ = write!(out, " -- {}", short(comment, MAX_COMMENT));
        }
        out.push('\n');
    }
    out
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| word.chars().count() > 2)
        // "orders" should find "order_items".
        .map(|word| {
            let word = word.to_lowercase();
            word.strip_suffix('s').map_or(word.clone(), str::to_owned)
        })
        .collect()
}

fn relevance(relation: &Relation, focus: &[String]) -> u32 {
    let has = |text: &str, word: &str| text.to_lowercase().contains(word);
    let commented =
        |comment: &Option<String>, word: &str| comment.as_deref().is_some_and(|c| has(c, word));
    focus
        .iter()
        .map(|word| {
            let mut score = 0;
            if has(&relation.name, word) {
                score += 100;
            }
            if commented(&relation.comment, word) {
                score += 20;
            }
            if relation.columns.iter().any(|c| has(&c.name, word)) {
                score += 10;
            }
            if relation.columns.iter().any(|c| commented(&c.comment, word)) {
                score += 5;
            }
            score
        })
        .sum()
}

type Id<'a> = (&'a str, &'a str);

fn id(relation: &Relation) -> Id<'_> {
    (&relation.schema, &relation.name)
}

/// What a summary should cover.
#[derive(Default)]
pub struct Wanted<'a> {
    /// Only these schemas, if any are named.
    pub schemas: Vec<&'a str>,
    /// Only these relations, if any are named, with or without their schema.
    pub tables: Vec<&'a str>,
    /// What the question is about, to put the likeliest tables first.
    pub focus: &'a str,
}

fn names(relation: &Relation, wanted: &str) -> bool {
    wanted.eq_ignore_ascii_case(&relation.name)
        || wanted.eq_ignore_ascii_case(&format!("{}.{}", relation.schema, relation.name))
}

/// PostgreSQL's own schemas, shown only when asked for. The other drivers do
/// not load their databases' system schemas.
fn is_system(schema: &str, dialect: Dialect) -> bool {
    dialect == Dialect::Postgres && matches!(schema, "pg_catalog" | "information_schema")
}

/// Most relevant first: what matches the focus, then what that joins to, then
/// the schemas searched for bare names.
fn ranked<'a>(catalog: &'a Catalog, dialect: Dialect, wanted: &Wanted) -> Vec<&'a Relation> {
    let focus = words(wanted.focus);
    let mut scores: HashMap<Id, u32> = catalog
        .relations
        .iter()
        .map(|r| (id(r), relevance(r, &focus)))
        .collect();
    let matched: HashSet<Id> = scores
        .iter()
        .filter(|(_, score)| **score >= 100)
        .map(|(id, _)| *id)
        .collect();
    let mut neighbours = HashSet::new();
    for relation in &catalog.relations {
        for key in &relation.foreign_keys {
            let target = (key.target_schema.as_str(), key.target_table.as_str());
            if matched.contains(&id(relation)) {
                neighbours.insert(target);
            }
            if matched.contains(&target) {
                neighbours.insert(id(relation));
            }
        }
    }
    for neighbour in neighbours {
        if let Some(score) = scores.get_mut(&neighbour) {
            *score += 30;
        }
    }
    let place = |schema: &str| {
        catalog
            .search_path
            .iter()
            .position(|s| s == schema)
            .unwrap_or(usize::MAX)
    };
    let mut relations: Vec<&Relation> = catalog
        .relations
        .iter()
        .filter(|r| {
            wanted.schemas.is_empty()
                || wanted
                    .schemas
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&r.schema))
        })
        .filter(|r| wanted.tables.is_empty() || wanted.tables.iter().any(|t| names(r, t)))
        .filter(|r| {
            !is_system(&r.schema, dialect)
                || !wanted.schemas.is_empty()
                || !wanted.tables.is_empty()
        })
        .collect();
    relations.sort_by(|a, b| {
        scores[&id(b)]
            .cmp(&scores[&id(a)])
            .then_with(|| place(&a.schema).cmp(&place(&b.schema)))
            .then_with(|| id(a).cmp(&id(b)))
    });
    relations
}

/// As much of the schema as fits in `budget_tokens`: relations in full, then
/// the names of others, then how many are left out.
pub fn summary(
    catalog: &Catalog,
    dialect: Dialect,
    wanted: &Wanted,
    budget_tokens: usize,
) -> String {
    let budget = budget_tokens * CHARS_PER_TOKEN;
    let relations = ranked(catalog, dialect, wanted);
    let own = |schemas: &[String]| {
        schemas
            .iter()
            .filter(|s| !is_system(s, dialect))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = format!(
        "Schemas: {}\nBare names are looked up in: {}\n{} tables and views match.\n\n",
        short(&own(&catalog.schemas), budget / 4),
        short(&own(&catalog.search_path), budget / 8),
        relations.len()
    );
    let entries: Vec<String> = relations.iter().map(|r| entry(r, dialect)).collect();
    let everything = out.len() + entries.iter().map(String::len).sum::<usize>() <= budget;
    // Room kept for the names of those that do not fit in full.
    let for_entries = if everything { budget } else { budget * 4 / 5 };
    let mut left = Vec::new();
    for (relation, entry) in relations.iter().zip(&entries) {
        if out.len() + entry.len() <= for_entries {
            out.push_str(entry);
        } else {
            left.push(*relation);
        }
    }
    if left.is_empty() {
        return out;
    }
    /// For the line saying how many are not even named.
    const CLOSING: usize = 160;
    out.push_str("\nNot described (ask with \"tables\" or \"focus\"):\n");
    let mut named = 0;
    for relation in &left {
        let name = qualified(&relation.schema, &relation.name, dialect);
        if out.len() + name.len() + 1 + CLOSING > budget {
            break;
        }
        let _ = writeln!(out, "{name}");
        named += 1;
    }
    if named < left.len() {
        let _ = writeln!(
            out,
            "…and {} more not named here. Use search_schema to find them.",
            left.len() - named
        );
    }
    out
}

/// Adds lines while the answer stays small enough, then says what was dropped.
fn capped(lines: Vec<String>) -> String {
    let mut out = String::new();
    for (index, entry) in lines.iter().enumerate() {
        if out.len() + entry.len() > MAX_ANSWER {
            let _ = writeln!(out, "…{} more lines left out.", lines.len() - index);
            break;
        }
        out.push_str(entry);
        out.push('\n');
    }
    out
}

/// Names and comments holding every word of `query`. Name matches come first.
pub fn search(catalog: &Catalog, dialect: Dialect, query: &str, limit: usize) -> String {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return "Give a word to look for.".into();
    }
    let mut found: Vec<(u8, String)> = Vec::new();
    let mut consider = |name: &str, comment: Option<&str>, shown: &dyn Fn() -> String| {
        let name = name.to_lowercase();
        let all = format!("{name} {}", comment.unwrap_or_default().to_lowercase());
        if !words.iter().all(|word| all.contains(word)) {
            return;
        }
        let rank = if words.len() == 1 && name == words[0] {
            0
        } else if words.iter().all(|word| name.contains(word)) {
            1
        } else {
            2
        };
        let mut text = shown();
        if let Some(comment) = comment {
            let _ = write!(text, " -- {}", short(comment, MAX_COMMENT));
        }
        found.push((rank, text));
    };
    let user_relations = catalog
        .relations
        .iter()
        .filter(|r| !is_system(&r.schema, dialect));
    for relation in user_relations {
        let table = || qualified(&relation.schema, &relation.name, dialect);
        consider(&relation.name, relation.comment.as_deref(), &|| {
            format!("{} {}", noun(relation.kind), table())
        });
        for column in &relation.columns {
            consider(&column.name, column.comment.as_deref(), &|| {
                format!(
                    "column {}.{} {}",
                    table(),
                    column_name(&column.name, dialect),
                    line(&column.type_name)
                )
            });
        }
    }
    let functions = catalog.functions.iter();
    for function in functions.filter(|f| !is_system(&f.schema, dialect)) {
        consider(&function.name, None, &|| {
            format!(
                "function {}({})",
                qualified(&function.schema, &function.name, dialect),
                short(&function.arguments, MAX_COMMENT)
            )
        });
    }
    let objects = catalog.objects.iter();
    for object in objects.filter(|o| !is_system(&o.schema, dialect)) {
        consider(&object.name, None, &|| {
            format!(
                "{} {}",
                format!("{:?}", object.kind).to_lowercase(),
                qualified(&object.schema, &object.name, dialect)
            )
        });
    }
    if found.is_empty() {
        return "Nothing matches. Try one shorter word.".into();
    }
    found.sort();
    let total = found.len();
    let mut lines: Vec<String> = found
        .into_iter()
        .take(limit)
        .map(|(_, text)| text)
        .collect();
    if total > limit {
        lines.push(format!(
            "…{} more matches. Add a word to narrow them.",
            total - limit
        ));
    }
    capped(lines)
}

/// The relations `wanted` can mean. An exact spelling wins over one differing
/// in case.
fn find<'a>(catalog: &'a Catalog, wanted: &str) -> Vec<&'a Relation> {
    let exact: Vec<&Relation> = catalog
        .relations
        .iter()
        .filter(|r| wanted == r.name || wanted == format!("{}.{}", r.schema, r.name))
        .collect();
    if exact.is_empty() {
        catalog
            .relations
            .iter()
            .filter(|r| names(r, wanted))
            .collect()
    } else {
        exact
    }
}

/// The one relation `wanted` means, as a bare name in a query would.
fn one<'a>(catalog: &'a Catalog, dialect: Dialect, wanted: &str) -> Result<&'a Relation, String> {
    let found = find(catalog, wanted);
    let searched = catalog
        .search_path
        .iter()
        .find_map(|schema| found.iter().find(|r| r.schema == *schema));
    match (searched, &found[..]) {
        (Some(relation), _) | (None, [relation]) => Ok(relation),
        (None, []) => Err(format!(
            "there is no table or view {:?}: use search_schema",
            line(wanted)
        )),
        (None, several) => Err(format!(
            "{:?} could be any of: {}",
            line(wanted),
            several
                .iter()
                .map(|r| qualified(&r.schema, &r.name, dialect))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Everything known about a table, view or function.
pub fn describe(catalog: &Catalog, dialect: Dialect, object: &str) -> Result<String, String> {
    let object = object.trim();
    let relation = match one(catalog, dialect, object) {
        Ok(relation) => relation,
        Err(error) => return describe_other(catalog, dialect, object).ok_or(error),
    };
    let mut lines: Vec<String> = entry(relation, dialect)
        .lines()
        .map(str::to_owned)
        .collect();
    for key in &relation.foreign_keys {
        lines.push(format!(
            "foreign key ({}) references {} ({})",
            columns_list(&key.columns, dialect),
            qualified(&key.target_schema, &key.target_table, dialect),
            columns_list(&key.target_columns, dialect)
        ));
    }
    for other in &catalog.relations {
        for key in &other.foreign_keys {
            if key.target_schema == relation.schema && key.target_table == relation.name {
                lines.push(format!(
                    "referenced by {} ({})",
                    qualified(&other.schema, &other.name, dialect),
                    columns_list(&key.columns, dialect)
                ));
            }
        }
    }
    for part in &relation.parts {
        let kind = match part.kind {
            TablePartKind::Index => "index",
            TablePartKind::Constraint => "constraint",
            TablePartKind::Trigger => "trigger",
        };
        lines.push(format!(
            "{kind} {}: {}",
            line(&part.name),
            short(&part.definition, MAX_DEFINITION)
        ));
    }
    Ok(capped(lines))
}

fn describe_other(catalog: &Catalog, dialect: Dialect, wanted: &str) -> Option<String> {
    let matches = |schema: &str, name: &str| {
        wanted.eq_ignore_ascii_case(name)
            || wanted.eq_ignore_ascii_case(&format!("{schema}.{name}"))
    };
    let mut lines: Vec<String> = catalog
        .functions
        .iter()
        .filter(|f| matches(&f.schema, &f.name))
        .map(|f| {
            format!(
                "function {}({}) returns {}",
                qualified(&f.schema, &f.name, dialect),
                line(&f.arguments),
                line(&f.returns)
            )
        })
        .collect();
    lines.extend(
        catalog
            .objects
            .iter()
            .filter(|o| matches(&o.schema, &o.name))
            .map(|o| {
                format!(
                    "{} {}: {}",
                    format!("{:?}", o.kind).to_lowercase(),
                    qualified(&o.schema, &o.name, dialect),
                    short(&o.detail, MAX_DEFINITION)
                )
            }),
    );
    (!lines.is_empty()).then(|| capped(lines))
}

/// One foreign key, from either end.
struct Link<'a> {
    to: Id<'a>,
    /// Pairs of (column here, column there).
    columns: Vec<(&'a str, &'a str)>,
}

fn links(catalog: &Catalog) -> HashMap<Id<'_>, Vec<Link<'_>>> {
    let known: HashSet<Id> = catalog.relations.iter().map(id).collect();
    let mut links: HashMap<Id, Vec<Link>> = HashMap::new();
    for relation in &catalog.relations {
        for key in &relation.foreign_keys {
            let target = (key.target_schema.as_str(), key.target_table.as_str());
            if !known.contains(&target) || target == id(relation) {
                continue;
            }
            let pairs = key.columns.iter().zip(&key.target_columns);
            links.entry(id(relation)).or_default().push(Link {
                to: target,
                columns: pairs
                    .clone()
                    .map(|(a, b)| (a.as_str(), b.as_str()))
                    .collect(),
            });
            links.entry(target).or_default().push(Link {
                to: id(relation),
                columns: pairs.map(|(a, b)| (b.as_str(), a.as_str())).collect(),
            });
        }
    }
    links
}

/// The shortest chain of foreign keys between two tables, as a `FROM` clause.
pub fn join_path(
    catalog: &Catalog,
    dialect: Dialect,
    from: &str,
    to: &str,
) -> Result<String, String> {
    let from = id(one(catalog, dialect, from.trim())?);
    let to = id(one(catalog, dialect, to.trim())?);
    if from == to {
        return Err("both names are the same table".into());
    }
    let links = links(catalog);
    // How each table was first reached.
    let mut reached: HashMap<Id, (Id, &Link)> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(table) = queue.pop_front() {
        for link in links.get(&table).into_iter().flatten() {
            if link.to != from && !reached.contains_key(&link.to) {
                reached.insert(link.to, (table, link));
                queue.push_back(link.to);
            }
        }
    }
    let mut hops = Vec::new();
    let mut at = to;
    while at != from {
        let Some((before, link)) = reached.get(&at) else {
            return Err("no chain of foreign keys joins these tables".into());
        };
        hops.push((*before, *link));
        at = *before;
    }
    hops.reverse();

    let name = |table: Id| qualified(table.0, table.1, dialect);
    let condition = |here: Id, link: &Link| {
        link.columns
            .iter()
            .map(|(a, b)| {
                format!(
                    "{}.{} = {}.{}",
                    name(link.to),
                    column_name(b, dialect),
                    name(here),
                    column_name(a, dialect)
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let mut out = format!("FROM {}\n", name(from));
    let mut others = Vec::new();
    for (before, link) in hops {
        let _ = writeln!(out, "JOIN {} ON {}", name(link.to), condition(before, link));
        // Two keys between the same tables usually mean different things.
        for other in links.get(&before).into_iter().flatten() {
            if other.to == link.to && other.columns != link.columns {
                others.push(format!("  or: {}", condition(before, other)));
            }
        }
    }
    if !others.is_empty() {
        out.push_str("Some tables are joined by more than one key; pick the one meant:\n");
        out.push_str(&capped(others));
    }
    out.push_str("This is one shortest path. Longer ones may mean something else.\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use zed_db_proto::{CatalogColumn, ForeignKey};

    use super::*;

    fn table(name: &str, columns: &[&str], keys: &[(&str, &str)]) -> Relation {
        Relation {
            schema: "public".into(),
            name: name.into(),
            kind: RelationKind::Table,
            columns: columns
                .iter()
                .map(|c| CatalogColumn {
                    name: (*c).into(),
                    type_name: "int4".into(),
                    nullable: true,
                    primary_key: *c == "id",
                    comment: None,
                })
                .collect(),
            foreign_keys: keys
                .iter()
                .map(|(column, target)| ForeignKey {
                    columns: vec![(*column).into()],
                    target_schema: "public".into(),
                    target_table: (*target).into(),
                    target_columns: vec!["id".into()],
                })
                .collect(),
            parts: Vec::new(),
            comment: None,
        }
    }

    fn shop() -> Catalog {
        Catalog {
            search_path: vec!["public".into()],
            schemas: vec!["public".into()],
            relations: vec![
                table("addresses", &["id"], &[]),
                table("customers", &["id"], &[]),
                table(
                    "orders",
                    &["id", "customer_id", "ship_to", "bill_to"],
                    &[
                        ("customer_id", "customers"),
                        ("ship_to", "addresses"),
                        ("bill_to", "addresses"),
                    ],
                ),
                table(
                    "order_items",
                    &["id", "order_id"],
                    &[("order_id", "orders")],
                ),
                table("Audit Log", &["id"], &[]),
            ],
            functions: Vec::new(),
            objects: Vec::new(),
        }
    }

    #[test]
    fn a_large_schema_fits_the_budget_with_the_focus_first() {
        let mut catalog = shop();
        for n in 0..5000 {
            catalog
                .relations
                .push(table(&format!("filler_{n:04}"), &["id", "a", "b"], &[]));
        }
        for budget in [500, 4000, 20_000] {
            let wanted = Wanted {
                focus: "which customers ordered",
                ..Wanted::default()
            };
            let out = summary(&catalog, Dialect::Postgres, &wanted, budget);
            let tokens = out.len() / CHARS_PER_TOKEN;
            assert!(
                tokens <= budget && tokens * 10 >= budget * 9,
                "{tokens} of {budget}"
            );
            let first = out.find("public.customers (table)").expect("customers");
            assert!(
                out.find("public.filler_0000")
                    .is_none_or(|filler| first < filler)
            );
            assert!(out.contains("public.orders (table)"), "{out}");
            assert!(out.contains("more not named here"));
        }
    }

    #[test]
    fn a_small_schema_is_described_whole_with_names_ready_to_use() {
        let out = summary(&shop(), Dialect::Postgres, &Wanted::default(), 4000);
        assert!(out.contains("public.\"Audit Log\" (table)"), "{out}");
        assert!(
            out.contains("  customer_id int4 -> public.customers.id\n"),
            "{out}"
        );
        assert!(!out.contains("Not described"));
        let wanted = Wanted {
            tables: vec!["PUBLIC.Orders"],
            ..Wanted::default()
        };
        let out = summary(&shop(), Dialect::Postgres, &wanted, 4000);
        assert!(out.contains("1 tables and views match") && !out.contains("customers (table)"));
    }

    #[test]
    fn system_tables_appear_only_when_asked_for() {
        let mut catalog = shop();
        let mut system = table("pg_class", &["id"], &[]);
        system.schema = "pg_catalog".into();
        catalog.relations.push(system);
        catalog.search_path.insert(0, "pg_catalog".into());
        let out = summary(&catalog, Dialect::Postgres, &Wanted::default(), 4000);
        assert!(!out.contains("pg_c"), "{out}");
        let found = search(&catalog, Dialect::Postgres, "pg_class", 10);
        assert!(found.starts_with("Nothing matches"), "{found}");
        let wanted = Wanted {
            schemas: vec!["pg_catalog"],
            ..Wanted::default()
        };
        let out = summary(&catalog, Dialect::Postgres, &wanted, 4000);
        assert!(out.contains("pg_catalog.pg_class (table)"), "{out}");
        assert!(describe(&catalog, Dialect::Postgres, "pg_class").is_ok());
    }

    #[test]
    fn joins_follow_foreign_keys_and_show_the_choices() {
        let path = join_path(&shop(), Dialect::Postgres, "order_items", "addresses").expect("path");
        assert!(
            path.starts_with(
                "FROM public.order_items\n\
                 JOIN public.orders ON public.orders.id = public.order_items.order_id\n\
                 JOIN public.addresses ON public.addresses.id = public.orders.ship_to\n"
            ),
            "{path}"
        );
        assert!(
            path.contains("or: public.addresses.id = public.orders.bill_to"),
            "{path}"
        );
        assert!(join_path(&shop(), Dialect::Postgres, "orders", "Audit Log").is_err());
        assert!(join_path(&shop(), Dialect::Postgres, "orders", "public.orders").is_err());
    }

    #[test]
    fn search_and_describe_find_things_by_name_and_comment() {
        let mut catalog = shop();
        catalog.relations[1].comment = Some("People who\nbuy \u{1b}[2J".into());
        let found = search(&catalog, Dialect::Postgres, "buy", 10);
        assert_eq!(
            found,
            "table public.customers -- People who⏎buy \u{fffd}[2J\n"
        );
        let found = search(&catalog, Dialect::Postgres, "order", 2);
        assert!(found.contains("more matches"), "{found}");
        let described = describe(&catalog, Dialect::Postgres, "ORDERS").expect("orders");
        assert!(
            described.contains("referenced by public.order_items (order_id)"),
            "{described}"
        );
        assert!(describe(&catalog, Dialect::Postgres, "nothing").is_err());
    }
}
