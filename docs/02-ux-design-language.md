# 02 — UX: Zed's Design Language, within the Extension API

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.

An extension cannot draw GPUI UI. "Following Zed's design language" therefore means two things:
1. **Use Zed's own surfaces** for everything they can express: completion menu, hover popovers, code-actions menu,
   project-symbols picker, inlay hints, diagnostics, gutter runnables, tasks, terminal, settings JSON, Agent panel.
   Those surfaces automatically look and behave like the rest of Zed.
2. **Make the one custom surface, the TUI, feel like a Zed panel.** It uses the theme's ANSI palette
   (so it re-colours with every Zed theme), has minimal chrome, is keyboard-first with Zed-like bindings,
   and has a palette-style command menu.

## 1. Principles

| Zed principle | How we honour it |
|---------------|------------------|
| Keyboard-first | Every action is a task (bindable via `task::Spawn`) or a code action (`cmd-.`), and the TUI is fully keyboard driven |
| Minimal chrome | No ASCII-art boxes. Thin single-line separators, muted secondary text, one header line, one status line |
| Content first | Grid fills the terminal. Explorer is a toggleable left column (`cmd-b`-like `ctrl-b`) |
| Pickers | Code-actions menu as a chooser ("Attach data source → pg-local / mysql-stg / ora-prod"); project symbols for "go to object"; in-TUI fuzzy palette (`ctrl-p`) |
| Settings as JSON | Data sources in `settings.json` → `lsp.database-tools.settings`, so they live in Zed's own settings files |
| Text as the escape hatch | Generated DDL / DML / ALTER scripts open as regular Zed buffers |
| Theme fidelity | TUI uses only the 16 ANSI colours + default fg/bg, which Zed maps from the active theme's `terminal.ansi.*` tokens. No truecolour constants |
| Fonts | The terminal uses Zed's terminal (buffer) font, so the grid is monospace by design |

## 2. Surface map

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ Project panel │ orders.sql                                                            │
│  (Zed)        │  1   -- zed-db: source=pg-local schema=public     ● pg-local · PG 16 · auto  ← inlay hint (status)
│               │  2                                                                    │
│               │  3 ▶ SELECT o.id, c.name, o.total                  ← ▶ runnable (tasks)│
│               │  4     FROM orders o                                                  │
│               │  5     JOIN customers c ON c.id = o.customer_id   ← completion via FK  │
│               │  6    WHERE o.total > :min;      ✓ 1,204 rows · 38 ms  ← inlay hint     │
│               │  7                                                                    │
│               │  8 ▶ DELETE FROM ordrs;          ⚠ unknown table "ordrs"  ← diagnostic │
├───────────────┴──────────────────────────────────────────────────────────────────────┤
│ Terminal: zed-db ui                                                   (Zed terminal panel)
│  pg-local · app.public · auto-commit          Results  Output  Plan  History  Sessions  │ header line
│  orders(1)  customers 📌                                                               │ result tabs
│  where  total > 100                         order by  id desc            1–500 / 1,204 │ filter line
│  id   name           total     created_at                                             │ bold header
│  41   Ada Lovelace   120.00    2026-11-02 10:14:00                                    │
│  42   NULL           310.50    2026-11-02 10:15:12        ← yellow = modified cell     │
│  +    Grace Hopper    99.00    DEFAULT                    ← green = new row            │
│  2 pending · ctrl-s submit · ctrl-z revert · p preview           Σ 430.50 · n 2       │ status line
└──────────────────────────────────────────────────────────────────────────────────────┘
```

## 3. Editor surfaces (provided by the LSP)

| Surface | Behaviour |
|---------|-----------|
| **Header inlay hint** | On line 1 (the attachment comment), shows `● pg-local · PG 16 · public · auto-commit` or `tx open (3 stmts)`. Prod sources add a ` PROD` badge. Refreshes on state change via `workspace/inlayHint/refresh`. |
| **Statement result hints** | End-of-statement inlay: `✓ 1,204 rows · 38 ms`, `✓ 3 rows affected`, `■ cancelled`, `✗ 42P01`. The full error is a diagnostic at the server-reported position. |
| **Completion** | Columns show their type in the detail (`total  numeric(10,2)`), tables show their schema, and FK joins show `ON c.id = o.customer_id  (fk_orders_customer)`. Documentation pane shows DDL excerpt. |
| **Hover** | Markdown: object kind, qualified name, column table (top 20), comment, row estimate. For a table at cursor, it adds a code-action hint "Open data". |
| **Go to definition** | Opens a generated DDL file `~/.cache/zed-db/ddl/<source>/<schema>/<kind>/<name>.sql` (already attached, so you can edit and run an ALTER). |
| **Project symbols** (`cmd-t`) | `orders  table · public · pg-local`. Fuzzy over all connected sources. Picking one opens its DDL. |
| **Code actions** (`cmd-.`) | Context-sensitive: *Run statement* · *Run file* · *Explain* · *Open data in results* · *Commit* / *Rollback* (only when a tx is open) · *Attach data source… → one entry per source* · *Switch schema → …* · *Cancel* · *Generate SELECT/INSERT/UPDATE* · *Refresh schema* |
| **Diagnostics** | Unresolved table/column (warning). Execution errors (error). Missing Oracle Instant Client (info on header line, with a link to the setup docs). |
| **Formatting** | `editor: format` uses the LSP formatter. Keyword case and indentation come from settings. |

## 4. Runnables & keybindings

The extension ships the languages `PostgreSQL`, `MySQL` and `Oracle SQL`, each with a `runnables.scm` that tags each top-level
statement with `zed-db-statement`. The user adds the tasks once, through a generated snippet (`zed-db setup` prints and/or writes it):

```jsonc
// ~/.config/zed/tasks.json
[
  { "label": "zed-db: run statement", "tags": ["zed-db-statement"],
    "command": "zed-db", "args": ["run", "--file", "$ZED_FILE", "--row", "$ZED_ROW", "--selection", "$ZED_SELECTED_TEXT"],
    "use_new_terminal": false, "allow_concurrent_runs": false, "reveal": "never", "hide": "on_success" },
  { "label": "zed-db: results", "command": "zed-db", "args": ["ui", "--workspace", "$ZED_WORKTREE_ROOT"],
    "use_new_terminal": false, "allow_concurrent_runs": false, "reveal": "always" },
  { "label": "zed-db: new console", "command": "zed-db", "args": ["console", "--open"], "reveal": "never" }
]
```

```jsonc
// ~/.config/zed/keymap.json
[
  { "context": "Editor && (extension == sql || extension == pgsql)",
    "bindings": {
      "ctrl-enter":       ["task::Spawn", { "task_name": "zed-db: run statement" }],
      "ctrl-alt-r":       ["task::Spawn", { "task_name": "zed-db: results" }]
  } }
]
```
The `run` command is a thin client. It asks the daemon to execute and **returns immediately**. Results stream to the open
`zed-db ui` and to the editor via LSP inlay hints/diagnostics. If no UI is open, it opens one (`reveal`).

## 5. The TUI (`zed-db ui`): a Zed-styled panel

### 5.1 Layout
- **Header line:** `source · database.schema · tx-mode · RO` (left), tabs `Results Output Plan History Sessions Approvals Explorer` (right; active = bold + underline).
  The `RO` badge (blue) appears for read-only sessions, and `RO·guard` when only the daemon guard enforces it (Oracle). The Approvals tab shows a count badge when agent proposals are waiting.
- **Body:** the active tab. The Explorer can also be pinned as a left column (`ctrl-b`).
- **Status line:** context hints in muted colour (`dim`) plus aggregates and paging. It is never more than one line.

### 5.2 Visual tokens (ANSI → theme)
| Meaning | ANSI | Equivalent Zed token |
|---------|------|----------------------|
| Default text / background | default fg/bg | `terminal.foreground/background` |
| Muted / secondary, NULL | bright black (`dim`) | `text.muted` |
| Accent, selection, active tab | blue + reverse for selection | `accent` / `element.selected` |
| Added row | green | `version_control.added` |
| Modified cell | yellow | `version_control.modified` |
| Deleted row | red + strikethrough | `version_control.deleted` |
| Error | red | `status.error` |
| Prod source header | red bg on header only | — |
| Numbers | default, right-aligned | — |

### 5.3 Keybindings (mirror Zed defaults where they exist)
| Key | Action |
|-----|--------|
| `ctrl-p` | Command palette (fuzzy list of every TUI action) |
| `ctrl-b` | Toggle explorer column |
| `tab` / `shift-tab` | Next / previous result tab |
| arrows / `hjkl` (vim mode on) | Move cell. `shift` extends the selection |
| `/` | Quick search. `ctrl-f` focuses the WHERE filter |
| `enter` / `f2` | Edit cell. `esc` cancels. `ctrl-n` adds a row. `ctrl-backspace` deletes rows. `ctrl-d` sets NULL |
| `ctrl-s` / `ctrl-z` | Submit / revert pending changes. `p` previews the DML |
| `v` | Value viewer. `e` opens the value in Zed |
| `t` | Record (transposed) view |
| `y` / `Y` | Copy TSV / "Copy as…" menu |
| `ctrl-e` | Export… |
| `ctrl-c` | Cancel the running query (a second press closes the UI) |
| `ctrl-k ctrl-c` / `ctrl-k ctrl-r` | Commit / rollback (manual tx) |
| `c` / `R` (explorer) | Connect / connect **read-only** |
| `ctrl-k ctrl-o` | Toggle session read-only ⇄ read-write (RO→RW asks for confirmation) |
| `ctrl-g` | "Ask agent about this": copy SQL + error/plan + selected rows (masked) + schema summary for the agent |
| `a` / `r` / `e` (Approvals tab) | Approve / reject / edit an agent's proposed change |

### 5.4 Dialogs inside the TUI
- These are centred, single-border overlays with a title and `enter` confirm / `esc` cancel, like Zed's modals.
- **Prod / unsafe confirmation:** `Run DELETE without WHERE on ora-prod (PROD)?  type the source name to confirm`.
- **Parameters:** one input per `:name` / `?`, with remembered values.
- **Password prompt:** masked, with "remember in keychain [y/N]".

## 6. Settings shape

```jsonc
// settings.json (user) or .zed/settings.json (project)
{
  "file_types": { "PostgreSQL": ["pgsql", "**/db/pg/**/*.sql"], "Oracle SQL": ["pls", "pks", "pkb"] },
  "lsp": {
    "database-tools": {
      "settings": {
        "results": { "page_size": 500, "null_display": "NULL" },
        "execution": { "confirm_dml_without_where": true, "on_error": "ask" },
        "attachments": { "migrations/**/*.sql": "pg-local" },
        "oracle": { "instant_client_path": "/opt/oracle/instantclient_23_5", "dbms_output": true },
        "data_sources": {
          "pg-local": { "driver": "postgres", "host": "localhost", "port": 5432, "database": "app", "user": "app",
                        "password": { "store": "keychain" }, "color": "dev",
                        "ssh": { "host": "bastion.example.com", "user": "deploy", "auth": "agent" } },
          "mysql-stg": { "driver": "mysql", "url": "mysql://app@stg-db:3306/shop", "color": "test" },
          "ora-prod":  { "driver": "oracle", "tns_alias": "PRODDB", "user": "APP_RO", "color": "prod", "read_only": true }
        }
      }
    }
  },
  "context_servers": { "database-tools": { "settings": { "allow_writes": false } } }
}
```

## 7. Design review checklist
- No hard-coded RGB in the TUI. Check it in at least One Dark, One Light, Ayu Light/Dark, Gruvbox and a high-contrast theme.
- Every TUI action is in `ctrl-p` and shows its binding.
- Inlay hints stay ≤ 40 characters, with detail in hover/diagnostics.
- Code-action titles are sentence case, start with a verb, and end in "…" when they open a further choice (Zed's convention).
- The TUI is usable at 80×20 terminal size, and the explorer column auto-hides below 100 columns.
