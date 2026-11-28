use zed_db_proto::{Catalog, CatalogColumn, Dialect, ForeignKey, Function, Relation, RelationKind};

use super::{Completion, Kind, complete};

fn table(schema: &str, name: &str, columns: &[&str], keys: &[(&str, &str, &str)]) -> Relation {
    Relation {
        schema: schema.into(),
        name: name.into(),
        kind: RelationKind::Table,
        columns: columns
            .iter()
            .map(|column| CatalogColumn {
                name: (*column).into(),
                type_name: "text".into(),
                nullable: true,
                primary_key: *column == "id",
                comment: None,
            })
            .collect(),
        foreign_keys: keys
            .iter()
            .map(|(column, target, target_column)| ForeignKey {
                columns: vec![(*column).into()],
                target_schema: "public".into(),
                target_table: (*target).into(),
                target_columns: vec![(*target_column).into()],
            })
            .collect(),
        parts: Vec::new(),
        comment: None,
    }
}

fn shop() -> Catalog {
    Catalog {
        search_path: vec!["pg_catalog".into(), "public".into()],
        schemas: vec!["billing".into(), "pg_catalog".into(), "public".into()],
        relations: vec![
            table("public", "customers", &["id", "name", "email"], &[]),
            table(
                "public",
                "orders",
                &["id", "customer_id", "total", "Status", "user"],
                &[("customer_id", "customers", "id")],
            ),
            table(
                "public",
                "order_items",
                &["id", "order_id", "sku"],
                &[("order_id", "orders", "id")],
            ),
            table(
                "billing",
                "invoices",
                &["id", "order_id", "amount"],
                &[("order_id", "orders", "id")],
            ),
            table("pg_catalog", "pg_class", &["relname"], &[]),
        ],
        functions: vec![Function {
            schema: "pg_catalog".into(),
            name: "count".into(),
            arguments: "*".into(),
            returns: "bigint".into(),
        }],
        objects: Vec::new(),
    }
}

/// `|` marks the cursor.
fn at(sql: &str) -> Completion {
    let offset = sql.find('|').unwrap();
    let text = sql.replacen('|', "", 1);
    complete(&text, offset, Dialect::Postgres, Some(&shop()))
}

fn inserts(sql: &str, kind: Kind) -> Vec<String> {
    at(sql)
        .items
        .into_iter()
        .filter(|item| item.kind == kind)
        .map(|item| item.insert)
        .collect()
}

#[test]
fn tables_after_from_use_a_schema_only_when_needed() {
    for sql in [
        "select * from |",
        "select * from customers, |",
        "select * from customers join |",
        "update |",
        "delete from |",
        "insert into |",
        "truncate |",
    ] {
        let tables = inserts(sql, Kind::Table);
        assert!(tables.contains(&"orders".into()), "{sql}: {tables:?}");
        assert!(
            tables.contains(&"billing.invoices".into()),
            "{sql}: {tables:?}"
        );
        assert!(!tables.iter().any(|t| t.contains("pg_class")), "{sql}");
    }
    assert!(inserts("select * from pg_|", Kind::Table).contains(&"pg_class".into()));
    assert_eq!(
        inserts("select * from billing.|", Kind::Table),
        ["invoices"]
    );
    assert_eq!(
        inserts("select * from ord|", Kind::Table),
        ["order_items", "orders"]
    );
    // Letters in order also match, ranked after prefixes.
    assert_eq!(inserts("select * from oi|", Kind::Table)[0], "order_items");
}

#[test]
fn columns_come_from_tables_named_before_or_after_the_cursor() {
    assert_eq!(
        inserts("select | from customers", Kind::Column),
        ["email", "id", "name"]
    );
    assert_eq!(
        inserts(
            "select o.| from orders o join customers c on true",
            Kind::Column
        ),
        ["\"Status\"", "customer_id", "id", "total", "\"user\""],
        "names that need quotes get them"
    );
    // The prefix match comes first; `customer_id` only has the letters in order.
    assert_eq!(
        inserts("select * from orders as o where o.to|", Kind::Column),
        ["total", "customer_id"]
    );
    assert_eq!(
        inserts(
            "select * from public.orders where orders.cus|",
            Kind::Column
        ),
        ["customer_id"]
    );
    assert_eq!(
        inserts(
            "select billing.invoices.am| from billing.invoices",
            Kind::Column
        ),
        ["amount"]
    );
    assert_eq!(
        inserts("select x from customers where na|", Kind::Column),
        ["name"]
    );
    assert_eq!(
        inserts("select count(na|) from customers", Kind::Column),
        ["name"]
    );
}

#[test]
fn ambiguous_columns_are_qualified() {
    let columns = inserts(
        "select | from orders o join customers c on true",
        Kind::Column,
    );
    assert!(
        columns.contains(&"o.id".into()) && columns.contains(&"c.id".into()),
        "{columns:?}"
    );
    assert!(columns.contains(&"total".into()) && columns.contains(&"email".into()));
    assert_eq!(
        inserts("select | from orders o, customers c", Kind::Alias),
        ["c", "o"]
    );
}

#[test]
fn only_the_current_statement_counts() {
    assert_eq!(
        inserts(
            "select * from orders;\nselect | from customers;\nselect * from billing.invoices",
            Kind::Column
        ),
        ["email", "id", "name"]
    );
}

#[test]
fn update_and_insert_targets() {
    assert!(inserts("update customers set |", Kind::Column).contains(&"email".into()));
    assert!(
        inserts("update customers set name = 'a', em|", Kind::Column).contains(&"email".into())
    );
    assert_eq!(
        inserts("insert into customers (id, na|", Kind::Column),
        ["name"]
    );
    assert!(inserts("delete from customers where |", Kind::Column).contains(&"email".into()));
}

#[test]
fn joins_follow_foreign_keys_in_both_directions() {
    assert_eq!(
        inserts("select * from orders o join |", Kind::Join),
        [
            "customers c ON c.id = o.customer_id",
            "billing.invoices i ON i.order_id = o.id",
            "order_items oi ON oi.order_id = o.id",
        ]
    );
    // A taken alias is not reused.
    assert!(
        inserts("select * from orders c join cus|", Kind::Join)
            .contains(&"customers c2 ON c2.id = c.customer_id".into())
    );
    assert_eq!(
        inserts("select * from orders o join customers c on |", Kind::Join),
        ["c.id = o.customer_id"]
    );
    assert_eq!(
        inserts(
            "select * from customers c join orders o on | join order_items i on true",
            Kind::Join
        ),
        ["o.customer_id = c.id"]
    );
}

#[test]
fn with_queries_schemas_and_functions() {
    assert_eq!(
        inserts(
            "with recent as (select 1), big (n) as (select 2) select * from |",
            Kind::With
        ),
        ["big", "recent"]
    );
    assert_eq!(inserts("select * from bil|", Kind::Schema), ["billing"]);
    assert_eq!(inserts("select cou|", Kind::Function), ["count("]);
}

#[test]
fn keywords_follow_the_typed_case() {
    assert_eq!(inserts("sel|", Kind::Keyword), ["select"]);
    assert_eq!(inserts("SEL|", Kind::Keyword), ["SELECT"]);
    assert!(inserts("select * from orders whe|", Kind::Keyword).contains(&"where".into()));
    assert!(inserts("select * from orders |", Kind::Table).is_empty());
}

#[test]
fn nothing_inside_strings_or_comments() {
    for sql in [
        "select 'from |'",
        "select * from t where a = 'x|",
        "-- from |",
        "/* from | */ select 1",
    ] {
        assert!(at(sql).items.is_empty(), "{sql}");
    }
    assert!(!at("select 'a' from |").items.is_empty());
}

#[test]
fn the_replaced_range_covers_what_was_typed() {
    assert_eq!(at("select * from ord|").replace, 14..17);
    assert_eq!(at("select \"Sta| from orders").replace, 7..11);
    assert_eq!(
        inserts("select \"Sta| from orders", Kind::Column),
        ["\"Status\""]
    );
    assert_eq!(at("select * from |").replace, 14..14);
}

#[test]
fn without_a_catalog_there_are_keywords() {
    let completion = complete("se", 2, Dialect::Oracle, None);
    assert!(
        completion
            .items
            .iter()
            .all(|item| item.kind == Kind::Keyword)
    );
}

#[test]
fn unfinished_input_never_panics() {
    let catalog = shop();
    let text =
        "with a as (select \"é' from (( x.. join on where $$ -- 世界\n select * from orders o.";
    for offset in 0..=text.len() + 1 {
        complete(text, offset, Dialect::Postgres, Some(&catalog));
    }
}

/// E4-06: 5,000 tables with 100,000 columns.
#[test]
fn large_catalogs_stay_fast() {
    let columns: Vec<String> = (0..20).map(|c| format!("column_{c}")).collect();
    let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
    let catalog = Catalog {
        search_path: vec!["public".into()],
        schemas: vec!["public".into()],
        relations: (0..5000)
            .map(|t| {
                table(
                    "public",
                    &format!("table_{t}"),
                    &columns,
                    &[("column_1", "table_0", "column_0")],
                )
            })
            .collect(),
        functions: Vec::new(),
        objects: Vec::new(),
    };
    for sql in [
        "select * from |",
        "select * from table_1|",
        "select | from table_4999 a join table_4998 b on true",
        "select * from table_0 z join |",
        "select * from table_4999 a join table_4998 b on |",
    ] {
        let offset = sql.find('|').unwrap();
        let text = sql.replacen('|', "", 1);
        let started = std::time::Instant::now();
        let completion = complete(&text, offset, Dialect::Postgres, Some(&catalog));
        let elapsed = started.elapsed();
        assert!(completion.items.len() <= 200);
        // The target is 30 ms in release builds; this allows for debug builds.
        assert!(elapsed.as_millis() < 1000, "{sql}: {elapsed:?}");
        println!("{elapsed:?}  {sql}");
    }
}

#[test]
fn a_new_quote_does_not_pair_with_a_later_name() {
    let columns = inserts("select \"St| from \"orders\"", Kind::Column);
    assert_eq!(columns[0], "\"Status\"");
}

mod mysql {
    use super::*;

    /// The same shop, as a MySQL database named `shop`.
    fn catalog() -> Catalog {
        let mut catalog = shop();
        catalog.search_path = vec!["shop".into()];
        catalog.schemas = vec!["Billing".into(), "shop".into()];
        catalog.relations.retain(|r| r.schema != "pg_catalog");
        for relation in &mut catalog.relations {
            relation.schema = if relation.schema == "billing" {
                "Billing".into()
            } else {
                "shop".into()
            };
            for key in &mut relation.foreign_keys {
                key.target_schema = "shop".into();
            }
        }
        catalog
            .relations
            .push(table("shop", "Order", &["Key", "user"], &[]));
        catalog.functions.clear();
        catalog
    }

    /// `|` marks the cursor.
    fn inserts(sql: &str, kind: Kind) -> Vec<String> {
        let offset = sql.find('|').unwrap();
        let text = sql.replacen('|', "", 1);
        complete(&text, offset, Dialect::MySql, Some(&catalog()))
            .items
            .into_iter()
            .filter(|item| item.kind == kind)
            .map(|item| item.insert)
            .collect()
    }

    #[test]
    fn names_are_quoted_with_backticks_only_when_needed() {
        let tables = inserts("select * from |", Kind::Table);
        // `Order` is reserved; capitals alone need no quotes; another
        // database's table says which one.
        for wanted in ["`Order`", "customers", "Billing.invoices"] {
            assert!(tables.iter().any(|t| t == wanted), "{wanted} in {tables:?}");
        }
        let columns = inserts("select | from orders", Kind::Column);
        for wanted in ["Status", "user", "customer_id"] {
            assert!(
                columns.iter().any(|c| c == wanted),
                "{wanted} in {columns:?}"
            );
        }
        // `Key` is reserved too, and its new quote must not pair with the next.
        let typed = inserts("select `K| from `Order`", Kind::Column);
        assert_eq!(typed, ["`Key`"]);
    }

    #[test]
    fn names_are_matched_ignoring_case() {
        for sql in [
            "select o.| from Orders o",
            "select O.| from orders o",
            "select o.| from `orders` as `O`",
            "select o.| from SHOP.ORDERS o",
        ] {
            let columns = inserts(sql, Kind::Column);
            assert!(columns.contains(&"total".to_owned()), "{sql}: {columns:?}");
        }
        let tables = inserts("select * from billing.|", Kind::Table);
        assert_eq!(tables, ["invoices"]);
    }

    #[test]
    fn joins_follow_foreign_keys() {
        let joins = inserts("select * from orders o join |", Kind::Join);
        assert!(
            joins.contains(&"customers c ON c.id = o.customer_id".to_owned()),
            "{joins:?}"
        );
    }

    #[test]
    fn mysql_strings_and_comments_offer_nothing() {
        for sql in [
            "select \"from orders where |",
            "select 'it' from orders where x = \"a|b\"",
            "select 1 # from |",
        ] {
            let offset = sql.find('|').unwrap();
            let text = sql.replacen('|', "", 1);
            let found = complete(&text, offset, Dialect::MySql, Some(&catalog()));
            assert!(found.items.is_empty(), "{sql}: {:?}", found.items.len());
        }
        // An unfinished backtick does not hide the tables after the cursor.
        assert!(inserts("select `to| from orders", Kind::Column).contains(&"total".to_owned()));
    }
}
