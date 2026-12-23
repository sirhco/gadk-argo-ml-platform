//! `validate`: every file with a problem is reported once, in one run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{TeamDir, main_model};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::tools::EndpointKind;
use runtime::validate::validate;

const SET: &str = "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";

/// Each problem's file, relative to the team folder, and its message.
async fn problems(t: &TeamDir, agents: &[&str]) -> Vec<(String, String)> {
    let p = t.dir.path();
    let (models, tools) = (p.join("models.yaml"), p.join("tools.yaml"));
    let dirs: Vec<_> = agents.iter().map(|a| p.join("agents").join(a)).collect();
    match validate(&models, &tools, &dirs).await {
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

/// Asserts that exactly these files of the agent `bot` and the team have a problem, one each, with
/// this text.
async fn expect(t: &TeamDir, want: &[(&str, &str)]) {
    expect_of(t, &["bot"], want).await;
}

async fn expect_of(t: &TeamDir, agents: &[&str], want: &[(&str, &str)]) {
    let got = problems(t, agents).await;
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
async fn limits_in_a_file_with_another_name_are_one_problem() {
    let t = TeamDir::new(&main_model(""));
    t.write("agents/bot/agent.yaml", &agent("bot", ""))
        .write("agents/bot/Deploy.yaml", "limits: {}\n");
    expect(
        &t,
        &[("agents/bot/Deploy.yaml", "must be named deploy.yaml")],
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
    let got = problems(&t, &["bot"]).await;
    assert_eq!(got.len(), 1, "{got:#?}");
    assert!(got[0].1.contains("cycle"), "{got:#?}");

    // Two agents with one name.
    t.write("agents/bot/b.yaml", &agent("a", ""));
    let got = problems(&t, &["bot"]).await;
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
    let got = problems(&t, &["bot"]).await;
    assert_eq!(got.len(), 1, "{got:#?}");
    assert!(got[0].1.contains("nope"), "{got:#?}");
    // Files in the volume refer to each other by the names in the folder.
    for (name, text) in [
        (
            "agent.yaml",
            agent("bot", "sub_agents: [{config_path: a.yaml}]"),
        ),
        ("a.yaml", agent("a", "sub_agents: [{config_path: b.yaml}]")),
        ("b.yaml", agent("b", "")),
    ] {
        t.write(&format!("agents/bot/..2026_12_21/{name}"), &text);
        let _ = symlink(format!("..data/{name}"), dir.join(name));
    }
    expect(&t, &[]).await;
    t.write("agents/bot/..2026_12_21/b.yaml", "name: b\nmodel: nope\n");
    let got = problems(&t, &["bot"]).await;
    assert_eq!(got.len(), 1, "{got:#?}");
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
            ("models.yaml", "models.free.price"),
        ],
    )
    .await;
}

const TOOL: &str = "tools: [{name: RemoteTool, args: {endpoint: nope}}]";

#[tokio::test]
async fn an_agents_own_problem_is_reported_beside_its_sub_agents() {
    let t = TeamDir::new(&main_model(""));
    let subs = "sub_agents: [{config_path: one.yaml}, {config_path: two.yaml}]";
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", &format!("{subs}\n{TOOL}")),
    )
    .write("agents/bot/one.yaml", "name: one\nmodel: nope1\n");
    // A sub-agent that is missing is this file's problem too.
    let got = problems(&t, &["bot"]).await;
    let files: Vec<_> = got.iter().map(|(f, _)| f.as_str()).collect();
    let root = "agents/bot/agent.yaml";
    assert_eq!(files, [root, root, "agents/bot/one.yaml"], "{got:#?}");

    t.write(
        "agents/bot/two.yaml",
        &agent("two", "instruction_prompt: p"),
    );
    expect(
        &t,
        &[
            ("agents/bot/agent.yaml", "unknown tool \"nope\""),
            ("agents/bot/one.yaml", "unknown model \"nope1\""),
            ("agents/bot/two.yaml", "\"p\""),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_problem_in_one_agent_hides_none_in_another() {
    let t = TeamDir::new(&main_model(""));
    std::fs::remove_dir_all(t.agent_dir()).unwrap();
    t.write("agents/bot2/agent.yaml", "name: b\nmodel: nope\n")
        .write("agents/bot2/deploy.yaml", "nope: 1\n")
        .write("agents/bot2/a.yaml", "name: a\nmodel: nope\n")
        .write("agents/bot2/a.yaml.yaml", "name: c\nmodel: nope\n");
    let bot2 = [
        ("agents/bot2/a.yaml", "unknown model"),
        ("agents/bot2/a.yaml.yaml", "unknown model"),
        ("agents/bot2/agent.yaml", "unknown model"),
        ("agents/bot2/deploy.yaml", "nope"),
    ];
    let mut want = vec![("agents/bot", "no such folder")];
    want.extend(bot2);
    expect_of(&t, &["bot", "bot2"], &want).await;
    expect_of(&t, &["bot2", "bot"], &want).await;
    // The same agent twice is reported once.
    expect_of(&t, &["bot2", "bot2"], &bot2).await;
}

#[tokio::test]
async fn a_bad_file_that_two_agents_share_is_reported_once() {
    let t = TeamDir::new(&main_model(""));
    let both = "sub_agents: [{config_path: x.yaml}, {config_path: y.yaml}]";
    let shared = "sub_agents: [{config_path: shared.yml}]";
    t.write("agents/bot/agent.yaml", &agent("bot", both))
        .write("agents/bot/x.yaml", &agent("x", shared))
        .write("agents/bot/y.yaml", &agent("y", shared))
        .write("agents/bot/shared.yml", "name: s\nmodel: nope\n");
    expect(&t, &[("agents/bot/shared.yml", "unknown model")]).await;
}

#[tokio::test]
async fn a_broken_team_file_hides_no_problem_of_an_agent() {
    let t = TeamDir::new("models: 1\n");
    t.write("agents/bot/agent.yaml", &agent("bot", TOOL))
        .write(
            "agents/bot2/agent.yaml",
            &agent("a", "sub_agents: [{config_path: b.yaml}]"),
        )
        // Two agents with one name.
        .write("agents/bot2/b.yaml", &agent("a", ""));
    expect_of(
        &t,
        &["bot", "bot2"],
        &[
            ("models.yaml", "`models`"),
            ("agents/bot/agent.yaml", "unknown tool"),
            ("agents/bot2/agent.yaml", "\"a\""),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_cycle_is_reported_beside_a_bad_file() {
    let t = TeamDir::new(&main_model(""));
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "sub_agents: [{config_path: a.yaml}]"),
    )
    .write(
        "agents/bot/a.yaml",
        &agent(
            "a",
            "sub_agents: [{config_path: bad.yaml}, {config_path: agent.yaml}]",
        ),
    )
    .write("agents/bot/bad.yaml", "name: b\nmodel: nope\n");
    expect(
        &t,
        &[
            ("agents/bot/a.yaml", "cycle"),
            ("agents/bot/bad.yaml", "unknown model"),
        ],
    )
    .await;
}

#[tokio::test]
async fn each_node_of_a_workflow_is_checked() {
    let t = TeamDir::new(&main_model(""));
    let node = |rest: &str| format!("name: n\nagent_class: {rest}\n");
    t.write(
        "agents/bot/agent.yaml",
        &node("Workflow\nedges: [[START, a.yaml], [a.yaml, {x: tool.yaml, default: join.yaml}]]"),
    )
    .write("agents/bot/a.yaml", &agent("a", ""))
    .write("agents/bot/join.yaml", "name: j\nagent_class: JoinNode\n")
    .write(
        "agents/bot/tool.yaml",
        "name: t\nagent_class: ToolNode\ntool_code: exit_loop\n",
    );
    expect(&t, &[]).await;

    t.write(
        "agents/bot/agent.yaml",
        &node("Workflow\nedges: [[START, a.yaml], [a.yaml, {x: tool.yaml, default: func}]]"),
    )
    .write("agents/bot/a.yaml", "name: a\nmodel: nope\n")
    .write(
        "agents/bot/tool.yaml",
        "name: t\nagent_class: ToolNode\ntool_code: RemoteTool\nargs: {endpoint: nope}\n",
    )
    .write("agents/bot/f.yaml", &node("FunctionNode\nfunc_code: func"));
    expect(
        &t,
        &[
            ("agents/bot/agent.yaml", "\"func\""),
            ("agents/bot/a.yaml", "unknown model"),
            ("agents/bot/f.yaml", "\"func\""),
            ("agents/bot/tool.yaml", "unknown tool"),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_bad_prompt_file_hides_no_other_prompt_problem() {
    let t = TeamDir::new(&main_model(""));
    t.prompt("draft", "Hello.", false).await;
    t.prompt("nested/good", "Hello.", true).await;
    t.write("agents/bot/prompts/bad.yaml", "nope: 1\n")
        .write(
            "agents/bot/agent.yaml",
            &agent("bot", "instruction_prompt: draft\nsub_agents: [{config_path: a.yaml}, {config_path: b.yaml}]"),
        )
        .write("agents/bot/a.yaml", &agent("a", "instruction_prompt: bad"))
        .write("agents/bot/b.yaml", &agent("b", "instruction_prompt: nested/good"));
    expect(
        &t,
        &[
            ("agents/bot/agent.yaml", "production"),
            ("agents/bot/prompts/bad.yaml", "nope"),
        ],
    )
    .await;
}

#[tokio::test]
async fn an_experiments_own_problems_are_reported_beside_a_bad_agent() {
    let t = TeamDir::new(&main_model(""));
    t.prompt("used", "Hello.", true).await;
    t.prompt("other", "Hello.", true).await;
    t.write("agents/bot/evals/s.yaml", SET)
        .write("agents/bot/evals/bad.yaml", "nope: 1\n")
        .write(
            "agents/bot/loop.yaml",
            "name: l\nagent_class: LoopAgent\nsub_agents: [{config_path: sub.yaml}]\n",
        )
        .write(
            "agents/bot/sub.yaml",
            &agent("sub", "instruction_prompt: used"),
        );
    let experiment = |name: &str, set: &str, rest: &str, a: &str, b: &str| {
        t.write(
            &format!("agents/bot/experiments/{name}.yaml"),
            &format!(
                "set: ../evals/{set}.yaml\nmax_cost_usd: 1\n{rest}\nvariants: [{{name: a{a}}}, {{name: b{b}}}]\n"
            ),
        );
    };
    let looping = ", agent: loop.yaml";
    experiment("good", "s", "", "", ", prompt: {version: 1}");
    experiment("bad_set", "bad", "", "", "");
    experiment("no_set", "gone", "", "", "");
    experiment("unused", "s", "", "", ", prompt: {name: other, version: 1}");
    experiment("version", "s", "", "", ", prompt: {name: used, version: 7}");
    experiment("model", "s", "", "", ", model: nope");
    experiment("no_model", "s", "", "", ", agent: loop.yaml, model: main");
    experiment(
        "no_name",
        "s",
        "",
        "",
        ", agent: loop.yaml, prompt: {version: 1}",
    );
    experiment("no_judge", "s", "", looping, "");
    experiment("judge", "s", "judge: nope", looping, "");
    experiment("a.b", "s", "", "", "");
    let own = |name: &str| format!("agents/bot/experiments/{name}.yaml");
    let files = [
        "a.b", "judge", "model", "no_judge", "no_model", "no_name", "no_set", "unused", "version",
    ]
    .map(own);
    let texts = [
        "file name",
        "judge: unknown model",
        "(b): model: unknown model",
        "judge: is required",
        "(b): model: the root agent has no model",
        "(b): prompt.name: is required",
        "set: ",
        "does not use prompt \"other\"",
        "no version 7",
    ];
    let mut want: Vec<_> = files.iter().map(String::as_str).zip(texts).collect();
    want.push(("agents/bot/evals/bad.yaml", "nope"));

    // The same problems, whether or not the root agent is good.
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "instruction_prompt: used"),
    );
    expect(&t, &want).await;
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: nope\ninstruction_prompt: used\n",
    );
    want.push(("agents/bot/agent.yaml", "unknown model"));
    expect(&t, &want).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_out_of_the_folder_is_the_agents_problem_alone() {
    let t = TeamDir::new(&main_model(""));
    let root = t.agent_dir().join("agent.yaml");
    std::fs::rename(&root, t.dir.path().join("agent.yaml")).unwrap();
    std::os::unix::fs::symlink("../../agent.yaml", root).unwrap();
    t.write("agents/bot/evals/s.yaml", SET).write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    expect(&t, &[("agents/bot", "agent.yaml")]).await;
}

/// Whether `runner serve` would load the agent.
async fn serves(t: &TeamDir) -> bool {
    let options = LoadOptions::new(EndpointKind::Live);
    AgentBundle::load(&t.agent_dir(), &t.team(), &options)
        .await
        .is_ok()
}

const GREET: &str = "name: greet\nlabels: {production: 1}\nversions:\n- {name: greet, version: 1, template: Hi., meta: {created_at: '2026-12-21T09:30:00Z', hash: h}}\n";

#[tokio::test]
async fn a_prompt_file_that_only_gadk_refuses_is_reported_beside_a_bad_file() {
    let t = TeamDir::new(&main_model(""));
    let label = GREET.replace("labels: {", "labels: {'not a label': 1, ");
    t.write("agents/bot/prompts/greet.yaml", &label)
        .write("agents/bot/agent.yaml", "name: bot\nmodel: nope\n");
    assert!(!serves(&t).await);
    expect(
        &t,
        &[
            ("agents/bot/agent.yaml", "unknown model"),
            ("agents/bot/prompts", "greet.yaml"),
        ],
    )
    .await;
}

#[tokio::test]
async fn validate_and_serve_accept_the_same_prompt_files() {
    let t = TeamDir::new(&main_model(""));
    let write = |name: &str, text: &str| t.write(&format!("agents/bot/prompts/{name}"), text);
    write("greet.yaml", GREET);
    expect(&t, &[]).await;
    assert!(serves(&t).await);

    let entry = GREET.lines().last().unwrap();
    let second = entry.replace("version: 1", "version: 2");
    let descending = GREET.replace(entry, &format!("{second}\n{entry}"));
    for (name, text, want) in [
        ("greet.yaml", descending.as_str(), "ascending"),
        ("greet.yaml", "nope: 1\n", "nope"),
        ("other.yaml", GREET, "must match the file name"),
        (
            "Upper.yaml",
            &GREET.replace("name: greet", "name: Upper"),
            "Upper",
        ),
    ] {
        write(name, text);
        expect(&t, &[(&format!("agents/bot/prompts/{name}"), want)]).await;
        assert!(!serves(&t).await, "{want}");
        std::fs::remove_file(t.agent_dir().join("prompts").join(name)).unwrap();
        write("greet.yaml", GREET);
    }
}

#[tokio::test]
async fn hidden_files_are_skipped() {
    let t = TeamDir::new(&main_model(""));
    for path in [
        "._agent.yaml",
        ".old/agent.yaml",
        "prompts/._greet.yaml",
        "prompts/.old/greet.yaml",
        "evals/._s.yaml",
        "experiments/._x.yaml",
    ] {
        t.write(&format!("agents/bot/{path}"), "nope: 1\n");
    }
    assert!(serves(&t).await);
    expect(&t, &[]).await;
}

#[tokio::test]
async fn an_agents_wrong_prompt_is_not_repeated_at_an_experiment() {
    let t = TeamDir::new(&main_model(""));
    t.write("agents/bot/evals/s.yaml", SET).write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, prompt: {version: 1}}]\n",
    );
    t.write(
        "agents/bot/agent.yaml",
        &agent("bot", "instruction_prompt: gone"),
    );
    expect(&t, &[("agents/bot/agent.yaml", "\"gone\" not found")]).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_prompt_file_may_not_be_a_link_out_of_the_folder() {
    use std::os::unix::fs::symlink;

    let t = TeamDir::new(&main_model(""));
    t.write("agents/bot/prompts/..data/greet.yaml", GREET);
    let link = t.agent_dir().join("prompts/greet.yaml");
    symlink("..data/greet.yaml", &link).unwrap();
    assert!(serves(&t).await);
    expect(&t, &[]).await;

    std::fs::remove_file(&link).unwrap();
    t.write("greet.yaml", GREET);
    symlink("../../../greet.yaml", &link).unwrap();
    assert!(!serves(&t).await);
    let got = problems(&t, &["bot"]).await;
    assert_eq!(got.len(), 1, "{got:#?}");
}

#[tokio::test]
async fn a_broken_cluster_file_is_a_problem() {
    let t = TeamDir::new(&main_model(""));
    let check = async || {
        let root = t.dir.path();
        validate(
            &root.join("models.yaml"),
            &root.join("tools.yaml"),
            &[t.agent_dir()],
        )
        .await
    };
    check().await.unwrap();
    t.write("cluster.yaml", "namespace: team-a\n");
    let e = check().await.unwrap_err().to_string();
    assert!(e.contains("cluster.yaml") && e.contains("image"), "{e}");
    t.write(
        "cluster.yaml",
        include_str!("../../../examples/team/cluster.yaml"),
    );
    check().await.unwrap();
    let link = t.dir.path().join("cluster.yaml");
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("gone.yaml", &link).unwrap();
    let e = check().await.unwrap_err().to_string();
    assert!(e.contains("cluster.yaml"), "{e}");
}
