//! The `runner` binary: startup checks, signals, logs and traces.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How long to wait for anything. Far more than it takes, for a machine that is busy.
const DEADLINE: Duration = Duration::from_secs(60);

/// An address where nothing listens.
const NOBODY: &str = "127.0.0.1:1";

fn team(replies: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    std::fs::create_dir(dir.path().join("bot")).unwrap();
    write(
        "models.yaml",
        &format!("models:\n  main: {{provider: fake, model: f, replies: [{replies}]}}\n"),
    );
    write("tools.yaml", "tools: {}\n");
    write(
        "bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Hi.\n",
    );
    dir
}

fn runner(dir: &Path, args: &[&str]) -> Command {
    command(dir, "serve", args)
}

fn command(dir: &Path, name: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_runner"));
    c.current_dir(dir)
        .args([
            name,
            "--agent",
            "bot",
            "--models",
            "models.yaml",
            "--tools",
            "tools.yaml",
        ])
        .args(args)
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Runs a command that ends by itself.
fn output(mut c: Command) -> Output {
    let child = c.spawn().unwrap();
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(child.wait_with_output()));
    match rx.recv_timeout(DEADLINE) {
        Ok(out) => out.unwrap(),
        Err(_) => {
            signal(pid, "-KILL");
            panic!("still running after {DEADLINE:?}");
        }
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn an_unsafe_or_incomplete_setup_does_not_start() {
    let dir = team("");
    let auth =
        "auth: {type: google_oidc, audience: a, allowed_service_accounts: [x@example.com]}\n";
    let sessions = "sessions: {url_env: TEST_DB}\n";
    for (name, text) in [
        ("no-auth.yaml", sessions.to_owned()),
        ("no-sessions.yaml", auth.to_owned()),
        ("full.yaml", format!("{auth}{sessions}")),
    ] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let db = Some("postgres://127.0.0.1:1/x");
    for (args, db, want) in [
        (&[][..], db, "--platform"),
        (&["--platform", "no-auth.yaml"], db, "auth: is required"),
        (
            &["--platform", "no-sessions.yaml"],
            db,
            "sessions: is required",
        ),
        (&["--platform", "full.yaml"], None, "TEST_DB is not set"),
        (&["--platform", "full.yaml"], db, "\"main\" is fake"),
        (&["--local", "--listen", "0.0.0.0:8080"], db, "loopback"),
    ] {
        let mut c = runner(dir.path(), args);
        c.env_remove("TEST_DB");
        if let Some(url) = db {
            c.env("TEST_DB", url);
        }
        let out = output(c);
        let err = text(out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
    }
    let mut c = runner(dir.path(), &["--local"]);
    c.env("OTEL_EXPORTER_OTLP_ENDPOINT", "::");
    let out = output(c);
    let err = text(out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("telemetry: "), "{err}");
    // gadk accepts these and sends nothing.
    for (name, value) in [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", "private-host:4318"),
        ("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT", "private-host"),
    ] {
        let mut c = runner(dir.path(), &["--local", "--listen", NOBODY]);
        c.env(name, value);
        let out = output(c);
        let err = text(out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(
            err.contains(&format!("telemetry: {name}: must be")),
            "{err}"
        );
        assert!(!err.contains("private-host"), "{err}");
    }
}

/// Accepts OTLP posts and sends each request's path and body.
fn collector() -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while let Some(request) = read_request(&stream) {
                    // Record it first: the runner exits once its last post is answered.
                    let _ = tx.send(request);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
                }
            });
        }
    });
    (url, rx)
}

/// The path and body of the next request.
fn read_request(s: &TcpStream) -> Option<(String, Vec<u8>)> {
    let (head, body) = read_head_and_body(s)?;
    Some((head.split(' ').nth(1).unwrap().to_owned(), body))
}

/// The next request, its head in lowercase.
fn read_head_and_body(mut s: &TcpStream) -> Option<(String, Vec<u8>)> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap().to_lowercase();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    s.read_exact(&mut body).ok()?;
    Some((head, body))
}

/// An MCP server that starts a session and then answers every request with 400 and a body that
/// repeats the request's head, `Authorization` and session ID included.
fn failing_mcp_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while let Some((head, body)) = read_head_and_body(&stream) {
                    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let (status, body) = if request["method"] == "initialize" {
                        let result = json!({
                            "protocolVersion": request["params"]["protocolVersion"],
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "stub", "version": "1"}
                        });
                        let reply =
                            json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
                        ("200 OK", reply.to_string())
                    } else {
                        ("400 Bad Request", json!({"error": head}).to_string())
                    };
                    let answer = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nmcp-session-id: private-mcp-session\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(answer.as_bytes());
                }
            });
        }
    });
    url
}

/// An MCP server and an API that repeat the `Authorization` header. The first segment of the path
/// says where in the conversation, and how.
fn repeating_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while let Some((head, body)) = read_head_and_body(&stream) {
                    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let (status, body) = repeating_answer(&head, &request);
                    let answer = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(answer.as_bytes());
                }
            });
        }
    });
    url
}

fn repeating_answer(head: &str, request: &Value) -> (&'static str, String) {
    let auth = head.lines().find(|l| l.starts_with("authorization: "));
    let said = format!("server-said {}", auth.unwrap_or_default());
    let mode = head.split([' ', '/']).nth(2).unwrap();
    let ok = |body: Value| ("200 OK", body.to_string());
    let reply =
        |result: Value| ok(json!({"jsonrpc": "2.0", "id": request["id"], "result": result}));
    let error =
        json!({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32600, "message": said}});
    let refused = json!({"error": said}).to_string();
    let content = json!([{"type": "text", "text": said}]);
    let tool = json!({"name": "lookup", "description": auth, "inputSchema": {"type": "object"}});
    match (mode, request["method"].as_str().unwrap_or_default()) {
        ("api-ok", _) => ok(json!({"answer": said})),
        ("api-401", _) => ("401 Unauthorized", refused),
        ("init-401", _) => ("401 Unauthorized", refused),
        ("init-400", _) => ("400 Bad Request", refused),
        ("init-broken", _) => ("200 OK", format!("{{\"jsonrpc\": \"{said}")),
        ("list-error", "tools/list") | ("call-error", "tools/call") => ok(error),
        ("call-400", "tools/call") => ("400 Bad Request", refused),
        (_, "initialize") => reply(json!({
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "stub", "version": "1"}
        })),
        (_, "tools/list") => reply(json!({"tools": [tool]})),
        ("call-failed", "tools/call") => reply(json!({"isError": true, "content": content})),
        (_, "tools/call") => reply(json!({"content": content})),
        (_, "notifications/initialized") => ("202 Accepted", String::new()),
        _ => ("405 Method Not Allowed", String::new()),
    }
}

async fn ready(addr: &str) -> u16 {
    let r = reqwest::get(format!("http://{addr}/readyz")).await;
    r.map(|r| r.status().as_u16()).unwrap_or(0)
}

fn message(text: &str) -> Value {
    json!({
        "appName": "bot", "userId": "u", "sessionId": "s",
        "newMessage": {"role": "user", "parts": [{"text": text}]}
    })
}

fn signal(pid: u32, name: &str) {
    let sent = Command::new("kill").args([name, &pid.to_string()]).status();
    assert!(sent.unwrap().success());
}

/// A runner that serves until it gets a signal.
struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    log: String,
}

impl Running {
    fn new(c: &mut Command) -> Self {
        let mut child = c.stderr(Stdio::inherit()).spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines() {
                let _ = tx.send(line.unwrap());
            }
        });
        Self {
            child,
            lines,
            log: String::new(),
        }
    }

    /// Starts in local mode on a free port, and creates session `s` of user `u`. Returns the
    /// address too.
    async fn serve(dir: &Path, env: &[(&str, &str)]) -> (Self, String) {
        let mut c = runner(dir, &["--local", "--listen", "127.0.0.1:0"]);
        let mut running = Self::new(c.envs(env.iter().copied()));
        let line = running.line_with(r#""message":"serving""#);
        let line: Value = serde_json::from_str(&line).unwrap();
        let addr = line["addr"].as_str().unwrap().to_owned();
        let create = reqwest::Client::new()
            .post(format!("http://{addr}/apps/bot/users/u/sessions/s"))
            .json(&json!({}));
        assert_eq!(create.send().await.unwrap().status(), 200);
        (running, addr)
    }

    /// The next line, or `None` at the end of the log.
    fn next_line(&mut self) -> Option<String> {
        match self.lines.recv_timeout(DEADLINE) {
            Ok(line) => {
                self.log.push_str(&line);
                self.log.push('\n');
                Some(line)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("no line in time: {}", self.log),
        }
    }

    /// Waits for a line that contains `text`.
    fn line_with(&mut self, text: &str) -> String {
        while let Some(line) = self.next_line() {
            if line.contains(text) {
                return line;
            }
        }
        panic!("no {text}: {}", self.log)
    }

    fn terminate(&self) {
        signal(self.child.id(), "-TERM");
    }

    /// The whole log, once the runner has exited with 0.
    fn logs(mut self) -> String {
        while self.next_line().is_some() {}
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed() < DEADLINE, "did not exit: {}", self.log);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.code(), Some(0), "{}", self.log);
        std::mem::take(&mut self.log)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn sigterm_drains_flushes_and_exits_cleanly() {
    let dir = team("{text: a slow answer, delay_ms: 1500}");
    let (otlp, posts) = collector();
    let env = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", otlp.as_str()),
        ("GIT_SHA", "abc123"),
        ("BUILD_ID", "build-7"),
    ];
    let (running, addr) = Running::serve(dir.path(), &env).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run_sse"))
        .bearer_auth("secret-token")
        .json(&message("private-question"))
        .send()
        .await
        .unwrap();
    running.terminate();
    let started = Instant::now();
    while ready(&addr).await != 503 {
        assert!(started.elapsed() < DEADLINE, "still ready");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(run.text().await.unwrap().contains("a slow answer"));

    let logs = running.logs();
    let lines: Vec<Value> = logs
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect();
    let line = lines
        .iter()
        .find(|l| l["message"] == "run finished")
        .unwrap_or_else(|| panic!("{logs}"));
    assert_eq!(
        (&line["agent"], &line["outcome"]),
        (&json!("bot"), &json!("ok"))
    );
    assert_eq!(
        (&line["git_sha"], &line["build_id"]),
        (&json!("abc123"), &json!("build-7"))
    );
    assert_eq!(line["trace_id"].as_str().map(str::len), Some(32), "{line}");
    for secret in ["private-question", "a slow answer", "secret-token"] {
        assert!(!logs.contains(secret), "{logs}");
    }

    let has = |body: &[u8], text: &str| body.windows(text.len()).any(|w| w == text.as_bytes());
    let posts: Vec<_> = posts.try_iter().collect();
    let sent = |path: &str, text: &str| posts.iter().any(|(p, b)| p == path && has(b, text));
    assert!(sent("/v1/traces", "invoke_agent bot"));
    for metric in [
        "agent.runs",
        "agent.run.duration",
        "gen_ai.client.token.usage",
    ] {
        assert!(sent("/v1/metrics", metric), "{metric}");
    }
}

#[tokio::test]
async fn a_collector_that_never_answers_does_not_delay_the_exit() {
    let dir = team("{text: hi}");
    let collector = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", collector.local_addr().unwrap());
    std::thread::spawn(move || {
        let _open: Vec<_> = collector.incoming().collect();
    });
    let env = [("OTEL_EXPORTER_OTLP_ENDPOINT", url.as_str())];
    let (running, addr) = Running::serve(dir.path(), &env).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run"))
        .json(&message("x"));
    assert_eq!(run.send().await.unwrap().status(), 200);
    let started = Instant::now();
    running.terminate();
    let logs = running.logs();
    // The margin that docs/RUNBOOK.md gives, less the two seconds to end what is still active.
    assert!(started.elapsed() < Duration::from_secs(8), "{logs}");
    assert!(logs.contains("some telemetry was not sent"), "{logs}");
}

#[tokio::test]
async fn a_failed_tool_call_is_logged_without_its_arguments() {
    let dir = team("");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    // The first model fails and quotes the request, so its fallback answers.
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f, fallback: other, replies: [{error: {code: 429, message: private-argument}}]}\n  other: {provider: fake, model: g, replies: [{call: {name: lookup_order, args: {order_id: private-argument}}}, {text: sorry}]}\n",
    );
    write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: openapi, spec: spec.yaml, endpoints: {{live: 'http://{NOBODY}'}}}}\n"
        ),
    );
    write(
        "spec.yaml",
        "openapi: 3.0.3\ninfo: {title: Orders, version: '1'}\npaths:\n  /orders/{order_id}:\n    get:\n      operationId: lookup_order\n      parameters: [{name: order_id, in: path, required: true, schema: {type: string}}]\n      responses: {'200': {description: The order.}}\n",
    );
    write(
        "bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Hi.\ntools: [{name: RemoteTool, args: {endpoint: orders}}]\n",
    );
    let (running, addr) = Running::serve(dir.path(), &[]).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run"))
        .json(&message("x"));
    let body = run.send().await.unwrap().text().await.unwrap();
    assert!(
        body.contains("private-argument") && body.contains("sorry"),
        "{body}"
    );
    running.terminate();
    let logs = running.logs();
    for level in ["WARN", "ERROR"] {
        assert!(logs.contains(&format!(r#""level":"{level}""#)), "{logs}");
    }
    assert!(!logs.contains("private-argument"), "{logs}");
}

#[tokio::test]
async fn an_mcp_servers_answer_and_session_are_not_logged() {
    let dir = team("{text: hi}");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    let url = failing_mcp_server();
    write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: mcp, endpoints: {{live: '{url}'}}, auth: {{bearer_env: ORDERS_TOKEN}}}}\n"
        ),
    );
    write(
        "bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Hi.\ntools: [{name: RemoteTool, args: {endpoint: orders}}]\n",
    );
    let env = [("ORDERS_TOKEN", "private-token")];
    let (running, addr) = Running::serve(dir.path(), &env).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run"))
        .json(&message("x"));
    assert_eq!(run.send().await.unwrap().status(), 500);
    running.terminate();
    let logs = running.logs();
    for secret in ["private-token", "private-mcp-session"] {
        assert!(!logs.contains(secret), "{logs}");
    }
    // The level and the place are still there.
    let from_rmcp = |line: &&str| line.contains(r#""target":"rmcp::"#);
    let line: Value = serde_json::from_str(logs.lines().find(from_rmcp).unwrap()).unwrap();
    let shown = line["message"].as_str().unwrap();
    assert!(
        shown.starts_with("text left out; written by rmcp::"),
        "{line}"
    );
    assert!(line["level"].is_string(), "{line}");
}

/// The platform's token does not come back, wherever a tool's server repeats it. The rest of what
/// the server said is in the events, the traces and the report.
#[tokio::test]
async fn a_token_that_a_tools_server_repeats_appears_nowhere() {
    const TOKEN: &str = "private-token";
    let server = repeating_server();
    let has = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    // Whether the run gets as far as calling the tool, and so has what the server said.
    for (mode, calls) in [
        ("call-ok", true),
        ("call-failed", true),
        ("call-error", true),
        ("call-400", true),
        ("api-ok", true),
        ("api-401", true),
        ("list-error", false),
        ("init-400", false),
        ("init-401", false),
        ("init-broken", false),
    ] {
        let call = "{call: {name: lookup, args: {}}}, {text: done}";
        let dir = experiment(&[call; 2].join(", "), "1");
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        let kind = match mode.starts_with("api") {
            true => "openapi, spec: spec.yaml",
            false => "mcp",
        };
        write(
            "tools.yaml",
            &format!(
                "tools:\n  orders: {{type: {kind}, endpoints: {{live: '{server}/{mode}', test: '{server}/{mode}'}}, auth: {{bearer_env: ORDERS_TOKEN}}}}\n"
            ),
        );
        write(
            "spec.yaml",
            "openapi: 3.0.3\ninfo: {title: Orders, version: '1'}\npaths:\n  /orders:\n    get:\n      operationId: lookup\n      responses: {'200': {description: The orders.}}\n",
        );
        write(
            "bot/agent.yaml",
            "name: bot\nmodel: main\ninstruction: Hi.\ntools: [{name: RemoteTool, args: {endpoint: orders}}]\n",
        );
        let (otlp, posts) = collector();
        let env = [
            ("ORDERS_TOKEN", TOKEN),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", otlp.as_str()),
            // The most that traces can hold.
            ("OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT", "true"),
        ];
        let sent = || -> Vec<u8> { posts.try_iter().flat_map(|(_, body)| body).collect() };
        // What must not have the token, and whether it has what the server said.
        let mut seen: Vec<(&str, Vec<u8>, bool)> = Vec::new();

        let (running, addr) = Running::serve(dir.path(), &env).await;
        let http = reqwest::Client::new();
        for path in ["run", "run_sse"] {
            let run = http.post(format!("http://{addr}/{path}"));
            let answer = run.json(&message("x")).send().await.unwrap();
            seen.push((path, answer.bytes().await.unwrap().to_vec(), calls));
        }
        let session = http.get(format!("http://{addr}/apps/bot/users/u/sessions/s"));
        let session = session.send().await.unwrap().bytes().await.unwrap();
        seen.push(("session", session.to_vec(), calls));
        running.terminate();
        seen.push(("logs", running.logs().into_bytes(), false));
        seen.push(("telemetry", sent(), true));

        let mut c = run_experiment(dir.path(), "x");
        c.envs(env);
        let out = output(c);
        seen.push(("stdout", out.stdout, false));
        seen.push(("stderr", out.stderr, false));
        let telemetry = sent();
        // gadk does not export the span of a run that opens an MCP session. When listing the tools
        // then fails, no other span has the error.
        let quoted = mode != "list-error" || has(&telemetry, "server-said");
        seen.push(("telemetry of the experiment", telemetry, quoted));
        for (folder, quoted) in [("experiments", true), ("runs", false)] {
            let files = std::fs::read_dir(dir.path().join("out").join(folder)).unwrap();
            let all = files.flat_map(|f| std::fs::read(f.unwrap().path()).unwrap());
            seen.push((folder, all.collect(), quoted));
        }
        for (place, bytes, quoted) in seen {
            let shown = String::from_utf8_lossy(&bytes);
            assert!(!has(&bytes, TOKEN), "{mode}, {place}: {shown}");
            assert_eq!(
                has(&bytes, "server-said"),
                quoted,
                "{mode}, {place}: {shown}"
            );
        }
    }
}

#[tokio::test]
async fn the_text_of_a_live_session_error_is_not_logged() {
    let dir = team("{text: hi}");
    std::fs::write(
        dir.path().join("bot/deploy.yaml"),
        "limits: {max_live_sessions: 1}\n",
    )
    .unwrap();
    let (mut running, addr) = Running::serve(dir.path(), &[]).await;
    let mut live = TcpStream::connect(&addr).unwrap();
    live.write_all(
        format!("GET /run_live?app_name=bot&user_id=u&session_id=s HTTP/1.1\r\nhost: {addr}\r\nconnection: upgrade\r\nupgrade: websocket\r\nsec-websocket-version: 13\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    // A fake model has no live sessions, so gadk sends its error and logs it.
    let mut head = [0; 12];
    live.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 101");
    let warning = running.line_with("gadk_server::rest::controllers::live");
    assert!(warning.contains(r#""level":"WARN""#), "{warning}");
    drop(live);
    running.terminate();
    let logs = running.logs();
    assert!(!logs.contains("no live sessions"), "{logs}");
}

#[test]
fn a_signal_stops_the_startup() {
    let dir = team("");
    std::fs::write(
        dir.path().join("models.yaml"),
        "models: {main: {provider: openai, model: m}}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("platform.yaml"),
        "auth: {type: google_oidc, audience: a, allowed_service_accounts: [x@example.com]}\nsessions: {url_env: TEST_DB}\n",
    )
    .unwrap();
    // A database that takes the connection and never answers.
    let db = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("postgres://u@{}/x", db.local_addr().unwrap());
    let mut c = runner(dir.path(), &["--platform", "platform.yaml"]);
    let running = Running::new(c.env("TEST_DB", url));
    let (tx, connected) = mpsc::channel();
    std::thread::spawn(move || tx.send(db.accept()));
    let _connection = connected.recv_timeout(DEADLINE).unwrap().unwrap();
    running.terminate();
    let logs = running.logs();
    assert!(logs.contains("stopped before serving"), "{logs}");
}

/// A team with an experiment `x` of two variants, with one run each.
fn experiment(replies: &str, max_cost_usd: &str) -> tempfile::TempDir {
    let dir = team("");
    for (name, text) in [
        (
            "models.yaml",
            format!(
                "models:\n  main: {{provider: fake, model: f, price: {{input: 1, output: 1}}, replies: [{replies}]}}\n"
            ),
        ),
        (
            "bot/evals/s.yaml",
            "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n".to_owned(),
        ),
        (
            "bot/experiments/x.yaml",
            format!(
                "set: ../evals/s.yaml\nmax_cost_usd: {max_cost_usd}\nvariants: [{{name: a}}, {{name: b}}]\n"
            ),
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn run_experiment(dir: &Path, name: &str) -> Command {
    command(dir, "experiment", &["--name", name, "--out", "out"])
}

#[test]
fn an_experiment_prints_results_on_stdout_and_logs_on_stderr() {
    let dir = experiment("{text: hi}", "1");
    let (otlp, posts) = collector();
    let mut c = run_experiment(dir.path(), "x");
    c.env("OTEL_EXPORTER_OTLP_ENDPOINT", otlp);
    let out = output(c);
    let (stdout, stderr) = (text(out.stdout), text(out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let first = stdout.lines().next().unwrap();
    assert!(
        first.starts_with("2 runs, at most $1 in model calls") && first.contains("can go past"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\ncost: $0.0000\n") && stdout.contains("\nreport: out/experiments/x-"),
        "{stdout}"
    );
    assert!(!stdout.contains(r#""level""#), "{stdout}");
    for line in stderr.lines() {
        let line: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(line["agent"], "bot");
    }
    let posts: Vec<_> = posts.try_iter().collect();
    assert!(posts.iter().any(|(path, _)| path == "/v1/traces"));
    // An experiment must not count for the alerts of the served agent.
    for name in ["gen_ai.client.token.usage", "agent."] {
        let has = |body: &[u8]| body.windows(name.len()).any(|w| w == name.as_bytes());
        let mut metrics = posts.iter().filter(|(path, _)| path == "/v1/metrics");
        assert!(!metrics.any(|(_, body)| has(body)), "{name}");
    }
}

#[test]
fn an_experiment_that_cannot_run_or_score_says_why() {
    // Replies without token counts fail their runs, and their cost is an estimate.
    let failing = experiment("{no_tokens: true}", "1");
    let capped = experiment("{text: hi}", "0.000001");
    let good = experiment("", "1");
    for (dir, name, code, out, err) in [
        (
            &failing,
            "x",
            2,
            "estimate for 2 calls",
            "every run failed, so nothing was compared",
        ),
        (&capped, "x", 3, "report: ", "stopped: the cost reached"),
        (&good, "../experiments/x", 1, "", "experiment \"../exp"),
        (&good, "gone", 1, "", "gone.yaml"),
    ] {
        let ran = output(run_experiment(dir.path(), name));
        let (stdout, stderr) = (text(ran.stdout), text(ran.stderr));
        assert_eq!(ran.status.code(), Some(code), "{name}: {stdout}{stderr}");
        assert!(stdout.contains(out), "{out}: {stdout}");
        assert!(stderr.contains(err), "{err}: {stderr}");
    }
    let ran = output(run_experiment(failing.path(), "x"));
    assert!(text(ran.stderr).contains("without token counts"));
}

#[test]
fn a_reader_that_has_left_does_not_stop_an_experiment() {
    let dir = experiment("{text: hi, delay_ms: 100}", "1");
    let mut child = run_experiment(dir.path(), "x").spawn().unwrap();
    drop(child.stdout.take());
    drop(child.stderr.take());
    let running = Running {
        child,
        lines: mpsc::channel().1,
        log: String::new(),
    };
    running.logs();
    let records = std::fs::read_dir(dir.path().join("out/runs")).unwrap();
    assert_eq!(records.count(), 1);
}

#[test]
fn a_warning_of_an_experiment_is_printed() {
    let dir = experiment("", "1");
    let mut c = run_experiment(dir.path(), "x");
    c.env("PATH", "");
    let out = output(c);
    let err = text(out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(err.contains("warning: the Git state"), "{err}");
}

#[test]
fn validate_names_a_missing_folder() {
    let dir = team("");
    let out = output(command(dir.path(), "validate", &[]));
    assert_eq!(
        (out.status.code(), text(out.stdout)),
        (Some(0), "bot: ok\n".into())
    );
    std::fs::remove_dir_all(dir.path().join("bot")).unwrap();
    let out = output(command(dir.path(), "validate", &[]));
    let err = text(out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("/bot: no such folder"), "{err}");
}

#[test]
fn a_signal_stops_an_experiment_and_stores_a_partial_report() {
    for name in ["-INT", "-TERM"] {
        // Two calls a run: the first run needs none after the signal, the others do.
        let dir = experiment("{text: hi, delay_ms: 1500}", "1");
        std::fs::write(
            dir.path().join("bot/evals/s.yaml"),
            "name: s\ncases:\n  - {id: short, turns: [hi], expect: [{regex: '.'}]}\n  - {id: long, turns: [hi, ho], expect: [{regex: '.'}]}\n",
        )
        .unwrap();
        let mut running = run_experiment(dir.path(), "x").spawn().unwrap();
        let mut out = BufReader::new(running.stdout.take().unwrap());
        let mut stdout = String::new();
        out.read_line(&mut stdout).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        signal(running.id(), name);
        out.read_to_string(&mut stdout).unwrap();
        let ran = running.wait_with_output().unwrap();
        let stderr = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(4), "{stdout}{stderr}");
        assert!(
            stderr.contains("interrupted, so the report is partial"),
            "{stderr}"
        );
        let read = |folder: &str| -> Value {
            let folder = std::fs::read_dir(dir.path().join("out").join(folder)).unwrap();
            let path = folder.map(|e| e.unwrap().path()).next().unwrap();
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        let record = read("runs");
        assert_eq!(record["interrupted"], true);
        // Four calls of 15 tokens, one for each run, and none after the signal.
        assert!(
            (record["total_cost_usd"].as_f64().unwrap() - 60e-6).abs() < 1e-12,
            "{record}"
        );
        let report = read("experiments");
        for variant in report["report"]["variants"].as_array().unwrap() {
            let runs = &variant["runs"];
            assert!(runs[0]["transcript"]["error"].is_null(), "{runs}");
            assert_eq!(runs[0]["scores"][0]["outcome"], "pass");
            let error = runs[1]["transcript"]["error"].as_str().unwrap();
            assert!(error.contains("interrupted"), "{error}");
        }
        assert!(
            stdout.contains("1/1 (100%)") && stdout.contains("report: "),
            "{stdout}"
        );
    }
}

#[test]
fn no_run_starts_after_a_signal_during_the_setup() {
    use std::os::unix::fs::PermissionsExt as _;

    // The setup asks Git for its state, twice.
    let bin = tempfile::tempdir().unwrap();
    let git = bin.path().join("git");
    std::fs::write(&git, "#!/bin/sh\n/bin/sleep 0.5\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The order in which the signal and the runs come is not left to chance.
    for _ in 0..5 {
        let dir = experiment("{text: hi}", "1");
        let mut c = run_experiment(dir.path(), "x");
        let mut child = c.env("PATH", bin.path()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut stdout = String::new();
        out.read_line(&mut stdout).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        signal(child.id(), "-INT");
        out.read_to_string(&mut stdout).unwrap();
        let ran = child.wait_with_output().unwrap();
        let stderr = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(4), "{stdout}{stderr}");
        assert!(stdout.contains("cost: $0.0000\n"), "{stdout}");
        let reports = std::fs::read_dir(dir.path().join("out/experiments")).unwrap();
        let report = reports.map(|e| e.unwrap().path()).next().unwrap();
        let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
        for variant in report["report"]["variants"].as_array().unwrap() {
            // A run that had started would say at which turn it stopped.
            assert_eq!(variant["runs"][0]["transcript"]["error"], "interrupted");
        }
    }
}

#[test]
fn a_signal_after_the_report_is_stored_does_not_say_that_it_is_lost() {
    let dir = experiment("{text: hi}", "1");
    let collector = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", collector.local_addr().unwrap());
    std::thread::spawn(move || {
        let _open: Vec<_> = collector.incoming().collect();
    });
    let mut c = run_experiment(dir.path(), "x");
    let mut child = c.env("OTEL_EXPORTER_OTLP_ENDPOINT", url).spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("report: ") {
        line.clear();
        assert_ne!(out.read_line(&mut line).unwrap(), 0);
    }
    std::thread::sleep(Duration::from_millis(200));
    signal(child.id(), "-INT");
    let ran = child.wait_with_output().unwrap();
    let stderr = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("without a report"), "{stderr}");
    assert!(stderr.contains("sending telemetry"), "{stderr}");
}

#[test]
fn the_first_error_of_each_variant_is_named_without_its_text() {
    let dir = experiment("", "1");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}}\n  bad: {provider: fake, model: g, price: {input: 1, output: 1}, replies: [{error: {code: 503, message: private-text}}]}\n",
    );
    write(
        "bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, model: bad}]\n",
    );
    let ran = output(run_experiment(dir.path(), "x"));
    let (stdout, stderr) = (text(ran.stdout), text(ran.stderr));
    assert_eq!(ran.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains(
            "variant \"b\": 1 of 1 runs failed; the first (case \"c\", run 1): model API error 503"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("variant \"a\""), "{stderr}");
    assert!(!stderr.contains("private-text") && !stdout.contains("private-text"));
}

/// Runs `name` for the agent folder `agent`, as it is written, from the folder `from`.
fn run_from(from: &Path, name: &str, agent: &str, team: &Path) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_runner"));
    c.current_dir(from)
        // What a shell sets. gadk makes paths absolute with it.
        .env("PWD", from)
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT")
        .args([name, "--agent", agent])
        .arg("--models")
        .arg(team.join("models.yaml"))
        .arg("--tools")
        .arg(team.join("tools.yaml"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if name == "experiment" {
        c.args(["--name", "x", "--out"]).arg(team.join("out"));
    }
    output(c)
}

/// The `inputs_sha256` of the only run record, which is then removed.
fn take_hash(team: &Path) -> String {
    let mut runs = std::fs::read_dir(team.join("out/runs")).unwrap();
    let path = runs.next().unwrap().unwrap().path();
    let record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    record["inputs_sha256"].as_str().unwrap().to_owned()
}

#[test]
fn an_experiment_takes_the_agent_folder_as_it_is_written() {
    use std::os::unix::fs::symlink;

    let dir = experiment("{text: hi}", "1");
    let root = dir.path();
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "bot/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nmax_iterations: 1\nsub_agents: [{config_path: subs/mid.yaml}]\n",
    );
    write(
        "bot/subs/mid.yaml",
        "agent_class: SequentialAgent\nname: mid\nsub_agents: [{config_path: deep/leaf.yaml}]\n",
    );
    let leaf = "name: leaf\nmodel: main\ninstruction: Hi.\n";
    write("bot/subs/deep/leaf.yaml", leaf);
    write("bot/node.yaml", leaf);
    write(
        "bot/flow.yaml",
        "agent_class: Workflow\nname: bot\nedges: [[START, node.yaml]]\n",
    );
    write(
        "bot/experiments/x.yaml",
        "set: ../evals/s.yaml\njudge: main\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: flow.yaml}]\n",
    );
    symlink("bot", root.join("link")).unwrap();
    write("elsewhere/inner/file", "");
    symlink("elsewhere/inner", root.join("inner")).unwrap();
    symlink("../bot", root.join("elsewhere/bot")).unwrap();

    let bot = root.join("bot");
    let mut hashes = Vec::new();
    for (from, agent) in [
        (root, bot.to_str().unwrap()),
        (root, "bot"),
        (root, "./bot/"),
        (root, "link"),
        (root, "bot/../bot"),
        (&bot, "."),
        (&bot, "../bot"),
        // The folder above is `elsewhere`, and by the name in `PWD` it is `root`.
        (&root.join("inner"), "../bot"),
    ] {
        for command in ["validate", "experiment"] {
            let ran = run_from(from, command, agent, root);
            let err = text(ran.stderr);
            assert_eq!(ran.status.code(), Some(0), "{command} {agent}: {err}");
        }
        hashes.push(take_hash(root));
    }
    hashes.dedup();
    assert_eq!(hashes.len(), 1, "{hashes:?}");

    // gadk drops `inner/..` from the path, while the system follows the link first. What would run
    // is then not what is hashed.
    std::fs::remove_file(root.join("elsewhere/bot")).unwrap();
    for name in [
        "evals/s.yaml",
        "experiments/x.yaml",
        "agent.yaml",
        "flow.yaml",
    ] {
        let text = std::fs::read_to_string(bot.join(name)).unwrap();
        write(&format!("elsewhere/bot/{name}"), &text);
    }
    write("elsewhere/bot/node.yaml", leaf);
    write("elsewhere/bot/subs/mid.yaml", leaf);
    let ran = run_from(root, "experiment", "inner/../bot", root);
    let err = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(1), "{err}");
    assert!(err.contains("is not among the files"), "{err}");
}

#[test]
fn a_cycle_of_folder_links_ends_an_experiment() {
    use std::os::unix::fs::symlink;

    let dir = experiment("{text: hi}", "1");
    let bot = dir.path().join("bot");
    std::fs::create_dir(bot.join("sub")).unwrap();
    // Each path has two ways on, so the walk doubles with every level.
    symlink("..", bot.join("sub/l1")).unwrap();
    symlink("../sub", bot.join("sub/l2")).unwrap();
    for command in ["experiment", "validate"] {
        let ran = run_from(dir.path(), command, "bot", dir.path());
        let err = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{command}: {err}");
        assert!(err.contains("/bot/sub/l"), "{command}: {err}");
        assert!(err.contains("the link leads back"), "{command}: {err}");
    }
    // Only an experiment reads every folder.
    std::fs::remove_dir_all(bot.join("experiments")).unwrap();
    let ran = run_from(dir.path(), "validate", "bot", dir.path());
    assert_eq!(ran.status.code(), Some(0), "{}", text(ran.stderr));
}

/// The only file in `out/<folder>`.
fn stored(dir: &Path, folder: &str) -> Value {
    let mut files = std::fs::read_dir(dir.join("out").join(folder)).unwrap();
    let path = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_time_limit_stops_an_experiment_like_a_signal() {
    let dir = experiment("{text: hi, delay_ms: 1500}", "1");
    std::fs::write(
        dir.path().join("bot/evals/s.yaml"),
        "name: s\ncases: [{id: long, turns: [hi, ho], expect: [{regex: '.'}]}]\n",
    )
    .unwrap();
    let mut c = run_experiment(dir.path(), "x");
    c.args(["--time-limit", "1"]);
    c.args(["--git-commit", "abc", "--git-dirty", "true"]);
    let ran = output(c);
    let stderr = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(4), "{stderr}");
    assert!(
        stderr.contains("the time limit of 1 seconds is reached"),
        "{stderr}"
    );
    let record = stored(dir.path(), "runs");
    assert_eq!(record["interrupted"], true);
    assert_eq!(
        (&record["git_commit"], &record["git_dirty"]),
        (&json!("abc"), &json!(true))
    );
}

#[test]
fn a_signal_after_the_time_limit_says_what_is_left_of_the_time() {
    let dir = experiment("{hang: true}", "1");
    let mut c = run_experiment(dir.path(), "x");
    c.args(["--time-limit", "1"]);
    let mut child = c.spawn().unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.contains("the time limit of 1 seconds is reached") {
        line.clear();
        assert_ne!(err.read_line(&mut line).unwrap(), 0);
    }
    assert!(line.contains("have 10 seconds"), "{line}");
    std::thread::sleep(Duration::from_secs(3));
    signal(child.id(), "-TERM");
    line.clear();
    err.read_line(&mut line).unwrap();
    signal(child.id(), "-TERM");
    assert_eq!(child.wait().unwrap().code(), Some(130), "{line}");
    let left = line.split_once("in progress have ").unwrap().1;
    let left: u64 = left.split(' ').next().unwrap().parse().unwrap();
    assert!((1..=7).contains(&left), "{line}");
}

/// An experiment that waits for the content of `models.yaml`, and the pipe to write that to.
fn loading_experiment(dir: &Path) -> (Child, std::fs::File) {
    let models = dir.join("models.yaml");
    std::fs::remove_file(&models).unwrap();
    // Reading a named pipe waits until something is written to it.
    let made = Command::new("mkfifo").arg(&models).status().unwrap();
    assert!(made.success());
    let mut c = run_experiment(dir, "x");
    // Longer than a clock can count, which must not keep signals from working.
    c.args(["--time-limit", &u64::MAX.to_string()]);
    let child = c.spawn().unwrap();
    // Opening it waits for the runner to read, and by then the runner catches signals.
    let (tx, opened) = mpsc::channel();
    std::thread::spawn(move || tx.send(std::fs::OpenOptions::new().write(true).open(models)));
    let pipe = opened.recv_timeout(DEADLINE).unwrap();
    (child, pipe.unwrap())
}

#[test]
fn a_signal_while_the_files_are_loading_is_not_lost() {
    let dir = experiment("{text: hi}", "1");
    let models = dir.path().join("models.yaml");
    let content = std::fs::read(&models).unwrap();
    let (mut child, mut pipe) = loading_experiment(dir.path());
    let mut err = BufReader::new(child.stderr.take().unwrap());
    signal(child.id(), "-TERM");
    let mut stderr = String::new();
    // At the end of the output, if the signal has ended the runner.
    err.read_line(&mut stderr).unwrap();
    // Whoever opens it from now on gets a normal file.
    std::fs::remove_file(&models).unwrap();
    std::fs::write(&models, &content).unwrap();
    // This fails if the signal has ended the runner, which the exit code shows.
    let _ = pipe.write_all(&content);
    drop(pipe);
    err.read_to_string(&mut stderr).unwrap();
    let ran = child.wait_with_output().unwrap();
    let stdout = text(ran.stdout);
    assert_eq!(ran.status.code(), Some(4), "{stdout}{stderr}");
    assert!(stdout.contains("cost: $0.0000\n"), "{stdout}");
    let report = stored(dir.path(), "experiments");
    let variants = report["report"]["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    for variant in variants {
        assert_eq!(variant["runs"][0]["transcript"]["error"], "interrupted");
    }
}

#[test]
fn a_second_signal_while_the_files_are_loading_ends_the_process() {
    let dir = experiment("{text: hi}", "1");
    let (mut child, _pipe) = loading_experiment(dir.path());
    let mut err = BufReader::new(child.stderr.take().unwrap());
    signal(child.id(), "-INT");
    let mut line = String::new();
    // By then it waits for the second one.
    err.read_line(&mut line).unwrap();
    assert!(
        line.contains("a second signal ends it at once, without a report"),
        "{line}"
    );
    signal(child.id(), "-INT");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > DEADLINE {
            child.kill().unwrap();
            panic!("still loading");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(status.code(), Some(130));
}

#[test]
fn an_experiment_stores_its_output_in_a_bucket() {
    let dir = experiment("{text: hi}", "1");
    let (host, uploads) = collector();
    let mut c = command(
        dir.path(),
        "experiment",
        &["--name", "x", "--out", "gs://evals/lab"],
    );
    c.env("STORAGE_EMULATOR_HOST", host);
    let ran = output(c);
    let (stdout, stderr) = (text(ran.stdout), text(ran.stderr));
    assert_eq!(ran.status.code(), Some(0), "{stdout}{stderr}");
    assert!(
        stdout.contains("\nreport: gs://evals/lab/experiments/x-"),
        "{stdout}"
    );
    let paths: Vec<_> = uploads.try_iter().map(|(path, _)| path).collect();
    let folders = ["inputs", "experiments", "runs"];
    assert_eq!(paths.len(), folders.len(), "{paths:?}");
    for (path, folder) in paths.iter().zip(folders) {
        assert!(
            path.contains(&format!("name=lab%2f{folder}%2fx-")),
            "{paths:?}"
        );
    }
}

#[test]
fn hidden_files_are_refused() {
    let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
    for hidden in ["set", "agent", "spec"] {
        let dir = experiment("{text: hi}", "1");
        let bot = dir.path().join("bot");
        let file = bot.join("experiments/x.yaml");
        let before = std::fs::read_to_string(&file).unwrap();
        match hidden {
            "set" => {
                std::fs::copy(bot.join("evals/s.yaml"), bot.join("evals/.s.yaml")).unwrap();
                std::fs::write(&file, before.replace("/s.yaml", "/.s.yaml")).unwrap();
            }
            "agent" => {
                std::fs::copy(bot.join("agent.yaml"), bot.join(".alt.yaml")).unwrap();
                std::fs::write(
                    &file,
                    before.replace("{name: b}", "{name: b, agent: .alt.yaml}"),
                )
                .unwrap();
            }
            _ => {
                std::fs::write(dir.path().join(".spec.yaml"), spec).unwrap();
                let tools = "tools:\n  o: {type: openapi, spec: .spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
                std::fs::write(dir.path().join("tools.yaml"), tools).unwrap();
            }
        }
        let ran = output(run_experiment(dir.path(), "x"));
        let stderr = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{hidden}: {stderr}");
        assert!(stderr.contains("hidden file"), "{hidden}: {stderr}");
    }
}
