# 04 — High-Level Design (Extension architecture)

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.

## 1. Context

```mermaid
flowchart LR
    dev([Developer]) --> zed[Zed editor]
    subgraph ext[zed-db extension - WASM, sandboxed]
        wasm[extension.wasm<br/>download + launch binary,<br/>pass settings]
    end
    zed --- wasm
    zed <-- LSP stdio --> lsp[zed-db lsp]
    zed <-- MCP stdio --> mcp[zed-db mcp]
    zed -- terminal / task --> ui[zed-db ui · TUI]
    zed -- task --> cli[zed-db run / console / export]
    lsp & mcp & ui & cli <-- local socket RPC --> dmn[zed-db daemon]
    dmn -->|TCP/TLS| pg[(PostgreSQL)]
    dmn -->|TCP/TLS/socket| my[(MySQL/MariaDB)]
    dmn -->|OCI via ODPI-C| ora[(Oracle)]
    dmn -->|SSH| bastion[Bastion]
    dmn --> kc[[OS keychain]]
    dmn --> cache[[~/.cache/zed-db<br/>catalog, DDL files, history]]
```

There is **one binary, several roles**. `zed-db` is a single executable, and its subcommand picks the role.
The daemon is started on demand by whichever client needs it first. It uses a per-user socket,
`$XDG_RUNTIME_DIR/zed-db/daemon.sock` (macOS: `~/Library/Caches/zed-db/daemon.sock`, Windows: named pipe `\\.\pipe\zed-db-<user>`).

### Remote development
Zed runs language servers on the remote host, so the extension downloads `zed-db` there, and the LSP starts the daemon
**on the remote host**, next to the database. Tasks and terminals also run remotely in remote projects, so `zed-db ui`
connects to the same remote daemon. Nothing special is needed (V8 must be verified).

## 2. Why a daemon?
Four kinds of processes need the same connections, transactions and result cursors:
- the LSP (inlay hints, diagnostics, code-action execution),
- the TUI (grid, editing, explorer),
- task-run CLI invocations (`zed-db run`),
- the MCP server (Agent).

A manual transaction started from `ctrl-enter` in the editor must be committed from the TUI, so state can't live in any one client.
The daemon owns it all, and the clients are stateless views. This also means a TUI crash or restart loses nothing.

## 3. Components

```mermaid
flowchart TB
    subgraph bin[zed-db binary]
        direction TB
        subgraph clients[Client roles]
            LSP[lsp<br/>tower-lsp-server]
            TUI[ui<br/>ratatui + crossterm]
            CLI[cli: run, console, export, source, setup]
            MCP[mcp<br/>rmcp]
        end
        CORE[client_core<br/>daemon connect/autostart, RPC client,<br/>settings loader]
        subgraph daemon[daemon role]
            RPC[RPC server + event bus]
            REG[SourceRegistry<br/>settings → configs]
            SES[SessionManager<br/>actors, tx, cursors]
            EXE[ExecutionManager<br/>runs, result windows, history]
            SCH[SchemaService<br/>introspection, cache, DDL files]
            EDT[EditService<br/>DML gen + apply]
            TUN[TunnelManager - russh]
            SEC[Secrets - keyring]
            DRV[Drivers: postgres / mysql / oracle]
        end
        SA[sql_assist<br/>lexer, splitter, classifier,<br/>completion, resolve, format]
        PROTO[proto<br/>types + messages]
    end
    WASM[extension crate - wasm32-wasip2]
    LSP & TUI & CLI & MCP --> CORE --> RPC
    LSP --> SA
    RPC --> REG & SES & EXE & SCH & EDT
    SES --> DRV & TUN & SEC
    EXE --> SA
    SCH --> DRV
```

| Component | Responsibility |
|-----------|----------------|
| `extension` (WASM) | Implements `zed::Extension`: `language_server_command` (find/download binary → `zed-db lsp`), `language_server_workspace_configuration` / `initialization_options` (forward `lsp.database-tools.settings`), `context_server_command` (`zed-db mcp`). It also ships languages, grammars, query files and snippets |
| `proto` | Serde types and RPC messages, shared by all roles |
| `client_core` | Connect to the daemon (autostart with `zed-db daemon --detach`, wait for socket), version handshake, request/notify API, subscriptions |
| `daemon` | All state and I/O. Tokio multi-thread runtime. Exits after 10 min with no clients and no open transactions |
| `drivers` | `tokio-postgres`, `mysql_async`, `oracle` (ODPI-C, blocking thread per session) behind one `Driver` trait |
| `sql_assist` | Pure-Rust, dialect-aware analysis used by the LSP (completion, diagnostics) and the daemon (splitting, classification, safety) |
| `lsp` | Maps editor features to daemon + `sql_assist`. Keeps an in-memory document store and a catalog snapshot per attached source |
| `ui` | TUI "panel": Results, Output, Plan, History, Sessions, Explorer tabs; data editing; dialogs |
| `cli` | `run` (fire-and-forget execute), `console` (create attached scratch file and `zed` it), `export`, `source add/test/list/import`, `setup` (write tasks/keymap snippets) |
| `mcp` | Agent-native surface: schema summaries/search/join paths, validated read-only queries, explain, UI context, history, and `propose_change` with human approval. See [06](06-read-only-and-agent-native.md) |
| `daemon: AccessGuard` | Read-only enforcement: statement guard + server-level session read-only. Reports strength |
| `daemon: AgentPolicy` | Per-source agent access level, allow/deny lists, masking, cost guard, budgets, approvals queue, audit log |

## 4. Configuration flow
1. The user edits `lsp.database-tools.settings` in `settings.json` (user or project).
2. Zed hands the settings to the LSP via `workspace/configuration` / `didChangeConfiguration`. The extension's
   `language_server_workspace_configuration` returns `LspSettings::for_worktree("database-tools", worktree).settings`.
3. The LSP pushes `RegisterSources { workspace_root, sources, origin }` to the daemon.
4. The TUI, CLI and MCP don't get settings from Zed, so they ask the daemon for the sources registered for `--workspace <root>`.
   If the daemon has none yet (LSP not started), `client_core` parses Zed's settings files itself (JSONC):
   `~/.config/zed/settings.json` plus `<root>/.zed/settings.json`. **Zed settings stay the single source of truth.**
5. Secrets are never in settings. Resolution order is env reference → keychain (`zed-db/<source-id>`) → pgpass/wallet → interactive prompt.
   An LSP-initiated connect that needs a prompt shows a diagnostic "password required" with code action "Enter password in terminal…",
   which runs `zed-db source login <id>` as a task.

## 5. Key flows

### 5.1 Run statement (▶ or `ctrl-enter`)
```mermaid
sequenceDiagram
    participant Z as Zed
    participant T as zed-db run (task)
    participant D as daemon
    participant L as zed-db lsp
    participant U as zed-db ui (terminal)
    Z->>T: spawn task with $ZED_FILE $ZED_ROW $ZED_SELECTED_TEXT
    T->>D: Execute{file, row, selection, workspace}
    Note over D: read buffer text — from LSP doc store (unsaved edits!) else disk
    D->>D: split → statement at row, classify, safety checks
    alt needs confirmation / params / password
        D-->>T: Prompt{...}
        T->>T: render prompt in its terminal (reveal)
        T->>D: PromptReply
    end
    D-->>T: Accepted{exec_id}
    T-->>Z: exit 0 (task hides)
    D->>U: ResultSetStarted / Rows / Finished (event bus)
    D->>L: ExecutionFinished{file, range, summary, error?}
    L-->>Z: inlayHint/refresh + publishDiagnostics
```
**Unsaved buffers:** the LSP forwards `didOpen`/`didChange` text to the daemon's `DocumentMirror` (debounced 50 ms), so a run
always executes what the user sees even before saving. The LSP and CLI identify the document by path.

### 5.2 Run via code action
`cmd-.` → "Run statement" → `workspace/executeCommand zed-db.run {uri, range}` → LSP → daemon `Execute`. Results go to the TUI
(the TUI is auto-opened only via tasks. If none is open, the LSP shows a hint diagnostic "open results: ctrl-alt-r"
plus a hover summary of the first 10 rows).

### 5.3 Completion
LSP `textDocument/completion` → `sql_assist::complete(text, offset, dialect, &CatalogSnapshot)`. It runs fully in the LSP process
against a catalog snapshot fetched from the daemon on attach and refreshed on `CatalogUpdated` events. **No database round trip per keystroke.**

### 5.4 Edit data (TUI)
TUI keeps pending changes locally → `GenerateDml` (preview) → `ApplyChanges` → per-row results → refresh rows.
Data is edited in the session that is attached to the TUI tab's result set. In manual tx mode the edits join the open transaction.

### 5.5 Introspection
Connect → `SchemaService` runs dialect catalog queries (streamed, incremental via change markers) → writes `catalog.msgpack` and
regenerates changed DDL files → emits `CatalogUpdated{source, changed_objects}` to all clients.

## 6. Data & storage

| Data | Location |
|------|----------|
| Data source definitions | Zed `settings.json` → `lsp.database-tools.settings.data_sources` |
| Secrets | OS keychain (`keyring` crate: macOS Keychain, Secret Service/KWallet on Linux, Windows Credential Manager) |
| Catalog cache | `~/.cache/zed-db/catalog/<fingerprint>.msgpack` |
| DDL files (go-to-definition targets) | `~/.cache/zed-db/ddl/<source>/<schema>/<kind>/<name>.sql` (begin with `-- zed-db: source=… generated`) |
| Consoles | `~/.local/share/zed-db/consoles/<source>/console-N.sql` |
| History | `~/.local/share/zed-db/history.sqlite` (`rusqlite`) |
| Logs | `~/.local/state/zed-db/{daemon,lsp}.log` (redacted). LSP stderr also shows in Zed's language server log |

(Platform equivalents come from the `directories` crate.)

## 7. Security
- The daemon socket is user-only (0600 / pipe ACL), and every connection must authenticate with a random token in `~/.local/state/zed-db/token` (0600).
- `SecretString` is redacted in logs and zeroized on drop.
- Read-only connections are enforced in two layers: the daemon statement guard (fails closed) plus the server session read-only mode
  (PG, MySQL; Oracle per-transaction `SET TRANSACTION READ ONLY`). See [06 §1](06-read-only-and-agent-native.md).
- Prod sources: connect read-only by default. DML/DDL from **any** client requires an interactive confirmation.
- Agents: separate read-only sessions by default, masked results, cost/row/time budgets. Writes only via `propose_change` → dry-run → human approval
  in the TUI. Agents can never approve. Every agent call goes to an append-only audit log. See [06 §2](06-read-only-and-agent-native.md).
- SSH uses known_hosts verification and fails closed. TLS verify is on by default for non-localhost.
- Binary download: **not verified yet** beyond HTTPS from GitHub (ADR-002 finding 6).

## 8. Non-functional requirements

| NFR | Target |
|-----|--------|
| Completion latency | p95 < 30 ms on a 100k-column catalog |
| Run overhead (task spawn → first rows in TUI) | < 150 ms (task spawn dominates) |
| Daemon memory | < 150 MB with 100k-row window |
| TUI | 60 fps redraw, 80×20 minimum |
| Install | Under 1 min. Binary ≤ 30 MB compressed |
| Platforms | macOS, Linux, Windows (x64 + arm64 where Zed ships) |

## 9. Technology choices

| Concern | Choice |
|---------|--------|
| Extension | `zed_extension_api` (Rust → wasm32-wasip2) |
| LSP | `tower-lsp-server` (or `lsp-server` + `lsp-types` for sync control) |
| TUI | `ratatui` + `crossterm`, `tui-textarea` for inputs |
| MCP | `rmcp` (official Rust MCP SDK) |
| Daemon IPC | `interprocess` crate local sockets, length-prefixed MessagePack (`rmp-serde`) |
| Drivers | `tokio-postgres` (+rustls), `mysql_async`, `oracle` (ODPI-C, Instant Client at runtime) |
| SSH | `russh` |
| Secrets | `keyring` |
| History | `rusqlite` (bundled) |
| SQL grammar for highlighting | `tree-sitter-sql` (DerekStride) for PG/MySQL. Oracle uses the same grammar, with PL/SQL blocks highlighted via an injection fallback (P2: evaluate a PL/SQL grammar) |

## 10. Alternative considered: native Zed fork (see [ADR-001](adr/001-tui-for-results-and-explorer.md))
A native panel/grid built in a Zed fork (GPUI) would match DataGrip's UI more closely. It was rejected because the fork
would need ongoing rebases and couldn't be installed from the gallery. The daemon/driver/`sql_assist`/LSP layers are designed so that
a future native panel could replace only the TUI.
