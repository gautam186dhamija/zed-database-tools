# CLAUDE.md — the development bible

Read this before changing anything. The working rules in full (how to plan, commit, test and report) are in
[agents/zed-db-developer.md](agents/zed-db-developer.md). Read that file too if you were not started as that agent.
Edit that file: `.claude/agents/zed-db-developer.md`, where Claude Code loads it from, is a symlink to it.

## 1. The product
The database tools of IntelliJ Ultimate / DataGrip, in Zed, as an **installable extension**.

These decisions are made. Do not reopen them unless the owner does.
| Decision | Detail |
|---|---|
| **Extension only** | No fork of Zed and no patches to its source: that would be too hard to maintain |
| **TUI, for now** | Zed extensions cannot draw custom UI. Results and explorer run in Zed's terminal ([ADR-001](docs/adr/001-tui-for-results-and-explorer.md)) |
| **Zed's design language** | Use Zed's own surfaces where they can express a feature. The TUI uses only the 16 ANSI colours and default foreground and background, so it follows the theme ([UX](docs/02-ux-design-language.md)) |
| **Read-only mode** | Any connection can be opened read-only, and it is enforced, not advisory |
| **AI/agent native** | Agents are first-class users through machine interfaces, with safety on by default ([design](docs/06-read-only-and-agent-native.md)) |
| **Phase 1 databases** | PostgreSQL, MySQL/MariaDB, Oracle |
| **Licence** | Apache-2.0 |
| **Public later** | The repository is private only during development |

## 2. Where to look
| Question | Source of truth |
|---|---|
| What works today, and how it is used | [User guide](docs/user-guide.md), then [PostgreSQL](docs/postgresql.md), [MySQL](docs/mysql.md), [Oracle](docs/oracle.md), [Agents](docs/agents.md) |
| What is done, partly done or missing | [TASKS.md](TASKS.md): `[x]` done, `[~]` partly, `[ ]` not started |
| What the product should become | [Feature catalog](docs/01-feature-catalog.md), [plan](docs/03-plan.md) |
| Design | [HLD](docs/04-hld.md), [LLD](docs/05-lld.md), [read-only and agents](docs/06-read-only-and-agent-native.md) |
| Why it is built this way | [docs/adr/](docs/adr/) |
| What to check by hand in Zed | [Testing guide](docs/testing-guide.md), [Phase 0 checklist](docs/phase-0-checklist.md) |

**The design documents describe intentions, and parts are not built or were replaced.** Where they disagree with an
ADR, the ADR is right (for example, ADR-003 replaces the PostgreSQL read-only mechanism, and ADR-004 replaces the SSH
library). For current behaviour, trust the code and tests first.

Branch and pull request state changes often. Check it with `git branch -a` and `gh pr list --state all`; do not assume
`main` has the latest work.

## 3. Architecture
A thin WASM extension finds or downloads one native program, `zed-db`, which has several modes. The **daemon** is
shared by all the others and owns connections, SSH tunnels, transactions, the schema cache, results and history.

```
Zed ── extension (WASM) ──> zed-db lsp ─┐
Zed tasks (▶) ────────────> zed-db run ─┼── local socket ──> zed-db daemon ──> databases
Zed terminal ─────────────> zed-db ui ──┤
AI agents ────────────────> zed-db mcp ─┘
```

| Path | Responsibility |
|---|---|
| `extension/` | Manifest, languages, tasks, download and launch. **Not part of the Cargo workspace** |
| `crates/cli` | The `zed-db` program (package `zed-db-cli`): commands, running statements, terminal output. Also holds the end-to-end tests |
| `crates/proto` | Messages between daemon and clients (MessagePack frames), `PROTOCOL_VERSION`, paths |
| `crates/daemon` | Sessions, schema cache (`catalogs`), tunnels, results, history, COPY files |
| `crates/client_core` | Settings, access rules (`access`), project-source approval (`trust`), keyring (`secrets`), terminal-safe text |
| `crates/drivers` | PostgreSQL, MySQL, Oracle: execution, read-only sessions, catalog queries, TLS |
| `crates/sql_assist` | Lexer, statement splitter, read-only guard (`classify`), completion, parameters, explain. No network |
| `crates/lsp` | Language server |
| `crates/tui` | Results grid, explorer, history, export |
| `crates/mcp` | MCP server for agents: hand-written JSON-RPC over stdio |
| `playground/`, `scripts/` | Files for trying things in Zed; throwaway test servers |

Constraints from outside this repository:
- `zed_extension_api` is pinned to **0.7.0**, the newest that stable Zed accepts.
- The extension ID is `database-tools`: Zed's registry forbids "zed" in IDs.
- The grammar key must stay `sql`.
- What Zed lets an extension do is recorded in [ADR-002](docs/adr/002-extension-capabilities.md). **Check it, or Zed's
  source, before designing a feature around an editor capability.**
- Release asset names must match between `.github/workflows/release.yml` and `release_asset` in `extension/src/lib.rs`.
- The extension takes only **full** releases. Tags with a suffix such as `-rc.1` become pre-releases, which it ignores.

## 4. Safety invariants
A change that weakens one of these is a bug, even if every test passes. Do not change one without telling the owner.

**Read-only** ([ADR-003](docs/adr/003-read-only-enforcement.md), [ADR-005](docs/adr/005-oracle-read-only.md))
- Two layers: the guard in `sql_assist::classify` **and** the server's own read-only mode. Neither is enough alone.
- The guard fails closed: what it does not recognise as reading is refused.
- One command per run. On PostgreSQL every statement is prepared and wrapped in a read-only transaction that is rolled
  back. A read-only transaction alone does **not** stop `COPY … TO PROGRAM`.
- Oracle read-only prevents mistakes, not a hostile function. Never describe it as a guarantee.
- A file's `-- zed-db:` header can only make access **stricter**. Lifting a read-only default takes a command-line flag
  and a person confirming in a terminal (`client_core/src/access.rs`).
- Say what read-only does not cover. The only guarantee is a database account without the rights.

**Untrusted input**
- Text from a database goes through `safe_text` before it reaches a terminal.
- A project's settings are untrusted. Its data sources need approval, and any change to one asks again.
- Never take a local file path from SQL. `COPY` files are named by the person.
- Fill in parameters **before** the guard and the confirmations, so they judge what will run.

**Secrets**
- No passwords in settings files, command arguments, logs or history.
- A saved password is tied to driver, user, server, database and SSH route, never to a source's name.
- History keeps statements as written, never the values typed for parameters.
- Do not weaken TLS or SSH host-key checks to make something work.

**Agents**
- No source is open to agents unless settings say so. Opening a project's source is part of what a person approves.
- Agents are read-only, one statement per call, in their own sessions, with row and time ceilings. The daemon refuses
  writes from an MCP connection as well as the MCP server.
- No agent-facing tool may approve anything.
- Nothing is masked yet. Keep saying so wherever agent access is explained, until masking exists.

**Transactions**
- Do not hide, commit or roll back a user's transaction behind their back. Restarting the daemon rolls open
  transactions back, so check `zed-db daemon status` first.

## 5. Code conventions
- Rust 2024, minimum **1.89**. `unsafe_code` is denied. `unwrap` is denied outside tests.
- Match the surrounding code. Comments say **why**, briefly, in plain English. Module comments say what the module is for.
- Error messages say what happened and what the user can do next.
- Settings reject unknown keys. A mistyped safety setting must never be silently ignored.
- Bump `PROTOCOL_VERSION` (`crates/proto/src/lib.rs`) for any incompatible message change.
- Prefer a few well-understood dependencies. Explain a new one, and record a significant choice in an ADR.
- A dialect difference belongs in that dialect's driver or classifier. Do not assume PostgreSQL behaviour elsewhere:
  verify against a real server.
- `crates/lsp/src/probes.rs` is temporary Phase 0 code, to be deleted during epic E5.

## 6. Build, test, install
Needs Rust 1.89+ from `rustup`, the `wasm32-wasip2` target and a C compiler. Database tests need Docker; Oracle tests
also need Oracle Instant Client ([setup](docs/oracle.md)).

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test

# The extension is separate, so the commands above do not cover it.
(cd extension && cargo fmt --check \
  && cargo clippy --target wasm32-wasip2 -- -D warnings \
  && cargo build --release --target wasm32-wasip2)
```

**Database tests are skipped, and still reported as passing, unless their variables are set.** A green `cargo test`
alone says nothing about a database. Start the servers and load the variables each script prints:
```bash
eval "$(scripts/test-postgres.sh)"
eval "$(scripts/test-ssh.sh)"        # after PostgreSQL
eval "$(scripts/test-mysql.sh)"      # ZDB_TEST_MYSQL_IMAGE=mysql:5.7 or mariadb:11
eval "$(scripts/test-oracle.sh)"     # the first start takes minutes
cargo test -- --nocapture            # look for "skipped:" lines
```
On Linux, the Oracle driver tests also need `LD_LIBRARY_PATH` set to the Instant Client folder.
Each script **replaces** the container of the same name. Check that nothing else is using it.

Install for use in Zed:
```bash
zed-db daemon status                 # stop and ask if it shows "transaction open"
cargo install --path crates/cli --root ~/.local --locked --force
zed-db daemon stop
```
Then, in Zed: **zed: install dev extension** (or rebuild it), and choose `extension/`.

To try the TUI without Zed, drive it in `tmux`. Keep tests away from the owner's own settings and state:
`ZED_DB_USER_SETTINGS` points at another user settings file, and `ZED_DB_HOME` at another state folder. Keep that
folder's path short, because it holds a Unix socket.

**CI** (`.github/workflows/ci.yml`) runs on pull requests and pushes to `main`: Linux, macOS and Windows builds,
PostgreSQL 14 and 17, MySQL 5.7 and 8.4, MariaDB 11, Oracle, and the extension. Windows and older servers catch things a
local Linux run will not.

**Timing in tests:** the schema loads in the background, and CI is slower than a laptop. Wait for the whole expected
state, not for the first sign of it. A test that fails only sometimes may be showing a real race in the program, as
one on Oracle did.

## 7. Definition of done
- [ ] The behaviour meets the task's acceptance criteria in `TASKS.md`, or the gap is written there.
- [ ] Tests cover it, including the refusal and failure paths. For a safety rule, the test fails without the rule.
- [ ] Format, clippy and tests pass for the workspace **and** the extension.
- [ ] Behaviour on a database was verified against a real server of that kind.
- [ ] The user guide, the database's guide and the testing guide are updated. A decision has an ADR.
- [ ] `TASKS.md` status is honest: `[x]` only when every criterion is met.
- [ ] What was not tested is said plainly, especially anything not yet tried inside Zed or with a real MCP client.
- [ ] Nothing private or secret is in the files, commit message or pull request text.
