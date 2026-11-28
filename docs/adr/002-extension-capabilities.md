# ADR-002 — What a Zed extension can actually do (Phase 0 spike)

- **Status:** Accepted, some runtime checks pending
- **Date:** 2026-11-28
- **Checked against:** Zed **1.25.2** (source tag `v1.25.2`), `zed_extension_api` 0.7.0
- **Supersedes** the parts of docs 01–06 listed under "Changes to the design".

## How each item was checked
- **Source**: read in Zed's source or docs. This shows the code path exists, not that it behaves well on screen.
- **Test**: exercised by an automated test in this repository. These do not run Zed.
- **Zed**: seen working in the running editor. Seen on Linux on 2026-11-28, from the user's report and the Zed and daemon logs. See [phase-0-checklist](../phase-0-checklist.md).

## Results (assumptions from [03-plan §2](../03-plan.md))

| # | Question | Result | Checked | In Zed |
|---|----------|--------|---------|--------|
| V1 | LSP for extension-defined languages | Yes (`languages` in the manifest). Attaching to another extension's `SQL` language was not examined, and `SQL` is not listed | Source | **yes**: server started for a PostgreSQL file |
| V2 | ▶ runnables with tagged tasks | Yes, and better than assumed: an extension language can ship its own **`tasks.json`** | Source; queries compiled against the grammar | **yes**: ▶ appears and runs the task |
| V3 | Inlay hints and refresh | Supported, but Zed has inlay hints **off by default** | Source; test (server side) | pending |
| V4 | `window/showDocument` | Yes, opens the file in the workspace | Source; test (server side) | pending |
| V5 | Workspace symbols | `workspace/symbol` is requested from language servers | Source; test (server side) | pending |
| V6 | Task variables | Yes. All `ZED_*` values are also **environment variables**. Rows and columns are 1-based | Source; test (simulated environment) | **partly**: file, language and cursor position resolved a one-line statement. Selection not tried |
| V7 | MCP server in the extension | Possible today, but **MCP server extensions are being deprecated** in favour of the MCP registry, and registry rules say an MCP extension provides only that | Source (docs) | not tried |
| V8 | Remote development | The headless host loads extension language servers. Whether tasks, download and daemon work remotely is **unknown** | Source (partial) | pending |
| V9 | Download a binary and make it executable | APIs exist, subject to the `download_file` capability. Release assets match what the extension asks for | Source; release files inspected | blocked: repository is private |
| V10 | Settings completion for our settings | **No.** The schema methods are not in API 0.7.0, the newest that stable Zed accepts | Source | n/a |

## New findings

1. **The extension ID cannot contain "zed".** It is now `database-tools`. Settings live under `lsp.database-tools`. The executable is still `zed-db`.
2. **Extension layout.** Zed builds the extension in its own directory and reads `<dir>/target/`, so `extension/` is a standalone crate outside the root Cargo workspace.
3. **▶ needs `zed-db` on `PATH` (open problem).** A static `tasks.json` can only name a command. It cannot point at the copy the extension downloads into its private directory. Code actions do not have this problem, because the language server runs them. Options for Phase 1:
   - (a) users install the binary on `PATH` themselves;
   - (b) `zed-db setup`, run by the user, links the downloaded binary into `~/.local/bin`;
   - (c) offer run actions only through code actions and code lenses (code lenses are off by default).
   Silently writing outside the extension's directory is not an option: registry rules forbid the extension doing it.
4. **Registry "no workarounds" and overlap rules.** Extensions must not misuse the API to work around its limits, and should not duplicate existing ones. `sql`, `postgres-language-server` and several database MCP servers already exist. Whether a TUI-based database tool is accepted is a reviewer's decision. Ask early, before investing in publishing.
5. **License required** in `extension/` before publishing. Done: Apache-2.0 (`extension/LICENSE`).
6. **Download integrity.** The design said the binary would verify its own checksum. That proves nothing, since a tampered binary can lie. API 0.7.0's `download_file` extracts archives itself, so the extension currently **does not verify downloads**. It relies on HTTPS and GitHub. The release workflow publishes `SHA256SUMS`. Revisit before the first public release.
7. **Grammar limits.** `tree-sitter-sql` loses ▶ buttons on statements **after a syntax error**, and does not parse Oracle PL/SQL. It has no `#` comment, which affects MySQL highlighting. Code actions based on our own splitter should be the reliable way to run statements.

8. **Windows handle inheritance.** The daemon inherited its starter's output pipes and kept them open until idle shutdown. Fixed in `client_core`, with a regression assertion that runs in CI.
9. **Linux requirement.** Release builds made on Ubuntu 22.04 need **glibc 2.34 or newer**. Older distributions, including likely remote-development servers such as Ubuntu 20.04, cannot run them. If they matter, build against an older glibc or with musl.

## Changes to the design
| Design said | Now |
|-------------|-----|
| Extension ID `zed-db`, settings `lsp.zed-db` | ID and settings key `database-tools` |
| `zed-db setup` writes `tasks.json` | Tasks ship inside the extension. Setup is only about `PATH` and optional keybindings |
| Data-source settings get JSON-schema completion | Not possible on stable. Ship docs and the `source add` wizard |
| Inlay hints carry status and run results | Same, but users must enable `inlay_hints`. Errors still arrive as diagnostics |
| Extension registers the MCP server via `context_server_command` | Not declared. Before E8, choose between publishing `zed-db mcp` to the MCP registry and documenting a `context_servers` setting. This affects tasks E8-02 and L01 |
| Binary self-verifies its checksum | Removed (finding 6) |
| Runnables on every statement, including blocks | Statements only, including those inside `BEGIN…COMMIT`. No ▶ on procedural blocks until E4-03 |
