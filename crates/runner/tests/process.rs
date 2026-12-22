//! The `runner` binary: startup checks, signals, logs and traces.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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
    let mut c = Command::new(env!("CARGO_BIN_EXE_runner"));
    c.current_dir(dir)
        .args([
            "serve",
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
        let out = c.output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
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

fn read_request(mut s: &TcpStream) -> Option<(String, Vec<u8>)> {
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
    Some((head.split(' ').nth(1).unwrap().to_owned(), body))
}

/// An address that was free a moment ago.
fn free_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

async fn ready(addr: &str) -> u16 {
    let r = reqwest::get(format!("http://{addr}/readyz")).await;
    r.map(|r| r.status().as_u16()).unwrap_or(0)
}

/// Waits until the runner serves, then creates session `s` of user `u`.
async fn open_session(addr: &str) {
    let started = Instant::now();
    while ready(addr).await != 200 {
        assert!(started.elapsed() < Duration::from_secs(20), "not ready");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let create = reqwest::Client::new()
        .post(format!("http://{addr}/apps/bot/users/u/sessions/s"))
        .json(&json!({}));
    assert_eq!(create.send().await.unwrap().status(), 200);
}

fn message(text: &str) -> Value {
    json!({
        "appName": "bot", "userId": "u", "sessionId": "s",
        "newMessage": {"role": "user", "parts": [{"text": text}]}
    })
}

/// Sends SIGTERM.
fn terminate(child: &Running) {
    let killed = Command::new("kill")
        .args(["-TERM", &child.0.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
}

/// The log until the runner exits.
fn logs(child: &mut Running) -> String {
    let mut logs = String::new();
    let mut out = child.0.stdout.take().unwrap();
    out.read_to_string(&mut logs).unwrap();
    assert_eq!(child.0.wait().unwrap().code(), Some(0), "{logs}");
    logs
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[tokio::test]
async fn sigterm_drains_flushes_and_exits_cleanly() {
    let dir = team("{text: a slow answer, delay_ms: 1500}");
    let addr = free_addr();
    let (otlp, posts) = collector();
    let child = runner(dir.path(), &["--local", "--listen", &addr])
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", otlp)
        .env("GIT_SHA", "abc123")
        .env("BUILD_ID", "build-7")
        .spawn()
        .unwrap();
    let mut child = Running(child);
    open_session(&addr).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run_sse"))
        .bearer_auth("secret-token")
        .json(&message("private-question"))
        .send()
        .await
        .unwrap();
    terminate(&child);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ready(&addr).await, 503);
    assert!(run.text().await.unwrap().contains("a slow answer"));

    let logs = logs(&mut child);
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
            "tools:\n  orders: {{type: openapi, spec: spec.yaml, endpoints: {{live: 'http://{}'}}}}\n",
            free_addr()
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
    let addr = free_addr();
    let child = runner(dir.path(), &["--local", "--listen", &addr])
        .spawn()
        .unwrap();
    let mut child = Running(child);
    open_session(&addr).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run"))
        .json(&message("x"));
    let body = run.send().await.unwrap().text().await.unwrap();
    assert!(
        body.contains("private-argument") && body.contains("sorry"),
        "{body}"
    );
    terminate(&child);
    let logs = logs(&mut child);
    for level in ["WARN", "ERROR"] {
        assert!(logs.contains(&format!(r#""level":"{level}""#)), "{logs}");
    }
    assert!(!logs.contains("private-argument"), "{logs}");
}

#[tokio::test]
async fn the_text_of_a_live_session_error_is_not_logged() {
    let dir = team("{text: hi}");
    std::fs::write(
        dir.path().join("bot/deploy.yaml"),
        "limits: {max_live_sessions: 1}\n",
    )
    .unwrap();
    let addr = free_addr();
    let child = runner(dir.path(), &["--local", "--listen", &addr])
        .spawn()
        .unwrap();
    let mut child = Running(child);
    open_session(&addr).await;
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
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(live);
    terminate(&child);
    let logs = logs(&mut child);
    assert!(!logs.contains("no live sessions"), "{logs}");
    let warned = logs
        .lines()
        .any(|l| l.contains(r#""level":"WARN""#) && l.contains("live session"));
    assert!(warned, "{logs}");
}
