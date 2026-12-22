//! `validate`: every file with a problem is reported once, in one run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{AGENT, TeamDir, main_model};
use runtime::validate::validate;

const SET: &str = "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";

/// Each problem's file, relative to the team folder, and its message.
async fn problems(t: &TeamDir) -> Vec<(String, String)> {
    let p = t.dir.path();
    let (models, tools) = (p.join("models.yaml"), p.join("tools.yaml"));
    match validate(&models, &tools, &[t.agent_dir()]).await {
        Ok(()) => Vec::new(),
        Err(e) => {
            assert_eq!(e.exit_code(), 1, "{e}");
            let runtime::Error::Invalid(found) = e else {
                panic!("{e}")
            };
            let relative = |file: &std::path::Path| {
                let real = p.canonicalize().unwrap();
                let file = file.strip_prefix(p).or(file.strip_prefix(&real));
                file.unwrap().display().to_string()
            };
            let mut found: Vec<_> = found
                .0
                .into_iter()
                .map(|p| (relative(&p.file), p.message))
                .collect();
            found.sort();
            found
        }
    }
}

/// Asserts that exactly these files have a problem, one each, with this text.
async fn expect(t: &TeamDir, want: &[(&str, &str)]) {
    let got = problems(t).await;
    let files: Vec<_> = got.iter().map(|(f, _)| f.as_str()).collect();
    let mut want = want.to_vec();
    want.sort_unstable();
    let wanted: Vec<_> = want.iter().map(|(f, _)| *f).collect();
    assert_eq!(files, wanted, "{got:#?}");
    for ((_, message), (_, text)) in got.iter().zip(&want) {
        assert!(message.contains(text), "{text}: {message}");
    }
}

fn agent(name: &str, rest: &str) -> String {
    format!("name: {name}\ndescription: d\nmodel: main\n{rest}\n")
}

#[tokio::test]
async fn a_good_folder_has_no_problem() {
    let t = TeamDir::new(&main_model(""));
    t.write("agents/bot/evals/s.yaml", SET).write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t.prompt("greet", "Hello.", true).await;
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "instruction_prompt: greet"),
    );
    expect(&t, &[]).await;
}

#[tokio::test]
async fn every_file_with_a_problem_is_listed_once() {
    let t = TeamDir::new(&main_model(""));
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "sub_agents: [{config_path: model.yaml}, {config_path: tool.yaml}, {config_path: prompt.yaml}, {config_path: nested/ref.yaml}]"),
    )
    .write("agents/bot/model.yaml", "name: a\nmodel: nope\n")
    .write(
        "agents/bot/tool.yaml",
        &agent("b", "tools: [{name: RemoteTool, args: {endpoint: nope}}]"),
    )
    .write(
        "agents/bot/prompt.yaml",
        &agent("c", "instruction_prompt: nope"),
    )
    .write(
        "agents/bot/nested/ref.yaml",
        &agent("d", "sub_agents: [{config_path: gone.yaml}]"),
    )
    .write("agents/bot/key.yaml", &agent("e", "nope: 1"))
    .write("agents/bot/deploy.yaml", "nope: 1\n")
    .write("agents/bot/prompts/p.yaml", "nope: 1\n")
    .write("agents/bot/evals/e.yaml", "nope: 1\n")
    .write("agents/bot/evals/s.yaml", SET)
    .write("agents/bot/experiments/key.yaml", "nope: 1\n")
    .write(
        "agents/bot/experiments/judge.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\njudge: nope\nvariants: [{name: a}, {name: b}]\n",
    );
    expect(
        &t,
        &[
            ("agents/bot/model.yaml", "unknown model \"nope\""),
            ("agents/bot/tool.yaml", "unknown tool \"nope\""),
            ("agents/bot/prompt.yaml", "nope"),
            ("agents/bot/nested/ref.yaml", "gone.yaml"),
            ("agents/bot/key.yaml", "nope"),
            ("agents/bot/deploy.yaml", "nope"),
            ("agents/bot/prompts/p.yaml", "nope"),
            ("agents/bot/evals/e.yaml", "nope"),
            ("agents/bot/experiments/key.yaml", "nope"),
            (
                "agents/bot/experiments/judge.yaml",
                "judge: unknown model \"nope\"",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_broken_team_file_causes_no_other_problems() {
    let t = TeamDir::new("models: 1\n");
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "sub_agents: [{config_path: tool.yaml}]"),
    )
    .write(
        "agents/bot/tool.yaml",
        &agent("b", "tools: [{name: RemoteTool, args: {endpoint: nope}}]"),
    );
    // The model cannot be checked, but the tool can.
    expect(
        &t,
        &[
            ("models.yaml", "`models`"),
            ("agents/bot/tool.yaml", "unknown tool"),
        ],
    )
    .await;

    t.write("models.yaml", &main_model(""))
        .write("tools.yaml", "tools: 1\n")
        .write("agents/bot/model.yaml", "name: c\nmodel: nope\n");
    expect(
        &t,
        &[
            ("tools.yaml", "`tools`"),
            ("agents/bot/model.yaml", "unknown model"),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_problem_of_the_whole_tree_is_reported_once() {
    let t = TeamDir::new(&main_model(""));
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "sub_agents: [{config_path: a.yaml}]"),
    )
    .write(
        "agents/bot/a.yaml",
        &agent("a", "sub_agents: [{config_path: b.yaml}]"),
    )
    .write(
        "agents/bot/b.yaml",
        &agent("b", "sub_agents: [{config_path: a.yaml}]"),
    );
    let got = problems(&t).await;
    assert_eq!(got.len(), 1, "{got:#?}");
    assert!(got[0].1.contains("cycle"), "{got:#?}");

    // Two agents with one name.
    t.write("agents/bot/b.yaml", &agent("a", ""));
    let got = problems(&t).await;
    assert_eq!(got.len(), 1, "{got:#?}");
}

#[tokio::test]
async fn a_missing_folder_or_agent_file_is_named() {
    let t = TeamDir::new(&main_model(""));
    std::fs::remove_file(t.agent_dir().join("agent.yaml")).unwrap();
    expect(&t, &[("agents/bot/agent.yaml", "no such file")]).await;
    std::fs::remove_dir(t.agent_dir()).unwrap();
    expect(&t, &[("agents/bot", "no such folder")]).await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_copies_in_a_configmap_volume_are_skipped() {
    use std::os::unix::fs::symlink;

    let t = TeamDir::new(&main_model(""));
    let dir = t.agent_dir();
    std::fs::remove_file(dir.join("agent.yaml")).unwrap();
    t.write(
        "agents/bot/..2026_12_21/agent.yaml",
        "name: bot\nmodel: main\nnope: 1\n",
    );
    symlink("..2026_12_21", dir.join("..data")).unwrap();
    symlink("..data/agent.yaml", dir.join("agent.yaml")).unwrap();
    let got = problems(&t).await;
    assert_eq!(got.len(), 1, "{got:#?}");
    assert!(got[0].1.contains("nope"), "{got:#?}");
    t.write("agents/bot/..2026_12_21/agent.yaml", AGENT);
    expect(&t, &[]).await;
}

#[tokio::test]
async fn a_problem_in_an_experiment_is_found_and_the_agents_is_not_repeated() {
    let t = TeamDir::new(&format!(
        "{}  free: {{provider: fake, model: f}}\n",
        main_model("")
    ));
    t.write("agents/bot/evals/s.yaml", SET)
        .write(
            "agents/bot/experiments/a.yaml",
            "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: gone.yaml}]\n",
        )
        .write(
            "agents/bot/experiments/b.yaml",
            "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, model: free}]\n",
        );
    expect(
        &t,
        &[
            ("agents/bot/experiments/a.yaml", "gone.yaml"),
            ("models.yaml", "models.free.price"),
        ],
    )
    .await;

    t.write("agents/bot/agent.yaml", "name: bot\nmodel: nope\n");
    expect(
        &t,
        &[
            ("agents/bot/agent.yaml", "unknown model"),
            ("agents/bot/experiments/a.yaml", "gone.yaml"),
        ],
    )
    .await;
}
