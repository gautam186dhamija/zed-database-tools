# 01 — Feature Catalog (DataGrip / IntelliJ Ultimate Database Tools)

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.

This lists the features of IntelliJ IDEA Ultimate's *Database Tools & SQL* plugin, which has the same feature set as DataGrip.
Each feature is mapped to the **extension surface** that delivers it in Zed and to a phase.

**Surfaces:**
`LSP` = language server feature · `RUN` = runnables/tasks (▶ gutter, keybindings) · `TUI` = `zed-db ui` in Zed's terminal ·
`CFG` = Zed `settings.json` · `MCP` = context server for the Zed Agent · `FILE` = generated file opened in Zed (DDL, SVG, CSV) ·
`DMN` = daemon (invisible plumbing) · `ZED` = already provided by Zed · `✗` = not possible as an extension today

**Phase:** `P1` · `P2` · `P3` · `—` (not planned)

---

## A. Connectivity & Data Sources

| ID | Feature (DataGrip behaviour) | Surface | Phase |
|----|------------------------------|---------|-------|
| A01 | Data source definition (host, port, db, user, driver) | CFG | P1 |
| A02 | Connection URL paste (`postgres://`, `mysql://`, JDBC URL) → fields | CFG (url field) + `zed-db source add` wizard (TUI) | P1 |
| A03 | Test connection (version, latency) | TUI / LSP code action | P1 |
| A04 | Global vs project data sources | CFG (user vs `.zed/settings.json`) | P1 |
| A05 | Shared config vs local secrets | CFG + OS keychain (`keyring` crate in daemon) | P1 |
| A06 | Password storage: never / session / keychain / pgpass / env | DMN + TUI prompt | P1 |
| A07 | SSL/TLS modes, CA / client certs | CFG + DMN | P1 |
| A08 | SSH tunnel (key, agent, password); jump hosts | CFG + DMN | P1 (single hop) · P2 (jump) |
| A09 | HTTP/SOCKS proxy | CFG + DMN | P3 |
| A10 | Kerberos / GSSAPI | DMN | P2 |
| A11 | Cloud IAM auth (AWS RDS, Azure AD, GCP) | DMN | P2 |
| A12 | Oracle TNS names / `tnsnames.ora` / `TNS_ADMIN` | CFG + DMN | P1 |
| A13 | Oracle Wallet | CFG + DMN | P1 |
| A14 | Oracle SID vs Service Name, SYSDBA/SYSOPER | CFG | P1 |
| A15 | MySQL/MariaDB variants, unix socket | CFG | P1 |
| A16 | PG pgpass, service file, application_name | DMN | P1 |
| A17 | Driver management (Oracle Instant Client detection & guidance) | DMN + LSP diagnostic | P1 |
| A18 | Connection colour / Dev-Test-Prod tags | Partial: TUI header colour, inlay hint badge, prod confirmation. Editor tab colour is `✗` | P1 |
| A19 | Read-only data source (forced in settings) | CFG + DMN (guard + server-enforced) | P1 |
| A30 | **Open any connection in read-only mode** (connect RO, console `mode=ro`, CLI `--read-only`) | TUI + LSP code action + CLI | P1 |
| A31 | Toggle a live session RO ⇄ RW (RO→RW needs confirmation) | TUI + LSP code action | P1 |
| A32 | Prod sources default to read-only, with an enforcement-strength indicator (`RO` / `RO·guard`) | DMN + TUI + LSP | P1 |
| A20 | Startup script | CFG + DMN | P1 |
| A21 | Keep-alive, auto-disconnect | DMN | P1 |
| A22 | Single vs per-console session | CFG + DMN | P1 |
| A23 | Default tx mode / isolation | CFG + LSP code action | P1 |
| A24 | Schema filter / introspection scope | CFG | P1 |
| A25 | Groups / folders | CFG (`group` field) + TUI tree | P1 |
| A26 | Duplicate data source | TUI | P2 |
| A27 | DDL data source (schema from SQL scripts) | LSP | P3 |
| A28 | Env var substitution `${env:VAR}` | DMN | P1 |
| A29 | Import data sources from DBeaver / DataGrip | `zed-db source import` | P3 |

## B. Database Explorer

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| B01 | Tree: sources → databases → schemas → objects | TUI (Explorer tab). Native side panel is `✗` | P1 |
| B02 | Tables, views, columns, keys, indexes, FKs, checks, triggers | TUI + LSP | P1 |
| B03 | Sequences, functions, procedures | TUI + LSP | P1 |
| B04 | PG: materialized views, types, domains, extensions | TUI | P1 |
| B05 | Oracle: packages/bodies, synonyms (P1); DB links, jobs (P2) | TUI | P1 / P2 |
| B06 | MySQL: events, triggers | TUI | P1 |
| B07 | Users / roles / privileges | TUI | P2 |
| B08 | Speed search in tree | TUI (`/`) | P1 |
| B09 | Show/hide object kinds, hide empty groups | TUI | P1 |
| B10 | Refresh / incremental sync | DMN + TUI + LSP code action | P1 |
| B11 | Introspection levels | CFG | P1 |
| B12 | Quick documentation (DDL, comment, row estimate) | LSP hover | P1 |
| B13 | Go to table / column / routine (fuzzy) | LSP `workspace/symbol` → Zed **project symbols** picker | P1 |
| B14 | Open table data | TUI (enter) + LSP code action on identifier | P1 |
| B15 | Jump to DDL / source | LSP go-to-definition → FILE (generated read-only DDL) | P1 |
| B16 | Copy qualified name | TUI (`y`) | P1 |
| B17 | Find usages (SQL files) | LSP `references` | P2 |
| B18 | Edit object comments | TUI → generates `COMMENT ON` | P2 |
| B19 | Virtual views / virtual FKs | CFG | P3 |
| B20 | Row count / size stats | TUI + hover | P2 |
| B21 | Favourite objects | TUI | P2 |
| B22 | Search objects across all sources | LSP workspace symbols | P1 |

## C. Query Console & Execution

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| C01 | Query console per data source | FILE (`zed-db: new console` task creates an attached scratch `.sql`) | P1 |
| C02 | Attach data source/schema to a `.sql` file | Header comment `-- zed-db: source=… schema=…` + LSP code action "Attach…" + CFG glob rules | P1 |
| C03 | Run statement at cursor / selection / file | RUN (▶ gutter + keybound tasks) + LSP code actions | P1 |
| C04 | Dialect-aware statement splitting (`$$`, `DELIMITER`, PL/SQL `/`) | DMN/LSP (`sql_assist`) | P1 |
| C05 | Multiple result sets → tabs | TUI | P1 |
| C06 | Cancel running statement | RUN task / TUI (`ctrl-c`) / code action | P1 |
| C07 | Manual tx: commit/rollback, pending indicator | Code actions + TUI status line + inlay hint `tx open` | P1 |
| C08 | Isolation level per console | Code action | P1 |
| C09 | Server output: NOTICE, SHOW WARNINGS, DBMS_OUTPUT | TUI Output tab | P1 |
| C10 | Parameters / placeholders prompt | TUI prompt (tasks run in terminal) | P1 |
| C11 | Query history, searchable | TUI History tab | P1 |
| C12 | Timing / rows affected | LSP inlay hint `✓ 1,204 rows · 38 ms` + TUI | P1 |
| C13 | Explain plan (tree) | TUI Plan tab | P1 |
| C14 | Explain analyze, visual plan / flame graph | TUI + FILE (SVG opened in Zed's image viewer) | P2 |
| C15 | Run script file (stop/continue on error) | RUN | P1 |
| C16 | Run configurations / scheduled scripts | Zed tasks (ZED) | P2 |
| C17 | Pin result tab | TUI | P1 |
| C18 | Error policy for scripts | CFG + TUI prompt | P1 |
| C19 | Safety: DML without WHERE, prod confirmation | TUI confirmation (always shown in terminal) | P1 |
| C20 | Per-console session | DMN | P1 |
| C21 | Choose session to run in | Code action | P2 |
| C22 | In-editor (inline) results | Partial: inlay hint summary + hover "preview first 10 rows". Full inline grid is `✗` | P2 |

## D. SQL Code Intelligence

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| D01 | Dialect-aware syntax highlighting | Extension languages (`PostgreSQL`, `MySQL`, `Oracle SQL`) with tree-sitter grammar + highlights.scm | P1 |
| D02 | Keyword completion | LSP | P1 |
| D03 | Schema-aware completion: schemas, tables, columns, aliases, CTEs | LSP | P1 |
| D04 | Function/routine completion with signatures | LSP | P1 |
| D05 | JOIN … ON completion from foreign keys | LSP | P1 |
| D06 | INSERT column list, `*` expansion | LSP completion + code action | P2 |
| D07 | Go to definition | LSP | P1 |
| D08 | Hover docs | LSP | P1 |
| D09 | Parameter info | LSP `signatureHelp` | P2 |
| D10 | Unresolved table/column inspection | LSP diagnostics | P1 |
| D11 | More inspections (ambiguous column, unused alias, missing WHERE, type mismatch) | LSP diagnostics | P2 |
| D12 | Quick fixes / intentions (qualify, alias, expand `*`) | LSP code actions | P2 |
| D13 | Formatter | LSP `formatting` | P1 (basic) · P2 (configurable) |
| D14 | Rename alias / CTE | LSP `rename` | P2 |
| D15 | Live templates | Extension snippets | P1 |
| D16 | Outline / structure | `outline.scm` (ZED) + LSP document symbols | P1 |
| D17 | SQL injected in Python/Java/Rust/TS strings | `injections.scm` per host language **[verify]**; LSP on injected regions is limited | P3 |
| D18 | Dialect per file/dir | File-type mapping in CFG (`file_types`) + attachment | P1 |
| D19 | Current-statement highlight | LSP `documentHighlight` (approximation) | P1 |
| D20 | Find usages across project SQL | LSP `references` | P2 |

## E. Data Editor (Result Grid)

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| E01 | Virtualized grid, paging, fetch more/all | TUI | P1 |
| E02 | Sort (server/local) | TUI | P1 |
| E03 | WHERE / ORDER BY filter bar | TUI | P1 |
| E04 | Local quick search | TUI (`/`) | P1 |
| E05 | Cell editing (NULL / empty / default) | TUI | P1 |
| E06 | Add / clone / delete rows | TUI | P1 |
| E07 | Pending changes → submit / revert | TUI (git-diff-style colours: green/yellow/red ANSI) | P1 |
| E08 | Preview DML | TUI → FILE (opens generated SQL in Zed through `zed <file>` CLI) **[verify]** | P1 |
| E09 | Value editor (text, JSON, hex) | TUI viewer. "Edit in Zed" opens a temp file, saves back on close | P1 |
| E10 | Record (transposed) view | TUI | P1 |
| E11 | FK navigation | TUI | P2 |
| E12 | Hide / resize / freeze / reorder columns | TUI | P1 (hide/resize) · P2 |
| E13 | Aggregates of selection | TUI status line | P1 |
| E14 | Copy as TSV/CSV/JSON/SQL INSERT/Markdown/HTML | TUI (OSC 52 / system clipboard) | P1 |
| E15 | Custom extractors | CFG (templates) | P3 |
| E16 | Paste rows from clipboard | TUI | P2 |
| E17 | Export to file (CSV/TSV/JSON/SQL/MD; XLSX in P2) | TUI + RUN (`zed-db export`) | P1 |
| E18 | Export to another table / source | `zed-db copy` | P3 |
| E19 | Import CSV/TSV/XLSX with mapping | TUI wizard | P2 |
| E20 | Data compare | FILE (two CSVs → Zed diff) | P3 |
| E21 | Display formats (numbers, dates, TZ, binary) | CFG + TUI | P1 |
| E22 | Arrays, json/jsonb, ranges, intervals, LOBs | TUI | P1 |
| E23 | Geo viewer | — | — |
| E24 | Charts | FILE (SVG) | P3 |
| E25 | Full-text search across DB | TUI | P3 |
| E26 | Table data opened as an editor tab | `✗` (in-pane grid is not possible). Substitute: TUI in a terminal **tab in the center pane** | P1 |

## F. Schema Management & DDL

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| F01 | Generate / view DDL | FILE (via go-to-definition, TUI `d`) | P1 |
| F02 | Create table / index / FK | Snippets + code action "Generate CREATE template" | P2 |
| F03 | Modify table with DDL preview | TUI form → FILE (ALTER script to review & run) | P2 |
| F04 | Drop / truncate (P1), rename (P2) | TUI with confirmation → script | P1 / P2 |
| F05 | Schema compare & migration script | `zed-db diff` → FILE (script) + Zed diff view of DDL dumps | P2 |
| F06 | ER diagram | FILE (SVG in Zed image viewer; Mermaid in Markdown preview **[verify]**) | P2 |
| F07 | SQL generator (SELECT/INSERT/UPDATE for table) | LSP code action / TUI | P1 |
| F08 | Dump / restore (pg_dump, mysqldump, expdp) | Zed tasks | P2 |
| F09 | Copy structure between sources | `zed-db copy --ddl` | P3 |

## G. Routines & Procedural Code

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| G01 | View (P1) / edit & compile (P2) routine source | FILE + RUN | P1 / P2 |
| G02 | Run routine with parameter prompt | TUI | P2 |
| G03 | Oracle compile errors (`USER_ERRORS`), invalid objects | LSP diagnostics | P2 |
| G04 | PL/SQL debugger | Extension **debug adapter** (DAP) — the extension API supports debuggers | P3 |
| G05 | PL/pgSQL debugger (pldebugger) | Extension debug adapter | P3 |

## H. Sessions, Admin, Observability

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| H01 | Sessions manager | TUI Sessions tab | P1 |
| H02 | Server activity (pg_stat_activity / PROCESSLIST / V$SESSION) | TUI | P2 |
| H03 | Kill session / query | TUI | P2 |
| H04 | Users / roles UI | TUI | P3 |
| H05 | Connection / driver log | Zed's LSP log viewer (ZED) + `~/.local/state/zed-db/daemon.log` | P1 |

## I. Workspace Integration

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| I01 | Consoles persisted across restarts | FILE (consoles dir) | P1 |
| I02–I06 | Folders, VCS, local history, keymap, themes | ZED | P1 |
| I07 | AI: text→SQL, explain/optimize, schema-aware chat | MCP (Zed Agent) — see section L | P1 |
| I08 | Remote development | ZED runs LSP on remote → daemon remote | P1 |
| I09 | Share query + results in collaboration | — | — |
| I10 | Settings sync | ZED | P1 |

## J. Other databases

| ID | Feature | Phase |
|----|---------|-------|
| J01 | SQLite | P2 |
| J02 | SQL Server, ClickHouse, DuckDB, Snowflake, Redshift, CockroachDB | P3 |
| J03 | MongoDB, Redis, Cassandra | — |

## L. Agent-native (beyond DataGrip; see [06](06-read-only-and-agent-native.md))

| ID | Feature | Surface | Phase |
|----|---------|---------|-------|
| L01 | MCP server auto-registered for the Zed Agent; setup snippets for external agents (Claude Code, Gemini CLI, Codex) | MCP + CLI | P1 |
| L02 | Budgeted schema summaries, schema search incl. comments, describe object, FK join-path finder | MCP | P1 |
| L03 | `run_query` in isolated agent read-only sessions with row/time limits | MCP + DMN | P1 |
| L04 | `validate_sql` (parse/resolve without running) and actionable errors ("did you mean…") | MCP | P1 |
| L05 | Agent policy engine: access level, allow/deny schemas/tables, cost guard via EXPLAIN, rate budgets | DMN + CFG | P1 |
| L06 | Column masking by rules (P1) and auto-detectors (P2) on the agent path | DMN | P1 / P2 |
| L07 | Writes via `propose_change` → dry-run → human approval in the TUI Approvals tab | MCP + TUI | P1 (PG/MY DML) · P2 (Oracle, DDL diff) |
| L08 | Shared context: agent can read the user's current SQL/result/error/plan (`get_ui_context`); TUI `ctrl-g` hands off a bundle | MCP + TUI + LSP | P1 |
| L09 | Audit log + origin column in History + live agent sessions in the Sessions tab | DMN + TUI | P1 |
| L10 | `--json` on every CLI command with versioned schemas (for terminal agents) | CLI | P1 |
| L11 | Project schema notes `.zed/zed-db/<source>.md` included in summaries; `zed-db agent context` snapshot | FILE + MCP | P1 |
| L12 | MCP prompts and resources; elicitation-based approvals in the agent panel **[verify]** | MCP | P2 |
| L13 | Low-cardinality value sampling for better text→SQL (opt-in, masked) | DMN | P2 |

## K. Gaps vs DataGrip caused by extension limits (and substitutes)

| DataGrip surface | Why not possible as extension | Substitute |
|------------------|-------------------------------|------------|
| Database Explorer side panel | Extensions can't add dock panels | TUI Explorer in the terminal panel + project-symbol search + DDL files |
| Data grid in an editor tab | No custom editor items | TUI grid in a terminal tab (center pane or bottom dock) |
| Console toolbar (source/schema pills) | No toolbar API | Header comment + code actions + TUI status line |
| Status bar item | No status bar API | Inlay hint on header comment: `● pg-local · public · auto-commit` |
| Data-source modal dialog | No modal API | JSON settings with schema-backed completion **[verify]** + `zed-db source add` TUI wizard |
| Coloured tabs for prod | No API | Prod badge inlay hint, TUI header in red, confirmation prompts |
| Inline result grid | No custom blocks | Inlay summary + hover preview |

## Phase 1 scope summary

PG 12+, MySQL 5.7/8.x (+ basic MariaDB), Oracle 12c–23ai. About 90 catalog items in P1, including read-only modes (A19, A30–A32) and agent-native L01–L11.
