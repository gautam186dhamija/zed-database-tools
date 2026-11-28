# 06 — Read-only Connections & Agent-Native Design

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.
> **Phase 1 correction:** the PostgreSQL mechanism in §1.2 can be switched off from SQL. [ADR-003](adr/003-read-only-enforcement.md) replaces it.

Two cross-cutting features are part of Phase 1:
1. **Read-only connections.** Any connection can be opened, or switched, into read-only mode. The mode is enforced, not just advisory.
2. **Agent-native.** AI agents (the Zed Agent, external agents in Zed via ACP such as Claude Code or Gemini CLI, and terminal agents)
   are first-class users of the database tool. They have the same capabilities as a human, through machine interfaces, with safety rails by default.

They are designed together because **read-only is the backbone of agent safety**.

---

## Part 1 — Read-only connections

### 1.1 Three ways to be read-only

| Level | How it is set | Can it be lifted? |
|-------|---------------|-------------------|
| **Source-forced** | `"read_only": true` on the data source in settings | No. Only by editing settings |
| **Connection** | "Connect read-only" in the TUI explorer (`R`), `zed-db connect <id> --read-only`, the LSP code action *Connect read-only*, or the console header `-- zed-db: source=pg-local mode=ro` | Yes, after a confirmation prompt (typed confirmation on prod sources) |
| **Session toggle** | `ctrl-k ctrl-o` in the TUI or the *Toggle read-only* code action on a live session | RW→RO is instant. RO→RW needs confirmation, the same as above |

Defaults:
- Sources tagged `"color": "prod"` connect **read-only by default** (`"default_mode": "ro"` can be set on any source).
- **Agent sessions are always read-only** unless the write policy allows otherwise (Part 2 §2.5).
- Non-interactive CLI calls (no TTY, e.g. a terminal agent running `zed-db query`) default to read-only.

### 1.2 Enforcement: two layers

**Layer 1 — Daemon guard (all dialects).** Before anything reaches the server, `sql_assist::classify` must return an allowed class:
- Allowed: `SELECT`/`WITH … SELECT`, `VALUES`, `TABLE`, `SHOW`, `DESCRIBE`/`DESC`, `EXPLAIN` (without `ANALYZE` on non-SELECT), and a whitelist of harmless session settings (`SET search_path`, `SET TIME ZONE`, `ALTER SESSION SET NLS_*`, `CURRENT_SCHEMA`, `USE db`).
- Blocked: DML, DDL, `MERGE`, `CALL`/`EXEC`, anonymous PL/SQL blocks, `SELECT … FOR UPDATE/SHARE`, `LOCK`, `COPY … FROM`, `LOAD DATA`, `GRANT`/`REVOKE`, `EXPLAIN ANALYZE` of a write, and any `SET` that touches the read-only variables themselves (`transaction_read_only`, `default_transaction_read_only`, MySQL `tx_read_only`).
- Unparseable statements are blocked in read-only mode. The guard fails closed.

**Layer 2 — Server-enforced.** This catches what static analysis can't, such as side-effecting functions called from a SELECT.

| Dialect | Mechanism | Strength |
|---------|-----------|----------|
| PostgreSQL | `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY` + `SET default_transaction_read_only = on` (+ the guard blocks turning it off) | **Strong.** Writes inside functions, `nextval()` and temp-table writes to permanent tables all fail |
| MySQL / MariaDB | `SET SESSION TRANSACTION READ ONLY` | **Strong** for permanent tables. Temporary tables are still writable (harmless) |
| Oracle | `SET TRANSACTION READ ONLY` issued at the start of every transaction by the daemon, plus the guard blocks DDL and PL/SQL | **Medium.** Oracle has no session-level read-only. Autonomous-transaction functions can still write. For a hard guarantee, use a DB user with SELECT-only grants |

The daemon reports which strength applies. The UI shows `RO` (server-enforced) or `RO·guard` (guard only / medium) so users know what they are getting.
`zed-db self-check --source ora-prod` warns if the connected Oracle user has write privileges (it queries `SESSION_PRIVS` / `USER_TAB_PRIVS`).

### 1.3 UX
- **TUI header:** `pg-local · app.public · RO` with `RO` in a blue badge. Prod + RO shows the red prod header with a blue `RO` badge.
- **TUI explorer:** a lock glyph `` / `ro` next to read-only sessions. `c` connects, `R` connects read-only, and `ctrl-k ctrl-o` toggles.
- **Editing keys** (`enter` on a cell, `ctrl-n`, delete) in a read-only result show a status-line hint:
  `read-only session — ctrl-k ctrl-o to switch (confirmation required)`.
- **Editor (LSP):** the header inlay hint reads `● pg-local · PG 16 · public · 🔒 read-only`. Blocked statements get a diagnostic
  `Blocked: UPDATE is not allowed in a read-only session` with code actions *Switch session to read-write…* and *Copy statement*.
- **CLI:** `--read-only` / `--read-write` flags on `connect`, `run`, `query`, `console`.

### 1.4 Design (LLD deltas)
```rust
pub enum AccessMode { ReadOnly, ReadWrite }
pub enum RoOrigin { SourceForced, Connection, Toggle, AgentPolicy, NonInteractive }
pub enum RoStrength { Server, GuardOnly }

pub struct SessionAccess { mode: AccessMode, origin: RoOrigin, strength: RoStrength, can_lift: bool }

// proto
Request::Connect { key, mode: AccessMode, … }
Request::SetAccessMode { session, mode, confirmation: Option<ConfirmToken> } -> Response::Access(SessionAccess)
Event::AccessChanged { session, access }
ErrorCode::ReadOnly   // payload: blocked statement class + span

trait DriverSession { async fn set_access_mode(&mut self, mode: AccessMode) -> Result<RoStrength>; … }
```
- Switching RO→RW with an **open transaction** is refused (`commit or roll back first`).
- Oracle: the driver wraps execution so that each new transaction begins with `SET TRANSACTION READ ONLY`. After `COMMIT`/`ROLLBACK` the next statement starts a new read-only transaction again.
- Tests: a guard corpus (≥ 200 statements per dialect, both allowed and blocked) + server-layer tests that a side-effecting function call fails on PG/MySQL.

---

## Part 2 — Agent-native

### 2.1 Principles
1. **Every capability has a machine interface.** Anything a human can do in the TUI can also be done through MCP and through `zed-db … --json`.
2. **Safe by default.** Agents get read-only sessions, row/time budgets and masked sensitive columns. Writes go through human approval.
3. **Token-efficient context.** Schema is served in compact, budgeted summaries, not raw catalog dumps.
4. **Shared situational awareness.** The agent can see what the user sees (current result, last error, plan), and the user can hand context to the agent in one key.
5. **Everything audited.** Every agent action is logged with its origin and shown in the TUI.

### 2.2 Who the agents are, and how they connect

```mermaid
flowchart LR
    za[Zed Agent panel] -- MCP stdio --> mcp[zed-db mcp]
    ext[External agents in Zed via ACP<br/>Claude Code, Gemini CLI, Codex] -- MCP config --> mcp
    term[Terminal agents<br/>running in Zed's terminal] -- "zed-db ... --json" --> cli[zed-db CLI]
    mcp & cli --> dmn[daemon<br/>policy engine · masking · audit]
    tui[zed-db ui<br/>Approvals tab] <--> dmn
    dmn --> db[(Databases)]
```
- The extension registers the MCP server via `context_server_command`, so the Zed Agent gets it with zero setup.
- For other agents, `zed-db agent setup` prints (and optionally writes, after confirmation) the MCP config snippet for that agent plus an `AGENTS.md` section that explains the tools.

### 2.3 MCP surface

**Tools**

| Tool | Purpose | Default policy |
|------|---------|----------------|
| `list_sources` | Sources, driver, status, prod/RO flags | allowed |
| `get_schema_summary {source, schemas?, tables?, budget_tokens=4000}` | Compact DDL-like summary: tables, columns+types, PK/FK, comments, row estimates, ranked by relevance to an optional `focus` text | allowed |
| `search_schema {query, source?}` | Fuzzy search over names **and comments** across sources | allowed |
| `describe_object {source, object}` | Full columns, keys, indexes, FKs, DDL | allowed |
| `find_join_path {source, from, to}` | Shortest FK path between tables, returned as a ready `JOIN … ON …` clause | allowed |
| `sample_rows {source, table, n<=20}` | A few masked rows to understand data shape | allowed (masking applied) |
| `run_query {source, sql, max_rows<=500, timeout_s<=30}` | Runs in an **agent read-only session**. Results are masked and truncated, with a `truncated` flag and a total-row estimate | allowed (read-only) |
| `explain {source, sql, analyze=false}` | Plan as a compact tree + top cost nodes | allowed (`analyze` only for SELECT) |
| `validate_sql {source, sql}` | Parse, split, classify and resolve objects without running. Returns diagnostics. This lets the agent self-correct cheaply | allowed |
| `propose_change {source, sql, rationale}` | Write path: dry-run + queue for human approval (§2.5) | allowed (never executes directly) |
| `get_proposal {id}` / `wait_for_approval {id, timeout_s<=300}` | Poll or wait for the decision | allowed |
| `get_ui_context` | What the user is looking at: active SQL file + statement, current result (selected rows, masked), last error, last plan | allowed |
| `get_history {source?, limit, origin?}` | Recent queries (text, status, duration), so the agent can learn conventions | allowed |

**Resources** (if Zed's MCP client supports resources **[verify]**; otherwise they are mirrored by the tools above):
`zed-db://sources`, `zed-db://<source>/schema/<schema>/<object>`, `zed-db://ui/current-result`, `zed-db://ui/last-error`, `zed-db://history/recent`.

**Prompts** (show up as slash commands in the agent panel where supported **[verify]**):
`/db-explain-query`, `/db-optimize-query`, `/db-write-query` (text→SQL with schema summary pre-loaded), `/db-write-migration`, `/db-explain-error`.

All tool outputs are **compact and structured**: Markdown tables for rows (≤ 50 columns, cell text truncated at 200 characters) plus a JSON block for metadata,
so agents can quote them back. Errors include SQLSTATE/ORA code, position and an actionable hint (e.g. `did you mean "orders"?` computed from the catalog).

### 2.4 Agent policy engine (daemon)
```jsonc
"data_sources": {
  "pg-local": {
    "agent": {
      "enabled": true,
      "access": "read-only",              // "read-only" | "propose" (writes via approval) | "read-write" (non-prod only)
      "max_rows": 500, "timeout_s": 30,
      "max_cost": 1e6,                    // reject if EXPLAIN estimate exceeds (PG/Oracle cost, MySQL query_cost)
      "allow_schemas": ["public", "billing"], "deny_tables": ["public.secrets"],
      "mask": { "*.*.email": "email", "*.*.ssn": "redact", "public.users.phone": "last4" },
      "sampling": true                     // allow sample_rows
    }
  }
}
```
- Defaults: `access = "read-only"`. Prod sources can never be `read-write` for agents; at most `propose`.
- **Cost guard:** before `run_query`, the daemon runs `EXPLAIN` and rejects queries above `max_cost` or that would do a full scan of a table over N rows (configurable), returning the plan and a hint to add filters.
- **Masking** runs in the daemon on the agent path only. The rules match `schema.table.column` globs, and some masks are applied by **semantic detectors** (column name heuristics + optional value regex for emails/cards) when `mask_auto: true`.
  Masked values keep their shape (`j***@example.com`, `***-**-1234`), so the agent can still reason about formats.
- **Budgets:** per-agent-session caps on queries/minute and total rows/minute, to stop runaway loops.
- **Isolation:** agent sessions are separate DB sessions from the user's, so an agent can never see or affect the user's open transaction.

### 2.5 Writes: propose → dry-run → approve
```mermaid
sequenceDiagram
    participant A as Agent
    participant M as zed-db mcp
    participant D as daemon
    participant U as TUI (Approvals tab)
    A->>M: propose_change{source, sql, rationale}
    M->>D: Propose
    D->>D: classify, policy check
    D->>D: dry-run: BEGIN → execute (RETURNING / count) → ROLLBACK
    D-->>U: Event ApprovalRequested{sql, rationale, impact}
    D-->>M: {id, status: pending, impact}
    A->>M: wait_for_approval{id}
    U->>D: approve (a) / reject (r) / edit (e)
    D->>D: execute in a fresh RW session, commit
    D-->>M: {status: applied, rows_affected} | {status: rejected, reason}
```
- **Dry-run impact:** affected row count, plus up to 10 before/after sample rows for UPDATE/DELETE (PG `RETURNING`; Oracle `RETURNING … INTO` for single rows,
  otherwise a `SELECT` built from the WHERE clause; MySQL: count via `SELECT COUNT(*)` derived from the WHERE). DDL can't be dry-run on MySQL/Oracle (it commits implicitly), so the TUI
  marks it `no dry-run available` and shows the DDL diff instead.
- **TUI Approvals tab:** each item shows the source (prod in red), SQL with syntax colours, rationale, impact and a time-out countdown. Keys: `a` approve, `r` reject (with optional reason, sent back to the agent), `e` edit SQL (opens in Zed, then re-dry-runs), `o` open as a console.
- Approvals need a human at a TTY. No agent-facing tool can approve.
- If Zed adds MCP *elicitation* support **[verify]**, approvals could also appear inline in the agent panel. The TUI stays the source of truth.

### 2.6 Human → agent handoff
- TUI `ctrl-g` (**"Ask agent about this"**) bundles the current SQL + error/plan + selected rows (masked) + relevant schema summary as Markdown on the clipboard
  and stores it as `get_ui_context`. You then paste it into the agent panel or just say "look at my current result".
- LSP code action on a failed statement: **"Explain this error with agent…"**. It copies the same bundle (the extension can't open the agent panel programmatically).
- LSP code action **"Ask agent to write a query here…"** inserts a `-- @agent: <describe what you want>` comment scaffold that agents are instructed (via AGENTS.md) to fill in.

### 2.7 Agent → human visibility
- The TUI **History** tab has an `origin` column (`you`, `agent:zed`, `agent:claude-code`, `cli`). Filter with `/origin:agent`.
- The TUI **Sessions** tab lists agent sessions with live query, rows read and budget used. `k` kills one.
- An **Audit log** (`~/.local/share/zed-db/audit.jsonl`) records every agent tool call: timestamp, agent identity (MCP client name), tool, source, SQL, policy decision, row count. It is append-only and rotated.

### 2.8 Schema context quality ("semantic layer")
- Comments from the database (`COMMENT ON`, MySQL `COMMENT`, Oracle `ALL_*_COMMENTS`) are first-class in summaries.
- **Project notes:** `.zed/zed-db/<source>.md` is optional Markdown written by the team ("`orders.status`: 1=new, 2=paid…"; "always filter `deleted_at IS NULL`").
  It is included in `get_schema_summary` under the matching tables and committed to git with the project.
- **Auto-enrichment (opt-in, `sampling: true`):** low-cardinality columns (≤ 20 distinct values) get their value list cached (masked) for better text→SQL.
- `zed-db agent context --source pg-local > docs/db-context.md` writes a static snapshot for agents that read files instead of calling tools.

### 2.9 CLI for terminal agents
Every command takes `--json`, which gives stable, versioned output schemas (`"schema": "zed-db/query@1"`):
```
zed-db sources --json
zed-db schema --source pg-local --summary --budget 4000 --json
zed-db query --source pg-local --sql "select …" --max-rows 100 --json        # read-only unless --read-write + TTY confirmation
zed-db explain --source pg-local --sql "…" --json
zed-db propose --source pg-local --sql "update …" --rationale "…" --wait 300 --json
```
Same policy engine, masking and audit as MCP (origin `cli`, or `agent:<name>` if `ZED_DB_AGENT=<name>` is set).

### 2.10 Phase placement
| Item | Phase |
|------|-------|
| Read-only modes, both layers, UX | **P1** |
| MCP read tools (`list_sources` … `validate_sql`, `get_ui_context`, `get_history`), policy engine, masking (rules), budgets, cost guard, audit, `--json` CLI, `agent setup`, project notes | **P1** |
| `propose_change` + dry-run + Approvals tab | **P1** (PG/MySQL DML) · P2 (Oracle sample rows, DDL diff) |
| Auto-masking detectors, value sampling, prompts/resources (if supported), elicitation | P2 |
| Built-in "Ask" box inside the TUI calling an LLM directly (own API key) | P3 (optional; Zed's agents cover it) |
