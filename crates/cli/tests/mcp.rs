//! `zed-db mcp` as an agent sees it. The parts that need a database are skipped
//! unless `ZDB_TEST_PG_PORT` is set (see `scripts/test-postgres.sh`).

#![allow(clippy::unwrap_used)]

mod common;

use std::{
    io::{BufRead as _, BufReader, Write as _},
    process::{Child, ChildStdin, ChildStdout, Stdio},
    time::{Duration, Instant},
};

use common::{Sandbox, text};
use serde_json::{Value, json};
use zed_db_proto::{
    AccessMode, ClientKind, Dialect, ErrorCode, ExecuteRequest, Request, RpcError, Secret,
};

struct Agent {
    server: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next_id: u64,
}

impl Agent {
    fn start(sandbox: &Sandbox) -> Self {
        let project = sandbox.root.display().to_string();
        let mut server = sandbox
            .command(&["mcp", "--project", &project])
            .env("PG_TEST_PASSWORD", "zdbtest")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = server.stdin.take();
        let output = BufReader::new(server.stdout.take().unwrap());
        Self {
            server,
            input,
            output,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &str) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.output.read_line(&mut line).unwrap() > 0, "server gone");
        serde_json::from_str(&line).unwrap()
    }

    fn start_call(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        id
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.start_call(method, params);
        let reply = self.receive();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    /// A tool's text, and whether it reported an error.
    fn tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let reply = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = &reply["result"];
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"].as_bool().unwrap(),
        )
    }

    fn query(&mut self, sql: &str) -> (String, bool) {
        self.tool("run_query", json!({"source": "open", "sql": sql}))
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn sources(sandbox: &Sandbox, port: &str) {
    let source = |extra: &str| {
        format!(
            r#"{{"driver": "postgres", "host": "127.0.0.1", "port": {port},
                "database": "zdbtest", "user": "postgres",
                "password": {{"env": "PG_TEST_PASSWORD"}}{extra}}}"#
        )
    };
    sandbox.settings(&format!(
        r#"{{"default_source": "open", "data_sources": {{
            "open": {}, "private": {}, "switched_off": {}}}}}"#,
        source(r#", "agent": {"enabled": true, "max_rows": 3, "timeout_s": 3}"#),
        source(""),
        source(r#", "agent": {"enabled": false}"#),
    ));
    // A project may offer sources, which need the user's approval.
    let zed = sandbox.root.join(".zed");
    std::fs::create_dir_all(&zed).unwrap();
    std::fs::write(
        zed.join("settings.json"),
        format!(
            r#"{{"lsp": {{"database-tools": {{"settings": {{"data_sources": {{
                "from_project": {}}}}}}}}}}}"#,
            source(r#", "agent": {"enabled": true}"#)
        ),
    )
    .unwrap();
}

#[test]
fn the_protocol_and_which_sources_agents_see() {
    let sandbox = Sandbox::new();
    sources(&sandbox, "1");
    let mut agent = Agent::start(&sandbox);
    let reply = agent.request(
        "initialize",
        json!({"protocolVersion": "2025-03-26", "clientInfo": {"name": "test"}}),
    );
    assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    agent.send(r#"{"jsonrpc": "2.0", "method": "notifications/initialized"}"#);
    let tools = agent.request("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "list_sources",
            "get_schema_summary",
            "search_schema",
            "describe_object",
            "find_join_path",
            "validate_sql",
            "explain",
            "run_query"
        ]
    );

    let (listed, error) = agent.tool("list_sources", json!({}));
    assert!(!error);
    assert!(
        listed.contains("- open: PostgreSQL (available, read-only)"),
        "{listed}"
    );
    assert!(
        listed.contains("from_project: PostgreSQL (unavailable"),
        "{listed}"
    );
    // What is not opened is not even named, and asking tells nothing.
    assert!(!listed.contains("private") && !listed.contains("switched_off"));
    for name in ["private", "switched_off", "nowhere"] {
        let (said, error) = agent.tool("run_query", json!({"source": name, "sql": "select 1"}));
        assert!(error && said.contains("there is no source"), "{said}");
    }
    let (said, error) = agent.tool(
        "run_query",
        json!({"source": "from_project", "sql": "select 1"}),
    );
    assert!(error && said.contains("not approved"), "{said}");
    let (said, error) = agent.tool(
        "validate_sql",
        json!({"source": "open", "sql": "drop table t"}),
    );
    assert!(error && said.contains("DROP is not allowed"), "{said}");

    agent.send("not json");
    assert_eq!(agent.receive()["error"]["code"], -32700);
    assert_eq!(
        agent.request("nonsense", json!({}))["error"]["code"],
        -32601
    );
    assert!(agent.request("ping", json!({}))["result"].is_object());
    // Closing its input ends the server.
    agent.input = None;
    assert!(agent.server.wait().unwrap().success());
}

#[test]
fn agents_read_within_limits_and_apart_from_the_user() {
    let Ok(port) = std::env::var("ZDB_TEST_PG_PORT") else {
        eprintln!("skipped: ZDB_TEST_PG_PORT is not set");
        return;
    };
    let sandbox = Sandbox::new();
    sources(&sandbox, &port);
    let user = |sql: &str| {
        let file = sandbox.sql_file("");
        let output = sandbox
            .command(&["run", "--read-write"])
            .env("ZED_FILE", file)
            .env("ZED_LANGUAGE", "PostgreSQL")
            .env("ZED_SELECTED_TEXT", sql)
            .env("PG_TEST_PASSWORD", "zdbtest")
            .output()
            .unwrap();
        let out = text(&output.stdout) + &text(&output.stderr);
        assert!(output.status.success(), "{sql}: {out}");
    };
    user("drop schema if exists t_mcp cascade");
    user("create schema t_mcp");
    user("create table t_mcp.t (id int)");
    user("create table t_mcp.owners (id int primary key)");
    user("create table t_mcp.pets (id int, owner_id int references t_mcp.owners)");
    user("comment on table t_mcp.pets is 'Animals kept at home'");
    user("insert into t_mcp.t values (1)");
    // The user's uncommitted work.
    user("begin");
    user("insert into t_mcp.t values (2)");

    let mut agent = Agent::start(&sandbox);
    agent.request("initialize", json!({"clientInfo": {"name": "test"}}));
    let (said, error) = agent.query("select count(*) as seen from t_mcp.t");
    assert!(!error, "{said}\n{}", sandbox.daemon_log());
    assert!(said.contains("| seen |\n| --- |\n| 1 |"), "{said}");

    let (said, error) = agent.query("select n, null as nothing from generate_series(1, 20) n");
    assert!(!error, "{said}");
    assert!(
        said.contains("\"rows_shown\":3") && said.contains("\"total_rows\":20"),
        "{said}"
    );
    // Asking for more than the source allows changes nothing.
    let (said, _) = agent.tool(
        "run_query",
        json!({"source": "open", "sql": "select * from generate_series(1, 20)", "max_rows": 999}),
    );
    assert!(said.contains("\"rows_shown\":3"), "{said}");

    for sql in [
        "delete from t_mcp.t",
        "select 1; delete from t_mcp.t",
        "commit",
    ] {
        let (said, error) = agent.query(sql);
        let why = said.contains("refused") || said.contains("exactly one");
        assert!(error && why, "{said}");
    }
    // Past the guard, the server still refuses: a function that writes.
    user("commit");
    user(
        "create function t_mcp.writes() returns int language sql as \
         'insert into t_mcp.t values (9) returning id'",
    );
    let (said, error) = agent.query("select t_mcp.writes()");
    assert!(error && said.contains("[25006]"), "{said}");
    let (said, error) = agent.query("select nme from t_mcp.t");
    assert!(error && said.contains("[42703]"), "{said}");

    // Schema tools. Reading the schema again sees what was just created.
    let (said, error) = agent.tool(
        "get_schema_summary",
        json!({"source": "open", "schemas": ["t_mcp"], "refresh": true}),
    );
    assert!(!error, "{said}");
    assert!(
        said.contains("t_mcp.pets (table) -- Animals kept at home"),
        "{said}"
    );
    assert!(
        said.contains("owner_id integer -> t_mcp.owners.id"),
        "{said}"
    );
    let (said, _) = agent.tool(
        "search_schema",
        json!({"source": "open", "query": "animals"}),
    );
    assert!(said.contains("table t_mcp.pets"), "{said}");
    let (said, _) = agent.tool(
        "describe_object",
        json!({"source": "open", "object": "t_mcp.owners"}),
    );
    assert!(
        said.contains("referenced by t_mcp.pets (owner_id)"),
        "{said}"
    );
    let (said, error) = agent.tool(
        "find_join_path",
        json!({"source": "open", "from": "t_mcp.pets", "to": "t_mcp.owners"}),
    );
    assert!(!error, "{said}");
    assert!(
        said.contains("JOIN t_mcp.owners ON t_mcp.owners.id = t_mcp.pets.owner_id"),
        "{said}"
    );
    let (said, _) = agent.tool("get_schema_summary", json!({"source": "open"}));
    assert!(!said.contains("pg_catalog"), "{said}");
    // The suggested clause really runs.
    let clause: String = said
        .lines()
        .filter(|line| line.starts_with("FROM ") || line.starts_with("JOIN "))
        .collect::<Vec<_>>()
        .join(" ");
    let (said, error) = agent.query(&format!("select count(*) {clause}"));
    assert!(!error, "{said}");
    let (said, error) = agent.tool(
        "explain",
        json!({"source": "open", "sql": "select * from t_mcp.pets where id = 1"}),
    );
    assert!(
        !error && said.contains("not run") && said.contains("Seq Scan on pets"),
        "{said}"
    );
    let (said, error) = agent.tool(
        "explain",
        json!({"source": "open", "sql": "delete from t_mcp.pets"}),
    );
    assert!(error && said.contains("agents may only read"), "{said}");

    // Schema tools keep the same doors shut.
    let (said, error) = agent.tool("get_schema_summary", json!({"source": "private"}));
    assert!(error && said.contains("there is no source"), "{said}");

    // The source's time limit stops a slow query, and the session is freed.
    let started = Instant::now();
    let (said, error) = agent.query("select pg_sleep(30)");
    assert!(error && said.contains("cancelled after 3 s"), "{said}");
    assert!(started.elapsed() < Duration::from_secs(10));
    wait_until_usable(&mut agent);

    // So does the client's cancellation, which gets no reply.
    let call = agent.start_call(
        "tools/call",
        json!({"name": "run_query", "arguments": {"source": "open", "sql": "select pg_sleep(31)"}}),
    );
    std::thread::sleep(Duration::from_millis(700));
    agent.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": call}})
        .to_string(),
    );
    let started = Instant::now();
    wait_until_usable(&mut agent);
    assert!(started.elapsed() < Duration::from_secs(2), "not cancelled");

    // What the agent read does not appear among the user's results.
    let results = daemon_request(&sandbox, ClientKind::Tui, Request::Results).unwrap();
    let shown = format!("{results:?}");
    assert!(
        !shown.contains("mcp://") && !shown.contains("generate_series"),
        "{shown}"
    );

    // But they are in the history, under the agent's name.
    let history = Request::History {
        source: None,
        search: "generate_series".into(),
        limit: 5,
    };
    let reply = daemon_request(&sandbox, ClientKind::Tui, history).unwrap();
    assert!(format!("{reply:?}").contains("agent test"), "{reply:?}");

    // And the daemon itself refuses a write from an agent's connection.
    let settings = zed_db_client_core::settings::Settings::load(
        Some(&sandbox.root.join("settings.json")),
        None,
    )
    .unwrap();
    let request = Request::Execute(Box::new(ExecuteRequest {
        path: "mcp://rogue".into(),
        row: 1,
        column: 1,
        selection: Some("delete from t_mcp.t".into()),
        dialect: Dialect::Postgres,
        connection: settings.sources["open"]
            .0
            .connection("open", Some(Secret::new("zdbtest"))),
        mode: AccessMode::ReadWrite,
        max_rows: 1,
        confirmed: None,
        copy_file: None,
        parameters: zed_db_proto::Parameters::Ask,
        record: true,
        explain: false,
    }));
    let refused = daemon_request(&sandbox, ClientKind::Mcp, request).unwrap_err();
    assert_eq!(
        refused.downcast_ref::<RpcError>().unwrap().code,
        ErrorCode::ReadOnly
    );
    let log = sandbox.daemon_log();
    assert!(
        !log.contains("pg_sleep") && !log.contains("t_mcp.t"),
        "{log}"
    );
}

/// A cancelled statement leaves the agent's session free again.
fn wait_until_usable(agent: &mut Agent) {
    let started = Instant::now();
    loop {
        let (said, error) = agent.query("select 'usable'");
        if !error {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{said}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn daemon_request(
    sandbox: &Sandbox,
    kind: ClientKind,
    request: Request,
) -> anyhow::Result<zed_db_proto::Response> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut daemon = zed_db_client_core::Client::connect(&sandbox.paths(), kind)
                .await?
                .unwrap();
            daemon.request(request).await
        })
}
