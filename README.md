# Zed DB — Database Tools as an installable Zed extension

Goal: bring as much of the IntelliJ Ultimate / DataGrip database tooling to Zed as possible,
**as an installable extension with no Zed source changes**, in Zed's design language.
Phase 1 covers **PostgreSQL, MySQL and Oracle**.

**Using it?** Start with the [user guide](docs/user-guide.md).

| # | Document | What it answers |
|---|----------|-----------------|
| 1 | [docs/01-feature-catalog.md](docs/01-feature-catalog.md) | Every DataGrip/IntelliJ DB feature, the extension surface that delivers it, and its phase |
| 2 | [docs/02-ux-design-language.md](docs/02-ux-design-language.md) | How it looks and feels "the Zed way" within the limits of an extension |
| 3 | [docs/03-plan.md](docs/03-plan.md) | Phases, milestones, risks, assumptions to verify |
| 4 | [docs/04-hld.md](docs/04-hld.md) | High-level design: extension + native binary (daemon, LSP, TUI, MCP) |
| 5 | [docs/05-lld.md](docs/05-lld.md) | Low-level design: crates, protocol, drivers, LSP features, TUI, algorithms |
| 6 | [docs/06-read-only-and-agent-native.md](docs/06-read-only-and-agent-native.md) | Read-only connections (enforced 2 layers) and the agent-native design (MCP, policies, masking, approvals) |
| 7 | [docs/adr/](docs/adr/) | Architecture decision records. [ADR-001](docs/adr/001-tui-for-results-and-explorer.md) explains why a TUI for now |
| 8 | [docs/testing-guide.md](docs/testing-guide.md), [phase-0-checklist](docs/phase-0-checklist.md) | Manual checks to run in Zed |
| 9 | [TASKS.md](TASKS.md) | Backlog: epics → tasks with IDs, estimates, dependencies, acceptance criteria |

## Key decisions (TL;DR)

1. **A pure extension, installed from Zed's extension gallery.** No fork and no patches to Zed.
2. **Thin WASM extension + one native binary `zed-db`.** The WASM part uses the
   `zed_extension_api` to download the right `zed-db` release for the platform and launch it. The binary has four modes:
   - `zed-db daemon` holds connections, SSH tunnels, transactions and the schema cache. It is shared by everything below.
   - `zed-db lsp` is the SQL language server: schema-aware completion, hover, go-to-definition (DDL), diagnostics,
     inlay hints with run results, code actions (run, explain, commit, attach data source…), workspace symbols ("go to table") and formatting.
   - `zed-db ui` is a terminal UI (TUI) that runs in Zed's terminal panel and acts as the **Results / Explorer / Output / History** panel,
     with data editing. It uses the terminal's ANSI palette, so it follows the active Zed theme.
   - `zed-db mcp` is a context server, so the Zed Agent can browse schemas and run (read-only by default) queries.
3. **Zed-native glue.** ▶ buttons on each statement come from `runnables.scm` and tasks. Keybindings bind to tasks. Configuration lives in
   Zed's `settings.json` (`lsp.database-tools.settings`). "Pickers" are the code-actions menu and project-symbols search.
4. **Read-only connections.** Any connection can be opened or switched to read-only. Enforcement happens in the daemon's statement guard
   **and** on the server (session read-only). Prod sources and agents default to read-only.
5. **Agent-native.** Agents get first-class access through MCP and `--json` CLI: budgeted schema summaries, join-path finder, validated
   queries, the user's current result and errors as context. They work under a policy engine (read-only by default, masking, cost guard, budgets, audit),
   and writes go through **propose → dry-run → human approval** in the TUI.
6. **Remote development works.** Zed runs language servers on the remote host, so the daemon runs next to the database.
7. **Honest limits.** A native tree panel, an in-pane data grid, toolbar pills, coloured editor tabs and modal dialogs
   are not possible with today's extension API. Each one has an extension-native substitute (see catalog §K).
   If Zed ships a UI extension API later, the daemon and the LSP stay as they are and only the TUI gets replaced.

> ⚠️ The extension API evolves. Capabilities marked **[verify]** in the docs are checked in the Phase 0 spike (task P0-01)
> before any further work is committed.

## Development

Current state: **Phase 1, in progress**. ▶ runs a statement on **PostgreSQL** and shows the result in Zed's terminal,
with read-only mode, table and column completion, a results grid and a schema explorer. See [Using PostgreSQL](docs/postgresql.md). [MySQL and MariaDB](docs/mysql.md) work too, with completion and the explorer. [Oracle](docs/oracle.md) works too, with some limits listed in its guide. AI agents can query sources you open to them, read-only: [Agents](docs/agents.md).

Needs Rust 1.89+ installed through `rustup`, with the `wasm32-wasip2` target.

```bash
cargo test                                    # unit and end-to-end tests
cargo clippy --all-targets -- -D warnings
(cd extension && cargo build --release --target wasm32-wasip2)
cargo install --path crates/cli --root ~/.local --locked
```

Database tests are skipped unless a test server is running. With Docker:

```bash
eval "$(scripts/test-postgres.sh)" && cargo test
eval "$(scripts/test-mysql.sh)" && cargo test   # also the MySQL tests
docker rm -f zdb-test-pg zdb-test-mysql       # when done
```

| Path | Contents |
|------|----------|
| `extension/` | The Zed extension: manifest, languages, download and launch. Install this folder as a dev extension |
| `crates/cli` | The `zed-db` executable |
| `crates/daemon`, `crates/client_core`, `crates/proto` | Background process, its client, shared protocol |
| `crates/lsp`, `crates/sql_assist` | Language server, SQL analysis |
| `crates/drivers` | Database drivers: PostgreSQL, MySQL, Oracle |
| `crates/tui`, `crates/mcp` | Results grid, explorer and history; server for AI agents |
| `playground/` | Files for manual testing in Zed |

## License

[Apache License 2.0](LICENSE). Third-party material in the extension is listed in
[extension/THIRD_PARTY_NOTICES.md](extension/THIRD_PARTY_NOTICES.md).
