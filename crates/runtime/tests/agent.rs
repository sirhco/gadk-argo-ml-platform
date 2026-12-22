//! Building an agent from its folder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use gadk_platform::env::MapEnv;
use runtime::Error;
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::tools::EndpointKind;

const TOOL: &str = "tools: [{name: RemoteTool, args: {endpoint: orders}}]\n";

async fn load(agent: &str, change: impl Fn(&mut LoadOptions)) -> Result<AgentBundle, Error> {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f}\n  other: {provider: fake, model: g}\n",
    );
    write(
        "tools.yaml",
        "tools:\n  orders: {type: mcp, endpoints: {live: 'http://127.0.0.1:9'}}\n",
    );
    write("agent.yaml", agent);
    write("sub.yaml", "name: sub\nmodel: main\ninstruction: Hi.\n");
    let p: &Path = dir.path();
    let env = Arc::new(MapEnv::default());
    let team = Team::load(&p.join("models.yaml"), &p.join("tools.yaml"), env)?;
    let mut options = LoadOptions::new(EndpointKind::Live);
    change(&mut options);
    AgentBundle::load(p, &team, &options).await
}

#[tokio::test]
async fn a_model_change_reaches_only_the_root() {
    let agent = "name: bot\nmodel: main\ninstruction: Hi.\nsub_agents: [{config_path: sub.yaml}]\n";
    let b = load(agent, |_| {}).await.unwrap();
    assert_eq!(b.agent.name(), "bot");
    assert_eq!(b.models.iter().collect::<Vec<_>>(), ["main"]);
    let b = load(agent, |o| o.root_model = Some("other".into()))
        .await
        .unwrap();
    assert_eq!(b.models.iter().collect::<Vec<_>>(), ["main", "other"]);
}

#[tokio::test]
async fn problems_name_the_file_and_the_cause() {
    let base = "name: bot\ninstruction: Hi.\n";
    for (extra, want) in [
        ("", "'model' is required"),
        ("model: nope\n", "unknown model \"nope\""),
        ("model: main\nmodle: x\n", "unknown key modle"),
        (
            "model: main\ntools: [{name: AgentTool}]\n",
            "tool 'AgentTool' is not allowed",
        ),
        (
            "model: main\ntools: [{name: RemoteTool, args: {endpoint: nope}}]\n",
            "unknown tool \"nope\"",
        ),
        (
            "model: main\ntools: [{name: RemoteTool, args: {url: x}}]\n",
            "unknown key args.url",
        ),
    ] {
        let e = load(&format!("{base}{extra}"), |_| {}).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        let e = e.to_string();
        assert!(
            e.contains("agent.yaml: ") && e.contains(want),
            "{extra}: {e}"
        );
    }
}

#[tokio::test]
async fn a_test_endpoint_is_required_only_for_tests() {
    let agent = format!("name: bot\nmodel: main\ninstruction: Hi.\n{TOOL}");
    load(&agent, |_| {}).await.unwrap();
    let e = load(&agent, |o| o.endpoints = EndpointKind::Test)
        .await
        .err()
        .unwrap();
    assert!(
        e.to_string().contains("\"orders\" has no test endpoint"),
        "{e}"
    );
}
