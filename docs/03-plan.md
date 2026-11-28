# 03 — Delivery Plan (Extension)

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.

## 1. Strategy
- Ship as **one Zed extension** (`zed-db`) published to the Zed extension registry (a PR to `zed-industries/extensions`),
  plus a **native `zed-db` binary** published as GitHub release assets for linux-x64/arm64, macOS-x64/arm64 and windows-x64.
  The extension downloads the matching binary on first use, the same way extensions like `rust-analyzer` or `elixir-ls` fetch theirs.
- No Zed fork or patches. Updates ship through the extension version bump and the binary release.
- **Future-proofing:** daemon, drivers, `sql_assist` and the LSP are UI-agnostic. If Zed adds a UI/panel extension API,
  only the TUI is replaced by a native panel.

Team assumption: **2 Rust engineers + part-time design/QA**. Units are ideal engineer-days (d).

## 2. Assumptions to verify in Phase 0 (blocking)

| # | Assumption | If false → fallback |
|---|-----------|---------------------|
| V1 | Extension can register a language server for languages it defines **and** for the existing `SQL` language | Ship own languages only. Document `file_types` mapping |
| V2 | Extension languages can ship `runnables.scm`, and tasks with matching `tags` show ▶ in the gutter | Code actions + keybound tasks only (no gutter ▶) |
| V3 | Zed renders LSP inlay hints for SQL and honours `workspace/inlayHint/refresh` | Use diagnostics with `Hint` severity for run summaries |
| V4 | Zed opens files from LSP `window/showDocument` | TUI/CLI opens files via the `zed <path>` CLI (works when `zed` is on PATH) |
| V5 | `workspace/symbol` results appear in project symbols (`cmd-t`) for non-file locations (point to generated DDL files) | Same; DDL files are real files, so OK |
| V6 | The task env exposes `$ZED_FILE`, `$ZED_ROW`, `$ZED_SELECTED_TEXT`, `$ZED_WORKTREE_ROOT` | Re-read buffer from disk; require save (`ZED_FILE` is stable) |
| V7 | Context server (MCP) extension works with the Agent panel and receives settings | Document manual MCP config |
| V8 | In remote dev, the extension's language server runs on the remote host and can download the binary there | Document remote limitations |
| V9 | `zed_extension_api` allows `download_file` + `make_file_executable` for a ~25 MB binary | Same pattern as existing LSP extensions, so expected OK |
| V10 | JSON schema for `lsp.zed-db.settings` gets completion in settings.json (via `language_server_initialization_options` schema / settings schema) | Ship docs + `zed-db source add` wizard |

## 3. Phases & milestones

```mermaid
gantt
    dateFormat  YYYY-MM-DD
    title Zed DB extension roadmap (2 engineers)
    section Phase 0
    Spike: verify V1–V10, skeleton ext + binary   :p0, 2026-12-07, 14d
    section Phase 1 — PG / MySQL / Oracle
    M1 Daemon, drivers, connect, introspect       :m1, after p0, 28d
    M2 LSP intelligence + attach                  :m2, after m1, 21d
    M3 Execute + runnables + TUI results          :m3, after m2, 28d
    M4 Data editing, explorer, export, history    :m4, after m3, 28d
    M5 Agent-native, hardening, publish           :m5, after m4, 35d
    section Phase 2
    Diff, ERD (SVG), visual explain, import, routines, inspections :p2, after m5, 90d
    section Phase 3
    Debug adapters, more DBs, charts, DDL data sources :p3, after p2, 120d
```

| Milestone | Scope (catalog IDs) | Demo |
|-----------|---------------------|------|
| **P0 Spike (2 wk)** | V1–V10. Hello-world extension downloads binary; LSP returns a completion; ▶ runs a task | Recorded demo + ADR-001 "extension capabilities" |
| **M1 Connect & introspect** | A01–A08, A12–A17, A19–A24, A28 · B10, B11 · H05 | `zed-db source test pg-local / mysql-stg / ora-prod` all pass; catalog cached on disk |
| **M2 SQL intelligence** | C02, C04 · D01–D05, D07, D08, D10, D13, D15, D16, D18, D19 · B12, B13, B15, B22 · F01 | Schema-aware completion incl. FK joins, hover, go-to-DDL, cmd-t objects, diagnostics in all 3 dialects |
| **M3 Execute & results** | C01, C03, C05–C13, C15, C17–C20 · E01–E04, E21, E22, E26 · A18 | ▶ run statement → TUI grid in < 100 ms overhead; cancel; manual tx; DBMS_OUTPUT/NOTICE; explain tree |
| **M4 Edit, explore, export** | E05–E10, E12–E14, E17 · B01–B09, B14, B16, A25 · F04, F07 · G01 · H01 · I01 | Edit/insert/delete rows with DML preview; explorer tree; export CSV/JSON/SQL; history |
| **M5 Agent-native, hardening, publish** | I07, L01–L11, I08, perf, docs, CI matrix, registry PR | Agent writes a query from a description, self-validates, runs it read-only, then proposes an UPDATE that the user approves in the TUI. Extension live in the Zed gallery (beta) |

Read-only modes (A19, A30–A32) land in **M1** (driver level) and **M3** (UX), because the agent work depends on them.

### Phase 1 Definition of Done
- Every Phase 1 catalog item passes its acceptance criteria (TASKS.md) on PG 12/16/17, MySQL 5.7/8.4, MariaDB 11 and Oracle 19c/23ai Free.
- Install works on clean macOS, Linux and Windows machines in under 1 minute, with no manual steps except the Oracle Instant Client.
- Perf: completion p95 < 30 ms; introspection of 5k tables < 10 s (PG/MY), < 30 s (OR); TUI scrolls 1M-row results at the terminal refresh rate; daemon RSS < 150 MB with a 100k-row window.
- A daemon crash is recovered automatically, and open consoles are never lost (they are just files).

### Phase 2 / Phase 3
See catalog columns. Highlights: schema diff (F05), ER diagram SVG (F06), visual explain (C14), import (E19), routine compile with diagnostics (G03),
more inspections and quick fixes (D06, D09, D11, D12, D14), Kerberos/IAM (A10, A11), SQLite (J01). P3: PL/SQL & PL/pgSQL debug adapters (G04, G05),
more engines (J02), charts (E24).

## 4. Risks

| Risk | Impact | Mitigation |
|------|--------|-----------|
| Extension API can't express a surface (V1–V10 fail) | Reduced UX | Spike first. Each surface has a documented fallback |
| Users find the TUI "less Zed" than a native panel | Adoption | Strict theme/ANSI discipline, Zed-like keys, compact layout. Run usability tests in M3. Track Zed's UI-extension roadmap |
| Two-step setup (tasks/keymap) | Friction | `zed-db setup` writes the task/keymap snippets after a confirmation. Code actions work with zero setup |
| Oracle Instant Client (native, not redistributable) | Setup friction | Runtime loading via ODPI-C. Detection with a guided message. PG/MySQL work without it |
| Conflict with the existing `sql` extension (same language name) | Highlighting clash | Use distinct language names (`PostgreSQL`, `MySQL`, `Oracle SQL`). Also attach the LSP to `SQL` if V1 allows |
| Extension registry review/policies (binary downloads) | Publishing delay | Follow existing LSP-extension patterns, use an OSI licence, and keep the release pipeline reproducible |
| Large results memory | Crash | Server-side cursors, a windowed cache and caps |
| Multi-process state consistency (LSP, TUI, MCP, CLI) | Bugs | A single daemon owns all state. The others are stateless clients |

## 5. Quality
- Unit: lexer/splitter/completion/DML golden tests per dialect (`insta`).
- Integration: testcontainers for PG, MySQL, MariaDB and Oracle Free in CI.
- LSP: scripted protocol tests (`lsp-types` + an in-memory transport).
- TUI: `ratatui` `TestBackend` snapshot tests for each tab in 80×24 and 160×48.
- E2E: manual checklist in Zed (stable + preview channel) per release.
