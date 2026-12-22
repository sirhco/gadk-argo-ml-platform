//! Experiments with scripted models and a stub tool server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{TeamDir, main_model};
use gadk_eval_monitor::ReportStore;
use runtime::Error;
use runtime::experiment::{ExperimentPlan, Outcome};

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
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path)
        .await
        .unwrap();
    let outcome = plan.run(&team, &t.dir.path().join("out")).await.unwrap();
    (outcome, team.models.fake("main").unwrap().calls())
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
