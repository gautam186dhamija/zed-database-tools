# Using PostgreSQL

What works today: running one statement at a time from a `.pgsql` file with ▶, in Zed's task terminal.
Table and column [completion](#5-completion), a [results grid](#6-results-grid) and an [explorer](#7-explorer) work too. [SSH tunnels](#ssh-tunnels) work too.

## 1. Define a data source
In your Zed settings (`zed: open settings file`):

```jsonc
"lsp": {
  "database-tools": {
    "settings": {
      "default_source": "local",
      "max_rows": 500,
      "data_sources": {
        "local": {
          "driver": "postgres",
          "host": "localhost",           // or the directory of a Unix socket
          "port": 5432,
          "database": "app",
          "user": "app",
          "password": "prompt"           // or { "env": "APP_DB_PASSWORD" }, or leave out
        },
        "production": {
          "driver": "postgres",
          "host": "db.example.com",
          "database": "app",
          "user": "reporting",
          "password": { "env": "PROD_DB_PASSWORD" },
          "color": "prod"                 // read-only unless you ask otherwise
        }
      }
    }
  }
}
```

| Key | Meaning |
|-----|---------|
| `password` | `"keychain"`, `"prompt"` or `{"env": "NAME"}` ([passwords](#passwords)). A password written in the file is rejected. With neither, you are asked only if the server wants one. An environment variable must be visible to Zed's tasks |
| `tls` | `disable`, `prefer`, `require` or `verify-full`. Default: `prefer` for this machine, `verify-full` for any other. As in libpq, `prefer` and `require` do **not** check the certificate |
| `ca_file` | Absolute path of an extra certificate authority for `verify-full` |
| `read_only` | `true`: nothing can lift it |
| `default_mode` | `"ro"` or `"rw"`. `"color": "prod"` implies `"ro"` |
| `connect_timeout_secs` | Default 10 |

Unknown keys are errors, so a misspelt `read_only` cannot be silently ignored. `zed-db sources` lists what is defined.

### Project settings
A project's `.zed/settings.json` may define data sources too. Because it arrives with the repository,
the first run shows where such a source connects and what it would send, and asks you to approve it.
Any change to the definition asks again. A project cannot redefine a source from your own settings.

## 2. Pick the source for a file
```sql
-- zed-db: source=local mode=ro
```
`--source` on the command line wins over this header, which wins over `default_source`.

## 3. Run
Click ▶. A password you type is asked for once per session; a mistyped one can be tried again once.

### SSH tunnels
To reach a database through a bastion host, add `ssh`. `host` and `port` are then **as the SSH host sees them**.
```jsonc
"prod": {
  "driver": "postgres", "host": "db.internal", "user": "app",
  "ssh": { "host": "bastion.example.com", "user": "me" }   // also "port" and "key_file"
}
```
zed-db runs your system's `ssh`, so a `Host` from `~/.ssh/config`, your agent and jump hosts work.
It cannot answer questions: connect once with `ssh` first to accept the host's key, and use a key that needs no
passphrase or is loaded with `ssh-add`. The agent is the one visible to Zed's tasks. SSH password login is not
supported ([why](adr/004-ssh-through-system-client.md)).

### Passwords
With `"password": "keychain"`, you are asked until the password works once. It is then kept in your system
keyring (macOS Keychain, Windows Credential Manager, or the Secret Service such as GNOME Keyring on Linux)
and used without asking. Manage it with:
```bash
zed-db password set --source local
zed-db password forget --source local
```
A saved password belongs to one user, host, port and database. A different server never receives it, even
under the same source name. Reading `~/.pgpass` is not supported yet.

- Each file has its own session, so `BEGIN`, ▶ more statements, then `COMMIT` works. Other files do not see the uncommitted changes.
- The daemon stays running while a transaction is open. `zed-db daemon status` lists sessions. `zed-db daemon stop` rolls open transactions back.
- Stopping the task cancels the running statement.
- Run one statement at a time: the server rejects several in one run.
- The terminal shows up to `max_rows` rows, with long values shortened. The daemon keeps up to 100,000 rows and values up to 1 MB.

### `COPY` to and from files
Write `COPY … TO STDOUT` or `COPY … FROM STDIN`; psql's `\copy` is not SQL and does not work. When you run it, you
are asked for the file **on your machine**. A path in the SQL is never used for this, so a file you received cannot
choose which of your files is read or replaced. From a shell, pass `--copy-file PATH`.

```sql
COPY orders TO STDOUT WITH (FORMAT csv, HEADER);
COPY orders FROM STDIN WITH (FORMAT csv, HEADER);
```
- An export is written beside the target and renamed into place only when complete, so a failure or a stopped task
  leaves an existing file as it was. The new file is readable only by you. Replacing a file asks first.
- An import loads everything or nothing. Importing is writing, so it is blocked in a read-only run.
- `~/` works at the prompt. Relative paths start from the task's folder, normally the project root.
- `COPY` with a **path or `PROGRAM`** in it works on the **database server**, as always in PostgreSQL. It is refused
  in read-only runs.

### Parameters
Write `:name` or `${name}` and you are asked for each value when you run the statement:
```sql
SELECT * FROM orders WHERE customer_id = :customer AND status = ${status};
```
The value is **put into the SQL as you type it**, so text needs its quotes (`'open'`), and you can give an expression
such as `now() - interval '1 day'`. A value may not hold a comment, an unfinished quote or `;`. The read-only rules
and confirmations apply to the statement **after** filling in, which is printed above the result.

From a shell: `--param customer=7 --param "status='open'"`. If your SQL uses `:name` for something else, run
`zed-db run --no-params`. Left alone: `::` casts, `:=`, anything in quotes or comments, `a[lo:hi]` slices, Oracle's
`:new`, `:old` and `:parent`, and `?` and `$1`. This works the same on MySQL and Oracle. Values are not remembered.

### Showing the plan
Select the statement and run the task **Database: explain statement** (or `zed-db run --explain`). You see how the
server would run it; **the statement is not run**, and the run is always read-only, so it also works for a `DELETE`
on a production source. This runs plain `EXPLAIN`. For measured timings, write `EXPLAIN ANALYZE …` yourself, which
**does run** the statement. On [MySQL](mysql.md#showing-the-plan) only queries can be explained this way. Not yet for
Oracle. There is no plan view in the grid, only the server's own text.

### History
Statements you run are remembered, on every database. Press **R** in `zed-db ui` to browse them (Enter shows one,
`y` copies it, `/` searches), or use a terminal:
```bash
zed-db history                      # the last 20
zed-db history --search "orders update" --source local --limit 100
```
- The file is `history.jsonl`, beside the daemon log that `zed-db self-check` shows. It is readable only by you and **not
  encrypted**. It holds up to about 4 MB; the oldest go first. Delete it to clear the history.
- Statements are kept **as written**: not the values typed for [parameters](#parameters), and no rows.
- A statement containing words such as `password`, `identified`, `secret` or `token` is listed without its text.
  This is a word list: **a secret written as an ordinary value is stored.**
- Turn it off with `"history": false` in **your** settings (`lsp.database-tools.settings`). A project cannot.
- Statements from [AI agents](agents.md) are listed with the agent's name, and are recorded even when yours are not.
  Only those that reached the database appear; refused ones do not. Opening a table in the explorer is not recorded.

## 4. Read-only
A run is read-only when any of these applies: `read_only: true`, `--read-only`, `mode=ro` in the header,
the source's default, or no terminal (scripts and agents).

### Writing where read-only is the default
▶ always uses the source's default. To write to such a source, put the cursor on the statement, or select it, then
use `task: spawn` → **Database: run statement (allow writing)**, and type the source name when asked. From a shell:
```bash
zed-db run --file query.pgsql --row 3 --language PostgreSQL --read-write
```
Nothing in a file can allow writing: a header can only make a run read-only. A `read_only: true` source stays
read-only.

**Transactions** keep their own read-write session, so run every statement of one with that task, `BEGIN` to
`COMMIT`; each asks again. While it is open, a read-only run of the same file (▶) is **refused** rather than shown a
different session that cannot see your changes.

### Changing every row
A read-write run of `UPDATE` or `DELETE` without a `WHERE` of its own, or of `TRUNCATE`, shows the statement and asks
you to type the source name, on every source. Without a terminal it does not run. This is a guard against slips, not
a safeguard: it cannot see what a procedure or block does, does not judge a `WHERE` such as `1 = 1`, and does not
cover `DROP`.

How it is enforced, and what it does not cover: [ADR-003](adr/003-read-only-enforcement.md).
For a guarantee, connect with a database user that has only the rights you want used.

## 5. Completion
Completion offers tables, columns, aliases, schemas, functions, joins along foreign keys and `ON` conditions.

**Where the schema comes from.** The editor never connects to your database. The daemon loads the schema
after your first successful ▶ for a source, reloads it after statements that change it
(once any transaction ends), and keeps a copy on disk. To load or reload it without running anything:

```bash
zed-db schema --source local
```
Run that after changes made by other tools. If completion shows only keywords, the reason is in
**dev: open language server logs → Database Tools**.

**Limits.** Columns of `WITH` queries and subqueries are not offered. Table names inside a subquery are
also visible outside it. Schema completion also works for [MySQL](mysql.md).

The cached copy holds names, types and comments (no rows), in a file only your user can read, under `catalog/` next to the daemon log.

## 6. Results grid
In a SQL file, open the command palette → **task: spawn** → **Database: open results grid** (or run `zed-db ui`
in any terminal panel). Leave it open: each ▶ with a result adds or refreshes a tab for that file.

| Key | Action |
|-----|--------|
| arrows or `hjkl` | Move (`g`/`G` first and last row, `Home`/`End` first and last column) |
| `shift` + move | Select; the status line shows count, sum, average, minimum and maximum |
| `tab` · `p` · `x` | Next result · pin it · close it |
| `s` · `/` | Sort by the column · search rows |
| `-` `=` · `<` `>` | Hide a column, show all · narrower, wider |
| `v` or `enter` · `t` | View the whole value · view the row as a record |
| `y` · `Y` | Copy · copy as TSV, CSV, JSON, SQL INSERT, Markdown or HTML |
| `ctrl-e` | Export the rows and columns shown to a new file |
| `?` · `q` | Help · quit |

Copying asks the terminal to set the clipboard. Exported file names are relative to the folder the grid
started in. Sorting and search work on the rows kept by the daemon (up to 100,000); they do not query the
database again. Results live in memory only and disappear when the daemon exits (after 10 idle minutes;
an open grid keeps it running).

## 7. Explorer
Press `b` in the grid to switch between results and the explorer. It lists the data sources that apply to the
folder the grid started in. Give a source `"group": "Name"` to file it in a folder.

| Key | Action |
|-----|--------|
| arrows or `hjkl` · `space` | Move, open and close · toggle |
| `r` | Load or reload the source's schema (asks for a password if needed) |
| `enter` | On a table or view: show its first 500 rows, **read-only**. On an index, constraint or trigger: show its definition |
| `/` · `esc` | Search loaded names · clear |
| `.` | Show or hide system schemas |
| `y` | Copy the qualified name |
| `S` `I` `U` | Copy a `SELECT`, `INSERT` or `UPDATE` for the table, with `:name` placeholders |

A source defined by a project must first be approved: run `zed-db schema --source NAME` in a terminal.
A typed password is kept in the grid's memory until it closes. The daemon also keeps it while its session is open.
