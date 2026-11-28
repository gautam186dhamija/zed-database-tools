# TASKS — Zed DB extension

Format: `ID · title · estimate (ideal days) · depends on` with acceptance criteria (AC).
Catalog IDs (A01, C03 …) refer to [docs/01-feature-catalog.md](docs/01-feature-catalog.md).
Status: `[ ]` todo · `[~]` in progress · `[x]` done

---

## Phase 0 — Spike & skeleton (≈2 weeks)

- [~] **P0-01 · Verify extension capabilities V1–V10** · 4d · —
  AC: each item in plan §2 has a recorded yes/no, a screenshot or log, and the Zed version tested. ADR-001 is written. Fallbacks have been chosen.
  **Status:** Checked in Zed 1.25.2 source: [ADR-002](docs/adr/002-extension-capabilities.md) (ADR-001 covers the TUI). **Pending:** remaining checks in [the checklist](docs/phase-0-checklist.md). Confirmed in Zed: V1, V2; V6 in part.
- [x] **P0-02 · Repo + workspace scaffolding** · 1d · —
  AC: Cargo workspace with all crates from LLD §1. `cargo build`, clippy and fmt pass in CI. Licence chosen (Apache-2.0/MIT).
  **Status:** Workspace builds; fmt, clippy and tests pass on Linux. Licensed Apache-2.0. CI passes on Linux, macOS and Windows.
- [~] **P0-03 · WASM extension skeleton** · 1d · P0-02
  AC: `extension.toml`, three languages with highlighting via `tree-sitter-sql`. Loads in Zed via *Install Dev Extension*.
  **Status:** Installs as a dev extension in Zed 1.25.2 on Linux, grammar included; ▶ buttons appear. **Pending:** confirm highlighting for all three languages (checks 1 and 10).
- [~] **P0-04 · Binary download & launch** · 2d · P0-03
  AC: `language_server_command` resolves override → PATH → cached → GitHub release. Install status is shown in Zed. Works on macOS, Linux and Windows.
  **Status:** Resolution order and download code written. Release asset names and layout match `release_asset`. **Blocked:** the download itself needs a public repository and a non-pre-release. Install status in Zed is unchecked. `zed-db` tests pass in CI on macOS and Windows; the extension has not run in Zed there.
- [x] **P0-05 · Release pipeline** · 2d · P0-02
  AC: tagging builds `zed-db` for 5 targets (cross/cargo-zigbuild for Linux, native runners for macOS/Windows), uploads tar.gz/zip plus a SHA256 manifest.
  **Status:** Workflow written. Verified with pre-release `v0.1.0-rc.2`: 5 targets, `SHA256SUMS`, archive contents and CPU types checked; the downloaded Linux x86_64 build was run. Linux targets use native runners instead of cargo-zigbuild.
- [x] **P0-06 · Hello-world LSP + daemon** · 2d · P0-04
  AC: `zed-db lsp` autostarts the daemon. The completion list contains `SELECT`. The daemon answers `Hello` with protocol check and token auth.
  **Status:** Verified on Linux by `crates/cli/tests/e2e.rs`.
- [x] **P0-07 · Runnable ▶ → task → daemon round trip** · 1d · P0-06, P0-01(V2)
  AC: clicking ▶ on a statement runs `zed-db run` and the daemon logs the exact statement text.
  **Status:** Verified in Zed 1.25.2 on Linux: ▶ ran `zed-db run` and the daemon logged `SELECT 1`. Multi-line and unsaved statements are still on the checklist (checks 5 and 7).

### Found during Phase 0 (do early in Phase 1)
- [ ] **P1-00a · Decide how `zed-db` gets onto `PATH` for ▶ tasks** (ADR-002 finding 3)
- [ ] **P1-00b · Ask Zed registry maintainers whether this extension is acceptable** (ADR-002 finding 4)

## Priority backlog — not built yet (as of 2026-11-28)
What is missing after the first PostgreSQL slice, highest priority first. This section only sets the **order**.
Each task's scope and status stay in its epic below. Work top to bottom, and within a row from left to right.
Estimates are the full task sizes, so partly done tasks (`[~]`) need less.

| Priority | Delivers | Tasks, in order | Estimate | Why here |
|----------|----------|-----------------|----------|----------|
| **1** | Table and column completion (PostgreSQL) | E3-01 → E3-04 → E4-01 → E4-02 → E4-03 → E4-05 → E4-07 → E4-06 → E5-01 → E5-02 → E5-03 | 33 d | Central to the DataGrip experience. The schema cache is also needed by the explorer and agents |
| **2** | Large results and the interactive results grid | E4-04 → E6-01 → E2-02 (portals) → E6-03 → E7-01 → E7-02 | 17 d + rest of E2-02 | Large results are currently read in full. The grid needs paged results first |
| **3** | Database explorer | E7-11 | 4 d | Needs the schema cache (priority 1) and the TUI shell (priority 2) |
| **4** | Everyday connections: SSH tunnels, system keyring, Unix sockets | E2-05 → E1-05 (keyring) → E2-10 | 5.5 d | **Move to the top if your databases are only reachable over SSH** |
| **5** | MySQL and MariaDB | E2-01 → E2-03 → E3-02 | 10 d | Settles the shared driver interface on a second database. Needs its own read-only rules (E10-01, E10-02) |
| **6** | Oracle | E2-04 → E3-03 | 10 d | Needs Oracle Instant Client ([setup](docs/oracle.md)) |
| **7** | Writing to production from ▶, and `COPY` | E6-02 → E6-12 → E2-09 | 5 d | Both have a workaround: `zed-db run --read-write`, or another client for `COPY` |

All of these remain in Phase 1, including MySQL and Oracle. Phase 1 tasks not listed here (such as agent-native and hardening) are not ranked by this table.

## Phase 1 — PostgreSQL, MySQL, Oracle

### Epic E1 · Daemon core (M1)
- [~] **E1-01 · `proto` types & envelope codec** · 2d · P0-02 — AC: round-trip property tests for all messages. Version-skew test.
  **Status:** Messages for sessions and execution (protocol 2). **Missing:** property tests; events/subscriptions.
- [~] **E1-02 · Daemon lifecycle** (lock, socket perms, token, detach, idle exit, upgrade) · 3d · E1-01 — AC: two concurrent autostarts produce one daemon. Socket is 0600. Exits after idle. Upgrade path is tested.
  **Status:** Stays alive while a transaction is open. A newer client can stop an older daemon (checked by hand, no automated test).
- [~] **E1-03 · `client_core`** (connect/autostart/backoff, request/subscribe API) · 2d · E1-02
  **Status:** Connect and autostart. **Missing:** subscribe API.
- [~] **E1-04 · Settings loader** (LSP-provided + JSONC fallback reading Zed settings files, user/project merge) · 2d · E1-03 — AC: project source overrides user source with the same id, with a warning. `${env:X}` substitution (A28).
  **Status:** Reads user and project settings files. A project **cannot** override a user source (changed for safety) and its sources need approval. **Missing:** settings supplied by the LSP.
- [~] **E1-05 · Secrets** (keyring, env, session cache, prompt flow) · 2d · E1-03 — AC: A05, A06. Secrets never appear in logs (test greps logs).
  **Status:** Environment variables, prompts with one retry, session cache and the system keyring (tried on GNOME Keyring; macOS and Windows not tried). **Missing:** `.pgpass`.
- [~] **E1-06 · Session actors + registry + cancel path** · 3d · E1-01
  **Status:** One session per file, source and mode, with cancel when the client leaves. No separate actor tasks.
- [~] **E1-07 · Log redaction + structured logs** · 1d · E1-02 — AC: H05.
  **Status:** The daemon log holds no SQL, values or server error messages. **Missing:** structured format.

### Epic E2 · Drivers (M1)
- [~] **E2-01 · Driver trait + Value/Column mapping framework** · 2d · E1-06
  **Status:** One session type over the drivers, with shared row limits. An enum rather than a trait. **Missing:** typed values: every value is the server's text.
- [~] **E2-02 · PostgreSQL driver** (connect, TLS modes, notices, cancel, portals, tx state, read-only, startup) · 5d · E2-01 — AC: A01, A07, A16, A19–A23 on PG 12/16/17. Cancelling `pg_sleep(60)` returns within 1 s.
  **Status:** Tested on PG 14 and 17: TLS modes, notices, cancel, transaction state, read-only ([ADR-003](docs/adr/003-read-only-enforcement.md)). **Missing:** portals (large results are read fully, then cut), startup SQL, PG 12/16 runs. Unix sockets untested.
- [~] **E2-03 · MySQL/MariaDB driver** (TLS, socket, warnings, KILL QUERY, unbuffered stream + spill, read-only) · 5d · E2-01 — AC: A15 + same as above on MySQL 5.7/8.4 and MariaDB 11.
  **Status:** TLS, socket (through a relay), warnings, KILL QUERY and read-only, tested on MySQL 5.7, 8.4 and MariaDB 11 ([guide](docs/mysql.md)). **Missing:** streaming to disk (large results are read fully, then cut), TLS to MySQL 5.7, bodies containing `;`.
- [~] **E2-04 · Oracle driver** (ODPI-C runtime load, EZConnect/SID/Service/TNS/Wallet, roles, DBMS_OUTPUT, break, NLS) · 6d · E2-01 — AC: A12–A14, A17 on 19c and 23ai Free. Missing Instant Client gives a clear `DriverUnavailable` message with a setup link.
  **Status:** Runs statements: service name, SID, TNS alias, SYSDBA, forwarded port, `DBMS_OUTPUT`, cancel, ISO dates, missing-client message with setup link; tested on 23ai Free only ([guide](docs/oracle.md), [ADR-005](docs/adr/005-oracle-read-only.md)). **Missing:** wallets and TCPS (settings pass through, untested), `SYSOPER` untested, SSH tunnel not tried end to end, 19c, macOS and Windows.
- [~] **E2-05 · SSH tunnel manager** · 3d · E1-06 — AC: A08 (key, agent, password). Unknown host key prompts. A mismatch fails.
  **Status:** Through the system `ssh` ([ADR-004](docs/adr/004-ssh-through-system-client.md)): keys and agent, tested against a real SSH server, including unknown and changed host keys, TLS and cancel. **Missing:** SSH password login; an unknown key gives instructions instead of a prompt.
- [ ] **E2-06 · Type mapping golden tests** (all common types × 3 dialects) · 2d · E2-02..04 — AC: E22.
- [~] **E2-07 · Test connection & `zed-db source test/list`** · 1d · E2-02..04 — AC: A03.
  **Status:** `zed-db sources` lists sources. **Missing:** connection test command.
- [~] **E2-08 · CI matrix with testcontainers** (Oracle job uses Instant Client image) · 2d · E2-02..04
  **Status:** CI jobs for PostgreSQL 14 and 17, MySQL 5.7 and 8.4, MariaDB 11 and Oracle 23ai Free, using Docker and scripts rather than testcontainers.
- [x] **E2-09 · `COPY` support** (`COPY … TO STDOUT` / `FROM STDIN` with local files) · 2d · E2-02, E6-01 — AC: export and import round-trip. Cancellable. `COPY FROM` is blocked in read-only sessions.
  **Status:** `COPY … TO STDOUT` and `FROM STDIN` with a local file asked for at run time or given with `--copy-file`. Tested on PostgreSQL: round trip, failed export and import, cancelling an export, read-only blocking. **Missing:** cancelling an import is not tested; no progress is shown.
- [x] **E2-10 · PostgreSQL over Unix sockets: tests and fixes** · 0.5d · E2-02 — AC: connect, query and cancel through a socket, covered in CI on Linux.
  **Status:** Tested through a socket relay to the test server, whose own socket is inside its container.

### Epic E3 · Schema service (M1)
- [~] **E3-01 · PG introspection** (all B02–B04 kinds, incremental via xmin) · 4d · E2-02
  **Status:** Schemas, tables, views, columns, primary and foreign keys, comments and functions on PG 14/17. Also indexes, constraints, triggers, sequences, types, procedures and extensions. **Missing:** users and privileges, partitions, incremental reload (every load is full).
- [~] **E3-02 · MySQL introspection** (B02, B03, B06, batching per schema) · 3d · E2-03
  **Status:** Tables, views, columns, keys, indexes, foreign keys, checks, triggers, functions, procedures, events and MariaDB sequences, tested on MySQL 5.7, 8.4 and MariaDB 11; completion and explorer use them. **Missing:** loading one database at a time (all load at once), the server's own databases, view and routine source text.
- [~] **E3-03 · Oracle introspection** (B02, B03, B05 packages/synonyms; ALL_/DBA_; lazy ALL_ARGUMENTS) · 4d · E2-04
  **Status:** Tables, views, materialized views, columns, comments, keys, checks, indexes, triggers, functions, procedures, packages (member names), synonyms, sequences and types, from the `ALL_` views, tested on 23ai Free. Completion, the explorer and the editor use them. **Missing:** `DBA_` views, arguments of packaged routines, source text and definitions, Oracle's own schemas, loading incrementally, a measurement on a large schema, 19c.
- [~] **E3-04 · Catalog cache on disk + rev/delta API + `CatalogUpdated` events** · 2d · E3-01 — AC: B10, B11. Cold start loads 5k tables in < 300 ms.
  **Status:** Cached in memory and on disk, with a revision number; loads after the first run and again after schema changes; `zed-db schema` loads on demand. **Missing:** deltas, `CatalogUpdated` events, the 5k-table cold-start measurement.
- [ ] **E3-05 · DDL generation & DDL files** · 3d · E3-01..03 — AC: F01, G01 (view). Files regenerate on change.
- [ ] **E3-06 · Perf benchmark: 5k tables / 100k columns** · 1d · E3-01..03 — AC: < 10 s PG/MY, < 30 s OR.

### Epic E4 · `sql_assist` (M2)
- [~] **E4-01 · Dialect descriptors** (keywords, reserved, functions, quoting, case fold) ×3 · 3d · E1-01
  **Status:** Reserved words and quoting for PostgreSQL, MySQL and Oracle; short keyword lists for all three. **Missing:** full descriptors and functions.
- [~] **E4-02 · Error-tolerant lexer + fuzzing** · 3d · E4-01
  **Status:** A lexer with positions that accepts unfinished input, tested at every cursor position of a broken sample. **Missing:** fuzzing.
- [~] **E4-03 · Statement splitter** (PG `$$`, MySQL `DELIMITER`, Oracle `/` and SQL*Plus) + incremental · 4d · E4-02 — AC: C04. Corpus of ≥ 150 tricky cases passes.
  **Status:** Splits statements with quotes, comments, PG `$$`, Oracle `q'…'`, and Oracle PL/SQL units ended by `/`. **Missing:** MySQL `DELIMITER`, incremental splitting, the 150-case corpus.
- [~] **E4-04 · Classifier + param extraction** · 2d · E4-03 — AC: C10 groundwork, C19 groundwork.
  **Status:** Statement classes for read-only and transaction handling for PostgreSQL, MySQL and Oracle. **Missing:** parameter extraction.
- [~] **E4-05 · Skeleton parser & completion context** · 5d · E4-03
  **Status:** Token-based reading of the half-typed statement (PostgreSQL). **Missing:** a skeleton parser: subquery scoping, columns of `WITH` queries and subqueries.
- [~] **E4-06 · Completion engine + ranking + FK joins** · 4d · E4-05, E3-04 — AC: D02–D05. p95 < 30 ms on the 100k-column catalog.
  **Status:** Tables, columns, aliases, schemas, functions, foreign-key joins and `ON` conditions for all three databases. Release build under 20 ms with 5k tables / 100k columns (PostgreSQL catalog; single runs, not a p95). **Missing:** ranking by usage, completing package members or through synonyms.
- [~] **E4-07 · Resolver (aliases, CTEs, search_path/current schema)** · 3d · E4-05 — AC: D07 groundwork.
  **Status:** Table aliases and `search_path`; `WITH` names are offered. **Missing:** columns of `WITH` queries and subqueries.
- [ ] **E4-08 · Basic formatter** · 3d · E4-02 — AC: D13. Idempotent. Never changes token text.

### Epic E5 · LSP (M2)
- [~] **E5-01 · LSP skeleton, doc store, DocumentMirror sync to daemon** · 2d · P0-06, E1-03
  **Status:** Language server starts the daemon and offers keyword completion (Phase 0). **Missing:** document sync to the daemon.
- [~] **E5-02 · Attachment: header comment, globs, "Attach data source…" / "Switch schema…" code actions** · 2d · E5-01 — AC: C02, D18.
  **Status:** The header comment and default source choose the catalog. **Missing:** glob rules, "Attach data source…" and "Switch schema…" actions.
- [~] **E5-03 · Completion provider** · 1d · E4-06, E5-02
  **Status:** PostgreSQL completion in the editor, tested against a real database through the language server. **Missing:** MySQL and Oracle; a check inside Zed.
- [ ] **E5-04 · Hover** · 1d · E4-07 — AC: B12, D08.
- [ ] **E5-05 · Go to definition → DDL file** · 1d · E4-07, E3-05 — AC: B15.
- [ ] **E5-06 · Workspace symbols (go to object across sources)** · 1d · E3-04 — AC: B13, B22.
- [ ] **E5-07 · Diagnostics: unresolved objects** · 2d · E4-07 — AC: D10. No false positives when the schema isn't introspected.
- [ ] **E5-08 · Document symbols + document highlight (current statement)** · 1d · E4-03 — AC: D16, D19.
- [ ] **E5-09 · Formatting** · 0.5d · E4-08
- [ ] **E5-10 · Snippets for three dialects** · 0.5d · P0-03 — AC: D15.

### Epic E6 · Execution (M3)
- [~] **E6-01 · Execution pipeline** (resolve source, mirror text, split, safety, params, session-per-file) · 4d · E4-04, E1-06 — AC: C03, C15, C18, C20.
  **Status:** PostgreSQL: resolves the source, splits, applies safety rules, one session per file. **Missing:** parameters, other databases.
- [~] **E6-02 · Prompts** (confirm, params, password) routed to the CLI or TUI · 2d · E6-01 — AC: C10, C19.
  **Status:** In the terminal: passwords, parameters (`:name`, `${name}`; [guide](docs/postgresql.md#parameters)), the write confirmation, and a confirmation for `UPDATE`/`DELETE` without `WHERE` and `TRUNCATE`. The daemon fills parameters in before checking the statement. **Missing:** prompts in the TUI, remembering values, trying the prompts inside Zed.
- [~] **E6-03 · Result sets, windows, FetchMore/GetRows, LRU, caps** · 3d · E6-01 — AC: E01. 1M rows with steady memory < 150 MB.
  **Status:** The daemon holds the last 10 result sets (100k rows or 64 MB each, 128 MB together) and serves pages. **Missing:** fetching more from the server (needs portals, E2-02), the 1M-row memory measurement.
- [~] **E6-04 · Transactions: modes, commit/rollback, tx-state events, Oracle DDL warning** · 2d · E6-01 — AC: C07, C08, A23.
  **Status:** PostgreSQL transactions work across runs. **Missing:** modes, events, Oracle warning.
- [ ] **E6-05 · Server output collection** (NOTICE / WARNINGS / DBMS_OUTPUT) · 1d · E6-01 — AC: C09.
- [~] **E6-06 · Explain (3 dialects → PlanNode tree)** · 3d · E6-01 — AC: C13.
  **Status:** The server's own plan text for PostgreSQL and MySQL, from a task, `--explain` or the agents' `explain` tool; never runs the statement. **Missing:** a parsed plan tree and Plan tab, Oracle, plans of changes on MySQL.
- [x] **E6-07 · History store** · 1d · E6-01 — AC: C11.
  **Status:** A private JSON-lines file of about 4 MB at most, in place of SQLite. Statements as written, with a word list that withholds likely secrets; `zed-db history`; can be turned off ([guide](docs/postgresql.md#history)).
- [~] **E6-08 · `zed-db run` CLI** · 1d · E6-02
  **Status:** Runs PostgreSQL statements. **Missing:** other databases.
- [~] **E6-09 · runnables.scm for 3 languages + `zed-db setup` (tasks/keymap writer)** · 2d · E6-08, P0-07 — AC: C03 via ▶ and keybinding. Setup previews the diff and asks before writing.
  **Status:** Gutter ▶ ships inside the extension for all three languages. **Missing:** `zed-db setup`.
- [ ] **E6-10 · LSP: run/explain/cancel/commit/rollback commands + inlay hints + error diagnostics** · 3d · E6-01, E5-01 — AC: C06, C12, A18 (header badge).
- [ ] **E6-11 · Consoles (`zed-db console`, persisted files)** · 1d · E5-02 — AC: C01, I01.
- [~] **E6-12 · Confirmed writes from ▶ on read-only-by-default sources** (design first: how to choose it in Zed, and how a transaction keeps its mode across clicks) · 1d · E6-02 — AC: needs typed confirmation. A file's contents alone can never allow it. `read_only: true` sources stay locked.
  **Status:** Chosen with a separate Zed task, **Database: run statement (allow writing)**; each run needs the typed source name; a read-only run is refused while the file has an open read-write transaction. The prompts were tried in a terminal. **Pending:** trying the task inside Zed.

### Epic E7 · TUI (M3–M4)
- [~] **E7-01 · TUI shell** (tabs, header, status line, palette `ctrl-p`, overlays, theme-safe colours lint) · 3d · E1-03
  **Status:** Header, result tabs, status line, help overlay; only the 16 theme colours (tested). **Missing:** command palette, the other tabs, connection mode badge.
- [~] **E7-02 · Results grid** (virtual rows/cols, widths, sticky header/row numbers, formats) · 5d · E7-01, E6-03 — AC: E01, E21, E22, E12 (hide/resize), smooth scrolling over 1M rows.
  **Status:** Only rows in view are drawn; sticky header and row numbers; hide and resize; numbers right-aligned and never cut by default. Tried on 100k PostgreSQL rows (46 MB). **Missing:** display format settings, saved widths, column scrolling by character, 1M rows (the daemon keeps 100k).
- [~] **E7-03 · Multiple result tabs, pin** · 1d · E7-02 — AC: C05, C17.
  **Status:** A tab per file, reused unless pinned; at most 10. **Missing:** several result sets from running a whole file or selection (▶ runs one statement).
- [~] **E7-04 · Filter bar (WHERE/ORDER BY), sort, quick search** · 2d · E7-02 — AC: E02–E04.
  **Status:** Local sort and quick search. **Missing:** WHERE / ORDER BY bar and server-side sort.
- [~] **E7-05 · Selection, aggregates, copy-as (TSV/CSV/JSON/SQL/MD/HTML, OSC 52)** · 2d · E7-02 — AC: E13, E14.
  **Status:** Block selection, count/sum/avg/min/max, copy as TSV/CSV/JSON/SQL INSERT/Markdown/HTML through OSC 52. **Missing:** a fallback where the terminal lacks OSC 52 (not yet checked in Zed); INSERT uses the placeholder `my_table`.
- [ ] **E7-06 · Cell editing, add/clone/delete rows, pending colours** · 4d · E7-02 — AC: E05, E06, E07.
- [ ] **E7-07 · DML preview + apply + per-row errors** · 2d · E7-06, E6-01 — AC: E07, E08.
- [~] **E7-08 · Value viewer + "edit in Zed" round trip** · 2d · E7-02 — AC: E09.
  **Status:** Value viewer with indented JSON. **Missing:** "edit in Zed".
- [x] **E7-09 · Record view** · 1d · E7-02 — AC: E10.
  **Status:** Record view.
- [~] **E7-10 · Output, Plan, History, Sessions tabs** · 3d · E6-05..07 — AC: C09, C11, C13, H01.
  **Status:** History view (**R**) with search and copy. **Missing:** Output, Plan and Sessions tabs; filtering by origin as its own control.
- [~] **E7-11 · Explorer (tree, filter, kinds, groups, actions)** · 4d · E3-04 — AC: B01–B09, B14, B16, A25.
  **Status:** Groups, sources, schemas, tables, views, materialized views, foreign tables, columns, keys and constraints, indexes, triggers, functions, procedures, sequences, types, extensions, MySQL events, Oracle packages and synonyms; search; hidden system schemas and empty folders; copy names; open a table read-only. **Missing:** choosing which kinds to show, a pinned side column, connection status dots, users and roles, opening a table from the editor.
- [~] **E7-12 · Drop/truncate with confirmation; SQL generator** · 1d · E7-11 — AC: F04 (P1 part), F07.
  **Status:** Copying SELECT, INSERT and UPDATE for a table. **Missing:** drop and truncate (they need confirmed writes, E6-12).
- [~] **E7-13 · Export to file (CSV/TSV/JSON/SQL/MD) with progress & cancel** · 2d · E6-03 — AC: E17.
  **Status:** Exports the rows and columns shown to a new file (never replaces one). **Missing:** progress and cancel, exporting rows beyond those kept.
- [ ] **E7-14 · `zed-db source add` wizard (comment-preserving JSONC write)** · 3d · E7-01 — AC: A02, A04.
- [ ] **E7-15 · Theme verification across 6 themes, 80×20 layout** · 1d · E7-02..11

### Epic E10 · Read-only connections (M1 + M3)
- [~] **E10-01 · Read-only statement guard** (allow/deny classes, protect RO session variables, fail closed) · 2d · E4-04 — AC: corpus of ≥ 200 statements per dialect passes. Unparseable input is blocked in RO.
  **Status:** PostgreSQL, MySQL and Oracle guards, fail closed ([ADR-003](docs/adr/003-read-only-enforcement.md)), each against over 200 statements (many are one form repeated over different table names). **Missing:** review of the corpora by a second person; fuzzing.
- [~] **E10-02 · Server-level RO per dialect + `set_access_mode` + strength reporting** · 2d · E2-02..04 — AC: a side-effecting function in a SELECT fails on PG/MySQL. Oracle starts every tx with `SET TRANSACTION READ ONLY`. RO→RW with an open tx is refused.
  **Status:** Server-side enforcement for all three; a function that writes fails. Oracle 23 also refuses autonomous writes, except by a function written to defeat it ([ADR-005](docs/adr/005-oracle-read-only.md)); before 23 it does not. **Missing:** switching modes, strength reporting beyond the Oracle header note, a test on an Oracle older than 23.
- [~] **E10-03 · `Connect{mode}`, `SetAccessMode` RPC, prod default RO, non-TTY CLI default RO** · 1d · E10-02 — AC: A19, A30–A32.
  **Status:** Production default and no-terminal default are read-only. **Missing:** connect and switch-mode requests.
- [ ] **E10-04 · RO UX:** TUI badge/explorer `R`/toggle, LSP header hint + blocked diagnostic + code actions, CLI flags, console `mode=ro` · 2d · E10-03, E7-01, E6-10
- [ ] **E10-05 · `self-check`: warn when an Oracle RO source's user has write privileges** · 0.5d · E10-02

### Epic E8 · Agent-native (M5; see docs/06)
- [~] **E8-01 · MCP server skeleton (`rmcp`), client identity → `ClientKind::Agent{name}`** · 1d · E1-03
  **Status:** `zed-db mcp`: initialize, tools, ping and cancellation. Written directly rather than with `rmcp`; the client's name names its sessions, and the daemon sees `ClientKind::Mcp`, not the name. Tested with a test client only ([guide](docs/agents.md)). **Missing:** trying real clients.
- [ ] **E8-02 · MCP distribution (decide first, see ADR-002 V7: registry vs `context_servers` settings) + `zed-db agent setup` (snippets for external agents + AGENTS.md section)** · 1d · E8-01 — AC: L01.
- [~] **E8-03 · Schema tools:** `list_sources`, `get_schema_summary` (token budget + focus ranking), `search_schema`, `describe_object`, `find_join_path` · 4d · E3-04 — AC: L02. A summary of 5k tables fits within `budget_tokens` ±10%.
  **Status:** All five tools; a 5,000-table summary fills 90–100% of its budget (measured as four characters per token, not with a tokenizer). Tried on PostgreSQL only. **Missing:** DDL in `describe_object`, searching all sources at once.
- [~] **E8-04 · Agent sessions + `run_query`/`explain`/`validate_sql` with limits and actionable errors** · 3d · E10-03, E6-01 — AC: L03, L04.
  **Status:** `run_query`, `explain` and `validate_sql`: opt-in per source, read-only, one statement, row and time limits, separate sessions, cancellation. **Missing:** resolving names in `validate_sql`, hints in errors, row estimates.
- [ ] **E8-05 · Policy engine:** access levels, allow/deny, cost guard via EXPLAIN, rate budgets · 3d · E8-04 — AC: L05. Prod can never be `read-write` for agents.
- [ ] **E8-06 · Masking (rule-based) on agent-routed rows** · 2d · E8-04 — AC: L06 (P1). Masked values never reach MCP output (test).
- [ ] **E8-07 · Propose → dry-run → approval queue** (PG/MySQL DML) + `get_proposal`/`wait_for_approval` · 4d · E8-05 — AC: L07. Dry-run always rolls back. Agents cannot approve.
- [ ] **E8-08 · TUI Approvals tab** (approve/reject/edit, countdown, prod highlighting) · 2d · E8-07, E7-01
- [ ] **E8-09 · Shared context:** `get_ui_context`, TUI `ctrl-g` handoff bundle, LSP "Explain this error with agent…" · 2d · E7-02, E6-10 — AC: L08.
- [ ] **E8-10 · Audit log + History origin column + agent sessions in Sessions tab** · 1.5d · E6-07 — AC: L09.
- [ ] **E8-11 · `--json` output for all CLI commands, versioned schemas, `ZED_DB_AGENT`** · 2d · E6-08 — AC: L10.
- [ ] **E8-12 · Project schema notes + `zed-db agent context`** · 1d · E8-03 — AC: L11.
- [ ] **E8-13 · Agent E2E evals:** scripted tasks (text→SQL on a seeded schema, error recovery, proposal flow) run against the Zed Agent and Claude Code · 2d · E8-*

### Epic E9 · Hardening & release (M5)
- [ ] **E9-01 · Remote development validation (SSH project)** · 2d · E6-10 — AC: I08 with a DB reachable only from the remote host.
- [ ] **E9-02 · Crash/restart resilience tests** (kill daemon mid-query, LSP restart) · 2d · E6-*
- [ ] **E9-03 · Security review** (socket auth, secrets, prod guards, checksum) · 2d · all
- [ ] **E9-04 · Docs:** install, Oracle Instant Client guide, settings reference, keybindings, troubleshooting · 3d
- [ ] **E9-05 · `zed-db self-check`** · 1d
- [ ] **E9-06 · Publish:** PR to `zed-industries/extensions`, versioning policy, changelog · 1d · all — AC: installable from the Zed extension gallery.

**Totals:** Phase 0 ≈ 13 ideal days. Phase 1 ≈ 207 ideal days (99 tasks overall; read-only + agent-native add ≈ 32 d) → about 21 weeks for 2 engineers, including about 15% buffer.

---

## Phase 2 — Professional features (epics)
- [ ] **P2-E1 Schema diff & migration scripts** (F05) — `zed-db diff A B` → script + Zed diff view of DDL dumps
- [ ] **P2-E2 ER diagrams** (F06) — SVG generated (layered layout), opened in Zed image viewer. Mermaid export
- [ ] **P2-E3 Visual explain / analyze** (C14) — TUI tree with cost bars + SVG flame graph
- [ ] **P2-E4 Import CSV/TSV/XLSX** (E19) + paste rows (E16) + XLSX export
- [ ] **P2-E5 Routines:** edit, compile, run with params, Oracle `USER_ERRORS` diagnostics (G01–G03)
- [ ] **P2-E6 Inspections & quick fixes** (D06, D09, D11, D12, D14, D20, B17)
- [ ] **P2-E7 Auth:** Kerberos, AWS/GCP/Azure IAM, SSH jump hosts (A08, A10, A11)
- [ ] **P2-E8 Admin:** activity, kill, users/roles read-only (H02, H03, B07)
- [ ] **P2-E9 FK navigation, freeze/reorder columns, favourites, stats** (E11, E12, B20, B21)
- [ ] **P2-E10 SQLite driver** (J01)
- [ ] **P2-E11 Hover row preview & inline result summaries** (C22 partial)
- [ ] **P2-E12 Agent-native v2:** auto-masking detectors, value sampling, MCP prompts/resources, elicitation approvals, Oracle dry-run samples, DDL diff for proposals (L06, L07, L12, L13)
- [ ] **P2-E13 Dump/restore tasks** (F08)

## Phase 3 — Breadth (epics)
- [ ] **P3-E1 PL/SQL debug adapter** (G04) · **P3-E2 PL/pgSQL debug adapter** (G05)
- [ ] **P3-E3 More engines:** SQL Server, ClickHouse, DuckDB, Snowflake, Redshift, CockroachDB (J02)
- [ ] **P3-E4 Data compare, cross-source copy, custom extractors** (E15, E18, E20, F09)
- [ ] **P3-E5 Charts (SVG)** (E24), full-text data search (E25)
- [ ] **P3-E6 DDL data sources, virtual FKs, data source import from DBeaver/DataGrip** (A27, A29, B19)
- [ ] **P3-E7 Native panel** if Zed ships a UI extension API: replace the TUI and keep the daemon and LSP
