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
