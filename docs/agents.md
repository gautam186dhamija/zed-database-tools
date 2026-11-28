# Using zed-db from AI agents (MCP)

`zed-db mcp` lets an agent list your databases, look up their structure and run **read-only** queries.

**Not yet:** data masking, writes through your approval,
an audit log, and setup from inside the Zed extension. **Not yet tried** with Zed's agent, Claude Code or any other
real client: it is tested with a test client that speaks the protocol.

## 1. Open a data source to agents
No source is open until you say so. In your Zed settings:
```jsonc
"reporting": {
  "driver": "postgres", "host": "db.internal", "database": "sales", "user": "agent_reader",
  "password": "keychain",
  "agent": { "enabled": true, "max_rows": 100, "timeout_s": 30 }
}
```
`max_rows` (default 100, at most 500) and `timeout_s` (default 30, at most 300) are ceilings: an agent can ask for
less, never more.

**What the agent reads is sent to its language model.** Nothing is masked yet. Open only sources whose data may go
there.

- The password must come from `"keychain"` (saved with `zed-db password set --source reporting`) or
  `{"env": "VARIABLE"}` set for the MCP server. An agent cannot be asked for one.
- A source from a project's settings also needs your approval, which running any statement with it from a terminal
  asks for. Opening an approved source to agents asks again.

## 2. Register the server
Run it from the project folder, or pass `--project /path/to/project`.

Zed (`settings.json`):
```jsonc
"context_servers": { "database-tools": { "command": "zed-db", "args": ["mcp"] } }
```
Claude Code:
```bash
claude mcp add database-tools -- zed-db mcp
```

## Tools
| Tool | What it does |
|---|---|
| `list_sources` | The sources opened to agents, and whether each can be used |
| `get_schema_summary` | Tables and views with columns, keys and comments, within `budget_tokens` (default 4000). `focus` puts the likeliest tables first; `schemas` and `tables` narrow it |
| `search_schema` | Names and comments holding every word given |
| `describe_object` | One table or view with indexes, constraints, triggers and the tables referring to it; or a function |
| `find_join_path` | The shortest chain of foreign keys between two tables, as `JOIN` clauses |
| `validate_sql` | Whether `run_query` would accept a statement. Does not connect, so it does not check names or syntax |
| `explain` | How the server would run one reading statement, without running it. Not for Oracle |
| `run_query` | Runs one read-only statement; returns up to `max_rows` rows as a table, long values cut |

The schema is read once and cached, shared with completion and the explorer. An agent passes `"refresh": true` to
read it again. It includes everything the database account can see, so **names and comments** go to the language
model too, even of tables the agent never queries.

## What protects your data
1. Only sources you opened are named. There is no way yet to open only some of a source's schemas or tables.
2. One statement per call. The [read-only guard](adr/003-read-only-enforcement.md) refuses writes, transactions,
   session settings and `COPY`.
3. Each query runs in the database's read-only mode, in a session of the agent's own: it cannot see or end your
   transaction. The daemon also refuses a write from any MCP connection.
4. Slow queries are cancelled, and cancelling in the agent cancels on the server.

The server logs no SQL, and an agent's results do not appear in your results grid. What an agent ran is in the
[history](postgresql.md#history), under its name. This is not an audit log: refused statements and schema lookups are
not in it.

## What does not
- **An agent that can run shell commands is not limited by any of this.** It can read your settings and do whatever
  your account can, including using `zed-db` or `psql` itself.
- Read-only has limits, mostly where a database function has effects of its own. They are **greater on
  [Oracle](oracle.md#read-only-mode)**, where such a function can write.
- Data can contain text written to mislead an agent. Results say they are data, which does not make a model obey.

**Use a database account with only the rights the agent should have.** It is the one protection that does not depend
on zed-db or the agent.
