//! Remote tools on a stub MCP server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{McpStub, TeamDir};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::chat::Chat;
use runtime::experiment::ExperimentPlan;
use runtime::tools::EndpointKind;

/// An agent whose model calls the tool `tool` and then answers, with the filter `tools`.
async fn team(tool: &str, tools: &str) -> (TeamDir, McpStub, McpStub) {
    let (live, test) = (McpStub::start().await, McpStub::start().await);
    let model = |replies: &str| {
        format!(
            "{{provider: fake, model: f, price: {{input: 1, output: 1}}, replies: [{replies}]}}"
        )
    };
    let call = format!("{{call: {{name: {tool}, args: {{}}}}}}, {{text: done}}");
    let models = format!(
        "models:\n  main: {}\n  judge: {}\n",
        model(&call),
        model("")
    );
    let mut t = TeamDir::new(&models);
    t.env.0.insert("ORDERS_TOKEN".into(), "secret".into());
    t.write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: mcp, endpoints: {{live: '{}', test: '{}'}}, auth: {{bearer_env: ORDERS_TOKEN}}}}\n",
            live.url, test.url
        ),
    );
    t.write(
        "agents/bot/agent.yaml",
        &format!(
            "name: bot\nmodel: main\ninstruction: Help.\ntools: [{{name: RemoteTool, args: {{endpoint: orders{tools}}}}}]\n"
        ),
    );
    (t, live, test)
}

async fn chat(t: &TeamDir, endpoints: EndpointKind) -> Result<String, runtime::Error> {
    let options = LoadOptions::new(endpoints);
    let bundle = AgentBundle::load(&t.agent_dir(), &t.team(), &options)
        .await
        .unwrap();
    let chat = Chat::new(&bundle).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(20), chat.send("hi"));
    reply.await.unwrap()
}

/// Asserts that the server was used, and got the token with every request.
fn assert_token(stub: &McpStub) {
    let requests = stub.requests.lock().unwrap();
    assert!(requests.iter().any(|(_, m)| m == "tools/list"));
    for (auth, method) in requests.iter() {
        assert_eq!(auth, "Bearer secret", "{method}");
    }
}

#[tokio::test]
async fn the_chosen_endpoint_gets_the_token_with_every_request() {
    for kind in [EndpointKind::Live, EndpointKind::Test] {
        let (t, live, test) = team("lookup", "").await;
        assert_eq!(chat(&t, kind).await.unwrap(), "done");
        let (used, unused) = match kind {
            EndpointKind::Live => (live, test),
            EndpointKind::Test => (test, live),
        };
        assert_eq!(used.calls(), ["lookup"]);
        assert_token(&used);
        assert!(unused.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_tool_that_the_filter_leaves_out_cannot_be_called() {
    let (t, live, _) = team("delete", "").await;
    let _ = chat(&t, EndpointKind::Live).await;
    assert_eq!(live.calls(), ["delete"]);
    let (t, live, _) = team("delete", ", tools: [lookup]").await;
    let _ = chat(&t, EndpointKind::Live).await;
    assert!(live.calls().is_empty());
    assert_token(&live);
}

#[tokio::test]
async fn an_experiment_calls_only_the_test_server() {
    let (t, live, test) = team("lookup", "").await;
    t.write(
        "agents/bot/evals/s.yaml",
        "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n",
    )
    .write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\njudge: judge\nvariants: [{name: a}, {name: b}]\n",
    );
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    plan.run(&team, &t.dir.path().join("out")).await.unwrap();
    assert!(test.calls().contains(&"lookup".to_owned()));
    assert_token(&test);
    assert!(live.requests.lock().unwrap().is_empty());
}

/// A client of the server is not told what a remote server answered. `lab run` still shows it.
#[tokio::test]
async fn a_client_does_not_get_a_tool_servers_error() {
    let refuse = |headers: axum::http::HeaderMap| async move {
        let got = headers["authorization"].to_str().unwrap().to_owned();
        (
            axum::http::StatusCode::BAD_REQUEST,
            format!("refused {got}"),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let app = axum::Router::new().route("/mcp", axum::routing::post(refuse));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (t, _, _) = team("lookup", "").await;
    t.write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: mcp, endpoints: {{live: '{url}', test: '{url}'}}, auth: {{bearer_env: ORDERS_TOKEN}}}}\n"
        ),
    );
    let shown = chat(&t, EndpointKind::Test).await.unwrap_err().to_string();
    assert!(shown.contains("refused"), "{shown}");

    let s = t.start().await;
    let failed = "failed to run agent: the run failed; its trace says why\n";
    let (status, run) = s.run_text("/run", "a").await;
    assert_eq!((status, run.as_str()), (500, failed));
    let (status, sse) = s.run_text("/run_sse", "b").await;
    let failed = "event: error\ndata: {\"error\":\"the run failed; its trace says why\"}\n\n";
    assert_eq!((status, sse.as_str()), (200, failed));
}
