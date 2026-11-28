use zed_db_proto::Dialect;

const COMMON: &[&str] = &[
    "ALTER", "AND", "AS", "ASC", "BETWEEN", "BY", "CASE", "COMMIT", "CREATE", "CROSS", "DELETE",
    "DESC", "DISTINCT", "DROP", "ELSE", "END", "EXISTS", "FROM", "FULL", "GROUP", "HAVING", "IN",
    "INDEX", "INNER", "INSERT", "INTO", "IS", "JOIN", "LEFT", "LIKE", "NOT", "NULL", "ON", "OR",
    "ORDER", "OUTER", "RIGHT", "ROLLBACK", "SELECT", "SET", "TABLE", "THEN", "TRUNCATE", "UNION",
    "UPDATE", "VALUES", "VIEW", "WHEN", "WHERE", "WITH",
];
const POSTGRES: &[&str] = &["ILIKE", "LIMIT", "OFFSET", "RETURNING"];
const MYSQL: &[&str] = &["DESCRIBE", "LIMIT", "OFFSET", "REPLACE", "SHOW"];
const ORACLE: &[&str] = &["CONNECT", "FETCH", "MERGE", "MINUS", "OFFSET", "ROWNUM"];

pub fn keywords(dialect: Dialect) -> impl Iterator<Item = &'static str> {
    let extra = match dialect {
        Dialect::Postgres => POSTGRES,
        Dialect::MySql => MYSQL,
        Dialect::Oracle => ORACLE,
    };
    COMMON.iter().chain(extra).copied()
}
