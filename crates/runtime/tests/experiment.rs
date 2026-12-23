//! Experiments with scripted models and a stub tool server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{TeamDir, main_model};
use gadk_eval_monitor::ReportStore;
use gadk_platform::env::MapEnv;
use runtime::Error;
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::experiment::{ExperimentPlan, Outcome, RunOptions};
use runtime::output::Output;
use runtime::tools::EndpointKind;
use tokio_util::sync::CancellationToken;

const SET: &str = "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";

fn team(models: &str, experiment: &str) -> TeamDir {
    let t = TeamDir::new(models);
    t.write("agents/bot/evals/s.yaml", SET);
    t.write(
        "agents/bot/experiments/x.yaml",
        &format!("set: ../evals/s.yaml\n{experiment}"),
    );
    t
}

async fn plan(t: &TeamDir) -> Result<ExperimentPlan, Error> {
    let path = t.agent_dir().join("experiments/x.yaml");
    ExperimentPlan::load(&t.agent_dir(), &t.team(), &path).await
}

/// Runs the experiment and returns the result and the calls `main` got.
async fn run(t: &TeamDir) -> (Outcome, usize) {
    let (outcome, team) = run_team(t).await;
    (outcome, calls(&team, "main"))
}

fn calls(team: &Team, model: &str) -> usize {
    team.models.fake(model).unwrap().calls()
}

async fn run_team(t: &TeamDir) -> (Outcome, Team) {
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    let outcome = plan.run(&team, &t.dir.path().join("out")).await.unwrap();
    (outcome, team)
}

fn run_error(o: &Outcome, variant: usize) -> String {
    o.report.report.variants[variant].runs[0]
        .transcript
        .error
        .clone()
        .unwrap_or_default()
}

#[tokio::test]
async fn variants_differ_in_model_prompt_and_file_and_are_recorded() {
    let t = team(
        "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}, fallback: spare}\n  \
         spare: {provider: fake, model: g, price: {input: 1, output: 1}}\n  \
         other: {provider: fake, model: h, price: {input: 1, output: 1}}\n",
        "max_cost_usd: 1\nvariants:\n  - {name: base}\n  - {name: p, prompt: {version: 2}}\n  \
         - {name: m, model: other}\n  - {name: f, agent: agent.alt.yaml}\n",
    );
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction_prompt: greet\n",
    );
    t.write(
        "agents/bot/agent.alt.yaml",
        "name: alt\nmodel: other\ninstruction: Hi.\n",
    );
    t.prompt("greet", "One.", true).await;
    t.prompt("greet", "Two.", false).await;
    let (o, _) = run(&t).await;
    let out = t.dir.path().join("out");
    let store = ReportStore::open(out.to_str().unwrap()).unwrap();
    let stored = store.find_experiment(&o.record.report).await.unwrap();
    assert_eq!(stored.as_ref(), Some(&o.report));

    let text = std::fs::read_to_string(out.join("runs").join(&o.record.report)).unwrap();
    let r: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (r["experiment"].as_str(), r["agent"].as_str()),
        (Some("x"), Some("bot"))
    );
    assert_eq!(r["inputs_sha256"].as_str().unwrap().len(), 64);
    assert!(r["git_commit"].is_null() && r["git_dirty"].is_null());
    assert_eq!(r["runner_version"], env!("CARGO_PKG_VERSION"));
    // Four runs of 15 tokens.
    assert!((r["total_cost_usd"].as_f64().unwrap() - 60e-6).abs() < 1e-12);
    assert_eq!(r["cost_cap_reached"], false);
    let v = &r["variants"];
    assert_eq!(
        (&v[0]["prompts"]["greet"], &v[1]["prompts"]["greet"]),
        (&1.into(), &2.into())
    );
    assert_eq!(v[0]["models"]["spare"]["model"], "g");
    assert_eq!(v[2]["models"]["other"]["provider"], "fake");
    assert!(v[2]["models"]["main"].is_null());
    assert_eq!(v[3]["agent_file"], "agent.alt.yaml");

    let before = o.record.inputs_sha256;
    t.write("agents/bot/deploy.yaml", "limits: {}\n");
    assert_ne!(run(&t).await.0.record.inputs_sha256, before);
}

#[tokio::test]
async fn git_state_is_recorded_in_a_checkout() {
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(t.dir.path())
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    };
    git(&["init", "-q"]);
    t.write(".gitignore", "out/\n");
    git(&["add", "."]);
    git(&["commit", "-qm", "x"]);
    let r = run(&t).await.0.record;
    assert_eq!(
        (r.git_commit.unwrap().len(), r.git_dirty),
        (40, Some(false))
    );
    t.write("agents/bot/deploy.yaml", "limits: {}\n");
    assert_eq!(run(&t).await.0.record.git_dirty, Some(true));
}

#[tokio::test]
async fn the_cost_cap_stops_new_calls_and_keeps_the_report() {
    // Each call costs 15 millionths of a dollar and evaluations run up to four at a time.
    let t = team(
        &main_model("{text: hi, delay_ms: 20}"),
        "runs: 20\nmax_cost_usd: 0.00003\nvariants: [{name: a}, {name: b}]\n",
    );
    let (o, calls) = run(&t).await;
    assert!(o.record.cost_cap_reached);
    assert!((2..=5).contains(&calls), "{calls}");
    let runs = &o.report.report.variants[1].runs;
    let error = runs.last().unwrap().transcript.error.clone().unwrap();
    assert!(error.contains("cost cap reached: max_cost_usd"), "{error}");
    assert!(
        t.dir
            .path()
            .join("out/experiments")
            .join(&o.record.report)
            .is_file()
    );
}

#[tokio::test]
async fn a_reply_without_token_counts_is_an_error() {
    let t = team(
        &main_model("{text: hi, no_tokens: true}"),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let error = run_error(&run(&t).await.0, 0);
    assert!(error.contains("without token counts"), "{error}");
}

#[tokio::test]
async fn run_limits_apply() {
    for (limits, reply, want, want_calls) in [
        (
            "max_model_calls: 2",
            "{text: again}",
            "limit reached: max_model_calls (2)",
            4,
        ),
        (
            "max_total_tokens: 30",
            "{text: again}",
            "limit reached: max_total_tokens (30)",
            4,
        ),
        (
            "run_timeout_seconds: 1",
            "{hang: true}",
            "run timed out after 1s",
            2,
        ),
    ] {
        let t = team(
            &main_model(reply),
            "max_cost_usd: 1\njudge: main\nvariants: [{name: a}, {name: b}]\n",
        );
        t.write(
            "agents/bot/agent.yaml",
            "agent_class: LoopAgent\nname: bot\nsub_agents: [{config_path: worker.yaml}]\n",
        );
        t.write(
            "agents/bot/worker.yaml",
            "name: worker\nmodel: main\ninstruction: Go on.\n",
        );
        t.write("agents/bot/deploy.yaml", &format!("limits: {{{limits}}}\n"));
        let (o, calls) = run(&t).await;
        let error = run_error(&o, 0);
        assert!(error.contains(want), "{limits}: {error}");
        assert_eq!(calls, want_calls, "{limits}");
    }
}

#[tokio::test]
async fn the_limits_are_those_of_the_files_at_the_start_of_the_run() {
    let t = team(
        &main_model("{text: again}"),
        "max_cost_usd: 1\njudge: main\nvariants: [{name: a}, {name: b}]\n",
    );
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nmax_iterations: 5\nsub_agents: [{config_path: worker.yaml}]\n",
    );
    t.write(
        "agents/bot/worker.yaml",
        "name: worker\nmodel: main\ninstruction: Go on.\n",
    );
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_model_calls: 2, max_output_tokens_per_call: 7}\n",
    );
    let o = plan.run(&team, &t.dir.path().join("out")).await.unwrap();
    let error = run_error(&o, 0);
    assert!(error.contains("max_model_calls (2)"), "{error}");
    let main = team.models.fake("main").unwrap();
    assert_eq!(main.max_output_tokens(), [7; 4]);
}

const SPEC: &str = "openapi: 3.0.0\ninfo: {title: Orders, version: '1'}\npaths:\n  /orders/{id}:\n    get:\n      \
operationId: lookup_order\n      summary: Finds an order.\n      parameters:\n        \
- {name: id, in: path, required: true, schema: {type: string}}\n      responses: {'200': {description: ok}}\n";

async fn stub() -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = axum::Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { axum::Json(serde_json::json!({"status": "shipped"})) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, hits)
}

#[tokio::test]
async fn only_test_endpoints_are_used_and_they_are_required() {
    let (live, live_hits) = stub().await;
    let (test, test_hits) = stub().await;
    let t = team(
        &main_model("{call: {name: lookup_order, args: {id: '7'}}}, {text: shipped}"),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t.write("specs/orders.yaml", SPEC);
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Help.\ntools:\n  \
         - {name: RemoteTool, args: {endpoint: orders, tools: [lookup_order]}}\n",
    );
    let tools = |endpoints: &str| {
        format!(
            "tools:\n  orders: {{type: openapi, spec: specs/orders.yaml, endpoints: {{{endpoints}}}}}\n"
        )
    };
    t.write(
        "tools.yaml",
        &tools(&format!("live: '{live}', test: '{test}'")),
    );
    let (o, _) = run(&t).await;
    assert_eq!(run_error(&o, 0), "");
    assert_eq!(
        (
            live_hits.load(Ordering::SeqCst),
            test_hits.load(Ordering::SeqCst)
        ),
        (0, 1)
    );

    t.write("tools.yaml", &tools(&format!("live: '{live}'")));
    let e = plan(&t).await.err().unwrap();
    assert_eq!(e.exit_code(), 1);
    assert!(
        e.to_string().contains("\"orders\" has no test endpoint"),
        "{e}"
    );
}

#[tokio::test]
async fn a_plan_that_cannot_run_is_refused() {
    let two = "variants: [{name: a}, {name: b}]\n";
    let main = main_model("");
    let no_price = "models:\n  main: {provider: fake, model: f}\n";
    let judge = format!("max_cost_usd: 1\njudge: nope\n{two}");
    let priced = format!("max_cost_usd: 1\n{two}");
    for (models, experiment, want) in [
        (no_price, priced.as_str(), "models.main.price"),
        (&main, judge.as_str(), "judge: unknown model \"nope\""),
        (
            &main,
            "max_cost_usd: 1\nvariants: [{name: a}, {name: b, model: nope}]\n",
            "unknown model \"nope\"",
        ),
        (
            &main,
            "max_cost_usd: 1\nvariants: [{name: a}, {name: b, prompt: {version: 9}}]\n",
            "no instruction_prompt",
        ),
    ] {
        let e = plan(&team(models, experiment)).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        assert!(e.to_string().contains(want), "{want}: {e}");
    }

    let t = team(
        &main,
        "max_cost_usd: 1\njudge: main\nvariants: [{name: a}, {name: b, model: main}]\n",
    );
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: SequentialAgent\nname: bot\nsub_agents: [{config_path: worker.yaml}]\n",
    );
    t.write(
        "agents/bot/worker.yaml",
        "name: worker\nmodel: main\ninstruction: Hi.\n",
    );
    let e = plan(&t).await.err().unwrap().to_string();
    assert!(e.contains("the root agent has no model to replace"), "{e}");
}

#[tokio::test]
async fn an_agent_file_outside_the_folder_is_refused_unread() {
    for variant in [
        "{name: b, agent: ../outside.yaml}",
        "{name: b, agent: ../outside.yaml, prompt: {version: 1}}",
    ] {
        let t = team(
            &main_model(""),
            &format!("max_cost_usd: 1\njudge: main\nvariants: [{{name: a}}, {variant}]\n"),
        );
        // Reading it would give a YAML error instead.
        t.write("agents/outside.yaml", "[not an agent");
        let e = plan(&t).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        let e = e.to_string();
        assert!(e.contains("variants[1] (b)"), "{variant}: {e}");
        assert!(e.contains("must not contain '..'"), "{variant}: {e}");
    }
}

/// Adds a rollout to a prompt's file, which `lab` cannot write yet.
fn roll_out(t: &TeamDir, prompt: &str, version: u32) {
    let path = t.agent_dir().join(format!("prompts/{prompt}.yaml"));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&format!(
        "rollouts:\n  production: {{version: {version}, percent: 50}}\n"
    ));
    std::fs::write(&path, text).unwrap();
}

#[tokio::test]
async fn a_rollout_does_not_mix_prompt_versions() {
    let t = team(
        &main_model("{echo_instruction: true}"),
        "runs: 20\nmax_cost_usd: 1\njudge: main\nvariants:\n  - {name: base}\n  \
         - {name: new, prompt: {name: greet, version: 2}}\n",
    );
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: SequentialAgent\nname: bot\nsub_agents: [{config_path: a.yaml}, {config_path: b.yaml}]\n",
    );
    for (agent, prompt) in [("a", "greet"), ("b", "part")] {
        t.write(
            &format!("agents/bot/{agent}.yaml"),
            &format!("name: {agent}\nmodel: main\ninstruction_prompt: {prompt}\n"),
        );
        t.prompt(prompt, &format!("{prompt}-one."), true).await;
        t.prompt(prompt, &format!("{prompt}-two."), false).await;
        roll_out(&t, prompt, 2);
    }
    let (o, _) = run(&t).await;
    for (i, greet, version) in [(0, "greet-one.", 1), (1, "greet-two.", 2)] {
        for r in &o.report.report.variants[i].runs {
            let reply = &r.transcript.turns[0].reply;
            assert!(
                reply.contains(greet) && reply.contains("part-one."),
                "{reply}"
            );
        }
        let prompts = &o.record.variants[i].prompts;
        assert_eq!((prompts["greet"], prompts["part"]), (version, 1));
    }
}

// The paused time moves only while every run waits, so four calls start before the first reply.
#[tokio::test(start_paused = true)]
async fn a_fallback_does_not_start_after_the_cap() {
    // The second call spends the cap while the first one is failing. The other two are in progress
    // by then, so they finish and are paid for.
    let t = team(
        "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}, fallback: spare, \
         replies: [{delay_ms: 200, error: {code: 503, message: x}}, \
         {text: hi, delay_ms: 20, tokens: {input: 30, output: 15}}, {text: hi, delay_ms: 40}]}\n  \
         spare: {provider: fake, model: g, price: {input: 1, output: 1}}\n",
        "runs: 20\nmax_cost_usd: 0.000045\nvariants: [{name: a}, {name: b}]\n",
    );
    let (o, team) = run_team(&t).await;
    assert_eq!((calls(&team, "main"), calls(&team, "spare")), (4, 0));
    assert!((o.record.total_cost_usd - 75e-6).abs() < 1e-12);
    assert_eq!(o.record.estimated_calls, 0);
    let error = run_error(&o, 0);
    assert!(error.contains("cost cap reached: max_cost_usd"), "{error}");
}

#[tokio::test]
async fn each_call_of_a_chain_is_paid_once_at_its_own_price() {
    let t = team(
        "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}, fallback: spare, \
         replies: [{error: {code: 503, message: x}}]}\n  \
         spare: {provider: fake, model: g, price: {input: 2, output: 2}}\n",
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let (o, team) = run_team(&t).await;
    assert_eq!((calls(&team, "main"), calls(&team, "spare")), (2, 2));
    // Two calls of 15 tokens; the refused ones are free.
    assert!((o.record.total_cost_usd - 60e-6).abs() < 1e-12);
    assert_eq!(o.record.estimated_calls, 0);
}

#[tokio::test]
async fn calls_of_unknown_cost_reach_the_cap() {
    let judged = "name: s\ncases: [{id: c, turns: [hi], expect: [{llm_judge: ok}]}]\n";
    let simulated = "name: s\ncases: [{id: c, simulate: {starting_prompt: hi, conversation_plan: p, max_turns: 2}, expect: [{regex: '.'}]}]\n";
    let bad = |reply: &str| {
        format!(
            "models:\n  main: {{provider: fake, model: f, price: {{input: 0.001, output: 0.001}}}}\n  \
             bad: {{provider: fake, model: g, price: {{input: 1, output: 1}}, replies: [{reply}]}}\n"
        )
    };
    for reply in ["{text: hi, no_tokens: true}", "{hang: true}"] {
        for (role, set) in [
            ("variants", SET),
            ("judge", judged),
            ("simulator", simulated),
        ] {
            let experiment = match role {
                "variants" => "variants: [{name: a, model: bad}, {name: b, model: bad}]\n",
                "judge" => "judge: bad\nvariants: [{name: a}, {name: b}]\n",
                _ => "simulator: bad\nvariants: [{name: a}, {name: b}]\n",
            };
            // Less than the 4096 output tokens of one call.
            let t = team(
                &bad(reply),
                &format!("runs: 20\nmax_cost_usd: 0.004\n{experiment}"),
            );
            t.write("agents/bot/evals/s.yaml", set);
            t.write(
                "agents/bot/deploy.yaml",
                "limits: {run_timeout_seconds: 1}\n",
            );
            let (o, team) = run_team(&t).await;
            let n = calls(&team, "bad");
            assert!((1..=4).contains(&n), "{role} {reply}: {n} calls");
            assert_eq!(o.record.estimated_calls, n as u64, "{role} {reply}");
            assert!(o.record.cost_cap_reached, "{role} {reply}");
            assert!(
                o.record.total_cost_usd > 0.004_096,
                "{role} {reply}: {}",
                o.record.total_cost_usd
            );
        }
    }
}

#[tokio::test]
async fn the_hash_covers_every_input_and_no_output() {
    let shared = |set: &str, comment: &str| {
        let t = TeamDir::new(&main_model(""));
        t.write("shared/s.yaml", set);
        t.write("specs/orders.yaml", SPEC);
        t.write(
            "tools.yaml",
            "tools:\n  orders: {type: openapi, spec: ./specs/orders.yaml, endpoints: {live: 'http://localhost', test: 'http://localhost'}}\n",
        );
        t.write(
            "shared/x.yaml",
            &format!(
                "{comment}set: s.yaml\nmax_cost_usd: 1\nvariants: [{{name: a}}, {{name: b}}]\n"
            ),
        );
        t
    };
    async fn hash(t: &TeamDir) -> String {
        let team = t.team();
        let path = t.dir.path().join("shared/x.yaml");
        let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
            .await
            .unwrap();
        // The output is in the agent folder.
        let out = t.agent_dir().join("out");
        plan.run(&team, &out).await.unwrap().record.inputs_sha256
    }
    let t = shared(SET, "");
    let first = hash(&t).await;
    assert_eq!(hash(&t).await, first, "reports are not inputs");
    assert_eq!(hash(&shared(SET, "")).await, first, "another location");
    assert_ne!(hash(&shared(&SET.replace("hi", "ho"), "")).await, first);
    assert_ne!(hash(&shared(SET, "# x\n")).await, first);
    // The copies that a Kubernetes ConfigMap volume keeps, and changes without a new content.
    t.write("agents/bot/..2026_12_21/agent.yaml", "x");
    assert_eq!(hash(&t).await, first, "copies are not inputs");
    t.write("specs/orders.yaml", &SPEC.replace("Finds", "Gets"));
    assert_ne!(hash(&t).await, first);
}

#[tokio::test]
async fn hidden_files_are_not_inputs() {
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let inputs = async || plan(&t).await.unwrap().inputs(&t.team(), &[]).unwrap();
    let before = inputs().await.sha256();
    t.write("agents/bot/.env", "KEY=secret");
    t.write("agents/bot/.idea/x.yaml", "secret");
    let after = inputs().await;
    assert_eq!(after.sha256(), before);
    assert!(!after.to_json().contains("secret"));
    // Not `..`, which the path of the eval set has.
    let hidden = |p: &std::path::Path| {
        let is_hidden = |c| matches!(c, std::path::Component::Normal(n) if n.to_string_lossy().starts_with('.'));
        p.components().any(is_hidden)
    };
    // The temporary folder itself can have a hidden name.
    let own = |p: &std::path::Path| p.strip_prefix(t.dir.path()).unwrap().to_owned();
    assert!(!after.files().any(|f| hidden(&own(&f.path))));
}

#[tokio::test]
async fn an_experiment_that_needs_a_hidden_file_is_refused() {
    let two = "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n";
    let refused = async |t: &TeamDir, want: &str| {
        let e = plan(t).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        assert!(e.to_string().contains(want), "{want}: {e}");
    };
    for set in ["../evals/.s.yaml", "../.evals/s.yaml", ".././.evals/s.yaml"] {
        let t = team(&main_model(""), two);
        t.write("agents/bot/evals/.s.yaml", SET);
        t.write("agents/bot/.evals/s.yaml", SET);
        t.write(
            "agents/bot/experiments/x.yaml",
            &format!("set: {set}\n{two}"),
        );
        refused(&t, "set: a hidden file").await;
    }
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: .alt.yaml}]\n",
    );
    t.write("agents/bot/.alt.yaml", common::AGENT);
    refused(&t, "variants[1] (b)").await;

    let t = team(&main_model(""), two);
    t.write("specs/.orders.yaml", SPEC);
    t.write(
        "tools.yaml",
        "tools:\n  orders: {type: openapi, spec: specs/.orders.yaml, endpoints: {live: 'http://localhost', test: 'http://localhost'}}\n",
    );
    refused(&t, "tools.orders.spec: a hidden file").await;
}

#[tokio::test]
async fn an_agent_file_that_refers_to_a_hidden_file_is_refused() {
    let with_sub = |name: &str, sub: &str| {
        format!("agent_class: LoopAgent\nname: {name}\nsub_agents: [{{config_path: {sub}}}]\n")
    };
    let workflow = "agent_class: Workflow\nname: bot\nedges: [[START, .sub.yaml]]\n".to_owned();
    let leaf = "name: leaf\nmodel: main\ninstruction: Hi.\n".to_owned();
    let bot = common::AGENT.to_owned();
    // The files beside `agent.yaml`, and the message.
    for (files, want) in [
        (
            vec![
                ("agent.yaml", with_sub("bot", ".sub.yaml")),
                (".sub.yaml", leaf.clone()),
            ],
            "variants[0] (a): {dir}/agent.yaml: agent file \".sub.yaml\": a hidden file",
        ),
        (
            vec![
                ("agent.yaml", with_sub("bot", "subs/mid.yaml")),
                ("subs/mid.yaml", with_sub("mid", ".deep/leaf.yaml")),
                ("subs/.deep/leaf.yaml", leaf.clone()),
            ],
            "/subs/mid.yaml: agent file \".deep/leaf.yaml\": a hidden file",
        ),
        (
            vec![
                ("agent.yaml", bot),
                ("alt.yaml", with_sub("bot", ".sub.yaml")),
                (".sub.yaml", leaf.clone()),
            ],
            "variants[1] (b): {dir}/alt.yaml: agent file \".sub.yaml\": a hidden file",
        ),
        (
            vec![("agent.yaml", workflow), (".sub.yaml", leaf.clone())],
            "variants[0] (a): {dir}/agent.yaml: agent file \".sub.yaml\": a hidden file",
        ),
    ] {
        let alt = files.iter().any(|(name, _)| *name == "alt.yaml");
        let b = if alt {
            "{name: b, agent: alt.yaml}"
        } else {
            "{name: b}"
        };
        let t = team(
            &main_model(""),
            &format!("judge: main\nmax_cost_usd: 1\nvariants: [{{name: a}}, {b}]\n"),
        );
        for (name, text) in &files {
            t.write(&format!("agents/bot/{name}"), text);
        }
        let want = want.replace("{dir}", t.agent_dir().to_str().unwrap());
        let e = plan(&t).await.err().expect(&want);
        assert_eq!(e.exit_code(), 1);
        assert!(e.to_string().contains(&want), "{want}: {e}");
        // Only an experiment refuses it.
        let options = LoadOptions::new(EndpointKind::Test);
        let served = AgentBundle::load(&t.agent_dir(), &t.team(), &options).await;
        assert!(served.is_ok(), "{:?}", served.err());
    }
}

/// A Kubernetes ConfigMap volume: each file is a link through the hidden `..data`.
#[cfg(unix)]
#[tokio::test]
async fn a_visible_link_to_a_hidden_file_is_an_input() {
    use std::os::unix::fs::symlink;
    let t = team(
        &main_model(""),
        "judge: main\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t.write(
        "agents/bot/..data/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nsub_agents: [{config_path: sub.yaml}]\n",
    );
    t.write(
        "agents/bot/..data/sub.yaml",
        "name: sub\nmodel: main\ninstruction: Linked.\n",
    );
    std::fs::remove_file(t.agent_dir().join("agent.yaml")).unwrap();
    for name in ["agent.yaml", "sub.yaml"] {
        symlink(format!("..data/{name}"), t.agent_dir().join(name)).unwrap();
    }
    let inputs = plan(&t).await.unwrap().inputs(&t.team(), &[]).unwrap();
    let copy: serde_json::Value = serde_json::from_str(&inputs.to_json()).unwrap();
    let sub = copy["files"]["agent/sub.yaml"]["text"].as_str().unwrap();
    assert!(sub.contains("Linked."), "{copy}");
}

/// References are relative to where a link leads, so a visible link can lead to a file that has no
/// visible name.
#[cfg(unix)]
#[tokio::test]
async fn every_agent_file_is_an_input_or_refused() {
    let sub = |name: &str, file: &str| {
        format!("agent_class: LoopAgent\nname: {name}\nsub_agents: [{{config_path: {file}}}]\n")
    };
    let leaf = "name: leaf\nmodel: main\ninstruction: Hi.\n";
    let linked = |folder: &str| {
        let t = team(
            &main_model(""),
            "judge: main\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
        );
        t.write("agents/bot/agent.yaml", &sub("bot", "mid.yaml"));
        t.write(
            &format!("agents/bot/{folder}/mid.yaml"),
            &sub("mid", "leaf.yaml"),
        );
        t.write(&format!("agents/bot/{folder}/leaf.yaml"), leaf);
        let link = t.agent_dir().join("mid.yaml");
        std::os::unix::fs::symlink(format!("{folder}/mid.yaml"), link).unwrap();
        t
    };
    let want = "agent file \"leaf.yaml\": is not among the files of the experiment";

    let t = linked(".hid");
    let e = plan(&t).await.err().expect("a leaf without a visible name");
    assert_eq!(e.exit_code(), 1);
    assert!(e.to_string().contains("variants[0] (a)"), "{e}");
    assert!(e.to_string().contains(want), "{e}");

    // With a visible name of its own, as in a ConfigMap volume, it is an input.
    let link = t.agent_dir().join("leaf.yaml");
    std::os::unix::fs::symlink(".hid/leaf.yaml", link).unwrap();
    let hash = async |t: &TeamDir| {
        let inputs = plan(t).await.unwrap().inputs(&t.team(), &[]);
        inputs.unwrap().sha256()
    };
    let before = hash(&t).await;
    t.write("agents/bot/.hid/leaf.yaml", &leaf.replace("Hi", "Ho"));
    assert_ne!(hash(&t).await, before);

    // The name can be in another folder.
    hash(&linked("shared")).await;

    // The output is not an input, which only the run knows.
    let t = linked("out/runs");
    let team = t.team();
    let plan = plan(&t).await.unwrap();
    let e = plan.run(&team, &t.agent_dir().join("out")).await;
    let e = e.err().expect("a leaf in the output");
    assert_eq!(e.exit_code(), 1);
    assert!(e.to_string().contains(want), "{e}");
    assert_eq!(calls(&team, "main"), 0);
}

#[tokio::test]
async fn an_output_that_cannot_be_written_is_refused_before_any_call() {
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t.write("file", "");
    t.write("half/runs", "");
    let root = t.dir.path().to_str().unwrap().to_owned();
    for (out, want) in [
        (format!("{root}/file"), "file"),
        (format!("{root}/half"), "runs"),
        (format!("file://{root}/x"), "must be a folder"),
    ] {
        let team = t.team();
        let path = t.agent_dir().join("experiments/x.yaml");
        let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
            .await
            .unwrap();
        let e = plan.run(&team, out.as_ref()).await.err().unwrap();
        assert_eq!(e.exit_code(), 1, "{e}");
        assert!(e.to_string().contains(want), "{out}: {e}");
        assert_eq!(calls(&team, "main"), 0);
    }
}

#[tokio::test]
async fn the_record_describes_what_ran() {
    let t = team(
        "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}}\n  \
         other: {provider: fake, model: g, price: {input: 1, output: 1}, fallback: spare}\n  \
         spare: {provider: fake, model: h, price: {input: 1, output: 1}}\n",
        "max_cost_usd: 1\njudge: main\nsimulator: other\nvariants: [{name: a}, {name: b}]\n",
    );
    let agent = |prompt: &str| {
        t.write(
            "agents/bot/agent.yaml",
            &format!("name: bot\nmodel: main\ninstruction_prompt: {prompt}\n"),
        );
    };
    agent("one");
    t.prompt("one", "One.", true).await;
    t.prompt("two", "Two.", true).await;
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    agent("two");
    let out = t.dir.path().join("out");
    let o = plan.run(&team, &out).await.unwrap();
    assert_eq!(
        o.record.variants[0].prompts.keys().collect::<Vec<_>>(),
        ["two"]
    );
    let text = std::fs::read_to_string(out.join("runs").join(&o.record.report)).unwrap();
    let r: serde_json::Value = serde_json::from_str(&text).unwrap();
    let model = |m: &str| serde_json::json!({"provider": "fake", "model": m});
    assert_eq!(r["judge"], serde_json::json!({"main": model("f")}));
    assert_eq!(
        r["simulator"],
        serde_json::json!({"other": model("g"), "spare": model("h")})
    );
    assert_eq!(r["estimated_calls"], 0);
}

#[tokio::test]
async fn a_broken_checkout_is_a_warning() {
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    assert_eq!(run(&t).await.0.warnings, Vec::<String>::new());
    t.write(".git", "nonsense\n");
    let (o, _) = run(&t).await;
    assert_eq!((&o.record.git_commit, o.record.git_dirty), (&None, None));
    assert_eq!(o.warnings.len(), 1, "{:?}", o.warnings);
    assert!(
        o.warnings[0].contains("invalid gitfile"),
        "{:?}",
        o.warnings
    );
}

#[tokio::test]
async fn a_missing_judge_or_simulator_key_is_found_before_any_call() {
    for role in ["judge", "simulator"] {
        let t = team(
            "models:\n  main: {provider: fake, model: f, price: {input: 1, output: 1}}\n  \
             paid: {provider: openai, model: m, price: {input: 1, output: 1}}\n",
            &format!("max_cost_usd: 1\n{role}: paid\nvariants: [{{name: a}}, {{name: b}}]\n"),
        );
        let team = t.team();
        let path = t.agent_dir().join("experiments/x.yaml");
        let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
            .await
            .unwrap();
        let out = t.dir.path().join("out");
        let e = plan.run(&team, &out).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        let want = format!(
            "{}: {role}: model \"paid\": environment variable OPENAI_API_KEY is not set",
            path.display()
        );
        assert_eq!(e.to_string(), want);
        assert_eq!(calls(&team, "main"), 0);
    }
}

#[tokio::test]
async fn nothing_starts_after_an_interruption() {
    let t = team(
        &main_model("{text: a}"),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    for _ in 0..10 {
        let team = t.team();
        let path = t.agent_dir().join("experiments/x.yaml");
        let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
            .await
            .unwrap();
        let out = t.dir.path().join("out");
        let output = Output::open(&out, &MapEnv::default()).unwrap();
        let stop = CancellationToken::new();
        stop.cancel();
        let options = RunOptions::default();
        let done = plan.run_until(&team, &output, &stop, &options);
        let o = done.await.unwrap();
        assert!(o.record.interrupted);
        assert_eq!(calls(&team, "main"), 0);
        // A run that had started would say at which turn it stopped.
        assert_eq!([run_error(&o, 0), run_error(&o, 1)], ["interrupted"; 2]);
    }
}

#[tokio::test]
async fn an_interruption_keeps_finished_runs_and_gives_up_the_others() {
    // Runs 1 to 3 finish, 4 to 7 hang, and there is no slot for the others.
    let t = team(
        &main_model("{text: a}, {text: b}, {text: c}, {hang: true}"),
        "runs: 10\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    let out = t.dir.path().join("out");
    let output = Output::open(&out, &MapEnv::default()).unwrap();
    let main = team.models.fake("main").unwrap();
    let stop = CancellationToken::new();
    let busy = async {
        while main.calls() < 7 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stop.cancel();
    };
    let options = RunOptions {
        grace: Duration::from_millis(100),
        ..Default::default()
    };
    let run = plan.run_until(&team, &output, &stop, &options);
    let done = async { tokio::join!(run, busy).0 };
    let o = tokio::time::timeout(Duration::from_secs(30), done)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(main.calls(), 7);
    assert!(o.record.interrupted && !o.record.cost_cap_reached);
    // Three known calls, and four whose cost is estimated.
    assert_eq!(o.record.estimated_calls, 4);
    let [a, b] = &o.report.report.variants[..] else {
        panic!("two variants");
    };
    let numbers: Vec<_> = a.runs.iter().map(|r| r.run).collect();
    assert_eq!(numbers, (1..=10).collect::<Vec<_>>());
    let finished = |r: &&gadk_eval::CaseRun| r.transcript.error.is_none();
    assert_eq!(a.runs.iter().filter(finished).count(), 3);
    assert_eq!(b.runs.len(), 10);
    for run in a.runs.iter().chain(&b.runs).filter(|r| !finished(r)) {
        assert_eq!(run.transcript.error.as_deref(), Some("interrupted"));
    }
    assert!(out.join("experiments").join(&o.record.report).is_file());
    let text = std::fs::read_to_string(out.join("runs").join(&o.record.report)).unwrap();
    assert!(text.contains("\"interrupted\": true"), "{text}");
}

#[tokio::test]
async fn only_the_keys_of_used_models_and_tools_are_needed() {
    let price = "price: {input: 1, output: 1}";
    let t = team(
        &format!(
            "models:\n  main: {{provider: openai, model: m, {price}, fallback: spare}}\n  \
             spare: {{provider: openai, model: m, base_url: 'http://x/v1', api_key_env: SPARE_KEY, {price}}}\n  \
             judge: {{provider: openai, model: m, api_key_env: JUDGE_KEY, {price}}}\n  \
             user: {{provider: openai, model: m, api_key_env: USER_KEY, {price}}}\n  \
             fake: {{provider: fake, model: m, {price}}}\n  \
             unused: {{provider: openai, model: m, api_key_env: UNUSED_KEY, {price}}}\n"
        ),
        "max_cost_usd: 1\njudge: judge\nsimulator: user\nvariants: [{name: a}, {name: b, model: fake}]\n",
    );
    let tool = |name: &str| {
        format!(
            "  {name}: {{type: mcp, endpoints: {{live: 'http://x', test: 'http://x'}}, auth: {{bearer_env: {}_TOKEN}}}}\n",
            name.to_uppercase()
        )
    };
    t.write(
        "tools.yaml",
        &format!("tools:\n{}{}", tool("used"), tool("idle")),
    );
    t.write(
        "agents/bot/agent.yaml",
        &format!(
            "{}tools: [{{name: RemoteTool, args: {{endpoint: used}}}}]\n",
            common::AGENT
        ),
    );
    let names = plan(&t).await.unwrap().env_names(&t.team());
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "JUDGE_KEY",
            "OPENAI_API_KEY",
            "SPARE_KEY",
            "USED_TOKEN",
            "USER_KEY"
        ]
    );
}

#[tokio::test]
async fn the_keys_of_every_variant_and_sub_agent_are_needed() {
    let t = team(
        &main_model(""),
        "max_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: alt.yaml}]\n",
    );
    let endpoints = "type: mcp, endpoints: {live: 'http://x', test: 'http://x'}";
    t.write(
        "tools.yaml",
        &format!(
            "tools:\n  one: {{{endpoints}, auth: {{bearer_env: ONE}}}}\n  \
             two: {{{endpoints}, auth: {{bearer_env: TWO}}}}\n  open: {{{endpoints}}}\n"
        ),
    );
    let remote = |name: &str| format!("{{name: RemoteTool, args: {{endpoint: {name}}}}}");
    let agent = common::AGENT;
    t.write(
        "agents/bot/agent.yaml",
        &format!("{agent}tools: [{}, {}]\n", remote("one"), remote("open")),
    );
    t.write(
        "agents/bot/alt.yaml",
        &format!("{agent}sub_agents: [{{config_path: sub.yaml}}]\n"),
    );
    t.write(
        "agents/bot/sub.yaml",
        &format!(
            "name: sub\nmodel: main\ninstruction: Hi.\ntools: [{}]\n",
            remote("two")
        ),
    );
    let names = plan(&t).await.unwrap().env_names(&t.team());
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    assert_eq!(names, ["ONE", "TWO"]);
}
