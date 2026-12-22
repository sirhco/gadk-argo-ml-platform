//! Building an agent from its folder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gadk_platform::env::MapEnv;
use runtime::Error;
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::tools::EndpointKind;
use runtime::validate::validate;

const SUB: &str = "name: sub\nmodel: main\ninstruction: Hi.\n";
const WITH_SUB: &str =
    "name: bot\nmodel: main\ninstruction: Hi.\nsub_agents: [{config_path: sub.yaml}]\n";
const TOOL: &str = "tools: [{name: RemoteTool, args: {endpoint: orders}}]\n";

/// An agent folder `bot` with a team's files, in a temporary directory.
fn folder(agent: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("bot");
    std::fs::create_dir(&dir).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f}\n  other: {provider: fake, model: g}\n",
    );
    write(
        "tools.yaml",
        "tools:\n  orders: {type: mcp, endpoints: {live: 'http://127.0.0.1:9'}}\n",
    );
    write("agent.yaml", agent);
    write("sub.yaml", SUB);
    (tmp, dir)
}

async fn load_from(p: &Path, change: impl Fn(&mut LoadOptions)) -> Result<AgentBundle, Error> {
    let env = Arc::new(MapEnv::default());
    let team = Team::load(&p.join("models.yaml"), &p.join("tools.yaml"), env)?;
    let mut options = LoadOptions::new(EndpointKind::Live);
    change(&mut options);
    AgentBundle::load(p, &team, &options).await
}

async fn load(agent: &str, change: impl Fn(&mut LoadOptions)) -> Result<AgentBundle, Error> {
    let (_tmp, dir) = folder(agent);
    load_from(&dir, change).await
}

#[tokio::test]
async fn a_model_change_reaches_only_the_root() {
    let b = load(WITH_SUB, |_| {}).await.unwrap();
    assert_eq!(b.agent.name(), "bot");
    assert_eq!(b.models.iter().collect::<Vec<_>>(), ["main"]);
    let b = load(WITH_SUB, |o| o.root_model = Some("other".into()))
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

/// These run at the model's provider, where neither the tool list nor test endpoints apply.
#[tokio::test]
async fn agent_files_cannot_add_provider_tools() {
    for (config, field) in [
        ("tools: [{codeexecution: {}}]", "tools"),
        (
            "tools: [{retrieval: {externalapi: {endpoint: 'https://live.example'}}}]",
            "tools",
        ),
        ("tools: [{mcpservers: [{name: x}]}]", "tools"),
        ("cachedcontent: cachedContents/x", "cachedcontent"),
    ] {
        let add = format!("generate_content_config: {{{config}}}\n");
        let (_tmp, dir) = folder(WITH_SUB);
        for (file, text) in [("agent.yaml", WITH_SUB), ("sub.yaml", SUB)] {
            std::fs::write(dir.join(file), format!("{text}{add}")).unwrap();
            let live = load_from(&dir, |_| {}).await.err();
            let test = load_from(&dir, |o| o.endpoints = EndpointKind::Test).await;
            let (models, tools) = (dir.join("models.yaml"), dir.join("tools.yaml"));
            let checked = validate(&models, &tools, std::slice::from_ref(&dir)).await;
            for (how, e) in [
                ("live", live),
                ("test", test.err()),
                ("validate", checked.err()),
            ] {
                let e = e.unwrap_or_else(|| panic!("{how} {file} {config}: accepted"));
                assert!(matches!(e, Error::Invalid(_)), "{how}: {e:?}");
                let e = e.to_string();
                let want = format!("'generate_content_config.{field}' is not allowed");
                assert!(e.contains(file) && e.contains(&want), "{how} {file}: {e}");
            }
            std::fs::write(dir.join(file), text).unwrap();
        }
        load_from(&dir, |_| {}).await.unwrap();
    }
}

#[tokio::test]
async fn a_broken_prompt_file_is_named_but_not_quoted() {
    let (_tmp, dir) = folder("name: bot\nmodel: main\ninstruction_prompt: greet\n");
    std::fs::create_dir(dir.join("prompts")).unwrap();
    for text in [
        "name: greet\nversions: sk-private\n",
        "name: greet\nsk-private: 1\nsk-private: 2\n",
        "name: [sk-private\n",
        "sk-private\n",
    ] {
        std::fs::write(dir.join("prompts/greet.yaml"), text).unwrap();
        let e = load_from(&dir, |_| {}).await.err().unwrap().to_string();
        assert!(e.contains("greet.yaml"), "{e}");
        assert!(!e.contains("private"), "{text}: {e}");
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

/// The rule of gadk's `Runner`, which would otherwise refuse the agent only when it is served.
#[tokio::test]
async fn agent_names_are_unique_in_the_tree() {
    let group = |name: &str, sub: &str| {
        format!(
            "agent_class: SequentialAgent\nname: {name}\nsub_agents: [{{config_path: {sub}}}]\n"
        )
    };
    let two = "agent_class: SequentialAgent\nname: bot\nsub_agents: [{config_path: a.yaml}, {config_path: b.yaml}]\n";
    let workflow = "agent_class: Workflow\nname: bot\nedges: [[START, a.yaml, b.yaml]]\n";
    let sub = |name: &str| SUB.replace("sub", name);
    for (case, root, a, b, want) in [
        ("root", two, sub("bot"), sub("b"), "duplicate: \"bot\""),
        ("siblings", two, sub("x"), sub("x"), "duplicate: \"x\""),
        (
            "deeper",
            two,
            group("a", "sub.yaml"),
            sub("sub"),
            "duplicate: \"sub\"",
        ),
        (
            "one file twice",
            two,
            group("a", "sub.yaml"),
            group("b", "sub.yaml"),
            "\"sub\" agent cannot have >1 parents",
        ),
        (
            "workflow",
            workflow,
            sub("bot"),
            sub("b"),
            "duplicate: \"bot\"",
        ),
    ] {
        let (_tmp, dir) = folder(root);
        std::fs::write(dir.join("a.yaml"), a).unwrap();
        std::fs::write(dir.join("b.yaml"), b).unwrap();
        let e = load_from(&dir, |_| {}).await.err();
        let e = e.unwrap_or_else(|| panic!("{case}: loaded"));
        assert!(matches!(e, Error::Invalid(_)), "{case}: {e:?}");
        let e = e.to_string();
        assert!(
            e.contains("agent.yaml: ") && e.contains(want),
            "{case}: {e}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_agent_file_stays_in_the_agent_folder() {
    use std::os::unix::fs::symlink;

    let (tmp, dir) = folder(WITH_SUB);
    let outside = tmp.path().join("outside.yaml");
    std::fs::write(&outside, SUB).unwrap();
    symlink(&outside, dir.join("link.yaml")).unwrap();
    symlink(tmp.path(), dir.join("up")).unwrap();
    for file in [
        "../outside.yaml",
        "../bot/agent.yaml",
        "x/../agent.yaml",
        "link.yaml",
        "up/outside.yaml",
        "",
        outside.to_str().unwrap(),
        dir.join("agent.yaml").to_str().unwrap(),
    ] {
        let e = load_from(&dir, |o| o.file = file.into()).await.err();
        let e = e.unwrap_or_else(|| panic!("{file}: loaded"));
        assert!(matches!(e, Error::Invalid(_)), "{file}: {e:?}");
        let e = e.to_string();
        assert!(e.contains(&format!("agent file {file:?}: ")), "{file}: {e}");
    }
}

/// Every file is a link into `..data`, itself a link to a folder with the current version.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_loads_from_a_config_map_volume() {
    use std::os::unix::fs::symlink;

    let (tmp, dir) = folder(WITH_SUB);
    std::fs::create_dir(dir.join("..v1")).unwrap();
    symlink("..v1", dir.join("..data")).unwrap();
    for name in ["agent.yaml", "sub.yaml"] {
        std::fs::rename(dir.join(name), dir.join("..v1").join(name)).unwrap();
        symlink(format!("..data/{name}"), dir.join(name)).unwrap();
    }
    let link = tmp.path().join("link");
    symlink(&dir, &link).unwrap();
    for dir in [&dir, &link] {
        let b = load_from(dir, |_| {}).await.unwrap();
        assert_eq!(b.agent.sub_agents()[0].name(), "sub");
    }
}
