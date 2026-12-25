//! `lab` as a researcher runs it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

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
    let out = ok(p, &save);
    assert!(out.starts_with("main version 3 saved\n"), "{out}");
    // What is live has not changed, and how to change it.
    assert!(out.contains("production is still version 1"), "{out}");
    assert!(
        out.contains("lab prompt save my-bot main --file p.txt --label production"),
        "{out}"
    );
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
fn prompt_save_suggests_a_command_that_a_shell_can_run() {
    let team = new_team();
    let p = team.path();
    let file = "it's $HOME; a prompt.txt";
    std::fs::write(p.join(file), "New text.").unwrap();
    let out = ok(p, &["prompt", "save", "my-bot", "main", "--file", file]);
    let command = out.split("lab prompt save").nth(1).unwrap();
    let args = Command::new("sh")
        .args(["-c", &format!("printf '%s\\n' {command}")])
        .output()
        .unwrap();
    let args = String::from_utf8(args.stdout).unwrap();
    assert!(args.contains(&format!("--file\n{file}\n--label")), "{args}");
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
        (
            "model: demo\ninstruction_prompt: nope\n",
            "agents/my-bot/agent.yaml: instruction_prompt: prompt \"nope\" not found",
        ),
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

/// A stdout whose reader has left: every write fails with a broken pipe. Dropping the reader of a
/// pipe is not enough: on macOS a process that another test starts at that moment can inherit it
/// and keep it open. This socket refuses writes whoever holds a copy of its other end.
#[cfg(unix)]
fn stdout_without_reader() -> Stdio {
    let (_reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    std::os::fd::OwnedFd::from(writer).into()
}

#[cfg(unix)]
#[test]
fn a_reader_that_has_left_is_not_an_error() {
    let dir = new_team();
    for args in [
        &["validate"][..],
        &["run", "my-bot", "hello"],
        &["new", "other"],
    ] {
        let out = command(dir.path(), args)
            .stdout(stdout_without_reader())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!((out.status.code(), &*err), (Some(0), ""), "{args:?}");
    }
}

/// An HTTP server that gives every request the same JSON answer, and its requests: the head and
/// the body. `AUTHORIZATION` in the answer stands for that header of the request.
fn stub(answer: &'static str) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut request, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = n.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            let auth = request
                .lines()
                .find_map(|l| l.strip_prefix("authorization: "));
            let answer = answer.replace("AUTHORIZATION", auth.unwrap_or_default());
            let _ = tx.send(request);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (url, requests)
}

const SPEC: &str = "openapi: 3.0.3\ninfo: {title: Orders, version: '1'}\npaths:\n  /orders/{id}:\n    get:\n      operationId: lookup_order\n      parameters: [{name: id, in: path, required: true, schema: {type: string}}]\n      responses: {'200': {description: The order.}}\n";

/// A team whose agent calls a tool and then answers. Returns the requests of the tool's live and
/// test endpoints.
fn tool_team() -> (
    tempfile::TempDir,
    mpsc::Receiver<String>,
    mpsc::Receiver<String>,
) {
    let dir = new_team();
    let (live, live_requests) = stub("{}");
    let (test, test_requests) = stub("{}");
    let write = |path: &str, text: &str| std::fs::write(dir.path().join(path), text).unwrap();
    write("spec.yaml", SPEC);
    write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: openapi, spec: spec.yaml, endpoints: {{live: '{live}', test: '{test}'}}}}\n"
        ),
    );
    write(
        "models.yaml",
        "models:\n  demo: {provider: fake, model: f, replies: [{call: {name: lookup_order, args: {id: '7'}}}, {text: shipped}]}\n",
    );
    write(
        "agents/my-bot/agent.yaml",
        "name: my_bot\nmodel: demo\ninstruction: Hi.\ntools: [{name: RemoteTool, args: {endpoint: orders}}]\n",
    );
    (dir, live_requests, test_requests)
}

const ENDPOINTS: [(&[&str], (usize, usize)); 2] = [(&[], (0, 1)), (&["--live-tools"], (1, 0))];

#[test]
fn run_uses_live_tools_only_when_told() {
    for (flag, want) in ENDPOINTS {
        let (dir, live, test) = tool_team();
        let out = ok(
            dir.path(),
            &[&["run", "my-bot", "where is it?"], flag].concat(),
        );
        assert_eq!(out, "shipped\n");
        let hits = (live.try_iter().count(), test.try_iter().count());
        assert_eq!(hits, want, "{flag:?}");
    }
}

#[test]
fn run_shows_a_servers_error_without_the_token() {
    let (dir, _, _) = tool_team();
    let (url, _requests) = stub(
        r#"{"jsonrpc": "2.0", "id": 0, "error": {"code": -32600, "message": "no entry for AUTHORIZATION"}}"#,
    );
    let tools = format!(
        "tools:\n  orders: {{type: mcp, endpoints: {{live: '{url}', test: '{url}'}}, auth: {{bearer_env: ORDERS_TOKEN}}}}\n"
    );
    std::fs::write(dir.path().join("tools.yaml"), tools).unwrap();
    let out = command(dir.path(), &["run", "my-bot", "hi"])
        .env("ORDERS_TOKEN", "private-token")
        .output()
        .unwrap();
    let shown = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert_eq!(out.status.code(), Some(2), "{shown}");
    assert!(shown.contains("no entry for <redacted>"), "{shown}");
    assert!(!shown.contains("private-token"), "{shown}");
}

/// Kills the process when the test ends.
struct Killed(std::process::Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn post(addr: &str, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{path}: {answer}");
    answer
}

#[test]
fn serve_answers_and_uses_live_tools_only_when_told() {
    for (flag, want) in ENDPOINTS {
        let (dir, live, test) = tool_team();
        let args = [&["serve", "my-bot", "--listen", "127.0.0.1:0"], flag].concat();
        let mut child = Killed(
            command(dir.path(), &args)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let addr = BufReader::new(child.0.stdout.take().unwrap())
            .lines()
            .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap())
            .find(|l| l["message"] == "serving")
            .expect("the agent is served")["addr"]
            .as_str()
            .unwrap()
            .to_owned();
        post(&addr, "/apps/my_bot/users/u/sessions/s", "{}");
        let run = r#"{"appName":"my_bot","userId":"u","sessionId":"s","newMessage":{"role":"user","parts":[{"text":"where is it?"}]}}"#;
        let answer = post(&addr, "/run", run);
        assert!(answer.contains("shipped"), "{answer}");
        let hits = (live.try_iter().count(), test.try_iter().count());
        assert_eq!(hits, want, "{flag:?}");
    }
}

#[test]
fn a_later_line_sees_the_earlier_ones() {
    let dir = new_team();
    let (url, requests) = stub(
        r#"{"id":"x","object":"chat.completion","created":1,"model":"m","choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"Noted."}}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#,
    );
    std::fs::write(
        dir.path().join("models.yaml"),
        format!("models:\n  demo: {{provider: openai, model: m, base_url: '{url}', api_key_env: STUB_KEY}}\n"),
    )
    .unwrap();
    let mut child = command(dir.path(), &["run", "my-bot"])
        .env("STUB_KEY", "k")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"my cat is Tom\nwho is Tom?\n").unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.stdout, b"Noted.\nNoted.\n");
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 2);
    assert!(!requests[0].contains("who is Tom?"), "{}", requests[0]);
    for text in ["my cat is Tom", "Noted.", "who is Tom?"] {
        assert!(requests[1].contains(text), "{text}: {}", requests[1]);
    }
}

fn set_replies(dir: &Path, replies: &str) {
    let text = format!(
        "models:\n  demo: {{provider: fake, model: f, price: {{input: 1, output: 1}}, replies: [{replies}]}}\n"
    );
    std::fs::write(dir.join("models.yaml"), text).unwrap();
}

#[test]
fn piped_lines_stop_at_the_first_error() {
    let dir = new_team();
    set_replies(
        dir.path(),
        "{text: one}, {error: {code: 400, message: broken}}, {text: three}",
    );
    let r = lab(dir.path(), &["run", "my-bot"], "a\nb\nc\n");
    assert_eq!((r.code, &*r.out), (2, "one\n"), "{}", r.err);
    assert!(r.err.contains("broken"), "{}", r.err);
}

#[cfg(unix)]
#[test]
fn run_stops_when_the_reader_has_left() {
    let dir = new_team();
    // Without stopping, the second message would hang.
    set_replies(dir.path(), "{text: one}, {hang: true}");
    let mut child = command(dir.path(), &["run", "my-bot"])
        .stdin(Stdio::piped())
        .stdout(stdout_without_reader())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"a\nb\nc\n").unwrap();
    let mut child = Killed(child);
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(started.elapsed().as_secs() < 60, "still calls the model");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(0));
}

#[cfg(unix)]
#[test]
fn new_removes_what_it_made_when_a_write_fails() {
    // No file may grow past 1024 bytes, or 512 with some shells. A model's long name makes
    // agent.yaml longer, after the folders and tools.yaml. Without room for a byte, the first file
    // fails.
    let long = format!(
        "models: {{{}: {{provider: fake, model: f, price: {{input: 1, output: 1}}}}}}\n",
        "m".repeat(1000)
    );
    for (models, blocks) in [(None, "0"), (Some(long), "1")] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        if let Some(text) = &models {
            std::fs::write(p.join("models.yaml"), text).unwrap();
            std::fs::create_dir_all(p.join("agents/other")).unwrap();
        }
        let before = tree(p);
        let script = "trap '' XFSZ; ulimit -f \"$1\"; exec \"$0\" new bot";
        let out = Command::new("sh")
            .args(["-c", script, env!("CARGO_BIN_EXE_lab"), blocks])
            .current_dir(p)
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{err}");
        let file = if models.is_some() {
            "agent.yaml"
        } else {
            "models.yaml"
        };
        assert!(err.contains(file), "{err}");
        assert_eq!(tree(p), before);
        // Nothing is in the way of another try.
        ok(p, &["new", "bot"]);
    }
}

#[test]
fn prompt_save_keeps_what_a_rewrite_would_lose() {
    let dir = new_team();
    let p = dir.path();
    std::fs::write(p.join("p.txt"), "Third.").unwrap();
    let path = p.join("agents/my-bot/prompts/main.yaml");
    let good = std::fs::read_to_string(&path).unwrap();
    let save = |text: &str| {
        std::fs::write(&path, text).unwrap();
        let args = ["prompt", "save", "my-bot", "main", "--file", "p.txt"];
        let r = lab(p, &args, "");
        let after = std::fs::read_to_string(&path).unwrap();
        (r, after)
    };
    let second = good.split_once("- name: main\n  version: 2").unwrap();
    let versions = |first: u32, last: u32| {
        format!(
            "{}- name: main\n  version: {last}{}",
            second
                .0
                .replace("  version: 1\n", &format!("  version: {first}\n")),
            second.1
        )
    };
    for (text, want) in [
        (format!("# Ask Ann first.\n{good}"), "line 1"),
        (good.replace("versions:\n", "versions: # all\n"), "comment"),
        (good.replace("template: |", "template: | # x"), "comment"),
        (format!("{good}owner: ann\n"), "unknown key `owner`"),
        (good.replacen("name: main", "name: other", 1), "file name"),
        (versions(2, 1), "ascending"),
        (versions(1, 1), "ascending"),
        ("nonsense".to_owned(), "main.yaml"),
    ] {
        assert_ne!(text, good, "{want}");
        let (r, after) = save(&text);
        assert_eq!(r.code, 1, "{want}: {}", r.out);
        assert!(r.err.contains(want), "{want}: {}", r.err);
        assert_eq!(after, text, "{want}");
        if want == "comment" {
            for help in ["rewrites the file", "`message`", "delete"] {
                assert!(r.err.contains(help), "{help}: {}", r.err);
            }
        }
    }
    // Not comments: a heading, a `#` in quotes, in a value and in a message.
    let hashes = good
        .replace(
            "    You are a helpful assistant.\n",
            "    # Role\n    Help. # not a comment\n",
        )
        .replace("message: \"\"", "message: \"see #12 # here\"")
        .replace("author: \"\"", "author: ann#1");
    assert_eq!(hashes.matches('#').count(), 8, "{hashes}");
    let (r, after) = save(&hashes);
    assert_eq!(r.code, 0, "{}", r.err);
    for text in [
        "# Role",
        "Help. # not a comment",
        "see #12 # here",
        "Third.",
    ] {
        assert!(after.contains(text), "{text}: {after}");
    }
}

#[test]
fn prompt_save_says_what_is_live() {
    let dir = new_team();
    let p = dir.path();
    let text = p.join("p.txt");
    std::fs::write(&text, "Text.").unwrap();
    let save = ["prompt", "save", "my-bot", "greet", "--file", "p.txt"];
    let out = ok(p, &save);
    assert!(
        out.starts_with("greet version 1 saved (new prompt)\n"),
        "{out}"
    );
    assert!(out.contains("no version is in production"), "{out}");
    let out = ok(p, &[&save[..], &["--label", "staging"]].concat());
    assert!(out.contains("staging is now version 1\n"), "{out}");
    assert!(out.contains("no version is in production"), "{out}");
    let out = ok(p, &[&save[..], &["--label", "production"]].concat());
    assert!(out.ends_with("production is now version 1\n"), "{out}");
    let out = ok(p, &save);
    assert_eq!(out, "greet version 1 unchanged\nproduction is version 1\n");

    let before = tree(p);
    std::fs::write(&text, " \n").unwrap();
    let r = lab(p, &["prompt", "save", "my-bot", "x", "--file", "p.txt"], "");
    assert_eq!(r.code, 1);
    assert!(r.err.contains("p.txt: is empty"), "{}", r.err);
    assert_eq!(tree(p), before);
}

/// The warning must follow gadk's rule, so `lab run`, where gadk fills in the text, is the judge.
#[test]
fn prompt_save_warns_of_placeholders_that_gadk_would_fill_in() {
    let dir = new_team();
    let p = dir.path();
    for (text, names) in [
        ("Hello {name}.", &["{name}"][..]),
        (
            "{ user:id } and {{app:x}}, {temp:t}",
            &["{user:id}", "{app:x}", "{temp:t}"],
        ),
        ("{a} {a} {b}", &["{a}", "{b}"]),
        ("{größe2}", &["{größe2}"]),
        ("{artifact.notes.txt}", &["{artifact.notes.txt}"]),
        ("{artifact.notes.txt?}", &["{artifact.notes.txt}"]),
        ("{\nname\n}", &["{name}"]),
        ("${a}{b}", &["{b}"]),
        ("Hello {name?}.", &[]),
        ("${name} \\{name}", &[]),
        (
            "{\"a\": 1} {a b} {1a} {other:x} {a:b:c} {} { } {a-b} {a.b}",
            &[],
        ),
        ("{ name ?}", &[]),
        ("{?}", &[]),
        ("No braces } here {", &[]),
    ] {
        std::fs::write(p.join("p.txt"), text).unwrap();
        let args = [
            "prompt",
            "save",
            "my-bot",
            "main",
            "--file",
            "p.txt",
            "--label",
            "production",
        ];
        let r = lab(p, &args, "");
        assert_eq!(r.code, 0, "{text}: {}", r.err);
        let ran = lab(p, &["run", "my-bot", "hi"], "");
        assert_eq!(
            ran.code != 0,
            r.err.contains("warning: "),
            "{text}: {}{}",
            r.err,
            ran.err
        );
        assert_eq!(!names.is_empty(), ran.code != 0, "{text}: {}", ran.err);
        if !names.is_empty() {
            assert!(r.err.contains(&names.join(", ")), "{text}: {}", r.err);
        }
    }
}

#[test]
fn a_wrong_name_lists_the_names_that_exist() {
    let dir = new_team();
    let p = dir.path();
    ok(p, &["new", "other"]);
    let r = lab(p, &["run", "my-bto", "hi"], "");
    assert_eq!(r.code, 1);
    assert!(r.err.contains("no agent \"my-bto\""), "{}", r.err);
    assert!(r.err.contains("my-bot, other"), "{}", r.err);
    let second = p.join("agents/my-bot/experiments/second.yaml");
    std::fs::copy(p.join("agents/my-bot/experiments/first.yaml"), second).unwrap();
    for name in ["frist", "first.yaml", "../evals/smoke"] {
        let r = lab(p, &["experiment", "my-bot", name], "");
        assert_eq!(r.code, 1);
        assert!(r.err.contains("first, second"), "{name}: {}", r.err);
    }
}

#[test]
fn help_explains_every_argument() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["new"][..],
        &["validate"],
        &["run"],
        &["serve"],
        &["experiment"],
        &["submit"],
        &["logs"],
        &["stop"],
        &["prompt", "save"],
        &["env", "new"],
        &["env", "update"],
        &["deploy"],
        &["prompt", "use"],
    ] {
        let out = ok(dir.path(), &[args, &["--help"]].concat());
        let arguments = out.split("Arguments:\n").nth(1).unwrap();
        for line in arguments.split("\n\n").next().unwrap().lines() {
            assert!(line.split_whitespace().count() > 3, "{args:?}: {out}");
        }
    }
    let new = ok(dir.path(), &["new", "--help"]);
    assert!(new.contains("lowercase") && new.contains("40"), "{new}");
    let save = ok(dir.path(), &["prompt", "save", "--help"]);
    assert!(save.contains("no '/'"), "{save}");
}

/// Starts the example experiment with slow replies and sends signals, each after its delay.
#[cfg(unix)]
fn interrupted(replies: &str, signals: &[(&str, u64)]) -> (tempfile::TempDir, Ran, u64) {
    let dir = new_team();
    set_replies(dir.path(), replies);
    let started = std::time::Instant::now();
    let mut child = command(dir.path(), &["experiment", "my-bot", "first"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The first line comes when the handlers are in place and before the first call.
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut text = String::new();
    out.read_line(&mut text).unwrap();
    for (signal, after_ms) in signals {
        std::thread::sleep(std::time::Duration::from_millis(*after_ms));
        let sent = Command::new("kill")
            .args([*signal, &child.id().to_string()])
            .status();
        assert!(sent.unwrap().success());
    }
    out.read_to_string(&mut text).unwrap();
    let rest = child.wait_with_output().unwrap();
    let ran = Ran {
        code: rest.status.code().unwrap_or(-1),
        out: text,
        err: String::from_utf8(rest.stderr).unwrap(),
    };
    (dir, ran, started.elapsed().as_secs())
}

#[cfg(unix)]
#[test]
fn a_signal_lets_calls_in_progress_finish() {
    for signal in ["-INT", "-TERM"] {
        // Both calls are the last of their runs, so nothing is lost.
        let (dir, r, _) = interrupted("{text: hi}, {text: ho, delay_ms: 3000}", &[(signal, 1000)]);
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
        let records = tree(&dir.path().join(".lab/reports/runs"));
        let record = std::fs::read_to_string(&records[0]).unwrap();
        assert!(record.contains("\"interrupted\": false"), "{record}");
    }
}

#[cfg(unix)]
#[test]
fn a_second_signal_ends_at_once() {
    let (dir, r, seconds) = interrupted("{hang: true}", &[("-INT", 500), ("-INT", 500)]);
    assert_eq!(r.code, 130, "{}{}", r.out, r.err);
    assert!(seconds < 8, "{seconds}");
    assert!(
        r.err.contains("a second signal ends it at once"),
        "{}",
        r.err
    );
    assert!(tree(&dir.path().join(".lab/reports/runs")).is_empty());
}

#[test]
fn every_command_refuses_limits_in_a_file_with_another_name() {
    let dir = new_team();
    let bot = dir.path().join("agents/my-bot");
    std::fs::write(bot.join("Deploy.yaml"), "limits: {}\n").unwrap();
    std::fs::write(dir.path().join("text"), "Hello.").unwrap();
    for args in [
        &["validate"][..],
        &["run", "my-bot", "hi"],
        &["serve", "my-bot"],
        &["experiment", "my-bot", "first"],
        &["prompt", "save", "my-bot", "greet", "--file", "text"],
    ] {
        let r = lab(dir.path(), args, "");
        assert_eq!(r.code, 1, "{args:?}: {}{}", r.out, r.err);
        assert!(
            r.err.contains("Deploy.yaml: must be named deploy.yaml"),
            "{args:?}: {}",
            r.err
        );
    }
    assert!(!bot.join("prompts/greet.yaml").exists());
}
