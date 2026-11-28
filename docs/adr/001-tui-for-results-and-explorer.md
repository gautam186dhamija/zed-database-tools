# ADR-001 — Use a TUI (in Zed's terminal) for the Results / Explorer UI, for now

- **Status:** Accepted
- **Date:** 2026-11-28
- **Deciders:** project owner
- **Revisit when:** Zed ships a supported UI/panel API for extensions (see "Triggers to revisit")

## Context

The goal is DataGrip-class database tooling in Zed (see [01-feature-catalog](../01-feature-catalog.md)), delivered as an
**installable extension** with no changes to Zed's source code. A fork would be hard to maintain and could not be installed from the extension gallery.

A database tool needs at least one rich interactive surface for:
- browsing a schema tree (explorer),
- viewing large result sets in a scrollable grid with paging, sorting and filtering,
- editing data (cells, row insert/delete, pending-change review, submit/revert),
- tabs for results, server output, query plans, history and sessions,
- confirmation prompts (prod writes, agent change approvals).

### What a Zed extension can do (as of Nov 2026)
Zed extensions are sandboxed WebAssembly modules that talk to Zed through a fixed API. They have **no access to GPUI**
(no window, no element tree, no rendering). They can contribute:

| Can contribute | Cannot contribute |
|----------------|-------------------|
| Languages, tree-sitter grammars, query files (highlights, outline, runnables) | Dock panels / side panels |
| Language servers (completion, hover, definitions, diagnostics, inlay hints, code actions, symbols, formatting) | Custom editor items (e.g. a data grid tab) |
| Themes, icon themes, snippets | Toolbar or status-bar items |
| Slash commands | Modals, dialogs, forms |
| Context servers (MCP) for the Agent | Custom inline blocks/widgets in the editor |
| Debug adapters (DAP) | Webviews (no HTML surface at all) |

A GUI extension API is being discussed but has **not shipped**:
- [RFC: Visual Extension API (Discussion #53403)](https://github.com/zed-industries/zed/discussions/53403): proposes sidebar panels, status-bar items and custom views rendered with GPUI.
- [UI modifications via extensions using GPUI (Discussion #48015)](https://github.com/zed-industries/zed/discussions/48015): asks for panels and table/grid components.
- [zed-industries/embedded_gpui](https://github.com/zed-industries/embedded_gpui): an experimental spike that runs GPUI inside WASM. It states nothing there is a supported API yet.

## Options considered

| # | Option | Pros | Cons |
|---|--------|------|------|
| A | **Fork Zed, build native GPUI panels** | Best UX. Identical to Zed's own panels | Violates the "no source change" requirement. Not installable from the gallery. Needs a weekly rebase on a fast-moving codebase. Users would have to switch editor builds |
| B | **Local web app in the browser** (daemon serves a localhost UI) | Full GUI freedom, rich grid widgets available | Lives outside Zed (context switch). Can't follow Zed's theme or keybindings. Extra security surface (local HTTP server, CSRF/auth) |
| C | **File-based output** (write results as CSV/Markdown and open them in Zed) | Pure Zed. Trivial to build | Read-only snapshots. No paging over large results, no editing, no live transaction state. Clutters the project |
| D | **Wait for the official GUI extension API** | Eventually the best extension UX | No timeline. Blocks the whole project. The API shape is unknown |
| E | **TUI in Zed's integrated terminal** ✅ | Runs **inside** Zed and docks like a panel (bottom dock or a center-pane tab). Uses the terminal's ANSI palette, which Zed maps from the active theme, so it follows every theme. Fully interactive: virtual scrolling over millions of rows, editing, tabs, overlays. Keyboard-first like Zed. Works in remote development (runs on the remote host). Zero changes to Zed | Not pixel-identical to native Zed panels (monospace cells, character-grid layout). Mouse support is more limited than GPUI. Launched via a task or keybinding rather than a dock button. Can't show images inline |

## Decision

**Option E: build the interactive surface as a TUI (`zed-db ui`, ratatui + crossterm) running in Zed's terminal.**
Use Zed's native surfaces everywhere else they suffice:
- **In the editor:** a language server for intelligence, inline run summaries, diagnostics and code actions; runnables for ▶ on each statement; tasks for keybindings.
- **For the Zed Agent:** a context server (MCP).

The TUI is **one replaceable client** of a daemon that owns all state. The daemon, drivers, `sql_assist`, LSP and MCP server
have no dependency on the TUI.

## Consequences

### Positive
- Ships as a normal extension from the Zed gallery, with no fork.
- Fully interactive data workflows (editing, transactions, approvals) are available in Phase 1.
- Theme-consistent by construction, as long as we only use ANSI colours (enforced by a lint test).
- The same TUI works in remote projects and in any terminal outside Zed (a bonus for SSH sessions).

### Negative / accepted trade-offs
- The look differs from native Zed panels. Mitigated by strict design rules ([02-ux-design-language §5](../02-ux-design-language.md)): minimal chrome, theme ANSI palette, Zed-like keys, `ctrl-p` palette.
- There's a one-time setup step for tasks and keybindings (`zed-db setup`). Code actions work without it.
- Some DataGrip affordances have no equivalent: coloured editor tabs for prod, a toolbar data-source picker, a status-bar item. Substitutes are listed in [01-feature-catalog §K](../01-feature-catalog.md).

### Design rules that follow from this decision
1. **No business logic in the TUI.** All state, policies, read-only enforcement and agent approvals live in the daemon. The TUI only renders and sends intents.
2. **Every TUI action also exists as a daemon RPC** (and therefore as CLI `--json` / MCP where it makes sense). This keeps a future native panel cheap.
3. **ANSI-only colours.** No `Color::Rgb`. Checked by test.
4. **Keys mirror Zed** where a Zed equivalent exists.

## Triggers to revisit
- Zed publishes a stable extension API for panels or custom views (track Discussions #53403 / #48015 and the extension API changelog).
- User research in M3 shows the TUI blocks adoption, and the team accepts a different trade-off (e.g. option B as a complement).

## Migration path when a GUI API ships
1. Implement a native panel client against the existing daemon RPC (task P3-E7).
2. Keep the TUI for terminal-only and remote use. Users choose with `"ui": "panel" | "terminal"`.
3. No change is needed to the daemon, drivers, LSP or MCP.
