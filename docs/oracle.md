# Using Oracle

Statements run from `.pls` files (also `.pks`, `.pkb`, `.plb`, `.pck`, `.trg`, `.prc`, `.fnc`, `.pkg`, `.spc`, `.bdy`, `.tps`, `.tpb`, `.vw` and `.sql`) with the same ▶, results, results grid,
completion and schema explorer as [PostgreSQL](postgresql.md). Passwords and SSH tunnels work the same way.

Tested with Oracle Database 23ai Free and Instant Client 23.26 on Linux. **Not yet tested:** older servers such as
19c, macOS, Windows, wallets and TCPS.

## Install Oracle Instant Client
zed-db uses Oracle's own client library, which you install yourself.

1. Download **Basic** or **Basic Light** from
   <https://www.oracle.com/database/technologies/instant-client.html>.
2. Unpack it into `~/.local/opt/oracle/`. On Linux it may also need the `libaio` package.
3. Run `zed-db daemon stop`, then `zed-db self-check`: the `oracle:` line shows the folder found.

To keep it elsewhere, set `ZED_DB_ORACLE_CLIENT` to its folder in the environment that starts Zed. zed-db searches
that variable, then `$ORACLE_HOME/lib`, `~/.local/opt/oracle/instantclient*` and `/opt/oracle/instantclient*`.
On Linux it sets `LD_LIBRARY_PATH` for its background process only; you do not need to.

## A data source
```jsonc
"erp": { "driver": "oracle", "host": "db.internal", "database": "ORCLPDB1", "user": "app", "password": "keychain" }
```
`database` is the **service name** and the port defaults to 1521. Other ways to connect go under `oracle`:

| Setting | Meaning |
|---|---|
| `"sid": "ORCL"` | Connect by SID instead of service name |
| `"tns": "erp_high"` | An alias from `tnsnames.ora`; `host`, `port` and `database` are then ignored. Not with `ssh` |
| `"tns_admin": "/path"` | The folder with `tnsnames.ora`, `sqlnet.ora` or a wallet. **Your own settings only** |
| `"role": "sysdba"` | Connect as `sysdba` or `sysoper` |

Without `tns_admin`, the client uses the `TNS_ADMIN` variable or its own default. The client reads **one** such
folder until the daemon restarts, so give all Oracle sources the same one.

### Encryption
`"require"` and `"verify-full"` use TCPS. `"disable"` and `"prefer"` do **not** encrypt: Oracle cannot try TCPS and
fall back, and with `"prefer"` each result says `(unencrypted)`. Unset means `prefer` for this machine and
`verify-full` for any other, as for other databases. So for a **remote server without TCPS**, which is common, you
must set `"tls": "disable"`; where the network is not trusted, add an `ssh` tunnel. With `ssh` and no TCPS, set
`disable` too. Certificates come from a wallet; `ca_file` is refused. With `tns`, the alias decides encryption.

## Running statements
- Statements end with `;`. PL/SQL blocks, procedures, functions, packages, triggers and types keep their `;` and end
  at a line holding only `/`, as in SQL*Plus. PL/SQL may get no ▶ button: put the cursor in it, or select it, then
  use `task: spawn` → **Database: run statement**.
- Outside a transaction, each statement **commits** if it succeeds. To start a transaction, run
  `SET TRANSACTION READ WRITE` or a `SAVEPOINT`; it lasts until `COMMIT` or `ROLLBACK`. Changing the schema
  commits it, as always in Oracle.
- `DBMS_OUTPUT` lines appear as notices. Code created with errors says so; `SELECT * FROM user_errors` lists them.
- Dates show as `YYYY-MM-DD HH:MM:SS`. Binary values show as hexadecimal, and values with no text form as their type.
- Large results are read fully, then cut.
- SQL*Plus commands such as `SHOW` and `DESCRIBE` are not SQL and do not work.

## Schema, completion and explorer
The schemas read are those Oracle does not maintain itself, plus your current schema (unless it is `SYS` or
`SYSTEM`), and only what your user can see. The explorer shows tables, views, materialized views, columns, keys,
checks, indexes, triggers, functions, procedures, packages with their member names, sequences, types and synonyms.
Completion writes names as Oracle stores them, usually upper case, and quotes them only where needed. The first load
after the database starts can take ten seconds or more; the test database then takes under three.

**Not there yet:** the `DBA_` views; source text and definitions of views and code; arguments of packaged
procedures; completing package members, or columns through a synonym; Oracle's own objects, such as `DUAL`.

Writing to a source that is read-only by default, and the confirmation for changing every row, work
[as for PostgreSQL](postgresql.md#writing-where-read-only-is-the-default). PL/SQL blocks are not examined.

## Read-only mode
**Oracle protects less than PostgreSQL or MySQL.** See [ADR-005](adr/005-oracle-read-only.md).

1. **The guard** allows queries, `COMMIT`, `ROLLBACK`, `SET TRANSACTION` (not read-write) and a few harmless
   `ALTER SESSION` settings. It refuses PL/SQL, `NEXTVAL`, `FOR UPDATE`, database links, most `DBMS_` and `UTL_`
   calls, and types that reach the network or server files, such as `HTTPURITYPE` and `BFILENAME`.
2. **The server, version 23 and later:** before each statement the session is made read-only and a read-only
   transaction begins. This refuses writes, schema changes, locks and autonomous transactions.
3. **The server, before 23:** only the read-only transaction. A function using an **autonomous transaction can
   still write**. The result header says `read-only relies on the guard`.

A function written to defeat this can still write, on any version: it can switch the session setting off inside its
own autonomous transaction. The guard cannot see what a function in your database does.

**For a hard guarantee,** use an account that has only `SELECT` (or `READ`) rights, with no `EXECUTE` on code that
writes: a function normally runs with its **owner's** rights, not the caller's.

## Parameters
`:name` and `${name}` ask for a value when you run a statement, as
[on PostgreSQL](postgresql.md#parameters).
