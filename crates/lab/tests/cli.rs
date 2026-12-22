//! `lab` as a researcher runs it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

/// What an experiment says before its first model call.
const SIZE: &str =
    "2 runs, at most $1 in model calls; calls in progress when that is reached can go past it\n";

struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lab"));
    c.args(args)
        .current_dir(dir)
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT");
    c
}

fn lab(dir: &Path, args: &[&str], input: &str) -> Ran {
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    Ran {
        code: out.status.code().unwrap(),
        out: String::from_utf8(out.stdout).unwrap(),
        err: String::from_utf8(out.stderr).unwrap(),
    }
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let r = lab(dir, args, "");
    assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
    r.out
}

fn new_team() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    ok(dir.path(), &["new", "my-bot"]);
    dir
}

#[test]
fn a_new_agent_validates_runs_and_compares() {
    let dir = new_team();
    let p = dir.path();
    std::fs::create_dir(p.join("agents/.idea")).unwrap();
    assert_eq!(ok(p, &["validate"]), "my-bot: ok\n");
    let out = ok(p, &["experiment", "my-bot", "first"]);
    assert!(out.starts_with(SIZE), "{out}");
    assert_eq!(
        std::fs::read_dir(p.join(".lab/reports/runs"))
            .unwrap()
            .count(),
        1
    );
    // A second agent joins the same team, and commands work from any folder in it.
    ok(p, &["new", "other"]);
    assert_eq!(
        ok(&p.join("agents/other"), &["validate"]),
        "my-bot: ok\nother: ok\n"
    );
    assert_eq!(lab(p, &["new", "other"], "").code, 1);
    assert_eq!(lab(p, &["new", "../x"], "").code, 1);
}

#[test]
fn a_new_agent_never_uses_a_paid_model() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let models = p.join("models.yaml");
    let paid = "models:\n  a-paid: {provider: gemini_vertex, model: m, location: global, price: {input: 1, output: 1}}\n";
    std::fs::write(&models, paid).unwrap();
    let r = lab(p, &["new", "bot"], "");
    assert_eq!(r.code, 1);
    assert!(r.err.contains("provider: fake"), "{}", r.err);
    let free = "  free: {provider: fake, model: f, price: {input: 1, output: 1}}\n";
    std::fs::write(&models, format!("{paid}{free}")).unwrap();
    ok(p, &["new", "bot"]);
    let agent = std::fs::read_to_string(p.join("agents/bot/agent.yaml")).unwrap();
    assert!(agent.contains("model: free"), "{agent}");
    ok(p, &["validate"]);
}

#[test]
fn reports_do_not_show_as_changes() {
    let dir = new_team();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    ok(dir.path(), &["experiment", "my-bot", "first"]);
    let status = git(&["status", "--porcelain"]);
    assert!(status.contains("models.yaml"), "{status}");
    assert!(!status.contains(".lab"), "{status}");
}

#[test]
fn an_experiment_prints_its_size_before_it_calls_a_model() {
    let dir = new_team();
    std::fs::write(
        dir.path().join("models.yaml"),
        "models:\n  demo: {provider: fake, model: f, price: {input: 1, output: 1}, replies: [{hang: true}]}\n",
    )
    .unwrap();
    let mut child = command(dir.path(), &["experiment", "my-bot", "first"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let running = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(line, SIZE);
    assert!(running);
}

#[test]
fn run_takes_a_message_or_lines() {
    let dir = new_team();
    let reply = "Hello! How can I help?\n";
    assert_eq!(ok(dir.path(), &["run", "my-bot", "hello"]), reply);
    let r = lab(dir.path(), &["run", "my-bot"], "one\ntwo\n");
    assert_eq!((r.code, r.out), (0, reply.repeat(2)));
}

#[test]
fn prompt_save_adds_a_version_and_moves_the_label() {
    let dir = new_team();
    let p = dir.path();
    std::fs::write(p.join("p.txt"), "Third.").unwrap();
    let save = ["prompt", "save", "my-bot", "main", "--file", "p.txt"];
    assert_eq!(ok(p, &save), "main version 3 saved\n");
    let file = p.join("agents/my-bot/prompts/main.yaml");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("production: 1")
    );
    let out = ok(p, &[&save[..], &["--label", "production"]].concat());
    assert_eq!(
        out,
        "main version 3 unchanged\nproduction is now version 3\n"
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("production: 3") && text.contains("Third."),
        "{text}"
    );
    let bad = lab(
        p,
        &["prompt", "save", "my-bot", "a/b", "--file", "p.txt"],
        "",
    );
    assert_eq!(bad.code, 1);
    ok(p, &["validate"]);
}

#[test]
fn validate_names_every_bad_file_and_contacts_nothing() {
    let dir = new_team();
    let p = dir.path();
    let stub = TcpListener::bind("127.0.0.1:0").unwrap();
    stub.set_nonblocking(true).unwrap();
    let url = format!("http://{}", stub.local_addr().unwrap());
    let agent = p.join("agents/my-bot");
    let write = |path: &str, text: &str| std::fs::write(p.join(path), text).unwrap();
    write(
        "models.yaml",
        &format!(
            "models:\n  demo: {{provider: openai, model: m, base_url: '{url}', api_key_env: K, price: {{input: 1, output: 1}}}}\n"
        ),
    );
    write(
        "tools.yaml",
        &format!("tools:\n  orders: {{type: mcp, endpoints: {{live: '{url}', test: '{url}'}}}}\n"),
    );
    let good = "name: my_bot\nmodel: demo\ninstruction_prompt: main\n\
                tools: [{name: RemoteTool, args: {endpoint: orders}}]\nsub_agents: [{config_path: sub.yaml}]\n";
    let sub = "name: sub\nmodel: demo\ninstruction: Hi.\n";
    write("agents/my-bot/agent.yaml", good);
    write("agents/my-bot/sub.yaml", sub);
    // The files are valid, so everything is loaded, with stand-ins.
    ok(p, &["validate"]);

    write(
        "agents/my-bot/agent.yaml",
        &format!("{good}instructions: x\n"),
    );
    write("agents/my-bot/sub.yaml", &format!("{sub}modle: x\n"));
    write("agents/my-bot/evals/smoke.yaml", "name: s\ncase: []\n");
    let r = lab(p, &["validate"], "");
    assert_eq!(r.code, 1);
    for want in [
        ("agent.yaml", "instructions"),
        ("sub.yaml", "modle"),
        ("evals/smoke.yaml", "case"),
    ] {
        let line = r.err.split(&*agent.join(want.0).to_string_lossy()).nth(1);
        assert!(
            line.is_some_and(|l| l.contains(want.1)),
            "{want:?}: {}",
            r.err
        );
    }
    // Problems in the team files are reported with the agent's.
    write("spec.yaml", "not: openapi\n");
    write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: openapi, spec: spec.yaml, endpoints: {{live: '{url}'}}}}\n"
        ),
    );
    write("models.yaml", "modles: {}\n");
    let r = lab(p, &["validate"], "");
    assert_eq!(r.code, 1);
    for want in ["models.yaml", "spec.yaml", "agent.yaml", "sub.yaml"] {
        assert!(r.err.contains(want), "{want}: {}", r.err);
    }
    assert_eq!(
        stub.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn unknown_names_and_forbidden_tools_are_refused() {
    for (agent, want) in [
        ("model: nope\n", "unknown model \"nope\""),
        (
            "model: demo\ntools: [{name: RemoteTool, args: {endpoint: nope}}]\n",
            "unknown tool \"nope\"",
        ),
        (
            "model: demo\ntools: [{name: AgentTool}]\n",
            "tool 'AgentTool' is not allowed",
        ),
        (
            "model: demo\ntools: [{name: McpToolset}]\n",
            "tool 'McpToolset' is not allowed",
        ),
        ("model: demo\ninstruction_prompt: nope\n", "not found: nope"),
    ] {
        let dir = new_team();
        let path = dir.path().join("agents/my-bot/agent.yaml");
        std::fs::write(path, format!("name: my_bot\n{agent}")).unwrap();
        let r = lab(dir.path(), &["validate"], "");
        assert_eq!(r.code, 1, "{agent}");
        assert!(r.err.contains(want), "{agent}: {}", r.err);
        assert_eq!(
            lab(dir.path(), &["run", "my-bot", "hi"], "").code,
            1,
            "{agent}"
        );
    }
}

#[test]
fn a_capped_experiment_exits_3_after_printing_the_run_count() {
    let dir = new_team();
    let path = dir.path().join("agents/my-bot/experiments/first.yaml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("max_cost_usd: 1", "max_cost_usd: 0.00001"),
    )
    .unwrap();
    let r = lab(dir.path(), &["experiment", "my-bot", "first"], "");
    assert_eq!(r.code, 3, "{}{}", r.out, r.err);
    assert!(r.out.starts_with("2 runs"), "{}", r.out);
    assert_eq!(
        std::fs::read_dir(dir.path().join(".lab/reports/experiments"))
            .unwrap()
            .count(),
        1
    );

    let models = dir.path().join("models.yaml");
    let text = std::fs::read_to_string(&models).unwrap();
    std::fs::write(
        &models,
        text.replace("    price: { input: 1, output: 1 }\n", ""),
    )
    .unwrap();
    let r = lab(dir.path(), &["experiment", "my-bot", "first"], "");
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    assert!(r.err.contains("models.demo.price"), "{}", r.err);
}

/// Every path under `dir`, links not followed.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        out.push(entry.path());
        if entry.file_type().unwrap().is_dir() {
            out.extend(tree(&entry.path()));
        }
    }
    out.sort();
    out
}

#[test]
fn new_creates_nothing_when_it_refuses() {
    let dir = new_team();
    let p = dir.path();
    let before = tree(p);
    let long = "a".repeat(41);
    for name in [
        "", ".", "..", "../x", "/x", "a/b", "a\\b", "A", "1a", "a-", "user", "my-bot", &long,
    ] {
        let r = lab(p, &["new", name], "");
        assert_eq!(r.code, 1, "{name:?}: {}{}", r.out, r.err);
        assert_eq!(tree(p), before, "{name:?}");
    }
    // In a folder below the team's, the files would land outside the current folder.
    let r = lab(&p.join("agents"), &["new", "other"], "");
    assert_eq!(r.code, 1);
    assert!(r.err.contains("run `lab new` there"), "{}", r.err);
    assert_eq!(tree(p), before);

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let paid =
        "models: {paid: {provider: gemini_vertex, model: m, price: {input: 1, output: 1}}}\n";
    std::fs::write(p.join("models.yaml"), paid).unwrap();
    assert_eq!(lab(p, &["new", "bot"], "").code, 1);
    assert_eq!(tree(p), [p.join("models.yaml")]);
}

#[test]
fn new_keeps_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let tools = "# ours\ntools: {}\n";
    std::fs::write(p.join("tools.yaml"), tools).unwrap();
    std::fs::create_dir_all(p.join("agents")).unwrap();
    std::fs::write(p.join("agents/taken"), "a file").unwrap();
    assert_eq!(lab(p, &["new", "taken"], "").code, 1);
    ok(p, &["new", "bot"]);
    let read = |path: &str| std::fs::read_to_string(p.join(path)).unwrap();
    assert_eq!(read("tools.yaml"), tools);
    assert_eq!(read("agents/taken"), "a file");
}

#[cfg(unix)]
#[test]
fn new_does_not_follow_links_out_of_the_folder() {
    use std::os::unix::fs::symlink;

    for link in ["models.yaml", "tools.yaml", "agents", "agents/bot"] {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        // A file link leads to a file that does not exist yet, `agents` to a folder that does.
        let target = match link {
            "agents" => outside.path().to_path_buf(),
            _ => outside.path().join("target"),
        };
        if link == "agents/bot" {
            std::fs::create_dir(dir.path().join("agents")).unwrap();
        }
        symlink(target, dir.path().join(link)).unwrap();
        let r = lab(dir.path(), &["new", "bot"], "");
        assert_eq!(r.code, 1, "{link}: {}{}", r.out, r.err);
        assert_eq!(tree(outside.path()), Vec::<PathBuf>::new(), "{link}");
    }
}

#[test]
fn names_that_yaml_reads_as_something_else_work() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(
        p.join("models.yaml"),
        "models:\n  \"it's: null\": {provider: fake, model: f, price: {input: 1, output: 1}, replies: [{text: Hi.}]}\n",
    )
    .unwrap();
    for name in ["null", "true", "no", "y"] {
        ok(p, &["new", name]);
        assert_eq!(ok(p, &["run", name, "hello"]), "Hi.\n");
    }
    ok(p, &["validate"]);
}

#[test]
fn an_example_experiment_calls_only_the_fake_model() {
    let dir = new_team();
    ok(dir.path(), &["experiment", "my-bot", "first"]);
    let runs = dir.path().join(".lab/reports/runs");
    let record = tree(&runs).remove(0);
    let record: Value = serde_json::from_slice(&std::fs::read(record).unwrap()).unwrap();
    let variants = record["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    for models in variants
        .iter()
        .map(|v| &v["models"])
        .chain([&record["judge"], &record["simulator"]])
    {
        for (name, model) in models.as_object().into_iter().flatten() {
            assert_eq!(model["provider"], "fake", "{name}: {record}");
        }
    }
    assert_eq!(variants[0]["prompts"]["main"], 1, "{record}");
    assert_eq!(variants[1]["prompts"]["main"], 2, "{record}");
}

#[test]
fn names_on_the_command_line_do_not_lead_out_of_their_folder() {
    let dir = new_team();
    let p = dir.path();
    std::fs::write(p.join("p.txt"), "Text.").unwrap();
    // Files that a `..` would reach.
    let bot = p.join("agents/my-bot");
    std::fs::copy(bot.join("experiments/first.yaml"), bot.join("evals/e.yaml")).unwrap();
    std::fs::create_dir(p.join("elsewhere")).unwrap();
    std::fs::copy(bot.join("agent.yaml"), p.join("elsewhere/agent.yaml")).unwrap();
    let before = tree(p);
    for name in ["../elsewhere", "..", "", "my-bot/", "nope"] {
        for args in [
            &["validate", name][..],
            &["run", name, "hi"],
            &["serve", name, "--listen", "127.0.0.1:0"],
            &["experiment", name, "first"],
            &["prompt", "save", name, "main", "--file", "p.txt"],
        ] {
            let r = lab(p, args, "");
            assert_eq!(r.code, 1, "{args:?}: {}{}", r.out, r.err);
        }
    }
    for name in ["../../x", "..", ".", "", "/x", "a\\b", "-x"] {
        let r = lab(
            p,
            &["prompt", "save", "my-bot", "--file", "p.txt", "--", name],
            "",
        );
        assert_eq!(r.code, 1, "{name:?}: {}{}", r.out, r.err);
    }
    let r = lab(
        p,
        &["experiment", "my-bot", "../evals/e", "--out", "reports"],
        "",
    );
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert_eq!(tree(p), before);
}

#[test]
fn a_reader_that_has_left_is_not_an_error() {
    let dir = new_team();
    for args in [
        &["validate"][..],
        &["run", "my-bot", "hello"],
        &["new", "other"],
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = command(dir.path(), args)
            .stdout(writer)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!((out.status.code(), &*err), (Some(0), ""), "{args:?}");
    }
}
