# 05 — Low-Level Design (Extension architecture)

> **Phase 0 update:** where this document disagrees with [ADR-002](adr/002-extension-capabilities.md) (extension ID, tasks setup, settings completion, MCP distribution, checksums), ADR-002 is correct.

> Design-level Rust. Check exact `zed_extension_api` signatures against the version pinned in P0-01.

## 1. Repository layout

```
zed-db/
├── extension.toml
├── Cargo.toml                      # workspace
├── extension/                      # cdylib → extension.wasm (zed_extension_api)
│   └── src/lib.rs
├── languages/
│   ├── postgresql/  config.toml highlights.scm brackets.scm outline.scm indents.scm injections.scm runnables.scm
│   ├── mysql/       …same set…
│   └── oracle-sql/  …same set…
├── snippets/  postgresql.json mysql.json oracle-sql.json
├── crates/
│   ├── proto/          # types + messages
│   ├── sql_assist/     # lexer, splitter, classifier, completion, resolve, format
│   ├── drivers/        # Driver trait + postgres/mysql/oracle (features: pg, mysql, oracle)
│   ├── daemon/         # registry, sessions, executions, schema, edits, tunnels, secrets, rpc server
│   ├── client_core/    # daemon connection, autostart, settings loader
│   ├── lsp/
│   ├── tui/
│   ├── mcp/
│   └── cli/            # bin `zed-db` → dispatches subcommands
└── .github/workflows/  ci.yml (matrix DBs) release.yml (cross-build + checksums)
```

Dependency rules: `proto` ← all. `sql_assist` → `proto` only. `drivers` → `proto`. `daemon` → `drivers, sql_assist, proto`.
Client roles → `client_core, proto` (+ `sql_assist` for the LSP). The WASM crate depends **only** on `zed_extension_api` and `serde`.

## 2. Extension (WASM)

### 2.1 `extension.toml`
```toml
id = "zed-db"
name = "Zed DB — Database Tools"
version = "0.1.0"
schema_version = 1
authors = ["…"]
description = "PostgreSQL, MySQL and Oracle: schema-aware SQL, run queries, browse and edit data."
repository = "https://github.com/<org>/zed-db"

[grammars.sql]
repository = "https://github.com/DerekStride/tree-sitter-sql"
rev = "<pinned sha>"

[language_servers.zed-db]
name = "Zed DB"
languages = ["PostgreSQL", "MySQL", "Oracle SQL", "SQL"]   # "SQL" only if V1 allows

[context_servers.zed-db]
```

### 2.2 `extension/src/lib.rs`
```rust
use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

struct ZedDb { cached_binary: Option<String> }

impl ZedDb {
    fn binary(&mut self, id: &LanguageServerId, wt: &zed::Worktree) -> Result<String> {
        // 1. user override: lsp.database-tools.binary.path
        if let Some(p) = LspSettings::for_worktree("database-tools", wt).ok().and_then(|s| s.binary).and_then(|b| b.path) { return Ok(p); }
        // 2. on PATH (dev builds)
        if let Some(p) = wt.which("zed-db") { return Ok(p); }
        // 3. cached download
        if let Some(p) = &self.cached_binary { if std::fs::metadata(p).is_ok() { return Ok(p.clone()); } }
        // 4. download GitHub release asset for (os, arch)
        zed::set_language_server_installation_status(id, &zed::LanguageServerInstallationStatus::CheckingForUpdate);
        let rel = zed::latest_github_release("<org>/zed-db", zed::GithubReleaseOptions { require_assets: true, pre_release: false })?;
        let (os, arch) = zed::current_platform();
        let asset_name = asset_for(os, arch);           // e.g. zed-db-aarch64-apple-darwin.tar.gz
        let asset = rel.assets.iter().find(|a| a.name == asset_name).ok_or("no asset for platform")?;
        let dir = format!("zed-db-{}", rel.version);
        let bin = format!("{dir}/zed-db{}", if matches!(os, zed::Os::Windows) { ".exe" } else { "" });
        if std::fs::metadata(&bin).is_err() {
            zed::set_language_server_installation_status(id, &zed::LanguageServerInstallationStatus::Downloading);
            zed::download_file(&asset.download_url, &dir, zed::DownloadedFileType::GzipTar)?;
            zed::make_file_executable(&bin)?;
            // download integrity is an open item: ADR-002 finding 6
        }
        self.cached_binary = Some(bin.clone());
        Ok(bin)
    }
}

impl zed::Extension for ZedDb {
    fn new() -> Self { Self { cached_binary: None } }
    fn language_server_command(&mut self, id: &LanguageServerId, wt: &zed::Worktree) -> Result<zed::Command> {
        Ok(zed::Command { command: self.binary(id, wt)?, args: vec!["lsp".into()], env: wt.shell_env() })
    }
    fn language_server_workspace_configuration(&mut self, _id: &LanguageServerId, wt: &zed::Worktree) -> Result<Option<zed::serde_json::Value>> {
        Ok(LspSettings::for_worktree("database-tools", wt).ok().and_then(|s| s.settings))
    }
    fn language_server_initialization_options(&mut self, _id: &LanguageServerId, wt: &zed::Worktree) -> Result<Option<zed::serde_json::Value>> {
        Ok(Some(zed::serde_json::json!({ "worktree_root": wt.root_path() })))
    }
    fn context_server_command(&mut self, _id: &zed::ContextServerId, project: &zed::Project) -> Result<zed::Command> {
        // binary path: same cache dir; resolve without worktree
        Ok(zed::Command { command: self.cached_binary.clone().unwrap_or_else(|| "zed-db".into()), args: vec!["mcp".into()], env: vec![] })
    }
}
zed::register_extension!(ZedDb);
```
Note: `wt.shell_env()` passes `ORACLE_HOME`, `LD_LIBRARY_PATH`, `TNS_ADMIN` and similar to the binary, which the Oracle driver needs.

### 2.3 Language files
- `config.toml` (PostgreSQL): `name = "PostgreSQL"`, `grammar = "sql"`, `path_suffixes = ["pgsql", "psql"]`, `line_comments = ["-- "]`,
  `block_comment = ["/*", "*/"]`, `brackets`, `word_characters = ["_", "$"]`. MySQL adds `"# "` as a line comment.
  Oracle SQL: `path_suffixes = ["pls","pks","pkb","plb","pck","sql","trg","prc","fnc","pkg","spc","bdy","tps","tpb","vw"]`.
- `runnables.scm`: capture every top-level statement node and tag it `zed-db-statement`:
  ```scheme
  ((program (statement) @run) (#set! tag zed-db-statement))
  ```
  (Adjust to the grammar's node names. Oracle `/`-terminated blocks may parse as `ERROR` nodes, so the fallback is the LSP code action.)
- `outline.scm`: `CREATE TABLE/VIEW/FUNCTION/PROCEDURE … name` → outline items. Statements with a leading `-- name:` comment also become items.

## 3. `proto`

### 3.1 Core types
```rust
pub const PROTOCOL_VERSION: u32 = 1;
pub enum DriverKind { Postgres, MySql, Oracle }
pub struct SourceId(pub String);                       // settings key, scoped by workspace
pub struct SourceKey { pub workspace: PathBuf, pub id: SourceId }  // user-level sources use workspace = "~"

pub struct DataSourceConfig {
    pub key: SourceKey, pub driver: DriverKind, pub endpoint: Endpoint, pub user: Option<String>,
    pub password: PasswordSpec,                        // Keychain | Session | Never | Env(String) | PgPass | MySqlOptionFile
    pub ssl: SslConfig, pub ssh: Option<SshConfig>, pub options: SessionOptions,
    pub color: ConnColor,                              // Dev | Test | Prod | None
    pub group: Option<String>, pub schemas: SchemaFilter, pub driver_props: BTreeMap<String, String>,
}
pub enum Endpoint {
    Tcp { host: String, port: u16, database: Option<String> }, Url(String),
    UnixSocket { path: PathBuf, database: Option<String> },
    OracleTns { alias: String, tns_admin: Option<PathBuf> },
    OracleEzConnect { host: String, port: u16, service: OracleService },   // Service(String) | Sid(String)
}
pub struct SessionOptions { pub read_only: bool, pub auto_commit: bool, pub isolation: Option<IsolationLevel>,
    pub oracle_role: Option<OracleRole>, pub startup_sql: Option<String>, pub keep_alive_secs: Option<u32>,
    pub connect_timeout_secs: u32, pub statement_timeout_secs: Option<u32>, pub default_schema: Option<String> }
pub struct SecretString(String);                       // Debug → "***", zeroize on drop
```

### 3.2 Values & columns
```rust
pub enum Value { Null, Bool(bool), Int(i64), UInt(u64), Float(f64), Decimal(String), Text(String), Bytes(Vec<u8>),
    Date(NaiveDate), Time(NaiveTime), Timestamp(NaiveDateTime), TimestampTz(DateTime<FixedOffset>), Interval(String),
    Uuid(Uuid), Json(String), Array(Vec<Value>),
    Lob { kind: LobKind, len: u64, preview: Box<Value>, handle: Option<LobHandle> },
    Other { type_name: String, text: String } }
pub struct ColumnMeta { pub name: String, pub type_name: String, pub type_class: TypeClass,
    pub nullable: Option<bool>, pub source: Option<ColumnSource /* table, column, is_pk */> }
```

### 3.3 Catalog
```rust
pub struct Catalog { pub server: ServerInfo, pub databases: Vec<DatabaseNode> }
pub struct SchemaNode { pub name: String, pub objects: Vec<DbObject>, pub level: IntrospectionLevel, pub introspected_at: DateTime<Utc> }
pub struct DbObject { pub id: ObjectId, pub kind: ObjectKind, pub name: String, pub comment: Option<String>,
    pub detail: ObjectDetail, pub change_marker: Option<String>, pub status: ObjectStatus /* Valid | Invalid (Oracle) */ }
pub enum ObjectDetail { Table { columns: Vec<ColumnInfo>, pk: Option<Key>, uniques: Vec<Key>, fks: Vec<ForeignKey>,
                                indexes: Vec<IndexInfo>, checks: Vec<Check>, row_estimate: Option<u64> },
    View { columns: Vec<ColumnInfo> }, Routine { args: Vec<Arg>, returns: Option<String>, language: Option<String> },
    Sequence { .. }, Synonym { target: ObjectRef }, Trigger { table: ObjectRef, timing: String, events: Vec<String> }, Other }
```
Dialect mapping: MySQL "schema" is a database (one database node). Oracle schemas are users (default: current user + `schemas.include`).
PG has one session per database (no cross-db queries).

### 3.4 Daemon RPC
Framing is a `u32` big-endian length followed by a MessagePack `Envelope`.
```rust
enum Envelope { Hello { protocol: u32, token: String, client: ClientKind /* Lsp | Tui | Cli | Mcp */, workspace: Option<PathBuf> },
                Request { id: u64, body: Request }, Response { id: u64, body: Result<Response, RpcError> },
                Event { body: Event }, Subscribe { topics: Vec<Topic> } }
```

| Request | Payload → Response |
|---------|--------------------|
| `RegisterSources` | `{workspace, sources: Vec<DataSourceConfig>, settings: GlobalSettings}` → `{}` |
| `ListSources` | `{workspace}` → `Vec<SourceStatus>` |
| `TestSource` | `{key}` → `{server_version, latency_ms}` |
| `Connect` / `Disconnect` | `{key}` → `{server: ServerInfo}` |
| `DocumentSync` | `{path, version, text \| delta}` → `{}` (LSP mirror) |
| `Execute` | `{workspace, target: ExecTarget, source_override: Option<SourceKey>, params: Option<Vec<ParamValue>>, mode: Statement\|Selection\|File, origin: ClientKind}` → `Accepted{exec_id}` \| `NeedsPrompt{prompt}` |
| `PromptReply` | `{prompt_id, answer}` → same as Execute |
| `FetchMore` | `{result_set, n}` → `{}` (rows as events) |
| `GetRows` | `{result_set, range}` → `{rows}` (TUI window refill) |
| `Cancel` | `{exec_id \| session}` |
| `Commit` / `Rollback` / `SetTxMode` | `{session}` → `{tx_state}` |
| `GetCatalog` | `{key, since_rev}` → `{rev, catalog \| delta}` |
| `Refresh` | `{key, scope}` |
| `GetDdl` | `{key, object}` → `{path}` (DDL file written/refreshed) |
| `Explain` | `{target, analyze}` → `{plan: PlanNode, raw}` |
| `GenerateDml` / `ApplyChanges` | `{result_set, changes: Vec<RowChange>}` → `{statements}` / `{results: Vec<RowChangeResult>}` |
| `History` | `{key?, query?, limit}` → `Vec<HistoryEntry>` |
| `Sessions` | `{workspace}` → `Vec<SessionInfo>` |
| `Export` | `{result_set \| sql, format, path, opts}` → `{job_id}` (progress via events) |

`ExecTarget = { path: PathBuf, row: Option<u32>, selection: Option<String>, range: Option<Range> }`.
The daemon reads the text from `DocumentMirror` (LSP-provided). If the document is not mirrored, it reads the file from disk.

**Events** (topic-filtered): `SourceStatus`, `CatalogUpdated{key, rev, changed}`, `ExecutionStarted{exec_id, path, range, session}`,
`ResultSetStarted{exec_id, rs, columns, editable}`, `Rows{rs, offset, rows}`, `UpdateCount`, `ServerMessage{session, severity, text}`,
`StatementFinished{exec_id, stmt_idx, range, elapsed, summary, error}`, `ExecutionFinished{exec_id, tx_state}`, `TxStateChanged{session, state}`,
`PromptRequested{prompt}` (routed to the TUI if no CLI is waiting), `ExportProgress`.

## 4. Daemon internals

### 4.1 Startup & lifecycle
- `zed-db daemon [--detach]`: acquire the lock file `daemon.lock` (flock), create the socket with 0600 perms, write the token.
- `client_core::connect()`: try the socket. On failure, spawn `current_exe() daemon --detach` (setsid / `DETACHED_PROCESS`), then retry with backoff for up to 3 s.
- Version skew: on `Hello` with a different `protocol`, the daemon replies `Upgrade`. If no tx is open, the old daemon exits, and the client restarts the daemon from its own binary.
- Idle exit: no clients for 10 min **and** no open tx **and** no running executions.

### 4.2 Session actors
```rust
struct SessionActor { id: SessionId, source: SourceKey, kind: SessionKind /* Console(path) | Shared | Data | Introspection */,
    driver: Box<dyn DriverSession>, cancel: Arc<dyn CancelHandle>, rx: mpsc::Receiver<SessionCmd>,
    cursors: HashMap<ResultSetId, Box<dyn CursorStream>>, tunnel: Option<TunnelGuard> }
```
- One tokio task per session processes commands in order. Cancel bypasses the queue through the `cancel` handle.
- **Session per console file** (default): `(source, path)` → session. So `ctrl-enter` in `orders.sql` and the TUI tab for its result share a transaction.
- `single_session: true` in source config maps every file to one shared session.

### 4.3 Driver trait
```rust
#[async_trait]
pub trait Driver: Send + Sync {
    fn kind(&self) -> DriverKind;
    fn availability(&self) -> DriverAvailability;                 // Oracle: try load ODPI-C/libclntsh
    async fn connect(&self, cfg: &DataSourceConfig, secret: Option<&SecretString>, net: NetTarget)
        -> Result<(Box<dyn DriverSession>, Arc<dyn CancelHandle>, ServerInfo)>;
}
#[async_trait]
pub trait DriverSession: Send {
    async fn execute(&mut self, stmt: &PreparedStatement, fetch: FetchOpts, sink: &EventSink) -> Result<ExecOutcome>;
    async fn fetch_more(&mut self, rs: ResultSetId, n: usize, sink: &EventSink) -> Result<CursorState>;
    async fn commit(&mut self) -> Result<()>;   async fn rollback(&mut self) -> Result<()>;
    async fn set_options(&mut self, o: &SessionOptions) -> Result<()>;
    async fn drain_server_messages(&mut self) -> Result<Vec<ServerMessage>>;
    async fn ping(&mut self) -> Result<()>;
    fn tx_state(&self) -> TxState;
}
pub trait CancelHandle: Send + Sync { fn cancel(&self) -> BoxFuture<'static, Result<()>>; }
```

### 4.4 Per-dialect behaviour

| Concern | PostgreSQL (`tokio-postgres`) | MySQL (`mysql_async`) | Oracle (`oracle`, `spawn_blocking` thread per session) |
|---------|------------------------------|-----------------------|----------------------------------------------|
| TLS | rustls; libpq `sslmode` semantics | `SslOpts` | TCPS via wallet / sqlnet.ora |
| Cancel | `cancel_token().cancel_query()` | side connection `KILL QUERY <id>` | `Connection::break_execution()` |
| Server messages | `AsyncMessage::Notice` | `SHOW WARNINGS` when warnings > 0 | `DBMS_OUTPUT.ENABLE` + `GET_LINES` after each exec |
| Params | `$n` (UI `:name`/`?` rewritten) | `?` | `:name` |
| Cursors | portals (`bind` + `query_portal(n)`) inside a tx; in auto-commit, wrap a read in an implicit tx or fall back to bounded fetch | unbuffered `query_iter` stream (one open stream per connection, so it is fetched fully into a bounded spill file if another statement runs) | `ResultSet` with `fetch_array_size` |
| Explain | `EXPLAIN (FORMAT JSON[, ANALYZE, BUFFERS])` | `EXPLAIN FORMAT=JSON` / `EXPLAIN ANALYZE` (8.0.18+) | `EXPLAIN PLAN` + `DBMS_XPLAN.DISPLAY` + `PLAN_TABLE` |
| Read-only | `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY` | `SET SESSION TRANSACTION READ ONLY` | `SET TRANSACTION READ ONLY` + classifier guard |
| Tx tracking | ReadyForQuery status | `@@in_transaction` / statement class | statement class (DDL commits implicitly → warn) |
| Row key for edits | PK/unique → `ctid` (warn) | PK/unique → else read-only | PK/unique → `ROWID` |
| Startup | `application_name='zed-db'`, `search_path` | `SET NAMES utf8mb4` | `CURRENT_SCHEMA`, ISO NLS formats |
| Types | numeric→Decimal, jsonb→Json, arrays, bytea, interval, ranges→Other | DECIMAL, JSON, BIT, ENUM/SET→Text, zero-dates→Other | NUMBER→Int/Decimal, DATE→Timestamp, TSTZ, CLOB/BLOB→Lob, RAW, ROWID→Other |

**Spill file (MySQL):** MySQL allows only one open unbuffered stream per connection. If a second statement must run on a session with an open
stream, the remainder is drained into a temp MessagePack file capped by `results.max_spill_mb`, and later pages are served from it.

### 4.5 Execution pipeline
```
Execute → resolve source (override → header comment → attachments globs → error "not attached")
        → text = DocumentMirror.get(path) ?: fs::read(path)
        → spans = sql_assist::split(text, dialect)
        → pick spans (row → span containing row; selection → split(selection); file → all)
        → for each span: classify → safety (read-only? prod+write? DML w/o WHERE? Oracle DDL in tx?) → maybe Prompt
        → params = sql_assist::params(span); missing → Prompt (remembered per (path, name))
        → session = sessions.for_console(source, path)
        → driver.execute(...) streaming events; on error apply on_error policy (stop | continue | ask)
        → history.insert(...)
```

### 4.6 Result windows
```rust
struct ResultSet { id: ResultSetId, exec: ExecId, columns: Arc<[ColumnMeta]>, pages: LruMap<PageIdx, Arc<[Row]>>,
                   fetched: usize, exhausted: bool, cursor: Option<CursorRef>, editable: Option<EditTarget>, pinned: bool }
```
Limits: `max_rows_in_memory` (100k) per result set, with pages evicted LRU. Refetching evicted pages requires a re-run with OFFSET
(`requires_stable_order` is flagged to the TUI). The last 20 unpinned result sets are kept per workspace.

### 4.7 DML generation & apply
`RowChange = Insert{values} | Update{key, set} | Delete{key}`. Apply uses bind parameters only. Preview renders literals with dialect rules.
Quoting: PG `"x"`, MySQL `` `x` ``, Oracle `"X"`, used only when required. Each row runs under a savepoint (PG/Oracle; MySQL: `SAVEPOINT` in InnoDB),
`affected == 1` is enforced for ctid/ROWID keys, and failures are reported per row.

### 4.8 SSH tunnels
`russh` client with agent → key → password/passphrase (prompted via `PromptRequested`). `direct-tcpip` is bridged to an ephemeral
127.0.0.1 listener. One tunnel per source, ref-counted. Uses known_hosts verification.

### 4.9 Introspection queries (abridged)
- **PG:** `pg_namespace`, `pg_class` (relkind r,p,v,m,f,S + `xmin` marker), `pg_attribute` + `format_type`, `pg_constraint`, `pg_index` + `pg_get_indexdef`,
  `pg_proc` + `pg_get_function_identity_arguments`, `pg_trigger`, `pg_type`, `pg_extension`. DDL from `pg_get_viewdef`/`pg_get_functiondef`, and tables assembled daemon-side.
- **MySQL:** `information_schema.{SCHEMATA,TABLES,COLUMNS,STATISTICS,KEY_COLUMN_USAGE,REFERENTIAL_CONSTRAINTS,ROUTINES,PARAMETERS,TRIGGERS,EVENTS,VIEWS}`.
  DDL via `SHOW CREATE …`. Change marker `UPDATE_TIME/CREATE_TIME`. Batched per schema.
- **Oracle:** `ALL_USERS`, `ALL_OBJECTS` (`LAST_DDL_TIME`, `STATUS`), `ALL_TAB_COLUMNS`, `ALL_CONSTRAINTS`+`ALL_CONS_COLUMNS`, `ALL_INDEXES`+`ALL_IND_COLUMNS`,
  `ALL_PROCEDURES`, `ALL_ARGUMENTS` (lazy, level Full), `ALL_SYNONYMS`, `ALL_SEQUENCES`, `ALL_MVIEWS`, `ALL_*_COMMENTS`.
  DDL via `DBMS_METADATA.GET_DDL` (storage transforms off) and `ALL_SOURCE`. `DBA_*` when `use_dba_views`.
- Incremental: compare markers, and report drops by id set difference. Catalog `rev` increments per change.

### 4.10 DDL files
`GetDdl` writes `~/.cache/zed-db/ddl/<source>/<schema>/<kind>/<name>.sql`:
```sql
-- zed-db: source=pg-local schema=public generated=2026-11-28T10:00Z (read-only snapshot; edit & run an ALTER)
CREATE TABLE public.orders ( … );
```
Files are regenerated on `CatalogUpdated` for changed objects. LSP definitions and workspace symbols point here.

## 5. `sql_assist`

### 5.1 Dialect descriptor
```rust
pub struct Dialect { pub kind: DriverKind, pub keywords: &'static phf::Set<&'static str>, pub reserved: &'static phf::Set<&'static str>,
    pub ident_quote: (char, char), pub strings: StringRules /* PG E'' $tag$; MySQL backslash, ""; Oracle q'[ ]' */,
    pub comments: CommentRules /* MySQL '#', '-- ' needs space, /*! */ */, pub case_fold: CaseFold /* Lower | Upper | ServerDefined */,
    pub params: &'static [ParamStyle], pub blocks: BlockRules, pub functions: &'static [BuiltinFn] }
```

### 5.2 Lexer
An error-tolerant tokenizer (`Keyword|Ident|QuotedIdent|String|Number|Operator|Punct|Comment|Param|Whitespace|Unknown`). Unterminated
constructs run to EOF. It is fuzzed with `cargo fuzz` and is ≥ 200 MB/s on simple SQL.

### 5.3 Splitter (state machine)
| Dialect | Rules |
|---------|-------|
| All | `;` at depth 0 outside strings/comments ends a statement |
| PG | `$tag$…$tag$` opaque. `BEGIN ATOMIC … END` blocks. psql meta-commands (`\set`, `\i`) are skipped with a warning |
| MySQL | `DELIMITER x` changes the terminator. `BEGIN…END` inside routine/trigger/event bodies. `/*! … */` kept |
| Oracle | PL/SQL units (`CREATE [OR REPLACE] PROCEDURE/FUNCTION/PACKAGE [BODY]/TRIGGER/TYPE BODY`, `DECLARE`, `BEGIN`) end at a line with only `/`. Trailing `;` is stripped for SQL and kept for PL/SQL. SQL*Plus `SET SERVEROUTPUT ON/OFF` toggles DBMS_OUTPUT; other SQL*Plus commands are skipped with a warning |

Output: `Vec<StatementSpan { range, class, params }>`, incrementally recomputed from the first dirty statement.

### 5.4 Classifier
`Select | Insert | Update{has_where} | Delete{has_where} | Merge | Ddl | Tx | Plsql | Session | Other`. Used for safety, read-only and tx tracking.

### 5.5 Completion
1. A skeleton recursive-descent parser over the current statement builds the scope (FROM/JOIN items + aliases, CTEs, INSERT target, UPDATE target)
   and the expectation: `Keyword(set) | Schema | Relation{schema} | Column{qualifier, scope} | JoinCondition{left, right} | Function | Any`.
2. Candidates come from the `CatalogIndex` (case-folded name map, columns by table, FK graph both directions, fuzzy list) plus scope and dialect keywords/functions.
3. JOIN ON: FK pairs between the new relation and the in-scope relations first, then same-named columns.
4. Ranking: exact prefix > fuzzy score; in-scope columns > default-schema objects > other schemas > keywords.
5. Insert text is quoted when needed. `CompletionItem.kind`: Field (column), Class (table), Interface (view), Function, Module (schema), Keyword.
   `detail` = type / schema. `documentation` = markdown DDL excerpt.

### 5.6 Resolve / hover / diagnostics / format
- Resolve: identifier → alias/CTE/search_path → `ObjectRef` → DDL file location.
- Hover: markdown (kind, qualified name, columns table ≤ 20, comment, row estimate).
- Diagnostics P1: unresolved relation / qualified column (warning), only when that schema is introspected at level ≥ Columns.
- Formatter P1: keyword case, clause newlines, subquery indentation, comma style. Never touches strings, quoted identifiers or PL/SQL bodies.

## 6. LSP (`zed-db lsp`)

### 6.1 Capabilities
```
completionProvider{triggerCharacters: [".", " ", "(", ","]}, hoverProvider, definitionProvider, referencesProvider (P2),
documentSymbolProvider, workspaceSymbolProvider, documentFormattingProvider, documentRangeFormattingProvider,
codeActionProvider{codeActionKinds: ["source", "quickfix", "refactor"]}, executeCommandProvider{commands: [...]},
inlayHintProvider, documentHighlightProvider, signatureHelpProvider (P2), textDocumentSync: Incremental
```

### 6.2 State
```rust
struct Server { client: Client, daemon: DaemonClient, docs: DashMap<Url, Doc>,
                catalogs: DashMap<SourceKey, Arc<CatalogSnapshot>>, settings: ArcSwap<Settings>,
                run_marks: DashMap<Url, Vec<RunMark>> }       // statement range → summary/error, for inlay hints
struct Doc { text: Rope, version: i32, dialect: DriverKind, attachment: Option<Attachment>, spans: Vec<StatementSpan> }
struct Attachment { source: SourceKey, database: Option<String>, schema: Option<String>, from: AttachOrigin /* HeaderComment | Glob */ }
```

### 6.3 Attachment
- Header comment grammar (first 5 lines): `-- zed-db: source=<id> [database=<db>] [schema=<s>]`.
- Code action "Attach data source…" returns one `CodeAction` per source, each with a `WorkspaceEdit` that inserts/replaces the header line.
  (This makes the code-actions menu act as a picker.)
- Without a header, the `attachments` globs from settings are matched relative to the worktree root.

### 6.4 Commands (`workspace/executeCommand`)
`zed-db.run {uri, range|position, mode}`, `zed-db.explain`, `zed-db.cancel {uri}`, `zed-db.commit {uri}`, `zed-db.rollback {uri}`,
`zed-db.setTxMode {uri, auto}`, `zed-db.refresh {source}`, `zed-db.openData {source, object}` (runs `SELECT * … LIMIT page`),
`zed-db.generate {kind, object}` (returns a WorkspaceEdit inserting the SQL).

### 6.5 Inlay hints & diagnostics from executions
- The LSP subscribes to `StatementFinished` for paths it has open. Each one is stored as `RunMark{range (shifted through later edits), summary, error}`
  and followed by `workspace/inlayHint/refresh`.
- Hint label examples: `✓ 1,204 rows · 38 ms`, `✓ 3 affected`, `■ cancelled`, `✗ ERROR 42P01`. The header-line hint shows source · version · schema · tx.
- Errors are published as diagnostics with source `zed-db`, a code (SQLSTATE / ORA-xxxxx / MySQL errno) and the position mapped from the server offset.
- Marks are cleared when the statement text changes.

### 6.6 Workspace symbols
Query → fuzzy match over every connected source's catalog (cap 200) → `SymbolInformation{name, kind, containerName: "schema · source", location: DDL file}`.
The DDL file is generated lazily: the daemon `GetDdl` runs when the symbol is resolved, or eagerly for the top-N results.

## 7. TUI (`zed-db ui`)

### 7.1 Architecture
- `ratatui` + `crossterm`, with an event loop that merges key/mouse/resize events with daemon events on a tokio `select!`.
- `App { tabs: Vec<Tab>, active, explorer: Option<ExplorerState>, overlay: Option<Overlay>, status: StatusLine, workspace }`.
- `Tab = Results(ResultView) | Output | Plan(PlanView) | History | Sessions | Explorer`.
- Subscribes to topics for `--workspace`. A new `ExecutionStarted` focuses or creates a results tab unless the current one is pinned.

### 7.2 Grid rendering
- Virtual rows: viewport height − 4 chrome lines, with rows fetched via `GetRows` for the visible window ± 2 pages.
- Columns: width = clamp(max(header, p95 of sample widths via `unicode-width`), 4, 60), plus user resize (`<`/`>`) persisted per (source, table) in `~/.local/state/zed-db/ui.json`.
- Horizontal scroll uses column granularity, with a sticky row-number column.
- Styles use only `Color::Reset|Black..White|Indexed(0..15)` (lint test enforces this), so the colours follow Zed's terminal palette.
- Cell formats: NULL dim italic, numbers right-aligned, long text truncated with `…`, JSON compact, binary as `0x…` preview.

### 7.3 Editing
`EditBuffer { changes: IndexMap<RowRef, PendingRow> }`. A cell editor overlay (`tui-textarea`) parses input by `TypeClass`, with inline errors.
The status line counts pending changes. `p` → `GenerateDml` → overlay preview (+ `o` opens it in Zed through `zed <tmpfile>`).
`ctrl-s` → `ApplyChanges` → per-row error markers.

### 7.4 Explorer
A lazy tree from `GetCatalog`. Keys: `enter` open data, `d` DDL (opens file in Zed), `y` copy name, `/` filter, `r` refresh.
It groups by kind with counts, and the source rows show status dots (`●` green connected, `○` dim, red error).

### 7.5 Opening files in Zed
Uses the `zed` CLI when it's on PATH (`zed <path>` opens in the existing window). Otherwise it prints an OSC-8 hyperlink (Zed's terminal makes it clickable).

## 8. CLI subcommands
| Command | Purpose |
|---------|---------|
| `zed-db run --file F [--row R] [--selection S] [--mode file]` | Execute via daemon. Handles prompts in its own terminal. Exits when accepted |
| `zed-db ui [--workspace W]` | TUI |
| `zed-db console [--source ID] [--open]` | Create an attached console file and open it in Zed |
| `zed-db source list/test/add/login/import` | Manage sources (`add` is a TUI wizard that writes JSON into settings via a comment-preserving JSONC edit) |
| `zed-db export --sql … --format csv --out F` | Headless export |
| `zed-db setup` | Show and optionally write the tasks.json/keymap.json snippets (with a diff preview and confirmation) |
| `zed-db daemon` / `lsp` / `mcp` / `self-check` | Roles and diagnostics (Instant Client, keychain, socket) |

## 9. MCP (`zed-db mcp`) and read-only enforcement
The full design is in [06-read-only-and-agent-native.md](06-read-only-and-agent-native.md). It covers the tool list, policy engine, masking,
propose/dry-run/approve flow, `AccessMode`/`RoStrength` types and the `SetAccessMode` RPC.
LLD additions to the components above:
- `proto`: `AccessMode`, `SessionAccess`, `Request::SetAccessMode`, `Event::AccessChanged`, `Request::Propose/GetProposal/Decide`,
  `Event::ApprovalRequested/Decided`, `ClientKind::Agent { name }`.
- `daemon`: `AccessGuard` (runs after classify in the §4.5 pipeline, before safety prompts), `AgentPolicy` (wraps every request whose origin is
  `Agent`), `Masker` (applied to `Rows` events on agent-routed subscriptions only), `ApprovalQueue` (persisted in `history.sqlite` table
  `proposals`), `AuditLog` (`audit.jsonl`).
- `DriverSession::set_access_mode()` per dialect, as in 06 §1.2.

## 10. Settings model
```rust
struct Settings { results: ResultsSettings, execution: ExecutionSettings, attachments: IndexMap<String, String>,
                  oracle: OracleSettings, data_sources: IndexMap<String, DataSourceSettings> }
```
The LSP doesn't own `settings.json`, so it can't put diagnostics there. Settings problems (unknown driver, plaintext password, duplicate id,
Oracle client missing) show as a warning diagnostic on the header line of attached files and in `zed-db self-check`.

## 11. Errors
```rust
pub struct RpcError { pub code: ErrorCode, pub message: String, pub db: Option<DbErrorInfo> }
pub struct DbErrorInfo { pub sqlstate: Option<String>, pub vendor_code: Option<i32>, pub position: Option<u32>, pub detail: Option<String>, pub hint: Option<String> }
pub enum ErrorCode { NotAttached, Connection, Auth, Tls, Ssh, Timeout, Cancelled, Sql, ReadOnly, Unsupported, DriverUnavailable, Protocol, Internal }
```

## 12. Testing
- `sql_assist`: golden corpora per dialect, proptest (split + join round-trip), fuzzing.
- `drivers`/`daemon`: testcontainers (`postgres:16`, `postgres:12`, `mysql:8.4`, `mysql:5.7`, `mariadb:11`, `gvenzl/oracle-free:23-slim`). Oracle is behind the `oracle-it` feature.
- LSP: in-memory duplex transport with scripted sessions (open → complete → run → inlay refresh).
- TUI: `ratatui::backend::TestBackend` snapshots, plus a lint test that no `Color::Rgb` appears.
- Extension: `cargo build --target wasm32-wasip2`, then load it as a dev extension in Zed (`zed: install dev extension`) for manual E2E on stable and preview.
