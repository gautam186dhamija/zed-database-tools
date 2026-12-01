# User guide

How to go from nothing installed to working with your database in Zed, and how to use each feature on the way.

> **Status:** Phase 1 is still being built. PostgreSQL, MySQL/MariaDB and Oracle work, with the gaps listed in
> [Not available yet](#not-available-yet). Installing the extension and running a statement with ▶ on PostgreSQL have
> been checked in Zed (Linux). **Many later features have not yet been tried inside Zed**; the
> [testing guide](testing-guide.md) is how they get checked.

## The journey

| Step | What you want to do | Section |
|---|---|---|
| 1 | Install it | [Install](#1-install) |
| 2 | Tell it about your database | [Connect](#2-connect-your-first-database) |
| 3 | Run SQL | [Run a statement](#3-run-your-first-statement) |
| 4 | Look through the results | [Results grid](#4-work-with-results) |
| 5 | See what is in the database | [Explorer](#5-explore-the-schema) |
| 6 | Write queries faster | [Completion and parameters](#6-write-queries) |
| 7 | Work out why a query fails or is slow | [Errors and plans](#7-understand-a-query) |
| 8 | Change data without accidents | [Read-only and writing](#8-change-data-safely) |
| 9 | Move data in or out | [Copy, export, COPY](#9-get-data-in-and-out) |
| 10 | Find something you ran before | [History](#10-find-what-you-ran) |
| 11 | Connect to a real server | [Passwords, TLS, SSH, teams](#11-connect-to-real-servers) |
| 12 | Use MySQL or Oracle | [Other databases](#12-mysql-mariadb-and-oracle) |
| 13 | Let an AI agent look at your data | [AI agents](#13-ai-agents) |

Also: [a typical day](#a-typical-day) · [when something goes wrong](#when-something-goes-wrong) ·
[quick reference](#quick-reference).

### How the pieces fit
You work in two places:
- **Your SQL file.** Completion appears as you type, and ▶ in the gutter runs a statement.
- **Zed's terminal panel.** Each run prints its result there. The **grid** (`zed-db ui`), which you can leave open,
  holds results, the schema explorer and history.

Behind both is one background process (the *daemon*) that holds your connections and transactions. It starts by
itself and exits after 10 idle minutes. It stays up while a transaction is open.

---

## 1. Install
To have an AI agent do this for you, give it [the agent installation guide](install-for-agents.md).

There is an **alpha** release,
[v0.2.0-alpha.2](https://github.com/gautam186dhamija/zed-database-tools/releases/tag/v0.2.0-alpha.2), with the
`zed-db` program ready built for Linux, macOS and Windows (these steps cover Linux and macOS). The extension does not
download an alpha by itself, and Zed compiles the extension on your computer.

1. Install the program: download and check it as in steps 1–4 of
   [the agent installation guide](install-for-agents.md). `~/.local/bin` must be on your `PATH`.
2. Get the source of the same version, for the extension:
   `git clone --branch v0.2.0-alpha.2 https://github.com/gautam186dhamija/zed-database-tools.git`.
   For it you need Rust 1.89 or later, installed through `rustup`, with the `wasm32-wasip2` target, and a C compiler.
3. Quit Zed completely and open it again, so it sees `rustup` and `zed-db`.
4. Command palette → **zed: install dev extension** → choose the **`extension/`** folder, not the repository root.
   The first build takes a few minutes.
5. Add the Database tasks to Zed's own task list, so that they work in **every** file, including ones the extension
   does not recognise (it only offers them for PostgreSQL, MySQL and Oracle files). In a terminal:
   ```bash
   zed-db setup tasks --dry-run    # shows what would be added, writes nothing
   zed-db setup tasks              # shows it again and asks before writing
   ```
   It adds the four **Database:** tasks to `~/.config/zed/tasks.json`. Everything already in that file, comments
   included, stays as it is, and a task with the same name is left alone. They appear under **task: spawn**, and
   you can bind keys to them as in the [quick reference](#quick-reference).

**To build the program yourself** instead of step 1, run this in the source folder:
`cargo install --path crates/cli --root ~/.local --locked --force`.

**After updating:** install the new program, run `zed-db daemon stop` (this rolls back open transactions), update the
source, and rebuild the dev extension so that new tasks appear.

### File names
The extension recognises these endings:

| Database | Files |
|---|---|
| PostgreSQL | `.pgsql`, `.psql` |
| MySQL, MariaDB | `.mysql` |
| Oracle | `.pls`, `.pks`, `.pkb`, `.plb`, `.pck`, `.trg`, `.prc`, `.fnc`, `.pkg`, `.spc`, `.bdy`, `.tps`, `.tpb`, `.vw`, `.sql` |

`.sql` is claimed by **Oracle** only, so the Database tasks appear for it as Oracle. For PostgreSQL or MySQL, pick the language
from the status bar.

**Adding more endings.** The list above is only what the extension recognises out of the box. Zed lets you add your own, with no
change to zed-db, in your settings (or a project's `.zed/settings.json`). The key is the language name, and globs work:
```jsonc
"file_types": {
  "Oracle SQL": ["ddl", "plsql", "**/db/oracle/**/*.sql"],
  "PostgreSQL": ["sql"],        // e.g. in a PostgreSQL project
  "MySQL": ["mysql8"]
}
```
A project setting beats the extension's own list, so a PostgreSQL project can take `.sql` back from Oracle. The language
name must be exactly `PostgreSQL`, `MySQL` or `Oracle SQL`. If you bind keys to run statements, add the new endings to the
`extension == …` list in your keymap too.

## 2. Connect your first database
A **data source** is a named connection. Open your settings (`zed: open settings file`) and add:

```jsonc
"lsp": {
  "database-tools": {
    "settings": {
      "default_source": "local",
      "data_sources": {
        "local": {
          "driver": "postgres",
          "host": "localhost",
          "port": 5432,
          "database": "app",
          "user": "app",
          "password": "keychain"
        }
      }
    }
  }
}
```

`"keychain"` asks once, then keeps the password in your system keyring. A password written into the file is rejected.
[Other choices](#passwords).

Check that it is picked up, from your project folder:
```console
$ zed-db sources
local  Postgres  postgres@127.0.0.1:55432/zdbtest  read-write  (project)
prod  Postgres  postgres@127.0.0.1:55432/zdbtest  read-only by default  (project)
```
(This sample comes from a project with two test sources.)

**No database to hand?** With Docker, `scripts/test-postgres.sh` starts a throwaway PostgreSQL (password `zdbtest`).
Then open the `playground/` folder in Zed, which already defines it.

### Choose a source for a file
Put this on the first line:
```sql
-- zed-db: source=local
```
Without it, the file uses `default_source`. Add `mode=ro` to make every run of the file read-only.

## 3. Run your first statement
1. Open a `.pgsql` file and write `SELECT * FROM orders;`.
2. Click **▶** in the gutter. The file is saved and that one statement runs.
3. Read the result in the terminal:

```
local · PostgreSQL 17.12 · read-write

SELECT * FROM guide_orders ORDER BY id

id │ status │ total
───┼────────┼───────
 1 │ new    │ 250.00
 2 │ paid   │  40.50
2 rows · 1 ms
```

The first line always tells you **which source** you used and **whether the run could write**. Check it.

> ⚠️ **On an ordinary source, ▶ can write.** Only sources you mark are
> [read-only by default](#8-change-data-safely). Mark anything you care about.

- **Run only part of a statement:** select it, then `task: spawn` → **Database: run statement**.
- **From the code-actions menu** (`editor: toggle code actions`, option-enter on macOS): with the cursor in a statement or with
  text selected, it offers **Database: run statement (read-only)** and **Database: explain statement** (not Oracle),
  which open the output in a file, and text edits: put `EXPLAIN` in front, wrap in `BEGIN … ROLLBACK`, and add `mode=ro`
  to the file. Save the file first. Running from here is always read-only, and the results grid cannot be opened from
  it: use the **Database** tasks (**task: spawn**) to write, or for the grid.
- **Cancel:** stop the task. The statement is cancelled on the server.
- **One at a time:** each run is a single statement.
- **No ▶ on some code?** Put the cursor in it, or select it, and use **Database: run statement**.
- **Long results:** the terminal shows up to `max_rows` rows (500 unless set). The grid keeps up to 100,000.

## 4. Work with results
Open the grid once and leave it open: `task: spawn` → **Database: open results grid** (or type `zed-db ui` in a
terminal). Each run that returns something adds a tab, or refreshes the tab for that file and source.

**Press `?` in the grid at any time to see the keys for the screen you are on.**

| I want to… | Keys |
|---|---|
| Move around | arrows or `hjkl`; `g` / `G` first and last row; `Home` / `End` first and last column; `PageUp` / `PageDown` |
| Switch result, keep one, close one | `tab` · `p` pins it so a new run does not replace it · `x` |
| Sort by a column, search the rows | `s` (again to change direction) · `/` |
| Read a long value or a whole row | `v` or `Enter` for the value (JSON is indented) · `t` for the row as a list |
| Add up some numbers | Select with `shift` + arrows (or `J` `K` `H` `L`); count, sum, average, min and max appear below |
| Select everything | `ctrl-a` (`Esc` clears) |
| Tidy the columns | `-` hides one, `=` shows all · `<` narrower, `>` wider |
| Switch screens | `b` explorer · `R` history |
| Leave | `q` or `ctrl-c` |

Sorting and searching work on the rows already fetched. They do not query the database again. Results are kept in
memory only and are gone once the daemon exits.

## 5. Explore the schema
Press **`b`** in the grid. You see the data sources for the folder the grid started in.

1. Move to a source and press **`r`** to load its schema. Type the password if asked.
2. Open it with the right arrow or `space`: schema → tables → one table → columns, keys, indexes.
3. Press **`Enter`** on a table or view to see its first 500 rows. This is always read-only.

| I want to… | Keys |
|---|---|
| Find a table or column by name | `/` and type; `Esc` clears. Only loaded schemas are searched |
| See an index, constraint or trigger definition | `Enter` on it |
| Copy a qualified name | `y` |
| Copy a ready-made statement for a table | `S` select · `I` insert · `U` update, with `:name` [parameters](#parameters) |
| Show system schemas | `.` |
| Pick up changes made by other tools | `r` again |

To group sources into folders, give them `"group": "Name"`.

## 6. Write queries

### Completion
Type, or press `ctrl-space`. You get tables, columns (after `alias.` too), schemas, functions and keywords. After
`JOIN`, joins that follow your foreign keys are offered with their `ON` condition filled in.

The editor **never connects to your database** itself. The schema is loaded after your first successful run, and
again after statements that change it. To load it without running anything:
```console
$ zed-db schema --source local
local: loaded 237 tables and views
```
(The count here comes from a test database and includes PostgreSQL's system views.)

**Only keywords showing?** Run that command. The reason is also in **dev: open language server logs → Database
Tools**. Columns of `WITH` queries and subqueries are not offered yet.

### Parameters
Write `:name` or `${name}` to be asked for a value each time:
```
$ (▶ on SELECT * FROM guide_orders WHERE status = :status)

Values are put in as typed: write text with quotes, as in 'Ann'. Empty cancels.
status = 'paid'
```
- **Type text with its quotes** (`'paid'`). Numbers need none. An expression such as `now() - interval '1 day'` works.
- A value cannot hold `;`, a comment or an unfinished quote.
- The filled-in statement is printed above the result, and the safety checks apply to it.
- From a shell: `--param "status='paid'"`. If your SQL really means `:name`, use `--no-params`.

The grid and AI agents send statements as written, with no questions.

## 7. Understand a query

### Errors
The server's error is shown with a marker under the spot, when the server gives one:
```
ERROR [42703] column "nope" does not exist
line 1 | SELECT nope FROM guide_orders
                ^
```
Errors are shown after a run. They are not underlined in the editor yet.

### Query plans (PostgreSQL, MySQL)
Select the statement, then `task: spawn` → **Database: explain statement**.
```
local · PostgreSQL 17.12 · read-only (--read-only)

EXPLAIN SELECT * FROM guide_orders ORDER BY id

Index Scan using guide_orders_pkey on guide_orders  (cost=0.15..63.45 rows=1020 width=52)
22 ms
```
The statement **is not run**, and the plan is made read-only, so on PostgreSQL you can explain a `DELETE` safely.
MySQL refuses to plan `UPDATE` and `DELETE` this way. To measure real timings, write `EXPLAIN ANALYZE …` yourself and
run it with ▶: that **does run** the statement.

## 8. Change data safely

### Mark what matters
```jsonc
"production": { /* … */ "color": "prod" }       // read-only unless you ask to write
"reporting":  { /* … */ "read_only": true }     // can never write
```

| Setting on the source | ▶ | **Run statement (allow writing)** |
|---|---|---|
| nothing | writes | writes |
| `"color": "prod"` or `"default_mode": "ro"` | read-only | writes, after you type the source name |
| `"read_only": true` | read-only | refused |

A file can only make things **stricter**: `mode=ro` in its first line works, but nothing in a file can allow writing.
Runs without a terminal, such as scripts, are read-only.

What a refusal looks like:
```
Error: blocked in a read-only session: INSERT is not allowed
```

### Write to a protected source
Put the cursor on the statement → `task: spawn` → **Database: run statement (allow writing)**:
```
Writing to "prod" (postgres@127.0.0.1:55432/zdbtest) is off by default.
Type the data source name to allow it: prod
```

### Whole-table changes
`UPDATE` or `DELETE` without `WHERE`, and `TRUNCATE`, ask on **every** source:
```
DELETE FROM guide_orders

On "local": this DELETE has no WHERE, so it removes every row.
Type the data source name to run it: no
Error: not confirmed; nothing was run
```
This catches slips only. It does not cover `DROP`, a condition such as `WHERE 1 = 1`, or what a procedure does.

### Transactions
Run `BEGIN;`, then your changes, then `COMMIT;` or `ROLLBACK;`, each with ▶ **from the same file**. Each file has its
own session, and the output reminds you while a transaction is open.

(Oracle starts a transaction differently: see [Oracle](oracle.md#running-statements).)

On a protected source, run **every** step with the write task. While that transaction is open, ▶ on the same file is
refused, because a read-only session could not see your uncommitted changes.

To see what is open, or to abandon it all:
```bash
zed-db daemon status    # sessions and open transactions
zed-db daemon stop      # rolls open transactions back
```

> **For a real guarantee, connect with a database user that has only the rights you want used.** zed-db's read-only
> mode is checked by zed-db and by the server, but has limits, which are
> [larger on Oracle](oracle.md#read-only-mode). Details: [ADR-003](adr/003-read-only-enforcement.md).

## 9. Get data in and out

| I want to… | Do this |
|---|---|
| Copy one cell exactly | Grid: `y` |
| Copy a selection as TSV, CSV, JSON, SQL `INSERT`, Markdown or HTML | Grid: `Y`, then `t` `c` `j` `i` `m` `h`. A selection of several cells copied with plain `y` is TSV |
| Save the result to a file | Grid: `ctrl-e`, choose the format, type a file name. It never replaces an existing file |
| Export a large table (PostgreSQL) | Run `COPY orders TO STDOUT WITH (FORMAT csv, HEADER);` |
| Import a file (PostgreSQL) | Run `COPY orders FROM STDIN WITH (FORMAT csv, HEADER);` with writing allowed |

Copying relies on your terminal letting programs set the clipboard. **This has not been checked in Zed's terminal.**
If pasting gives nothing, use `ctrl-e`.

For `COPY`, you are asked for a file **on your machine**:
```
Save the data to file (empty cancels): /home/me/orders.csv
…
Wrote 42 bytes to /home/me/orders.csv
```
Replacing a file asks first. An import loads everything or nothing. A path written **in the SQL** means a file on the
database server instead, as always in PostgreSQL. psql's `\copy` does not work.
More: [COPY](postgresql.md#copy-to-and-from-files).

## 10. Find what you ran
In the grid press **`R`**. `Enter` shows a whole statement, `y` copies it, `/` searches, `b` goes back.
Or in a terminal:
```console
$ zed-db history --limit 3
-- now  local rw · 0 rows · 1 ms
COPY guide_orders TO STDOUT WITH (FORMAT csv, HEADER)

-- now  local rw · failed 42703 · 0 ms
SELECT nope FROM guide_orders

-- now  prod rw · 2 rows · 28 ms
INSERT INTO guide_orders (status, total) VALUES ('new', 250), ('paid', 40.5)
```
Narrow it with `--search "orders update"` and `--source local`.

- Runs that failed in the database are listed. Statements that were refused, plans, and tables opened in the explorer
  are not.
- The history is a **plain, unencrypted** file readable by your user. Rows and parameter values are not stored.
  Statements with words such as `password` or `token` are listed without their text, but **a secret written as an
  ordinary value is stored.**
- To turn it off, put `"history": false` in your own settings. AI agents' statements are still recorded.

More: [History](postgresql.md#history).

## 11. Connect to real servers

### Passwords
| `"password"` | What happens |
|---|---|
| `"keychain"` (recommended) | Asked until it works once, then kept in your system keyring |
| `{ "env": "APP_DB_PASSWORD" }` | Read from that variable, which Zed's tasks must be able to see |
| `"prompt"` | Asked for each new session. A session belongs to one file, source and mode, so the first read-only or explain run of a file asks again |
| left out | Asked only if the server wants one |

```bash
zed-db password set --source local       # save or change it
zed-db password forget --source local    # remove it
```

### Encryption
`"tls"`: `disable`, `prefer`, `require` or `verify-full`. If unset, it is `prefer` for your own machine and
`verify-full` for any other. `prefer` and `require` do **not** check the server's certificate. For a private
certificate authority, set `"ca_file"` to its absolute path. MySQL 5.7 and Oracle behave differently: see their guides.

### SSH tunnels
```jsonc
"prod": {
  "driver": "postgres", "host": "db.internal", "user": "app", "color": "prod",
  "ssh": { "host": "bastion.example.com", "user": "me" }
}
```
`host` is the database **as the SSH host sees it**. Your system's `ssh` is used, so `~/.ssh/config` works. Connect
once with plain `ssh` first to accept the host key, and use a key that needs no typing (or load it with `ssh-add`).
SSH password login is not supported.

### Sharing sources with a team
A project's `.zed/settings.json` can define sources. Because that file arrives with the repository, you must approve
each one before it is used:
```
This project defines the data source local:
  connects to: postgres@127.0.0.1:55432/zdbtest
  sends:       a password you type, if the server asks
  defined in:  /path/to/project/.zed/settings.json
Only continue if you trust this project. Allow it? [y/N]
```
Read **connects to** and **sends** before typing `y`. Any change asks again. A project cannot redefine a source that
your own settings define. For the explorer or completion, approve by running `zed-db schema --source NAME` in a
terminal.

All source settings: [Quick reference](#data-source-settings).

## 12. MySQL, MariaDB and Oracle
The journey is the same. Set `driver` and use the matching [file ending](#file-names).

| Feature | PostgreSQL | MySQL / MariaDB | Oracle |
|---|:--:|:--:|:--:|
| Run, results, grid | ✅ | ✅ | ✅ |
| Completion, explorer | ✅ | ✅ | ✅ |
| Parameters, history | ✅ | ✅ | ✅ |
| Read-only mode | ✅ | ✅ | ⚠️ weaker |
| Query plans | ✅ | ✅ queries only | — |
| `COPY` to and from files | ✅ | — | — |
| AI agent tools | ✅ | ✅ | ✅ no plans |

This table shows what is built, not how well each has been tested. Parameters, history and the agent tools have had
less testing on MySQL and Oracle.

```jsonc
"shop": { "driver": "mysql",  "host": "127.0.0.1", "user": "app", "database": "shop", "password": "keychain" },
"erp":  { "driver": "oracle", "host": "db.internal", "database": "ORCLPDB1", "user": "app", "password": "keychain" }
```
- **MySQL:** procedure bodies and `DELIMITER` are not supported yet. Read [Using MySQL](mysql.md).
- **Oracle:** install Oracle Instant Client first. `database` is the service name. A remote server without TLS needs
  `"tls": "disable"`, which means **no encryption**. PL/SQL blocks end with a line holding only `/`. Read
  [Using Oracle](oracle.md), **especially its read-only section**.

## 13. AI agents
An agent can list the sources you open to it, study their structure and run **read-only** queries.

1. Open a source:
   ```jsonc
   "reporting": { /* … */ "password": "keychain", "agent": { "enabled": true, "max_rows": 100, "timeout_s": 30 } }
   ```
2. Save its password: `zed-db password set --source reporting`. An agent cannot be asked for one.
3. Register the server. In Zed's settings:
   ```jsonc
   "context_servers": { "database-tools": { "command": "zed-db", "args": ["mcp"] } }
   ```
   or for Claude Code: `claude mcp add database-tools -- zed-db mcp`
4. Ask something such as *"Which tables hold orders, and how do I join them to customers?"*

> ⚠️ **Whatever the agent reads goes to its language model**, including the names and comments of every table the
> account can see. Nothing is masked. An agent that can also run shell commands is **not** limited by these rules.
> Give it a database user with only the rights it should have.

This has been tested only with a test client, not yet with Zed's agent or Claude Code. Tools and limits:
[Agents](agents.md).

---

## A typical day
1. Open the project. Start the grid once: **Database: open results grid**.
2. Press `b`, `r` to refresh the schema if others have changed it.
3. In a `.pgsql` file headed `-- zed-db: source=local`, write queries with completion and run them with ▶.
4. Sort, search and inspect the results in the grid. Pin (`p`) one you want to compare against.
5. Slow query? **Database: explain statement**.
6. Checking production? Use a second file headed `-- zed-db: source=production mode=ro`.
7. A fix on production: **run statement (allow writing)** for `BEGIN;`, then the change. Check the row count, then
   `COMMIT;` or `ROLLBACK;`, still with the write task.
8. Need yesterday's query? Press `R`, then `/`.

## When something goes wrong

| What you see | What to do |
|---|---|
| No ▶, or no completion | Check the language in the status bar ([file endings](#file-names)). See **zed: open log** |
| `` `zed-db` was not found and could not be downloaded `` | [Install](#1-install) it on your `PATH`, or set `lsp.database-tools.binary.path` |
| A task named here is missing | Rebuild the dev extension |
| Odd behaviour after updating | `zed-db daemon stop` |
| `no data source chosen` / `no data source named …` | Check the file's first line and `default_source`; run `zed-db sources` from the project folder |
| `this file is … but the data source … is …` | The file's language and the source's driver differ |
| `comes from this project's settings and is not approved yet` | Run a statement, or `zed-db schema --source NAME`, in a terminal and approve it |
| `blocked in a read-only session` | Intended. See [writing to a protected source](#write-to-a-protected-source) |
| Password rejected | Check it; with `keychain`, run `zed-db password forget --source NAME` |
| Completion shows only keywords | `zed-db schema --source NAME`; see **dev: open language server logs** |
| Copy does nothing | Export with `ctrl-e` instead |

**To investigate:** `zed-db self-check` shows where the program, daemon log and Oracle client are. The log holds no
SQL.

**Leftovers you can ignore:** the editor's code actions include **Database probe: open a generated file**, project
symbol search lists `database_tools_probe`, and line 1 may show `● database daemon …`. The first two are temporary
development checks.

---

## Quick reference

### Zed tasks (`task: spawn`)
| Task | Use |
|---|---|
| **Database: run statement** | Same as ▶; also runs a selection |
| **Database: run statement (allow writing)** | Writes where read-only is the default |
| **Database: explain statement** | Shows the plan (PostgreSQL, MySQL) |
| **Database: open results grid** | Results, explorer, history |

**Optional shortcuts.** Zed's command palette cannot list extension tasks, so bind keys to them. Paste this into your keymap
(`zed: open keymap file`), and change the keys to taste. The bindings work in any file, but the tasks themselves exist
only for files Zed treats as PostgreSQL, MySQL or Oracle SQL. *Not yet checked in Zed.*
```json
[
  { "context": "Editor && (extension == pgsql || extension == mysql || extension == pls)",
    "bindings": { "ctrl-enter": "editor::SpawnNearestTask" } },
  { "bindings": {
      "ctrl-alt-d r": ["task::Spawn", { "task_name": "Database: run statement" }],
      "ctrl-alt-d w": ["task::Spawn", { "task_name": "Database: run statement (allow writing)" }],
      "ctrl-alt-d e": ["task::Spawn", { "task_name": "Database: explain statement" }],
      "ctrl-alt-d g": ["task::Spawn", { "task_name": "Database: open results grid" }]
  } }
]
```

### Terminal commands
| Command | Use |
|---|---|
| `zed-db sources` | List the data sources for this folder |
| `zed-db schema --source NAME` | Load or reload the schema |
| `zed-db ui` | Open the grid |
| `zed-db history [--search WORDS] [--source NAME] [--limit N]` | What ran |
| `zed-db password set\|forget --source NAME` | Manage a saved password |
| `zed-db daemon status\|stop` | Sessions; stop and roll back |
| `zed-db setup tasks [--dry-run]` | Add the Database tasks to Zed's tasks.json, for every file type |
| `zed-db self-check` | Where things are |
| `zed-db mcp [--project PATH]` | Server for AI agents (the agent starts it) |
| `zed-db run --file F --language L --row N` | What ▶ does. Options: `--source`, `--read-only`, `--read-write`, `--explain`, `--param`, `--no-params`, `--copy-file` |

`--language` is `PostgreSQL`, `MySQL` or `"Oracle SQL"`.

### First line of a file
`-- zed-db: source=NAME mode=ro` — both parts are optional. It must come before the first statement. A misspelt
setting is an error, so a typo cannot silently drop `mode=ro`.

### Settings
Under `lsp.database-tools.settings`:

| Key | Meaning |
|---|---|
| `data_sources` | Your named connections |
| `default_source` | Used when a file names none |
| `max_rows` | Rows printed in the terminal (default 500) |
| `history` | `false` turns history off (your own settings only) |

#### Data source settings
| Key | Meaning |
|---|---|
| `driver` | `postgres`, `mysql` (or `mariadb`), `oracle` |
| `host`, `port` | Where. Defaults: `localhost`; 5432, 3306 or 1521 |
| `database`, `user` | `user` is required. For Oracle, `database` is the service name |
| `password` | See [Passwords](#passwords) |
| `tls`, `ca_file` | See [Encryption](#encryption) |
| `read_only`, `default_mode`, `color` | See [Read-only](#8-change-data-safely) |
| `connect_timeout_secs` | Default 10 |
| `ssh` | `host`, `user`, `port`, `key_file` |
| `oracle` | `sid`, `tns`, `tns_admin`, `role`: see [Oracle](oracle.md#a-data-source) |
| `agent` | `enabled`, `max_rows`, `timeout_s`: see [Agents](agents.md) |
| `group` | Folder in the explorer |

Unknown keys are errors.

## Not available yet
- Editing data in the grid, and importing files into MySQL or Oracle
- Errors underlined in the editor, hover, go to definition, formatting
- A form for adding data sources
- A graphical tree or grid inside Zed: its extension system does not allow one ([why](adr/001-tui-for-results-and-explorer.md))
- For agents: data masking, writing with your approval, an audit log
- A downloadable release and a listing in Zed's extension gallery

The full list and its order are in [TASKS.md](../TASKS.md).
