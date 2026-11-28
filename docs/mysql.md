# Using MySQL and MariaDB

Statements run from `.mysql` files as they do from [PostgreSQL](postgresql.md) ones: the same ▶, results,
results grid, completion, schema explorer, passwords and SSH tunnels.

Tested with MySQL 8.4 and 5.7 and with MariaDB 11.

## A data source
```jsonc
"shop": { "driver": "mysql", "host": "127.0.0.1", "user": "app", "database": "shop", "password": "keychain" }
```
`"driver": "mariadb"` means the same. The port defaults to 3306. A `host` starting with `/` is the **socket file**
(unlike PostgreSQL, where it is the socket's folder).

## Schema, completion and explorer
They work as for PostgreSQL. A schema is a MySQL database; the source's `database` is listed first and its tables
complete without the database name. MySQL's own databases (`mysql`, `information_schema`, `performance_schema`,
`sys`) are **not** listed. The explorer also shows procedures and events, and MariaDB's sequences. Names are matched
ignoring case, and quoted with backticks only where needed. `USE` does not change what completion treats as the
current database.

## Differences from PostgreSQL
- Run one statement at a time. Statements containing `;` that MySQL cannot prepare, such as procedure bodies,
  are **not supported yet**; nor is `DELIMITER`.
- zed-db removes the `sql_mode` options that change how quotes and backslashes read (`ANSI_QUOTES`,
  `NO_BACKSLASH_ESCAPES` and modes including them), so `"text"` is always a string.
- Binary values show as `0x…`. A procedure that returns several results shows only the first.
- Warnings appear as notices. Large results are read fully, then cut.

## Encryption
`tls` works as for PostgreSQL. **MySQL 5.7** offers no key exchange that zed-db's TLS library accepts: `require` and
`verify-full` fail, and `prefer` connects **unencrypted**, saying so above each result. Use an `ssh` tunnel with
`"tls": "disable"` where the network is not trusted. MySQL 5.7 has had no updates since 2023.

Writing to a source that is read-only by default, and the confirmation for changing every row, work
[as for PostgreSQL](postgresql.md#writing-where-read-only-is-the-default).

## Read-only mode
Two layers, as in [ADR-003](adr/003-read-only-enforcement.md):
1. **The guard** refuses anything it does not recognise as reading, including `/*! … */` text the server would run,
   `INTO OUTFILE`, locking reads, `CALL`, and functions such as `LOAD_FILE`, `GET_LOCK` and `BENCHMARK`.
2. **The server**: the session is made read-only again before each statement, and each runs in
   `START TRANSACTION READ ONLY`, then rolls back. A function that writes is refused by the server.

Not covered by the server: temporary tables stay writable, and some effects are not database writes. A procedure
could leave the transaction, so only the guard's refusal of `CALL` stops one. For a hard guarantee, use an account
that has only `SELECT`.

## Parameters
`:name` and `${name}` ask for a value when you run a statement, as
[on PostgreSQL](postgresql.md#parameters).

## Showing the plan
As [on PostgreSQL](postgresql.md#showing-the-plan), with these differences. MySQL 8.0.18 or later draws a tree; older
servers and MariaDB answer with a table. **MySQL refuses to plan an `UPDATE` or `DELETE` in a read-only
transaction** (error 1792), and zed-db does not open a writable one for it. Run `EXPLAIN UPDATE …` yourself with the
write task if you need that.
