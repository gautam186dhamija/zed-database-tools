# Phase 0 — manual checks in Zed (about 10 minutes)

These need a person looking at the editor. Record yes/no for each in [ADR-002](adr/002-extension-capabilities.md).

## Setup
From the repository root (rerun the first command after code changes, then `zed-db daemon stop`):

```bash
cargo install --path crates/cli --root ~/.local --locked   # puts zed-db in ~/.local/bin
zed-db self-check
```

1. Quit Zed completely and start it again, so it sees `rustup` and `zed-db`.
2. Command palette → **zed: install dev extension** → select the `extension/` folder (not the repository root).
   The first build downloads the WASI SDK and the grammar, so give it a few minutes.
3. Open the **`playground/`** folder as a project. If Zed asks whether to trust it, its only settings file turns inlay hints on.
4. Open `demo.pgsql`.

## Checks

> From Phase 1, ▶ runs the statement for real. `playground/` expects the test server (`scripts/test-postgres.sh`), and checks 5–7 and 11 below reflect that.

Done on 2026-11-28 (Linux, Zed 1.25.2): the extension installs, check 4 shows ▶ buttons, and clicking ▶ on `SELECT 1` reached the daemon.
The inline status in check 2 only appears if `playground/` is opened as its own project, or inlay hints are on in your settings.

| # | Do this | Expected | Result |
|---|---------|----------|--------|
| 1 | Look at the language name (status bar) and colours | "PostgreSQL", keywords highlighted | |
| 2 | Look at the end of line 1 (V3) | `● database daemon 0.1.0` | |
| 3 | Type `SEL` on a new line | `SELECT` is offered as a keyword | |
| 4 | Look at the gutter (V2) | ▶ beside each statement, including the `UPDATE` inside `BEGIN … COMMIT` | |
| 5 | Click ▶ on the multi-line `SELECT` (V6) | A terminal shows that statement and its result table | |
| 6 | Select part of a statement, then run the action `editor: spawn nearest task` | Only the selection runs (record what happens if not) | |
| 7 | Edit a statement without saving, then click ▶ | The edited text runs, and the file gets saved | |
| 8 | Code actions (`alt-enter` in the JetBrains keymap) → **Database probe: open a generated file** (V4) | `probe.sql` opens | |
| 9 | Project symbol search (action `project symbols: toggle`), type `probe` (V5) | `database_tools_probe` is listed and opens `probe.sql` | |
| 10 | Open `demo.mysql` and `demo.pls` | Correct language, ▶ works | |
| 11 | Run `tail -5 "$(zed-db self-check \| sed -n 's/^daemon log: *//p')"` | Entries for your runs, with **no** SQL text | |
| 12 | Optional, V8: repeat checks 2 and 5 in an SSH remote project (`zed-db` installed on the remote) | Works the same | |

## If something fails
- Command palette → **zed: open log**, and **dev: open language server logs** → *Database Tools*.
- Run Zed with `zeditor --foreground` to see extension build errors.
- `zed-db daemon stop` resets the daemon. Do this after reinstalling the binary.

## Optional keybinding
```json
[{ "context": "Editor && (extension == pgsql || extension == mysql || extension == pls)",
   "bindings": { "ctrl-enter": "editor::SpawnNearestTask" } }]
```