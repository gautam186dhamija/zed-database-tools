# Install zed-db: instructions for an AI agent

You are installing **zed-db**, database tools for the Zed editor, on your user's computer. It has two parts you may
be asked for:
- **A.** the `zed-db` program, with the Zed extension;
- **B.** an MCP server that lets agents query databases **read-only**.

Both use the `zed-db` program, which you **download** from a GitHub release. Do not compile it. Only the Zed extension
(part A) needs Rust, because Zed compiles it on the user's computer.

Follow the steps in order. Run each check, and **stop and tell the user if one fails**.

```
REPOSITORY = gautam186dhamija/zed-database-tools
VERSION    = v0.2.0-alpha.1
DIRECTORY  = ~/.local/src/zed-database-tools      # source, for part A only
```
**This is an alpha release.** Tell the user before you install: parts are unfinished, many features have not been tried
inside Zed, and things may change or break. This guide installs exactly `VERSION`. The repository will be public; while
it is **private**, your user needs access to it.

The download steps are for Linux and macOS. **Windows is not covered: stop.**

## Rules
1. **Ask before** using `sudo`, installing system packages or Rust, or editing a shell profile or an editor's or
   agent's settings. Show the change first. Merge into settings files; never replace them. Zed's files allow comments:
   keep them.
2. **Never ask the user to give you a password**, and never write one into a file or a command. The user types it
   themselves.
3. **Never answer zed-db's own prompts for the user**: approving a project's data source, or typing a source name
   to allow writing. Do not get round them.
4. **Never open a data source to agents (`"agent"`) unless the user asks for that source by name** after reading the
   warning in step 7.
5. If you cannot get the release or the code, do not look for another copy or a download elsewhere. **Never install a
   file whose checksum does not match.**

## 1. Choose the download
```bash
uname -s -m
```
| It prints | `TARGET` |
|---|---|
| `Linux x86_64` | `x86_64-unknown-linux-gnu` |
| `Linux aarch64` or `Linux arm64` | `aarch64-unknown-linux-gnu` |
| `Darwin arm64` | `aarch64-apple-darwin` |
| `Darwin x86_64` | `x86_64-apple-darwin` |

Anything else: stop. The Linux x86_64 build needs glibc 2.34 or later. An older Linux system cannot run it; step 4
shows whether this one can.

## 2. Download and verify
Run these in one shell, with your `TARGET` in the second line. They use a new, empty folder.
```bash
tag=v0.2.0-alpha.1
asset=zed-db-TARGET.tar.gz
work=$(mktemp -d) && cd "$work" && echo "$work"
base=https://github.com/gautam186dhamija/zed-database-tools/releases/download/$tag
curl -fsSL --retry 3 -O "$base/$asset" && curl -fsSL --retry 3 -O "$base/SHA256SUMS"
```
**If `curl` reports 404,** the repository is probably private. Your user must be signed in with the GitHub CLI: check
with `gh auth status`, and if they are not, ask them to run `gh auth login` themselves. Then, in the same shell:
```bash
gh release download "$tag" --repo gautam186dhamija/zed-database-tools \
  --pattern "$asset" --pattern SHA256SUMS
```
If that fails too, the user lacks access or the release is gone. Stop.

Verify, in the same folder:
```bash
grep "  $asset\$" SHA256SUMS | sha256sum -c -        # macOS: ... | shasum -a 256 -c -
tar -tzf "$asset"
```
Success: the first prints `OK`, and the second prints only `zed-db`. The checksum comes from the same release, so it
catches a damaged download, not a release that someone has tampered with.

## 3. Install the program
If an older `zed-db` is installed, check it first:
```bash
zed-db daemon status
```
If a line says **`transaction open`**, stop and ask the user to finish it. Installing leads to restarting the
background process, which **rolls open transactions back**.

Then, in the download folder:
```bash
tar -xzf "$asset" zed-db
mkdir -p ~/.local/bin
install -m 755 zed-db ~/.local/bin/zed-db
~/.local/bin/zed-db daemon stop
```

## 4. Check the installation
```bash
~/.local/bin/zed-db --version
~/.local/bin/zed-db self-check
command -v zed-db
```
Success: the version is `zed-db 0.2.0-alpha.1`, and `self-check` ends with `daemon is not running` or
`daemon running: …`. A line saying Oracle Instant Client was not found is fine unless the user needs Oracle. An error
about a `GLIBC` version means this system is too old for the download: stop and tell the user.

`command -v` must print the full path of `~/.local/bin/zed-db`. If it prints another path, another copy comes first on
`PATH`: tell the user. If it prints nothing, `~/.local/bin` is not on `PATH`. Ask before adding it to the shell
profile. The Zed extension finds the program through `PATH`.

**For Oracle only:** the user must download Instant Client themselves, because Oracle's licence applies: follow
"Install Oracle Instant Client" in
<https://github.com/gautam186dhamija/zed-database-tools/blob/v0.2.0-alpha.1/docs/oracle.md>.

## 5. Part A: the Zed extension
Skip this if the user only wants the MCP server. **The release has no ready-built extension**, so this needs the source
and a Rust toolchain. The extension does not download an alpha release by itself; it uses the program you installed.

### Check what Zed needs
```bash
git --version
cc --version                  # a C compiler and linker
rustup --version
cargo --version               # 1.89 or later
rustup target list --installed | grep -x wasm32-wasip2
```
- **No `rustup`:** ask the user to install it from <https://rustup.rs> or their system's package manager. Zed needs
  Rust from `rustup` to build the extension.
- **Old Rust:** ask, then `rustup update stable`.
- **No `wasm32-wasip2`:** `rustup target add wasm32-wasip2`
- **No C compiler:** ask the user to install their system's build tools.

If the user does not want to install these, skip the rest of this step. The program and the MCP server work without
them, but Zed will not have ▶, completion or the tasks.

### Get the source of the same version
Start with plain `git`, which is all a public repository needs:
```bash
ghgit() { GIT_TERMINAL_PROMPT=0 git "$@"; }
```
Define it in the same shell as the commands that use it.

If `DIRECTORY` does not exist:
```bash
ghgit clone --depth 1 --branch v0.2.0-alpha.1 \
  https://github.com/gautam186dhamija/zed-database-tools.git ~/.local/src/zed-database-tools
```
If it already exists:
```bash
cd ~/.local/src/zed-database-tools
git status --porcelain        # must print nothing; otherwise stop and ask
ghgit fetch origin tag v0.2.0-alpha.1 && git checkout v0.2.0-alpha.1
```
Git says the checkout is a "detached HEAD". That is expected.

**If it fails asking to sign in** (`could not read Username`), or with "repository not found", the repository is
private. Check the user's GitHub CLI sign-in as in step 2. Then replace `ghgit` with this, which lets `git` read that
sign-in for one command without changing any configuration, and run the commands again:
```bash
ghgit() { GIT_TERMINAL_PROMPT=0 git -c credential.helper= \
  -c 'credential.helper=!f() { [ "$1" = get ] && gh auth git-credential get; }; f' "$@"; }
```
If it still fails that way, stop.

**If `git` hangs,** even after reporting that it is done, stop it after two minutes and retry once with `-4` (IPv4
only) after `clone` or `fetch`, for example `ghgit clone -4 --depth 1 …`. If it still hangs, stop and tell the user.

### The user installs it
You cannot do this step. Ask the user to:
1. Quit Zed completely and open it again.
2. Open the command palette, choose **zed: install dev extension**, and select
   `~/.local/src/zed-database-tools/extension` (give them the full path).
3. Wait for the first build, which takes a few minutes.

### Add the tasks to Zed's task list
The extension offers its **Database:** tasks only in PostgreSQL, MySQL and Oracle files. This adds them to Zed's own
`~/.config/zed/tasks.json`, so they work in every file. First show the user what it would do, with nothing written:
```bash
zed-db setup tasks --dry-run
```
Success: it lists the four tasks as `would add` (or `already there`, or `Nothing to do.`). If it reports an error about
`tasks.json`, stop and tell the user. Then ask the user to run `zed-db setup tasks` **in their own terminal** and answer
its question: it asks for their approval, so you cannot run it for them. It keeps everything already in the file,
comments included.

Keep `DIRECTORY`: the extension is built from it.

If it fails, ask them for the output of **zed: open log**.

## 6. Add a data source
Ask the user for: database type, host, port, database (for Oracle, the service name), user name, and whether it is
production. **Do not ask for the password.** Do not guess any of these.

With their agreement, merge this into Zed's user settings, `~/.config/zed/settings.json`. zed-db reads that file even
if Zed is not installed.
```jsonc
{
  "lsp": {
    "database-tools": {
      "settings": {
        "data_sources": {
          "NAME": {
            "driver": "postgres",          // or "mysql", "mariadb", "oracle"
            "host": "localhost",
            "port": 5432,
            "database": "app",
            "user": "app",
            "password": "keychain",
            "color": "prod"                // only for production: read-only by default
          }
        }
      }
    }
  }
}
```
Unknown keys are errors. Other settings, including TLS and SSH, are under "Quick reference" in the user guide (linked
in step 9). Without `tls`, a remote server must present a valid certificate. **Do not weaken `tls` to make a
connection work** without telling the user what it exposes.

Check it:
```bash
zed-db sources
```
Then ask the user to run this **in their own terminal** and type the password:
```bash
zed-db password set --source NAME
```

## 7. Part B: connect an agent (only if the user asks)
First tell the user, in these words or close to them:

> Whatever the agent reads from an opened database is sent to its language model, including the names and comments of
> every table the database account can see. Nothing is masked. An agent that can run shell commands is not limited by
> zed-db's rules. Use a database account that has only the rights the agent should have.

If they still want it, and name the source, add this inside that source:
```jsonc
"agent": { "enabled": true, "max_rows": 100, "timeout_s": 30 }
```
Its password must be `"keychain"` (saved in step 6) or `{ "env": "VARIABLE" }`. An agent cannot be asked for one.

Register the server with the client the user uses. Use the full path that `command -v zed-db` printed, and the
project folder whose `.zed/settings.json` should apply.

**Claude Code:**
```bash
claude mcp add database-tools -- /FULL/PATH/zed-db mcp --project /FULL/PATH/TO/PROJECT
```
**Zed** (`settings.json`):
```jsonc
"context_servers": {
  "database-tools": { "command": "/FULL/PATH/zed-db", "args": ["mcp"] }
}
```
**Other MCP clients** that use `mcpServers`:
```json
{ "mcpServers": { "database-tools": { "command": "/FULL/PATH/zed-db", "args": ["mcp", "--project", "/FULL/PATH/TO/PROJECT"] } } }
```
The server has been tested with a test client only, **not yet with these clients**. If registration fails, check the
client's own documentation for its current format.

## 8. Check the MCP server
This starts the server, performs the handshake and lists the sources agents may use. It reads no database.
```bash
printf '%s\n' \
 '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"install-check","version":"1"}}}' \
 '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
 '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
 | zed-db mcp
```
Success: two lines of JSON. The first names the server `zed-db`; the second lists tools including `list_sources` and
`run_query`.

Then, in the registered client (the user may need to restart it), call `list_sources`. Success: the source the user
opened is shown as `available, read-only`. If it says `unavailable`, tell the user the reason it gives.
`No data source is open to agents` means step 7 was not applied to settings this server reads.

A source from a **project's** settings must also be approved by the user, by running a statement or
`zed-db schema --source NAME` in their terminal.

## 9. Report to the user
Say, briefly:
- what you installed, where, and which `VERSION` (and that it is an alpha);
- every file you changed;
- which sources you added, and which are open to agents;
- what they still have to do (Zed extension, password, restarting a client);
- anything that failed or that you skipped.

How to use it:
<https://github.com/gautam186dhamija/zed-database-tools/blob/v0.2.0-alpha.1/docs/user-guide.md>.

## Uninstall
Only if asked. First `zed-db daemon status`, and stop if a transaction is open.
1. `zed-db password forget --source NAME` for each saved password (do this before removing the program).
2. `zed-db daemon stop`, then `rm ~/.local/bin/zed-db`.
3. Ask the user to remove the extension in Zed.
4. With their agreement, remove the settings and MCP registration you added, and then `DIRECTORY`, if you created it.
