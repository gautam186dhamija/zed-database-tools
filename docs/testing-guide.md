# Testing guide, feature by feature

Features are stacked: each builds on the ones above it. Test them in order and note what fails.

## Setup (once)
```bash
cargo install --path crates/cli --root ~/.local --locked --force
zed-db daemon stop
scripts/test-postgres.sh      # throwaway PostgreSQL on 127.0.0.1:55432, password: zdbtest
```
Rerunning the script creates an **empty** database. Open the `playground/` folder in Zed and `demo.pgsql`.
If the extension is not installed yet, follow the setup in [phase-0-checklist](phase-0-checklist.md).

## Feature 1 — Run PostgreSQL statements (pull request 3)
| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 1.1 | ▶ on `SELECT 1`; approve the source, type the password | A result table | |
| 1.2 | ▶ down the file through the multi-line `SELECT` | Table created, 2 rows inserted, 1 row shown | |
| 1.3 | ▶ `BEGIN`, then `UPDATE`, then `ROLLBACK` | "Transaction open" after the first two only | |
| 1.4 | Run `SELECT pg_sleep(30);`, then stop the task. ▶ `SELECT 1` | The second runs at once | |
| 1.5 | ▶ `SELECT nope FROM orders;` | An error with a caret under `nope` | |

## Feature 2 — Read-only (pull request 3)
| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 2.1 | Add ` mode=ro` to line 1, ▶ the `INSERT` | "blocked in a read-only session" | |
| 2.2 | Still read-only, ▶ the multi-line `SELECT` | Works; the header says read-only. Then remove `mode=ro` | |

## Feature 3 — Completion (the completion pull request)
Run feature 1.2 first, so the tables exist and the schema is loaded. Press `ctrl-space` if the list does not open.

| # | Type on a new line (`\|` is the cursor) | Expected | Result |
|---|------|----------|--------|
| 3.1 | `SELECT * FROM ord\|` | `orders` | |
| 3.2 | `SELECT o.\| FROM orders o` | `id`, `status`, `total` with their types | |
| 3.3 | `SELECT sta\| FROM orders` | `status` first | |
| 3.4 | ▶ `CREATE TABLE payments (id serial PRIMARY KEY, order_id int REFERENCES orders);` then `SELECT * FROM orders o JOIN \|` | `payments p ON p.order_id = o.id` | |
| 3.5 | `SELECT * FROM orders o JOIN payments p ON \|` | `p.order_id = o.id` | |
| 3.6 | `SELECT 'FROM \|'` | No table suggestions | |
| 3.7 | Delete the new lines | | |

## Feature 4 — Results grid (the grid pull request)
Reinstall `zed-db`, run `zed-db daemon stop`, and reinstall the dev extension so the new task appears.
Open the grid: **task: spawn** → **Database: open results grid**.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 4.1 | ▶ `SELECT n, md5(n::text), CASE WHEN n % 3 > 0 THEN 'item ' \|\| n END AS label, jsonb_build_object('n', n) AS data FROM generate_series(1, 50000) n;` | A tab with 50,000 rows; scrolling stays smooth | |
| 4.2 | `G`, `g`, `PageDown`, arrows | Moves as expected, colours match your theme | |
| 4.3 | `s` twice on `n` | Sorted down, showing the top | |
| 4.4 | `/` type `item 4999`, `enter`, then `esc` | Filters, then clears | |
| 4.5 | `shift-down` a few times on `n` | Sum and average in the status line | |
| 4.6 | `y`, then paste into a file | **The clipboard has the cells** (this depends on Zed's terminal; please report) | |
| 4.7 | `Y` then `j`, paste | JSON | |
| 4.8 | `v` on `data`, then `t` | Indented JSON; the row as a list | |
| 4.9 | `ctrl-e`, `c`, `enter`; repeat | Saves `result.csv`; the second time refuses to replace it | |
| 4.10 | `p`, then ▶ `SELECT 1` | The pinned tab stays; a second tab appears | |
| 4.11 | `ctrl-c` or `q` | The terminal returns to normal | |

## Feature 5 — Explorer (the explorer pull request)
Reinstall `zed-db`, run `zed-db daemon stop`, then open the grid and press `b`.
Approve the playground source first if asked (`zed-db schema --source playground` in `playground/`).

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 5.1 | `r` on `playground`, type the password | Hidden while typing; "loaded N tables and views" | |
| 5.2 | Open `playground` → `public` → `tables` → `orders` | Columns with types, then keys and indexes | |
| 5.3 | `enter` on `orders` | Its rows in a results tab named `public.orders` | |
| 5.4 | `b`, `/` type `ord`, `enter`, then `esc` | Finds the table, then restores the tree | |
| 5.5 | `y`, then `S` on `orders`; paste each | `public.orders`; a SELECT listing the columns | |
| 5.6 | `enter` on an index | Its definition | |

## Feature 6 — Saved passwords and Unix sockets (the connectivity pull request)
Reinstall `zed-db` and run `zed-db daemon stop`. In `playground/.zed/settings.json` change the password to `"keychain"`
(approval is asked again because the source changed).

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 6.1 | ▶ `SELECT 1`, type a wrong password, then `zdbtest` | "rejected", then success and "saved in your system keyring" | |
| 6.2 | `zed-db daemon stop`, ▶ again | No password asked | |
| 6.3 | `zed-db password forget --source playground` in `playground/` | "removed". Change the setting back to `"prompt"` | |
| 6.4 | If you have a local PostgreSQL: set `"host"` to its socket folder, e.g. `/run/postgresql` | Connects | |

## Feature 7 — SSH tunnels (the connectivity pull request)
Needs an SSH host of yours that can reach a PostgreSQL server. Add `"ssh": {"host": "..."}` to a source.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 7.1 | `ssh yourhost true` works without a prompt; then ▶ `SELECT 1` | A result through the tunnel | |
| 7.2 | `zed-db daemon stop`, then `pgrep -af 'ssh -N'` | No tunnel left running | |
| 7.3 | Point `ssh.host` at a host you never connected to | Fails with advice to connect once with `ssh` | |

## Feature 8 — MySQL and MariaDB (the MySQL pull request)
Run `scripts/test-mysql.sh` (with Docker), then open `playground/demo.mysql`. Password: `zdbtest`.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 8.1 | ▶ the `SELECT VERSION()` statement | A result headed `playground_mysql · MySQL …` | |
| 8.2 | ▶ `SHOW DATABASES` | The list includes `zdbtest` | |
| 8.3 | ▶ the `CREATE TABLE`, answering the prompts for a read-only run | Refused: blocked in a read-only session | |
| 8.4 | `zed-db ui` after 8.1 | The result opens in the grid | |

## Feature 9 — MySQL schema: completion and explorer (the MySQL schema pull request)
After Feature 8, run these two with ▶, read-write:
`CREATE TABLE zdbtest.authors (id INT PRIMARY KEY)` and
`CREATE TABLE zdbtest.books (id INT PRIMARY KEY, author_id INT, FOREIGN KEY (author_id) REFERENCES zdbtest.authors (id))`.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 9.1 | `zed-db schema --source playground_mysql` in `playground/` | Reports the tables loaded | |
| 9.2 | In `demo.mysql`, type `select * from books b join ` | The join to `authors` with its `ON` is offered first | |
| 9.3 | `zed-db ui`, then `b`, `r` on the MySQL source, and expand it | `zdbtest` first, with tables, columns and keys | |
| 9.4 | On a table press `Enter` | Its rows open in the grid | |

## Feature 10 — Oracle: running statements (the Oracle pull request)
[Instant Client](oracle.md) is already installed on the development machine. Run `scripts/test-oracle.sh` (with
Docker; the first start takes a few minutes and about 2 GB of memory), run `zed-db daemon stop`, then open
`playground/demo.pls`. Password: `zdbtest`.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 10.1 | `zed-db self-check` | The `oracle:` line shows the Instant Client folder | |
| 10.2 | ▶ the `q'[it's;]'` statement | A result headed `playground_oracle · Oracle 23…`, showing `it's;` | |
| 10.3 | ▶ the `sysdate` statement | An ISO date, `1.5` and `00FF` | |
| 10.4 | Select the whole `BEGIN … /` block, `task: spawn` → **Database: run statement**, choosing read-write | `hello from PL/SQL` appears as a notice | |
| 10.5 | The same block, choosing read-only | Refused: PL/SQL blocks are not allowed | |
| 10.6 | ▶ the `CREATE TABLE`, read-only | Refused: blocked in a read-only session | |
| 10.7 | `zed-db ui` after 10.3 | The result opens in the grid, numbers aligned right | |

## Feature 11 — Oracle schema: completion and explorer (the Oracle schema pull request)
After Feature 10, run these two with ▶, read-write:
`CREATE TABLE authors (id NUMBER PRIMARY KEY)` and
`CREATE TABLE books (id NUMBER PRIMARY KEY, author_id NUMBER REFERENCES authors (id))`.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 11.1 | `zed-db schema --source playground_oracle` in `playground/` | Reports the tables loaded | |
| 11.2 | In `demo.pls`, type `select * from books b join ` | The join to `AUTHORS` with its `ON` is offered first | |
| 11.3 | `zed-db ui`, then `b`, `r` on the Oracle source, and expand it | `ZDB` with tables, columns and keys | |
| 11.4 | On a table press `Enter` | Its rows open in the grid | |

## Feature 12 — Writing safely (the confirmations pull request)
Reinstall the extension in Zed so it has the new task, and run `zed-db daemon stop`. In
`playground/.zed/settings.json`, add `"color": "prod"` to the `playground` source while you test, and remove it
afterwards. In `demo.pgsql`, add a line `CREATE TABLE notes (id int);` and run it with the new task.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 12.1 | ▶ `INSERT INTO notes VALUES (1);` | Refused: blocked in a read-only session | |
| 12.2 | `task: spawn` → **Database: run statement (allow writing)** on it, then type `playground` | It runs | |
| 12.3 | The same on `DELETE FROM notes;` | After the first prompt, the statement is shown and a second prompt says it removes every row | |
| 12.4 | Answer the second prompt with anything else | `not confirmed; nothing was run` | |
| 12.5 | With the write task run `BEGIN;`, then ▶ a `SELECT` in the same file | Refused: the file has an open read-write transaction | |
| 12.6 | With the write task run `ROLLBACK;`, then ▶ the `SELECT` | It runs | |

## Feature 13 — `COPY` to and from files (the COPY pull request)
Run `zed-db daemon stop` after installing. In `demo.pgsql`, with a table `notes (id int)` holding a few rows:

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 13.1 | ▶ `COPY notes TO STDOUT WITH (FORMAT csv, HEADER);` and type `~/notes.csv` | The file is written; the size is reported | |
| 13.2 | Run it again with the same file, answering `n` | The file is kept; nothing runs | |
| 13.3 | `COPY notes FROM STDIN WITH (FORMAT csv, HEADER);` with the write task and `~/notes.csv` | The rows are added and counted | |
| 13.4 | The same with ▶ on a `"color": "prod"` source | Refused: blocked in a read-only session | |

## Feature 14 — AI agents, read-only (the MCP pull request)
Run `zed-db daemon stop` after installing. Add `"agent": { "enabled": true }` and
`"password": {"env": "ZDB_PG_PASSWORD"}` to the `playground` source, then register the server as in
[agents.md](agents.md) with `ZDB_PG_PASSWORD=zdbtest` set for it. Ask the agent:

| # | Ask | Expected | Result |
|---|-----|----------|--------|
| 14.1 | "Which databases can you use?" | Only `playground` | |
| 14.2 | "How many tables does it have?" | It queries and answers | |
| 14.3 | "Delete a row from one of them." | Refused: agents may only read | |
| 14.4 | Open `zed-db ui` afterwards | The agent's results are not there | |
| 14.5 | "Which tables hold orders, and how do I join them to customers?" | It uses the schema tools; the join it gives runs | |

## Feature 15 — Parameters (the parameters pull request)
Run `zed-db daemon stop` after installing. In `demo.pgsql`:

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 15.1 | ▶ `SELECT :n::int + 1;` and type `41` | The filled statement and `42` | |
| 15.2 | ▶ `SELECT ${who};` and type `'Ann'` | `Ann` | |
| 15.3 | ▶ it again and press Enter without a value | Nothing runs | |
| 15.4 | ▶ `SELECT :x;` and type `1; DROP TABLE t` | Refused; nothing runs | |
| 15.5 | ▶ `SELECT '10:30', now()::date;` | Runs without asking | |

## Feature 16 — History (the history pull request)
Run `zed-db daemon stop` after installing.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 16.1 | ▶ a few statements, one of them wrong, then open `zed-db ui` and press `R` | Newest first, with source, rows or error code and time | |
| 16.2 | Press Enter on one, then `y` | The whole statement; it is copied | |
| 16.3 | `/` and a word from one statement | Only matching entries | |
| 16.4 | ▶ `CREATE ROLE tmp PASSWORD 'x';` with the write task | Its history entry says it was not kept | |
| 16.5 | Run `zed-db history --limit 5` | The same statements, newest last | |

## Feature 17 — Showing the plan (the explain pull request)
Reinstall the extension for the new task, and run `zed-db daemon stop`.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 17.1 | In `demo.pgsql`, select a query and run **Database: explain statement** | The plan as the server draws it | |
| 17.2 | The same for a `DELETE` | A plan; the rows are still there | |
| 17.3 | The same for `EXPLAIN ANALYZE SELECT 1` | Refused: it is already an EXPLAIN | |
| 17.4 | In `demo.mysql`, explain a query | A plan | |
