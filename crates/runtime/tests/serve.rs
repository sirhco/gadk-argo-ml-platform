//! The server, over HTTP, with scripted models.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{TeamDir, main_model, token_auth};
use futures::StreamExt as _;
use runtime::serve::ServeConfig;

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

#[tokio::test]
async fn live_sessions_are_off_unless_allowed() {
    async fn upgrade(s: &common::TestServer) -> reqwest::Response {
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
