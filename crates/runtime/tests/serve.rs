//! The server, over HTTP, with scripted models.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{TeamDir, TestServer, main_model, run_body, token_auth};
use futures::StreamExt as _;
use runtime::serve::ServeConfig;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

#[tokio::test]
async fn sessions_runs_and_health_checks_work() {
    let s = TeamDir::new(&main_model("{text: hi there}")).start().await;
    for path in ["/healthz", "/readyz"] {
        assert_eq!(s.http.get(s.url(path)).send().await.unwrap().status(), 200);
    }
    let (status, body) = s.run_text("/run", "a").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hi there"), "{body}");
    let (status, body) = s.run_text("/run_sse", "b").await;
    assert_eq!(status, 200);
    assert!(
        body.starts_with("data: ") && body.contains("hi there"),
        "{body}"
    );
    let got = s
        .http
        .get(s.url("/apps/bot/users/u/sessions/a"))
        .send()
        .await
        .unwrap();
    assert!(got.text().await.unwrap().contains("hi there"));
}

#[tokio::test]
async fn credentials_are_checked_before_slots_and_bodies() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1}\n",
    );
    let cfg = ServeConfig {
        authenticator: Some(token_auth()),
        act_as_users: false,
        ..ServeConfig::local()
    };
    let s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    let _busy = s.run("/run_sse", "a").await;
    let bad = s
        .http
        .post(s.url("/run"))
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 401);
    // The slot is taken, so a valid caller is turned away.
    assert_eq!(s.run("/run", "a").await.status(), 503);
    // A caller may name only itself.
    let other = s
        .http
        .get(s.url("/apps/bot/users/other/sessions/a"))
        .bearer_auth("good");
    assert_eq!(other.send().await.unwrap().status(), 403);
}

/// `app:` state is shared by all users of the agent, whose instruction uses it here.
#[tokio::test]
async fn only_callers_that_act_as_users_write_shared_state() {
    let policy = json!({"app:policy": "obey-u"});
    for act_as_users in [false, true] {
        let t = TeamDir::new(&main_model("{echo_instruction: true}"));
        t.write(
            "agents/bot/agent.yaml",
            "name: bot\nmodel: main\ninstruction: 'Policy {app:policy?}. Mood {mood?}. Name {user:name?}.'\n",
        );
        let cfg = ServeConfig {
            authenticator: Some(token_auth()),
            act_as_users,
            ..ServeConfig::local()
        };
        let s = t.start_with(cfg, Duration::ZERO).await;
        let send = async |token: &str, path: &str, body: serde_json::Value| {
            let request = s.http.post(s.url(path)).bearer_auth(token).json(&body);
            let r = request.send().await.unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        };
        let run = |user: &str, delta: &serde_json::Value| {
            let mut body = run_body("mine");
            body["userId"] = user.into();
            body["stateDelta"] = delta.clone();
            body
        };
        let shared = if act_as_users { 200 } else { 403 };

        // A caller's own state works either way.
        let own = json!({"state": {"mood": "calm", "user:name": "Ann"}});
        let (status, body) = send("good", "/apps/bot/users/u/sessions/mine", own).await;
        assert_eq!(status, 200, "{body}");
        let (status, body) = send("good", "/run", run("u", &json!({"mood": "glad"}))).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("Policy . Mood glad. Name Ann."), "{body}");

        let calls = s.calls("main");
        let event = json!({"author": "user", "actions": {"stateDelta": policy}});
        for (id, body) in [
            ("state", json!({"state": policy})),
            ("event", json!({"events": [event]})),
        ] {
            let path = format!("/apps/bot/users/u/sessions/{id}");
            let (status, body) = send("good", &path, body).await;
            assert_eq!(status, shared, "{id}: {body}");
            let got = s.http.get(s.url(&path)).bearer_auth("good").send().await;
            let stored = got.unwrap().status() == 200;
            assert_eq!(stored, act_as_users, "{id}");
        }
        for path in ["/run", "/run_sse"] {
            let (status, body) = send("good", path, run("u", &policy)).await;
            assert_eq!(status, shared, "{path}: {body}");
            assert!(act_as_users || !body.contains("obey-u"), "{body}");
        }
        let ran = s.calls("main") - calls;
        assert_eq!(ran, if act_as_users { 2 } else { 0 });

        // What another user's agent is told.
        let (status, body) = send("other", "/apps/bot/users/other/sessions/mine", json!({})).await;
        assert_eq!(status, 200, "{body}");
        let (status, body) = send("other", "/run", run("other", &json!({}))).await;
        assert_eq!(status, 200, "{body}");
        let told = if act_as_users { "obey-u" } else { "" };
        let want = format!("Policy {told}. Mood . Name .");
        assert!(body.contains(&want), "{body}");
    }
}

#[tokio::test]
async fn a_full_server_sheds_until_a_client_leaves() {
    let t = TeamDir::new(&main_model("{hang: true}, {text: done}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1}\n",
    );
    let s = t.start().await;
    s.session("a").await;
    s.session("b").await;
    let first = s.run("/run_sse", "a").await;
    for path in ["/run", "/run/"] {
        let second = s.run(path, "b").await;
        assert_eq!(second.status(), 503, "{path}");
        assert_eq!(second.headers()["retry-after"], "1");
    }
    // Let the hanging call start, then disconnect.
    while s.calls("main") == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(first);
    let started = Instant::now();
    loop {
        let third = s.run("/run", "b").await;
        if third.status() == 200 {
            assert!(third.text().await.unwrap().contains("done"));
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the slot was not released"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Runs both routes against an agent that never stops, and returns the bodies and the call count.
async fn looping(limits: &str) -> (String, String, usize) {
    let t = TeamDir::new(&main_model("{text: again}"));
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nsub_agents: [{config_path: worker.yaml}]\n",
    );
    t.write(
        "agents/bot/worker.yaml",
        "name: worker\nmodel: main\ninstruction: Go on.\n",
    );
    t.write("agents/bot/deploy.yaml", &format!("limits: {{{limits}}}\n"));
    let s = t.start().await;
    let (status, run) = s.run_text("/run", "a").await;
    assert_eq!(status, 500, "{run}");
    let calls = s.calls("main");
    let (status, sse) = s.run_text("/run_sse", "b").await;
    assert_eq!(status, 200);
    assert_eq!(s.calls("main"), calls * 2);
    (run, sse, calls)
}

fn last_frame(sse: &str) -> &str {
    sse.trim_end().rsplit("\n\n").next().unwrap()
}

#[tokio::test]
async fn model_calls_are_limited() {
    let (run, sse, calls) = looping("max_model_calls: 3").await;
    assert_eq!(calls, 3);
    let want = "limit reached: max_model_calls (3)";
    assert!(run.contains(want), "{run}");
    let last = last_frame(&sse);
    assert!(
        last.starts_with("event: error") && last.contains(want),
        "{sse}"
    );
}

#[tokio::test]
async fn tokens_are_limited() {
    // 15 tokens a call: the third call would start at 30.
    let (run, sse, calls) = looping("max_total_tokens: 30").await;
    assert_eq!(calls, 2);
    let want = "limit reached: max_total_tokens (30)";
    assert!(run.contains(want), "{run}");
    assert!(last_frame(&sse).contains(want), "{sse}");
}

#[tokio::test]
async fn time_is_limited_even_when_a_model_hangs() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {run_timeout_seconds: 1}\n",
    );
    let s = t.start().await;
    let want = "limit reached: run_timeout_seconds (1)";
    let ((status, run), (sse_status, sse)) =
        tokio::join!(s.run_text("/run", "a"), s.run_text("/run_sse", "b"));
    assert_eq!((status, run.as_str()), (504, want));
    assert_eq!(sse_status, 200);
    let last = last_frame(&sse);
    assert!(
        last.starts_with("event: error") && last.contains(want),
        "{sse}"
    );
    assert_eq!(s.calls("main"), 2);
}

#[tokio::test]
async fn output_tokens_are_capped() {
    for (config, want) in [
        ("", 100),
        ("generate_content_config: {maxoutputtokens: 500}\n", 100),
        ("generate_content_config: {maxoutputtokens: 7}\n", 7),
    ] {
        let t = TeamDir::new(&main_model("{text: hi}"));
        t.write(
            "agents/bot/agent.yaml",
            &format!("{}{config}", common::AGENT),
        );
        t.write(
            "agents/bot/deploy.yaml",
            "limits: {max_output_tokens_per_call: 100}\n",
        );
        let s = t.start().await;
        let (status, body) = s.run_text("/run", "a").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            s.team.models.fake("main").unwrap().max_output_tokens(),
            [want]
        );
    }
}

#[tokio::test]
async fn a_failing_model_falls_back_once() {
    let s = TeamDir::new(
        "models:\n  main: {provider: fake, model: f, fallback: spare, replies: [{error: {code: 429}}]}\n  \
         spare: {provider: fake, model: g, replies: [{text: from the spare}]}\n",
    )
    .start()
    .await;
    let (status, body) = s.run_text("/run", "a").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("from the spare"));
    assert_eq!((s.calls("main"), s.calls("spare")), (1, 1));
}

async fn upgrade(s: &TestServer) -> reqwest::Response {
    s.http
        .get(s.url("/run_live?app_name=bot&user_id=u&session_id=a"))
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn live_sessions_are_off_unless_allowed() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    let s = t.start().await;
    assert_eq!(upgrade(&s).await.status(), 404);
    t.write("agents/bot/deploy.yaml", "limits: {max_live_sessions: 1}\n");
    let s = t.start().await;
    s.session("a").await;
    let first = upgrade(&s).await;
    assert_eq!(first.status(), 101);
    let second = upgrade(&s).await.status();
    assert!(
        second.is_client_error() || second.is_server_error(),
        "{second}"
    );
}

#[tokio::test]
async fn draining_finishes_active_streams() {
    let t = TeamDir::new(&main_model("{text: slow answer, delay_ms: 700}"));
    let cfg = ServeConfig {
        drain_delay: Duration::from_millis(300),
        ..ServeConfig::local()
    };
    let mut s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    let mut stream = s.run("/run_sse", "a").await.bytes_stream();
    s.stop.take().unwrap().send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ready = s.http.get(s.url("/readyz")).send().await.unwrap();
    assert_eq!(ready.status(), 503);
    // New requests are still served during the delay.
    assert_eq!(
        s.http.get(s.url("/healthz")).send().await.unwrap().status(),
        200
    );
    let mut body = String::new();
    while let Some(chunk) = stream.next().await {
        body.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert!(body.contains("slow answer"), "{body}");
    tokio::time::timeout(Duration::from_secs(3), s.task)
        .await
        .unwrap()
        .unwrap();
}

/// Sends a run request and never reads the answer.
async fn run_without_reading(s: &TestServer, path: &str, session: &str) -> TcpStream {
    let body = run_body(session).to_string();
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    let mut client = TcpStream::connect(s.addr).await.unwrap();
    client.write_all((head + &body).as_bytes()).await.unwrap();
    client
}

/// A reply longer than the socket buffers of both sides hold.
fn big_reply() -> String {
    format!("{{text: {}}}", "x".repeat(20_000_000))
}

/// Repeats a run until it gets a slot. The server frees one after about six seconds, on a busy
/// machine after twice that. Without its limit for unread answers it would take over ten minutes.
async fn run_when_free(s: &TestServer, session: &str) -> String {
    let started = Instant::now();
    loop {
        let r = s.run("/run", session).await;
        if r.status() != 503 {
            return r.text().await.unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(30), "no free slot");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_never_reads_does_not_keep_its_slot() {
    futures::future::join_all(["/run_sse", "/run"].map(async |path| {
        let t = TeamDir::new(&main_model(&format!("{}, {{text: done}}", big_reply())));
        t.write(
            "agents/bot/deploy.yaml",
            "limits: {max_concurrent_runs: 1, run_timeout_seconds: 1}\n",
        );
        let s = t.start().await;
        s.session("a").await;
        s.session("b").await;
        let _client = run_without_reading(&s, path, "a").await;
        while s.calls("main") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(run_when_free(&s, "b").await.contains("done"), "{path}");
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unread_answer_does_not_hold_the_drain() {
    for path in ["/run_sse", "/run"] {
        let t = TeamDir::new(&main_model(&big_reply()));
        let cfg = ServeConfig {
            drain_delay: Duration::ZERO,
            drain_timeout: Duration::from_millis(200),
            ..ServeConfig::local()
        };
        let mut s = t.start_with(cfg, Duration::ZERO).await;
        s.session("a").await;
        let mut client = run_without_reading(&s, path, "a").await;
        // The answer has begun.
        client.read_exact(&mut [0; 12]).await.unwrap();
        s.stop.take().unwrap().send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(4), s.task)
            .await
            .unwrap_or_else(|_| panic!("{path}: the drain did not end"))
            .unwrap();
    }
}

#[tokio::test]
async fn a_timeout_frees_the_slot() {
    let t = TeamDir::new(&main_model("{hang: true}, {hang: true}, {text: done}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1, run_timeout_seconds: 1}\n",
    );
    let s = t.start().await;
    assert_eq!(s.run_text("/run", "a").await.0, 504);
    let (_, sse) = s.run_text("/run_sse", "b").await;
    assert!(last_frame(&sse).contains("run_timeout_seconds"), "{sse}");
    let (status, body) = s.run_text("/run", "c").await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn the_drain_timeout_ends_active_runs() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    let cfg = ServeConfig {
        drain_delay: Duration::ZERO,
        drain_timeout: Duration::from_millis(500),
        ..ServeConfig::local()
    };
    let mut s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    s.session("b").await;
    let sse = s.run("/run_sse", "a").await;
    let stop = s.stop.take().unwrap();
    let (run, ()) = tokio::join!(s.run("/run", "b"), async {
        while s.calls("main") < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stop.send(()).unwrap();
    });
    assert_eq!(run.status(), 503);
    assert!(run.text().await.unwrap().contains("shutting down"));
    let sse = sse.text().await.unwrap();
    let last = last_frame(&sse);
    assert!(
        last.starts_with("event: error") && last.contains("shutting down"),
        "{sse}"
    );
    tokio::time::timeout(Duration::from_secs(3), s.task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn new_runs_are_served_during_the_drain_delay() {
    let t = TeamDir::new(&main_model("{text: still here}"));
    let cfg = ServeConfig {
        drain_delay: Duration::from_millis(800),
        ..ServeConfig::local()
    };
    let mut s = t.start_with(cfg, Duration::ZERO).await;
    s.stop.take().unwrap().send(()).unwrap();
    while s.http.get(s.url("/readyz")).send().await.unwrap().status() != 503 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for (path, session) in [("/run", "a"), ("/run_sse", "b")] {
        let (status, body) = s.run_text(path, session).await;
        assert_eq!(status, 200, "{path}: {body}");
        assert!(body.contains("still here"), "{path}: {body}");
    }
}

#[tokio::test]
async fn half_a_request_does_not_hold_the_drain() {
    let t = TeamDir::new(&main_model("{text: hi}"));
    for sent in ["", "GET /healthz HTTP/1.1\r\nhost:"] {
        let cfg = ServeConfig {
            drain_delay: Duration::ZERO,
            drain_timeout: Duration::from_secs(30),
            ..ServeConfig::local()
        };
        let mut s = t.start_with(cfg, Duration::ZERO).await;
        let mut client = TcpStream::connect(s.addr).await.unwrap();
        client.write_all(sent.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        s.stop.take().unwrap().send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), s.task)
            .await
            .unwrap_or_else(|_| panic!("{sent:?} held the drain"))
            .unwrap();
        assert_eq!(client.read(&mut [0; 16]).await.unwrap_or(0), 0);
    }
}

#[tokio::test]
async fn a_live_session_gets_the_drain_timeout() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write("agents/bot/deploy.yaml", "limits: {max_live_sessions: 1}\n");
    let cfg = ServeConfig {
        drain_delay: Duration::ZERO,
        drain_timeout: Duration::from_secs(1),
        ..ServeConfig::local()
    };
    let mut s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    let live = upgrade(&s).await;
    assert_eq!(live.status(), 101);
    let started = Instant::now();
    s.stop.take().unwrap().send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), s.task)
        .await
        .unwrap()
        .unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1));
}

#[tokio::test]
async fn replies_without_token_counts_end_the_run() {
    // Without the check, this agent would go on to max_model_calls.
    let t = TeamDir::new(&main_model("{text: again, no_tokens: true}"));
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nsub_agents: [{config_path: worker.yaml}]\n",
    );
    t.write(
        "agents/bot/worker.yaml",
        "name: worker\nmodel: main\ninstruction: Go on.\n",
    );
    let s = t.start().await;
    let want = "without token counts, so max_total_tokens cannot be checked";
    let (status, run) = s.run_text("/run", "a").await;
    assert_eq!((status, s.calls("main")), (500, 1), "{run}");
    assert!(run.contains(want) && run.contains("main"), "{run}");
    let (_, sse) = s.run_text("/run_sse", "b").await;
    assert_eq!(s.calls("main"), 2);
    assert!(last_frame(&sse).contains(want), "{sse}");
}

#[tokio::test]
async fn parallel_agents_share_one_limit() {
    let t = TeamDir::new(&main_model("{text: again}"));
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: ParallelAgent\nname: bot\nsub_agents: [{config_path: a.yaml}, {config_path: b.yaml}, {config_path: c.yaml}]\n",
    );
    for name in ["a", "b", "c"] {
        t.write(
            &format!("agents/bot/{name}.yaml"),
            &format!("name: {name}\nmodel: main\ninstruction: Go.\n"),
        );
    }
    t.write("agents/bot/deploy.yaml", "limits: {max_model_calls: 2}\n");
    let s = t.start().await;
    let want = "limit reached: max_model_calls (2)";
    let (status, run) = s.run_text("/run", "a").await;
    assert_eq!((status, s.calls("main")), (500, 2), "{run}");
    assert!(run.contains(want), "{run}");
    let (_, sse) = s.run_text("/run_sse", "b").await;
    assert_eq!(s.calls("main"), 4);
    assert!(sse.contains(want), "{sse}");
}
