//! Environments and deploys, as a team uses them. The Kubernetes files are also rendered with
//! `kubectl kustomize`, which contacts nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use sha2::{Digest as _, Sha256};

const IMAGE: &str =
    "r.example/runner@sha256:1111111111111111111111111111111111111111111111111111111111111111";
#[cfg(unix)]
const OTHER_IMAGE: &str =
    "r.example/runner@sha256:2222222222222222222222222222222222222222222222222222222222222222";
const CANARY: [&str; 4] = [
    "--prometheus",
    "http://prometheus.monitoring:9090",
    "--otlp-endpoint",
    "http://collector.monitoring:4318",
];

/// Runs `lab` and returns its exit code, stdout and stderr.
fn lab(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lab"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        out.status.code().unwrap(),
        text(out.stdout),
        text(out.stderr),
    )
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let (code, out, err) = lab(dir, args);
    assert_eq!(code, 0, "{args:?}: {out}{err}");
    out + &err
}

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(dir: &Path, path: &str) -> String {
    std::fs::read_to_string(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Replaces text that must be there.
fn edit(dir: &Path, path: &str, from: &str, to: &str) {
    let text = read(dir, path);
    assert!(text.contains(from), "{path} lacks {from:?}:\n{text}");
    std::fs::write(dir.join(path), text.replacen(from, to, 1)).unwrap();
}

/// Every file under `dir` with its content.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                out.insert(name.to_owned(), read(root, name));
            }
        }
    }
    let mut out = BTreeMap::new();
    if dir.is_dir() {
        walk(dir, dir, &mut out);
    }
    out
}

/// The files, and where each link leads, without following it.
#[cfg(unix)]
fn tree_with_links(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    use std::os::unix::ffi::OsStringExt as _;
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_symlink() {
                let to = std::fs::read_link(&path).unwrap();
                out.insert(path, to.into_os_string().into_vec());
            } else if path.is_dir() {
                open.push(path);
            } else {
                let content = std::fs::read(&path).unwrap();
                out.insert(path, content);
            }
        }
    }
    out
}

/// One prompt file with a version for each text, 1 in production.
fn prompt(name: &str, texts: &[&str]) -> String {
    let mut out = format!("name: {name}\nlabels:\n  production: 1\nversions:\n");
    for (i, text) in texts.iter().enumerate() {
        out += &format!(
            "- name: {name}\n  version: {}\n  template: {text}\n  config: null\n  meta: {{created_at: '2026-12-21T09:30:00Z', author: '', message: '', hash: h{i}}}\n",
            i + 1
        );
    }
    out
}

const MODELS: &str = "models:\n  main: {provider: openai, model: m, api_key_env: MAIN_KEY, fallback: spare}\n  spare: {provider: openai, model: s, api_key_env: SPARE_KEY}\n  other: {provider: openai, model: o, api_key_env: OTHER_KEY}\n  scripted: {provider: fake, model: f}\n";

fn team() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    write(p, "models.yaml", MODELS);
    write(
        p,
        "tools.yaml",
        "# The team's tools.\ntools:\n  orders:\n    type: openapi\n    spec: documents/orders.yaml # ours\n    endpoints: {live: 'https://orders.example'}\n    auth: {bearer_env: ORDERS_TOKEN}\n",
    );
    write(
        p,
        "documents/orders.yaml",
        &std::fs::read_to_string(repository().join("examples/team/specs/orders.yaml")).unwrap(),
    );
    write(
        p,
        "platform.yaml",
        "auth: {type: google_oidc, audience: a, allowed_service_accounts: [s@example.com]}\nsessions: {url_env: SESSION_DATABASE_URL}\n",
    );
    write(
        p,
        "agents/my-bot/agent.yaml",
        "name: my_bot\nmodel: main\ninstruction_prompt: main\ntools:\n  - {name: RemoteTool, args: {endpoint: orders}}\nsub_agents: [{config_path: parts/refunds.yaml}]\n",
    );
    write(
        p,
        "agents/my-bot/parts/refunds.yaml",
        "name: refunds\ndescription: Refunds.\nmodel: main\ninstruction_prompt: billing/refund\n",
    );
    write(
        p,
        "agents/my-bot/deploy.yaml",
        "limits: {max_model_calls: 5}\n",
    );
    write(p, "agents/my-bot/.notes", "hidden");
    write(
        p,
        "agents/my-bot/evals/smoke.yaml",
        "name: s\ncases: [{id: a, turns: [Hi], expect: [{regex: a}]}]\n",
    );
    write(
        p,
        "agents/my-bot/prompts/main.yaml",
        &prompt("main", &["One."]),
    );
    write(
        p,
        "agents/my-bot/prompts/billing/refund.yaml",
        &prompt("billing/refund", &["Refund."]),
    );
    dir
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `lab env new` with what every environment needs.
fn new_env(dir: &Path, name: &str, tool: &str, more: &[&str]) {
    let repository = "https://git.example/team.git";
    let args = [
        "env",
        "new",
        name,
        "--gitops",
        tool,
        "--repository",
        repository,
        "--image",
        IMAGE,
    ];
    ok(dir, &[&args, more].concat());
}

/// A team with `my-bot` in the environment `staging`, with Flux and a canary.
fn deployed() -> tempfile::TempDir {
    let dir = team();
    new_env(dir.path(), "staging", "flux", &CANARY);
    ok(dir.path(), &["deploy", "my-bot", "staging"]);
    dir
}

/// The same with two versions of the prompt `main`, 1 in production.
fn with_two_versions() -> tempfile::TempDir {
    let dir = deployed();
    let p = dir.path();
    let two = prompt("main", &["One.", "Two."]);
    write(p, "agents/my-bot/prompts/main.yaml", &two);
    ok(p, &["deploy", "my-bot", "staging"]);
    dir
}

const FILES: &str = "deploy/staging/agents/my-bot/files";

/// The objects of a Kustomize folder by kind and name; `None` without kubectl on a laptop.
fn render(dir: &Path) -> Option<BTreeMap<String, Value>> {
    let out = Command::new("kubectl").arg("kustomize").arg(dir).output();
    let out = match out {
        Ok(out) => out,
        Err(e) if std::env::var_os("CI").is_none() => {
            eprintln!("not rendered, without kubectl: {e}");
            return None;
        }
        Err(e) => panic!("kubectl: {e}"),
    };
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}: {err}", dir.display());
    let text = String::from_utf8(out.stdout).unwrap();
    // To Kustomize, Argo CD and Flux, which read YAML 1.1, U+2028 ends a line, and the indent of the
    // next line is not text. To the parser here it is.
    let lines = text
        .split('\u{2028}')
        .map(|line| line.trim_start_matches(' '));
    let text = lines.collect::<Vec<_>>().join("\u{2028}");
    let docs = text.split("\n---\n").filter(|d| !d.trim().is_empty());
    let objects = docs.map(|doc| {
        let object: Value = serde_saphyr::from_str(doc).unwrap();
        let (kind, name) = (&object["kind"], &object["metadata"]["name"]);
        let name = format!("{}/{}", kind.as_str().unwrap(), name.as_str().unwrap());
        (name, object)
    });
    Some(objects.collect())
}

fn rollout(dir: &Path) -> Option<Value> {
    render(&dir.join("deploy/staging/agents/my-bot"))?.remove("Rollout/my-bot-agent")
}

/// The files are compared with those in `tests/expected/`. To write them again after a change, set
/// `UPDATE_EXPECTED=1`, and read the difference.
#[test]
fn the_written_files_are_the_stored_ones() {
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expected");
    for (name, tool, more) in [
        ("argo-cd", "argo-cd", &CANARY[..]),
        (
            "flux",
            "flux",
            &[&CANARY[..], &["--path", "./examples/team/"]].concat(),
        ),
        ("flux-no-canary", "flux", &["--no-canary"]),
        (
            "argo-cd-no-canary",
            "argo-cd",
            &["--no-canary", "--path", "a/b", "--branch", "live"],
        ),
    ] {
        let dir = team();
        let p = dir.path();
        new_env(p, "staging", tool, more);
        ok(p, &["deploy", "my-bot", "staging"]);
        let got = tree(&p.join("deploy"));
        let want = expected.join(name);
        if std::env::var_os("UPDATE_EXPECTED").is_some() {
            let _ = std::fs::remove_dir_all(&want);
            got.iter().for_each(|(path, text)| write(&want, path, text));
        }
        let stored = tree(&want);
        for path in got.keys().chain(stored.keys()) {
            // It has the version of `lab`.
            if !path.ends_with("lab.json") {
                assert_eq!(got.get(path), stored.get(path), "{name}: {path}");
            }
        }
        assert_eq!(ok(p, &["validate"]), "my-bot: ok\ndeploy/staging: ok\n");
        for folder in ["setup", "agents/my-bot", "gitops"] {
            let folder = p.join("deploy/staging").join(folder);
            if folder.exists() {
                render(&folder);
            }
        }
    }
}

#[test]
fn documents_with_one_name_stay_apart() {
    let dir = team();
    let p = dir.path();
    let orders = read(p, "documents/orders.yaml");
    write(p, "specs/orders.yaml", &format!("{orders}# other\n"));
    // The copy of the first gets the path that the second has here.
    write(
        p,
        "tools.yaml",
        "tools:\n  a: {type: openapi, spec: documents/orders.yaml, endpoints: {live: 'https://a.example'}}\n  b: {type: openapi, spec: specs/orders.yaml, endpoints: {live: 'https://b.example'}}\n",
    );
    new_env(p, "staging", "flux", &["--no-canary"]);
    let tools: Value = serde_saphyr::from_str(&read(p, "deploy/staging/tools.yaml")).unwrap();
    for (tool, is_other) in [("a", false), ("b", true)] {
        let spec = tools["tools"][tool]["spec"].as_str().unwrap();
        let copy = read(p, &format!("deploy/staging/{spec}"));
        assert_eq!(copy.contains("# other"), is_other, "{tool}: {spec}");
    }
}

/// Every name that `lab new` allows works, those of `lab`'s own files too.
#[test]
fn an_agent_can_have_the_name_of_a_file() {
    let dir = deployed();
    let p = dir.path();
    for name in ["kustomization", "setup", "files"] {
        std::fs::create_dir(p.join("agents").join(name)).unwrap();
        for (path, text) in tree(&p.join("agents/my-bot")) {
            let text = text.replace("name: my_bot", &format!("name: {name}"));
            let text = text.replace("name: refunds", &format!("name: {name}_refunds"));
            write(p, &format!("agents/{name}/{path}"), &text);
        }
        ok(p, &["deploy", name, "staging"]);
    }
    let Some(entries) = render(&p.join("deploy/staging/gitops")) else {
        return;
    };
    let names: Vec<_> = entries.keys().map(String::as_str).collect();
    let want =
        ["files", "kustomization", "my-bot", "setup"].map(|n| format!("Kustomization/agent-{n}"));
    assert_eq!(names, want);
}

#[test]
fn an_agent_has_the_objects_and_settings_of_the_contract() {
    let dir = deployed();
    let Some(objects) = render(&dir.path().join("deploy/staging/agents/my-bot")) else {
        return;
    };
    let names: Vec<_> = objects.keys().map(String::as_str).collect();
    let files = names
        .iter()
        .find(|n| n.starts_with("ConfigMap/my-bot-files-"));
    let files = *files.unwrap();
    assert_eq!(
        names,
        [
            "AnalysisTemplate/my-bot-canary",
            files,
            "ConfigMap/my-bot-prompts",
            "NetworkPolicy/my-bot-agent",
            "PodDisruptionBudget/my-bot-agent",
            "Rollout/my-bot-agent",
            "Service/my-bot-agent",
            "ServiceAccount/my-bot-agent",
        ]
    );
    for (name, object) in &objects {
        assert_eq!(object["metadata"]["namespace"], "agents-staging", "{name}");
    }
    let meta = &objects[files]["metadata"];
    assert_eq!(meta["labels"]["lab/files"], "hashed");
    for (key, value) in [
        ("argocd.argoproj.io/sync-options", "Prune=false"),
        ("argocd.argoproj.io/compare-options", "IgnoreExtraneous"),
        ("kustomize.toolkit.fluxcd.io/prune", "disabled"),
    ] {
        assert_eq!(meta["annotations"][key], value);
    }
    let prompts = &objects["ConfigMap/my-bot-prompts"];
    assert!(prompts["metadata"]["annotations"].is_null());
    assert!(prompts["data"]["billing.SLASH.refund.yaml"].is_string());

    let spec = &objects["Rollout/my-bot-agent"]["spec"];
    let pod = &spec["template"]["spec"];
    let instance = |v: &Value| v["app.kubernetes.io/instance"] == "my-bot";
    assert!(instance(&spec["selector"]["matchLabels"]));
    assert!(instance(&spec["template"]["metadata"]["labels"]));
    assert!(instance(
        &objects["Service/my-bot-agent"]["spec"]["selector"]
    ));
    for (object, path) in [
        ("PodDisruptionBudget/my-bot-agent", "selector"),
        ("NetworkPolicy/my-bot-agent", "podSelector"),
    ] {
        assert!(
            instance(&objects[object]["spec"][path]["matchLabels"]),
            "{object}"
        );
    }
    assert_eq!(spec["replicas"], 3);
    assert_eq!(pod["serviceAccountName"], "my-bot-agent");
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(pod["terminationGracePeriodSeconds"], 315);
    let sources = pod["volumes"][0]["projected"]["sources"]
        .as_array()
        .unwrap();
    let maps: Vec<_> = sources.iter().map(|s| &s["configMap"]["name"]).collect();
    assert_eq!(
        maps,
        [files.strip_prefix("ConfigMap/").unwrap(), "my-bot-prompts"]
    );

    // Each key as a reference, and no other.
    let env = pod["containers"][0]["env"].as_array().unwrap();
    let secrets = env.iter().filter_map(|e| {
        let from = &e["valueFrom"]["secretKeyRef"];
        assert!(from.is_null() || (from["name"] == "my-bot-keys" && from["key"] == e["name"]));
        from["key"].as_str()
    });
    let want = [
        "MAIN_KEY",
        "ORDERS_TOKEN",
        "SESSION_DATABASE_URL",
        "SPARE_KEY",
    ];
    assert_eq!(secrets.collect::<Vec<_>>(), want);
    assert!(
        env.iter()
            .any(|e| e["name"] == "OTEL_EXPORTER_OTLP_ENDPOINT")
    );

    let steps = spec["strategy"]["canary"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 6);
    for step in [2, 5] {
        let analysis = &steps[step]["analysis"];
        assert_eq!(analysis["templates"][0]["templateName"], "my-bot-canary");
        let args = analysis["args"].as_array().unwrap();
        let names: Vec<_> = args.iter().map(|a| a["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["namespace", "new", "old", "agent"]);
        assert_eq!(args[3]["value"], "my-bot");
    }
}

#[test]
fn the_team_can_change_replicas_resources_and_thresholds() {
    let dir = deployed();
    let p = dir.path();
    let path = "deploy/staging/agents/my-bot/kustomization.yaml";
    let text = read(p, path);
    let (head, patches) = text.split_once("# patches:").unwrap();
    let patches = format!("# patches:{patches}").replace("\n# ", "\n");
    let patches = patches.trim_start_matches("# ");
    let changed = patches
        .replace("replicas, value: 3", "replicas, value: 5")
        .replace("cpu: 250m", "cpu: 2")
        .replace("args/0/value, value: \"20\"", "args/0/value, value: \"7\"");
    write(p, path, &format!("{head}{changed}"));
    let Some(objects) = render(&p.join("deploy/staging/agents/my-bot")) else {
        return;
    };
    let spec = &objects["Rollout/my-bot-agent"]["spec"];
    assert_eq!(spec["replicas"], 5);
    let container = &spec["template"]["spec"]["containers"][0];
    assert_eq!(container["resources"]["requests"]["cpu"], 2);
    assert_eq!(container["securityContext"]["readOnlyRootFilesystem"], true);
    let args = &objects["AnalysisTemplate/my-bot-canary"]["spec"]["args"];
    assert_eq!(
        (&args[0]["name"], &args[0]["value"]),
        (&"min-runs".into(), &"7".into())
    );
    assert_eq!(args.as_array().unwrap().len(), 8);
    // It stays as it is in every later deploy.
    ok(p, &["deploy", "my-bot", "staging"]);
    assert!(read(p, path).contains("replicas, value: 5"));
}

#[test]
fn everything_but_a_prompt_version_starts_new_pods() {
    let dir = deployed();
    let p = dir.path();
    let template = || rollout(p).map(|r| r["spec"]["template"].clone());
    let Some(mut before) = template() else { return };
    let deploy = ["deploy", "my-bot", "staging"];
    let update = ["env", "update", "staging"];
    let other = IMAGE.replace('1', "2");
    for (path, from, to, command, is_new) in [
        (
            "agents/my-bot/agent.yaml",
            "model: main",
            "model: spare",
            &deploy[..],
            true,
        ),
        (
            "agents/my-bot/deploy.yaml",
            "calls: 5",
            "calls: 6",
            &deploy,
            true,
        ),
        ("models.yaml", "model: m,", "model: m2,", &deploy, true),
        (
            "deploy/staging/platform.yaml",
            "auth:",
            "drain_delay_seconds: 9\nauth:",
            &deploy,
            true,
        ),
        (
            "deploy/staging/environment.yaml",
            "collector.",
            "other.",
            &update,
            true,
        ),
        (
            "deploy/staging/environment.yaml",
            IMAGE,
            &other,
            &update,
            true,
        ),
        (
            "agents/my-bot/prompts/main.yaml",
            "template: One.",
            "template: One.",
            &deploy,
            false,
        ),
    ] {
        edit(p, path, from, to);
        ok(p, command);
        let after = template().unwrap();
        assert_eq!(after != before, is_new, "{path}");
        before = after;
    }
    write(
        p,
        "agents/my-bot/prompts/main.yaml",
        &prompt("main", &["One.", "Two."]),
    );
    ok(p, &deploy);
    assert!(read(p, &format!("{FILES}/agent/prompts/main.yaml")).contains("Two."));
    assert_eq!(template().unwrap(), before);
    ok(
        p,
        &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
    );
    assert_eq!(template().unwrap(), before);
    ok(p, &["validate"]);
}

#[test]
fn a_deploy_copies_what_the_pod_needs() {
    let dir = deployed();
    let p = dir.path();
    let files = tree(&p.join(FILES));
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "agent/agent.yaml",
            "agent/deploy.yaml",
            "agent/parts/refunds.yaml",
            "agent/prompts/billing/refund.yaml",
            "agent/prompts/main.yaml",
            "kustomization.yaml",
            "lab.json",
            "models.yaml",
            "patch.yaml",
            "platform.yaml",
            "specs/orders.yaml",
            "tools.yaml",
        ]
    );
    let tools = read(p, "deploy/staging/tools.yaml");
    assert!(
        tools.contains("spec: \"specs/orders.yaml\" # ours"),
        "{tools}"
    );
    assert!(tools.starts_with("# The team's tools."), "{tools}");
    assert!(
        read(p, "deploy/staging/gitops/kustomization.yaml").contains("[\"agent-my-bot.yaml\"]")
    );
}

#[test]
fn production_gets_what_staging_has() {
    let dir = deployed();
    let p = dir.path();
    new_env(p, "production", "flux", &CANARY);
    edit(
        p,
        "deploy/production/platform.yaml",
        "audience: a",
        "audience: production",
    );
    // The source goes on; staging is what was tested.
    edit(p, "agents/my-bot/agent.yaml", "model: main", "model: other");
    edit(p, "models.yaml", "model: m,", "model: m2,");
    write(
        p,
        "agents/my-bot/prompts/main.yaml",
        &prompt("main", &["One.", "Two."]),
    );
    ok(p, &["deploy", "my-bot", "production", "--from", "staging"]);
    let staging = tree(&p.join(FILES));
    let production = tree(&p.join("deploy/production/agents/my-bot/files"));
    for (path, text) in &staging {
        let same = !["platform.yaml", "kustomization.yaml", "lab.json"].contains(&path.as_str());
        assert_eq!(production[path] == *text, same, "{path}");
    }
    assert_eq!(staging.len(), production.len());
    assert!(production["platform.yaml"].contains("production"));
    assert!(production["lab.json"].contains("\"source\": \"staging\""));

    // From itself, it gets only the environment's own files.
    edit(
        p,
        "deploy/staging/platform.yaml",
        "audience: a",
        "audience: b",
    );
    ok(p, &["deploy", "my-bot", "staging", "--from", "staging"]);
    let after = tree(&p.join(FILES));
    assert!(after["platform.yaml"].contains("audience: b"));
    assert_eq!(after["agent/agent.yaml"], staging["agent/agent.yaml"]);
    assert_eq!(after["models.yaml"], staging["models.yaml"]);
}

#[test]
fn prompts_keep_the_labels_of_the_environment() {
    let dir = deployed();
    let p = dir.path();
    let source = "agents/my-bot/prompts/main.yaml";
    let there = format!("{FILES}/agent/prompts/main.yaml");
    let deploy = ["deploy", "my-bot", "staging"];
    let mut text = prompt("main", &["One.", "Two."]);
    text = text.replace("production: 1", "production: 2\n  beta: 2");
    text += "rollouts: {production: {version: 1, percent: 10}}\n";
    // Only the notes on version 1 change.
    text = text.replacen("message: ''", "message: 'why'", 1);
    write(p, source, &text);
    let said = ok(p, &deploy);
    assert!(
        said.contains("prompt main: production is version 1, the newest is 2"),
        "{said}"
    );
    let got = read(p, &there);
    assert!(
        got.contains("production: 1") && got.contains("beta: 2"),
        "{got}"
    );
    assert!(got.contains("Two.") && !got.contains("rollouts"), "{got}");
    assert!(!got.contains("why"), "{got}");

    // A version never changes.
    let before = tree(p);
    write(p, source, &text.replace("template: One.", "template: Uno."));
    let (code, _, err) = lab(p, &deploy);
    assert!(code == 1 && err.contains("version 1 differs"), "{err}");
    assert!(err.contains("agents/my-bot/prompts/main.yaml"), "{err}");
    write(p, source, &text);
    assert_eq!(tree(p), before);

    // A prompt that is gone stays, because old pods may still read it.
    std::fs::remove_file(p.join("agents/my-bot/prompts/billing/refund.yaml")).unwrap();
    let parts = "agents/my-bot/parts/refunds.yaml";
    edit(
        p,
        parts,
        "instruction_prompt: billing/refund",
        "instruction: Refund.",
    );
    let said = ok(p, &deploy);
    assert!(said.contains("prompt billing/refund stays"), "{said}");
    read(p, &format!("{FILES}/agent/prompts/billing/refund.yaml"));

    new_env(p, "production", "flux", &CANARY);
    let rollout = "\nrollouts: {production: {version: 1, percent: 10}}\n";
    write_with_sum(p, "agent/prompts/main.yaml", |old| {
        format!("{old}{rollout}")
    });
    let (code, _, err) = lab(p, &deploy);
    assert!(code == 1 && err.contains("rollouts:"), "{err}");
    let promote = ["deploy", "my-bot", "production", "--from", "staging"];
    let (code, _, err) = lab(p, &promote);
    assert!(code == 1 && err.contains("rollouts:"), "{err}");
    assert!(!p.join("deploy/production/agents").exists());
}

const PROMOTE: [&str; 5] = ["deploy", "my-bot", "production", "--from", "staging"];
const PRODUCTION: &str = "deploy/production/agents/my-bot/files";

/// Staging has version 2 of `main` in production. The environment production has version 1 there,
/// and a prompt that only it has.
fn promoted() -> tempfile::TempDir {
    let dir = with_two_versions();
    let p = dir.path();
    new_env(p, "production", "flux", &CANARY);
    let spare = "agents/my-bot/prompts/spare.yaml";
    write(p, spare, &prompt("spare", &["Spare."]));
    ok(p, &["deploy", "my-bot", "production"]);
    std::fs::remove_file(p.join(spare)).unwrap();
    ok(
        p,
        &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
    );
    ok(p, &["validate"]);
    dir
}

/// Refused with exit code 1, `wants` in the message and nothing changed.
fn refused(dir: &Path, args: &[&str], wants: &[&str]) -> String {
    let before = tree(dir);
    let (code, _, err) = lab(dir, args);
    assert_eq!(code, 1, "{args:?}: {err}");
    for want in wants {
        assert!(err.contains(want), "{args:?} lacks {want:?}: {err}");
    }
    assert!(tree(dir) == before, "{args:?} changed files");
    err
}

/// What was lost is not taken for a first deploy, which would move the labels.
#[test]
fn a_deploy_does_not_take_lost_files_for_a_first_deploy() {
    let itself = ["deploy", "my-bot", "production", "--from", "production"];
    let own = "deploy/production/agents/my-bot";
    for lost in [
        "",
        "/agent/prompts",
        "/agent/prompts/main.yaml",
        "/agent/prompts/spare.yaml",
        "/lab.json",
    ] {
        let dir = promoted();
        let p = dir.path();
        let before = tree(p);
        let path = p.join(format!("{PRODUCTION}{lost}"));
        if path.is_dir() {
            std::fs::remove_dir_all(&path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        for command in [&PROMOTE[..], &itself, &["deploy", "my-bot", "production"]] {
            let name = format!("{PRODUCTION}{lost}");
            let wants = [
                &name,
                "is missing; get it back from Git",
                "To start over, remove the whole folder",
                "is lost",
            ];
            refused(p, command, &wants);
        }
        let err = refused(p, &["validate"], &["is missing; get it back from Git"]);
        assert!(!err.contains("deploy the agent again"), "{err}");

        // The advice: back from Git.
        for (path, text) in &before {
            write(p, path, text);
        }
        ok(p, &PROMOTE);
        assert!(
            read(p, &format!("{PRODUCTION}/agent/prompts/main.yaml")).contains("production: 1")
        );
        read(p, &format!("{PRODUCTION}/agent/prompts/spare.yaml"));

        // The other advice: a new start.
        std::fs::remove_dir_all(p.join(own)).unwrap();
        ok(p, &PROMOTE);
        assert!(
            read(p, &format!("{PRODUCTION}/agent/prompts/main.yaml")).contains("production: 2")
        );
        ok(p, &["validate"]);
    }

    let dir = promoted();
    let p = dir.path();
    std::fs::remove_file(p.join(own).join("kustomization.yaml")).unwrap();
    let wants = ["get it back from Git", "To start over", "is lost"];
    refused(p, &PROMOTE, &wants);
    std::fs::remove_dir_all(p.join(FILES)).unwrap();
    let used = ["prompt", "use", "my-bot", "main", "1", "--in", "staging"];
    refused(p, &used, &[FILES, "is missing; get it back from Git"]);
}

#[test]
fn a_deploy_takes_only_what_lab_wrote_from_an_environment() {
    let from_staging = ["deploy", "my-bot", "staging", "--from", "staging"];
    for (place, from, to, want) in [
        ("agent/agent.yaml", "model: main", "model: other", "by hand"),
        ("agent/prompts/main.yaml", "Two.", "Zwei.", "by hand"),
        (
            "agent/prompts/main.yaml",
            "production: 2",
            "production: 1",
            "lab prompt use",
        ),
        ("patch.yaml", "op: add", "op:  add", "by hand"),
        ("lab.json", "{", "<<<<<<< HEAD\n{", "agents/ or another"),
    ] {
        let dir = promoted();
        let p = dir.path();
        let path = format!("{FILES}/{place}");
        let old = read(p, &path);
        edit(p, &path, from, to);
        for command in [PROMOTE, from_staging] {
            refused(p, &command, &[&path, want, "back from Git"]);
        }
        write(p, &path, &old);
        ok(p, &PROMOTE);
        ok(p, &from_staging);
        ok(p, &["validate"]);
    }
    let dir = promoted();
    let p = dir.path();
    let path = format!("{FILES}/agent/extra.txt");
    write(p, &path, "a");
    refused(p, &PROMOTE, &[&path, "remove it"]);
    std::fs::remove_file(p.join(&path)).unwrap();
    ok(p, &PROMOTE);
}

#[test]
fn a_deploy_keeps_no_prompt_that_was_changed_by_hand() {
    let main = format!("{PRODUCTION}/agent/prompts/main.yaml");
    for (from, to) in [("production: 1", "production: 2"), ("Two.", "Zwei.")] {
        let dir = promoted();
        let p = dir.path();
        let old = read(p, &main);
        edit(p, &main, from, to);
        let wants = [&main, "was changed by hand", "lab prompt use"];
        refused(p, &PROMOTE, &wants);
        write(p, &main, &old);
        let used = ["prompt", "use", "my-bot", "main", "2", "--in", "production"];
        ok(p, &used);
        ok(p, &PROMOTE);
        assert!(read(p, &main).contains("production: 2"));
    }
    let dir = promoted();
    let p = dir.path();
    let extra = format!("{PRODUCTION}/agent/prompts/extra.yaml");
    write(p, &extra, &prompt("extra", &["Extra."]));
    refused(p, &PROMOTE, &[&extra, "remove it"]);
    std::fs::remove_file(p.join(&extra)).unwrap();

    // Any other file is replaced.
    let agent = format!("{PRODUCTION}/agent/agent.yaml");
    edit(p, &agent, "model: main", "model: other");
    write(p, &format!("{PRODUCTION}/agent/extra.txt"), "a");
    std::fs::remove_file(p.join(PRODUCTION).join("patch.yaml")).unwrap();
    ok(p, &PROMOTE);
    ok(p, &["validate"]);
}

/// A merge can leave `lab.json` unreadable. Then a person has to look at the labels.
#[test]
fn a_deploy_without_checksums_names_every_label() {
    let dir = promoted();
    let p = dir.path();
    let main = format!("{PRODUCTION}/agent/prompts/main.yaml");
    let record = format!("{PRODUCTION}/lab.json");
    let old = read(p, &main);
    write(p, &record, "<<<<<<< HEAD\n");
    write(p, &main, "<<<<<<< HEAD\n");
    refused(p, &PROMOTE, &[&main, "get the file back from Git"]);
    std::fs::remove_file(p.join(PRODUCTION).join("agent/prompts/billing/refund.yaml")).unwrap();
    write(p, &main, &old);
    let said = ok(p, &PROMOTE);
    for want in [
        "lab.json could not be read",
        "prompt main: production stays version 1",
        "prompt spare: production stays version 1",
        "prompt billing/refund: production is version 1, from the source",
    ] {
        assert!(said.contains(want), "{want}: {said}");
    }
    assert!(read(p, &main).contains("production: 1"));
    ok(p, &["validate"]);
    assert!(!ok(p, &PROMOTE).contains("could not be read"));
}

#[test]
fn the_advice_for_a_changed_version_helps() {
    let deploy = ["deploy", "my-bot", "staging"];
    let dir = with_two_versions();
    let p = dir.path();
    let main = "agents/my-bot/prompts/main.yaml";
    let there = format!("{FILES}/agent/prompts/main.yaml");
    edit(p, main, "template: Two.", "template: Zwei.");
    let save = "lab prompt save my-bot main --file";
    let err = refused(p, &deploy, &[main, &there, "version 2", save]);
    assert!(err.find("put the old one back").unwrap() < err.find(save).unwrap());
    edit(p, main, "template: Zwei.", "template: Two.");
    write(p, "new.txt", "Zwei.");
    let args = ["prompt", "save", "my-bot", "main", "--file", "new.txt"];
    assert!(ok(p, &args).contains("version 3 saved"));
    ok(p, &deploy);
    let got = read(p, &there);
    assert!(got.contains("Two.") && got.contains("Zwei."), "{got}");

    // `lab prompt save` takes no '/' in a name, and no config.
    for (name, from, to) in [
        ("billing/refund", "template: Refund.", "template: Money."),
        ("main", "config: null", "config: {temperature: 1}"),
    ] {
        let dir = deployed();
        let p = dir.path();
        let path = format!("agents/my-bot/prompts/{name}.yaml");
        let old = read(p, &path);
        edit(p, &path, from, to);
        let wants = [&path, "version 1", "add the new text to the file"];
        let err = refused(p, &deploy, &wants);
        assert!(!err.contains("lab prompt save"), "{err}");
        let version = old[old.find("- name").unwrap()..].replace("version: 1", "version: 2");
        write(p, &path, &(old + &version.replace(from, to)));
        ok(p, &deploy);
        ok(p, &["validate"]);
    }
}

#[test]
fn the_advice_for_two_environments_with_different_texts_helps() {
    let dir = with_two_versions();
    let p = dir.path();
    new_env(p, "production", "flux", &CANARY);
    let main = "agents/my-bot/prompts/main.yaml";
    edit(p, main, "template: Two.", "template: Zwei.");
    ok(p, &["deploy", "my-bot", "production"]);
    edit(p, main, "template: Zwei.", "template: Two.");
    ok(p, &["deploy", "my-bot", "staging"]);
    let there = format!("{FILES}/agent/prompts/main.yaml");
    let wants = [
        there.as_str(),
        &format!("{PRODUCTION}/agent/prompts/main.yaml"),
        "the two environments have different ones for one number",
        "a new version in agents/",
        "lab prompt save my-bot main --file",
        "remove the whole folder",
        "deploy/staging/agents/my-bot",
        "is lost",
    ];
    refused(p, &PROMOTE, &wants);

    edit(p, main, "template: Two.", "template: Zwei.");
    write(p, "new.txt", "Two.");
    let args = ["prompt", "save", "my-bot", "main", "--file", "new.txt"];
    assert!(ok(p, &args).contains("version 3 saved"));
    std::fs::remove_dir_all(p.join("deploy/staging/agents/my-bot")).unwrap();
    ok(p, &["deploy", "my-bot", "staging"]);
    ok(p, &PROMOTE);
    let got = read(p, &format!("{PRODUCTION}/agent/prompts/main.yaml"));
    assert!(got.contains("Two.") && got.contains("Zwei."), "{got}");
    ok(p, &["validate"]);
}

#[test]
fn files_of_an_older_lab_can_be_written_again() {
    let dir = deployed();
    let p = dir.path();
    let old = "\"lab\": \"0.0.1\"";
    let new = format!("\"lab\": \"{}\"", env!("CARGO_PKG_VERSION"));
    edit(p, &format!("{FILES}/lab.json"), &new, old);
    write_with_sum(p, "patch.yaml", |text| format!("{text}# Older.\n"));
    let command = ["deploy", "my-bot", "staging", "--from", "staging"];
    refused(p, &["validate"], &[&format!("lab {}", command.join(" "))]);
    ok(p, &command);
    ok(p, &["validate"]);
    assert!(read(p, &format!("{FILES}/lab.json")).contains(&new));
}

#[test]
fn validate_tells_what_an_agent_does_not_have_yet() {
    let dir = promoted();
    let p = dir.path();
    let out = "my-bot: ok\ndeploy/production: ok\ndeploy/staging: ok\n";
    let command = ["deploy", "my-bot", "staging", "--from", "staging"];
    // The team's folder has something new, which the command does not bring.
    edit(p, "agents/my-bot/agent.yaml", "model: main", "model: other");
    for (path, from, to) in [
        ("platform.yaml", "audience: a", "audience: b"),
        ("tools.yaml", "https://orders", "https://new"),
        ("specs/orders.yaml", "openapi:", "# New.\nopenapi:"),
    ] {
        assert_eq!(lab(p, &["validate"]), (0, out.to_owned(), String::new()));
        let agent = read(p, &format!("{FILES}/agent/agent.yaml"));
        edit(p, &format!("deploy/staging/{path}"), from, to);
        let (code, said, err) = lab(p, &["validate"]);
        assert_eq!((code, said.as_str()), (0, out), "{path}: {err}");
        assert_eq!(err.lines().count(), 1, "{path}: {err}");
        for want in [path, "my-bot", &format!("lab {}", command.join(" "))] {
            assert!(err.contains(want), "{path}: {err}");
        }
        ok(p, &command);
        assert_eq!(read(p, &format!("{FILES}/agent/agent.yaml")), agent);
    }
    assert_eq!(lab(p, &["validate"]), (0, out.to_owned(), String::new()));

    // The command would not help before the problem is solved.
    edit(
        p,
        "deploy/staging/platform.yaml",
        "audience: b",
        "audience: c",
    );
    write(p, &format!("{FILES}/agent/extra.txt"), "a");
    let (code, _, err) = lab(p, &["validate"]);
    assert!(code == 1 && !err.contains("--from staging"), "{err}");
}

#[test]
fn prompt_use_moves_only_the_production_label() {
    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "flux", &CANARY);
    let two = prompt("main", &["One.", "Two."]);
    write(p, "agents/my-bot/prompts/main.yaml", &two);
    ok(p, &["deploy", "my-bot", "staging"]);
    let there = format!("{FILES}/agent/prompts/main.yaml");
    let old = read(p, &there);
    let said = ok(
        p,
        &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
    );
    assert!(
        said.contains("production is now version 2 in staging, before version 1"),
        "{said}"
    );
    assert_eq!(
        read(p, &there),
        old.replace("production: 1", "production: 2")
    );
    ok(p, &["validate"]);
    for (args, want) in [
        (["my-bot", "main", "3"], "no version 3; there are: 1, 2"),
        (["my-bot", "nope", "1"], "there are: billing/refund, main"),
        (["nope", "main", "1"], "there are: my-bot"),
    ] {
        let (code, _, err) = lab(
            p,
            &[&["prompt", "use"], &args[..], &["--in", "staging"]].concat(),
        );
        assert!(code == 1 && err.contains(want), "{args:?}: {err}");
    }
}

#[test]
fn a_refused_deploy_changes_nothing() {
    let big = format!("# {}\n", "x".repeat(1_000_001));
    let many = prompt("main", &["One.", "x".repeat(930_000).as_str()]);
    let agent = "agents/my-bot/agent.yaml";
    let env = "deploy/staging";
    let models = MODELS.replace("api_key_env: SPARE_KEY", "api_key_env: POD_NAME");
    let endpoint = MODELS.replace("SPARE_KEY", "OTEL_EXPORTER_OTLP_ENDPOINT");
    let scripted = "name: my_bot\nmodel: scripted\ninstruction: Hi.\n";
    let fallback = "models:\n  main: {provider: fake, model: m, fallback: spare}\n  spare: {provider: fake, model: s}\n";
    let platform = read(team().path(), "platform.yaml");
    let port = format!("listen: 0.0.0.0:9000\n{platform}");
    let outside = "tools:\n  orders: {type: openapi, spec: ../../documents/orders.yaml, endpoints: {live: 'https://o.example'}}\n";
    for (path, text, want) in [
        (agent.to_owned(), scripted, "\"scripted\" is fake"),
        ("models.yaml".to_owned(), fallback, "is fake"),
        ("agents/my-bot/big.txt".to_owned(), big.as_str(), "1000000"),
        ("agents/my-bot/a=b".to_owned(), "", "'='"),
        (
            "agents/my-bot/prompts/main.yaml".to_owned(),
            &many,
            "900 KiB",
        ),
        (
            format!("{env}/platform.yaml"),
            &port,
            "deploy/staging/platform.yaml: listen: must be 0.0.0.0:8080",
        ),
        (
            format!("{env}/platform.yaml"),
            "{}",
            "deploy/staging/platform.yaml: auth: is required",
        ),
        (
            format!("{env}/tools.yaml"),
            outside,
            "outside the team folder",
        ),
        ("models.yaml".to_owned(), &models, "POD_NAME is a variable"),
        ("models.yaml".to_owned(), &endpoint, "ENDPOINT is set twice"),
    ] {
        for first in [true, false] {
            let dir = team();
            let p = dir.path();
            new_env(p, "staging", "flux", &CANARY);
            if !first {
                ok(p, &["deploy", "my-bot", "staging"]);
            }
            write(p, &path, text);
            let before = tree(p);
            let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
            assert_eq!(code, 1, "{path}: {err}");
            let shown = &err[..err.len().min(900)];
            assert!(err.contains(want), "{path} lacks {want:?}: {shown}");
            assert_eq!(tree(p), before, "{path}");
            assert_eq!(p.join("deploy/staging/agents").exists(), !first, "{path}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_deploy_takes_no_file_from_elsewhere() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.txt", "s");
    std::fs::write(outside.path().join("bytes"), [0xff, 0xfe]).unwrap();
    let dir = deployed();
    let p = dir.path();
    let agent = p.join("agents/my-bot");
    let before = tree(&p.join("deploy"));
    for (link, target, want) in [
        (
            "notes.txt",
            outside.path().join("secret.txt"),
            "outside the team folder",
        ),
        ("notes.txt", agent.join(".notes"), "which is hidden"),
        (
            "parts/refunds.yaml",
            agent.join("real.yaml"),
            "has no links",
        ),
    ] {
        let old = std::fs::read_to_string(agent.join(link)).ok();
        write(&agent, "real.yaml", &read(&agent, "parts/refunds.yaml"));
        let _ = std::fs::remove_file(agent.join(link));
        symlink(&target, agent.join(link)).unwrap();
        let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
        assert!(code == 1 && err.contains(want), "{link}: {err}");
        assert_eq!(tree(&p.join("deploy")), before);
        std::fs::remove_file(agent.join(link)).unwrap();
        std::fs::remove_file(agent.join("real.yaml")).unwrap();
        if let Some(old) = old {
            write(&agent, link, &old);
        }
    }
    std::fs::copy(outside.path().join("bytes"), agent.join("bytes")).unwrap();
    let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
    assert!(code == 1 && err.contains("is not UTF-8"), "{err}");
    assert_eq!(tree(&p.join("deploy")), before);
}

/// Every command that reads or writes the environment `staging`.
#[cfg(unix)]
const COMMANDS: [&[&str]; 5] = [
    &["validate"],
    &["deploy", "my-bot", "staging"],
    &["deploy", "my-bot", "production", "--from", "staging"],
    &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
    &["env", "update", "staging", "--image", OTHER_IMAGE],
];

/// Argo CD and Flux follow no link in a repository, wherever it leads.
#[cfg(unix)]
#[test]
fn nothing_in_an_environment_is_a_link() {
    let own = "deploy/staging/agents/my-bot";
    for place in [
        "deploy",
        "deploy/staging",
        "deploy/staging/environment.yaml",
        "deploy/staging/platform.yaml",
        "deploy/staging/tools.yaml",
        "deploy/staging/specs",
        "deploy/staging/specs/orders.yaml",
        "deploy/staging/notes.txt",
        "deploy/staging/agents",
        "deploy/staging/agents/other",
        own,
        &format!("{own}/kustomization.yaml"),
        &format!("{own}/patches"),
        FILES,
        &format!("{FILES}/kustomization.yaml"),
        &format!("{FILES}/lab.json"),
        &format!("{FILES}/agent/agent.yaml"),
        &format!("{FILES}/agent/parts"),
        &format!("{FILES}/agent/prompts/main.yaml"),
    ] {
        for to in ["outside", "inside", "hidden", "nowhere"] {
            let dir = with_two_versions();
            let p = dir.path();
            new_env(p, "production", "flux", &CANARY);
            write(p, "deploy/production/base/other.yaml", "a: 1\n");
            write(p, "deploy/staging/base/other.yaml", "a: 1\n");
            let outside = tempfile::tempdir().unwrap();
            let target = match to {
                "outside" => outside.path().join("there"),
                "hidden" => p.join(".there"),
                _ => p.join("there"),
            };
            let path = p.join(place);
            if !path.exists() {
                std::fs::create_dir(&path).unwrap();
            }
            replace_by_link(&path, &target);
            if to == "nowhere" {
                std::fs::rename(&target, outside.path().join("gone")).unwrap();
            }
            let before = [tree_with_links(p), tree_with_links(outside.path())];
            for command in COMMANDS {
                let case = format!("{place}, {to}, {command:?}");
                let (code, _, err) = lab(p, command);
                let line = format!("/{place}: is a link");
                let lines: Vec<_> = err.lines().filter(|l| l.contains(&line)).collect();
                assert!(code == 1 && lines.len() == 1, "{case}: {code}: {err}");
                for want in ["Argo CD and Flux", "replace it by the real file or folder"] {
                    assert!(lines[0].contains(want), "{case}: {err}");
                }
                let now = [tree_with_links(p), tree_with_links(outside.path())];
                assert!(now == before, "{case}");
                if command == ["validate"] {
                    // Every other problem that can be seen is named too.
                    let sees = |env: &str| err.contains(&format!("{env}/base/other.yaml"));
                    assert_eq!(sees("production"), place != "deploy", "{case}: {err}");
                    let is_open = !["deploy", "deploy/staging"].contains(&place)
                        && !place.ends_with("environment.yaml");
                    assert_eq!(sees("staging"), is_open, "{case}: {err}");
                    assert!(!err.contains("is missing"), "{case}: {err}");
                }
            }
            let args = ["env", "new", "third", "--gitops", "flux", "--no-canary"];
            let more = ["--repository", "https://git.example/a", "--image", IMAGE];
            let (code, _, err) = lab(p, &[&args[..], &more].concat());
            assert_eq!(code, i32::from(place == "deploy"), "{place}, {to}: {err}");
            assert_eq!(err.contains("deploy: is a link"), code == 1, "{err}");
            if code == 1 {
                let now = [tree_with_links(p), tree_with_links(outside.path())];
                assert!(now == before, "{place}, {to}");
            }
        }
    }
}

/// `lab env update` repairs these, so they stop nobody.
#[cfg(unix)]
#[test]
fn a_link_in_a_folder_of_lab_stops_no_command() {
    for place in ["base", "base/rollout.yaml", "setup", "gitops", "gitops/x"] {
        let dir = with_two_versions();
        let p = dir.path();
        new_env(p, "production", "flux", &CANARY);
        let outside = tempfile::tempdir().unwrap();
        let path = p.join("deploy/staging").join(place);
        if !path.exists() {
            std::fs::create_dir(&path).unwrap();
        }
        replace_by_link(&path, &outside.path().join("there"));
        let before = tree_with_links(outside.path());
        // The update is the last one.
        for command in &COMMANDS[1..] {
            ok(p, command);
            assert!(tree_with_links(outside.path()) == before, "{place}");
        }
        ok(p, &["validate"]);
    }
}

#[cfg(unix)]
#[test]
fn a_new_environment_does_not_take_the_place_of_a_link() {
    let dir = deployed();
    let p = dir.path();
    replace_by_link(&p.join("deploy/staging"), &p.join("there"));
    let before = tree_with_links(p);
    let args = "env new staging --gitops flux --repository https://git.example/a --no-canary";
    let args: Vec<&str> = args.split(' ').chain(["--image", IMAGE]).collect();
    let (code, _, err) = lab(p, &args);
    assert!(
        code == 1 && err.contains("deploy/staging: is a link"),
        "{err}"
    );
    assert!(tree_with_links(p) == before);
}

/// Hidden names are not looked at, but for those that `tools.yaml` or an agent file names.
#[cfg(unix)]
#[test]
fn a_hidden_link_counts_when_it_is_read() {
    use std::os::unix::fs::symlink;
    let dir = with_two_versions();
    let p = dir.path();
    new_env(p, "production", "flux", &CANARY);
    let staging = p.join("deploy/staging");
    symlink("nowhere", staging.join(".cache")).unwrap();
    symlink("nowhere", p.join(FILES).join(".cache")).unwrap();
    symlink("specs/orders.yaml", staging.join(".orders.yaml")).unwrap();
    symlink("specs", staging.join(".specs")).unwrap();
    ok(p, &["validate"]);
    ok(p, &["deploy", "my-bot", "staging"]);
    let tools = read(p, "deploy/staging/tools.yaml");
    for (spec, link) in [
        (".orders.yaml", ".orders.yaml"),
        (".specs/orders.yaml", ".specs"),
        ("specs/../.orders.yaml", "specs/../.orders.yaml"),
    ] {
        let text = tools.replace("specs/orders.yaml", spec);
        assert_ne!(text, tools);
        write(p, "deploy/staging/tools.yaml", &text);
        let before = tree_with_links(p);
        for command in COMMANDS {
            let (code, _, err) = lab(p, command);
            let want = format!("deploy/staging/{link}: is a link");
            assert!(
                code == 1 && err.contains(&want) && !err.contains(".cache"),
                "{spec}, {command:?}: {err}"
            );
            assert!(tree_with_links(p) == before, "{spec}, {command:?}");
        }
    }
    write(p, "deploy/staging/tools.yaml", &tools);
    // Only this check sees it, when the checksum is right too.
    symlink("refunds.yaml", p.join(FILES).join("agent/parts/.r.yaml")).unwrap();
    write_with_sum(p, "agent/agent.yaml", |old| {
        old.replace("parts/refunds", "parts/.r")
    });
    let before = tree_with_links(p);
    for command in COMMANDS {
        let (code, _, err) = lab(p, command);
        let want = format!("{FILES}/agent/parts/.r.yaml: is a link");
        assert!(code == 1 && err.contains(&want), "{command:?}: {err}");
        assert!(tree_with_links(p) == before, "{command:?}");
    }
}

#[cfg(unix)]
#[test]
fn validate_names_every_link_and_what_it_can_still_check() {
    let dir = deployed();
    let p = dir.path();
    let (env, own) = ("deploy/staging", "deploy/staging/agents/my-bot");
    let links = [
        format!("{env}/environment.yaml"),
        format!("{env}/specs/orders.yaml"),
        format!("{own}/kustomization.yaml"),
        format!("{FILES}/agent/parts"),
        format!("{FILES}/lab.json"),
    ];
    for (i, link) in links.iter().enumerate() {
        // What is behind a link is not looked at, whatever is wrong with it.
        replace_by_link(&p.join(link), &p.join(format!("there-{i}")));
        if p.join(format!("there-{i}")).is_file() {
            write(p, &format!("there-{i}"), "<<<<<<< HEAD\n");
        }
    }
    write(p, &format!("{env}/platform.yaml"), "{}");
    let main = format!("{FILES}/agent/prompts/main.yaml");
    let text = read(p, &main) + "rollouts: {production: {version: 1, percent: 10}}\n";
    write(p, &main, &text);
    let (code, _, err) = lab(p, &["validate"]);
    assert_eq!(code, 1, "{err}");
    for link in &links {
        assert!(err.contains(&format!("{link}: is a link")), "{link}: {err}");
    }
    assert!(err.contains("platform.yaml: auth: is required"), "{err}");
    assert!(err.contains("main.yaml: rollouts: "), "{err}");
    assert_eq!(err.lines().count(), links.len() + 2, "{err}");
}

#[cfg(unix)]
#[test]
fn a_team_folder_can_be_reached_by_a_link() {
    let dir = with_two_versions();
    let above = tempfile::tempdir().unwrap();
    let link = above.path().join("team");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    new_env(&link, "production", "flux", &CANARY);
    for command in COMMANDS {
        // The shell tells programs the path with the link.
        let out = Command::new(env!("CARGO_BIN_EXE_lab"))
            .args(command)
            .current_dir(&link)
            .env("PWD", &link)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{command:?}: {err}");
    }
}

#[test]
fn a_folder_that_is_no_agent_stops_a_deploy() {
    let dir = deployed();
    let p = dir.path();
    std::fs::create_dir(p.join("deploy/staging/agents/Old Bot")).unwrap();
    let before = tree(p);
    let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
    assert!(code == 1 && err.contains("\"Old Bot\""), "{code}: {err}");
    assert_eq!(tree(p), before);
}

#[test]
fn text_that_kustomize_would_change_is_refused() {
    let dir = deployed();
    let p = dir.path();
    let before = tree(p);
    let refused = |name: &str, text: &str, want: &str| {
        let path = p.join("agents/my-bot").join(name);
        // Not every disk takes every name.
        if std::fs::write(&path, text).is_err() {
            return;
        }
        let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
        std::fs::remove_file(path).unwrap();
        let want = format!("{name}: {want}");
        assert!(code == 1 && err.contains(&want), "{want:?}: {code}: {err}");
        assert!(!err.contains("secret"), "{err}");
        assert_eq!(tree(p), before);
    };
    for c in [
        '\u{7f}', '\u{80}', '\u{85}', '\u{9f}', '\u{fffe}', '\u{ffff}',
    ] {
        let code = format!("U+{:04X}", u32::from(c));
        let text = format!("secret{c}\n");
        refused("odd.txt", &text, &format!("has the character {code}"));
        let name = format!("odd{c}.txt");
        refused(&name, "", &format!("has the character {code} in its name"));
    }
    refused("odd.txt", "\tsecret\n", "starts with a tab");
}

#[test]
fn accepted_text_reaches_the_pod_byte_for_byte() {
    let texts = [
        "",
        "\n",
        "no line break",
        "a line break\n",
        "two\n\n",
        "a\tb\n\tc\t\n",
        "\n\ta\n",
        " \ta\n",
        "  spaces  \n   \nand more  ",
        "a\r\nb\r\n",
        "a\rb",
        "a\u{2028}b\n",
        "\u{feff}a\n",
        "\u{feff}",
        "'a' \"b\"\n",
        "{a: [b]}\n",
        "---\n",
        "a\n---\nb\n...\n",
        "$(NAME) $$ ${NAME}\n",
        "@@name@@\n",
        "# a\n- b: |\n",
        "null",
        "\0\u{1}\u{1b}\n",
        "\u{a0}\u{fffd}\u{e000}\u{1f600}\n",
    ];
    // By their names in the pod.
    let mut want: BTreeMap<_, _> = (texts.iter().enumerate())
        .map(|(i, text)| (format!("agent/{i}.txt"), *text))
        .collect();
    let names = [
        "a b",
        " a ",
        "a\tb",
        "a\nb",
        "a\r\nb",
        "a\u{2028}b",
        "\u{feff}a",
        "'a' \"b\"",
        "{a: [b]}, #c",
        "---",
        "$(NAME)",
        "@@name@@",
        "a\\b",
    ];
    want.extend(names.map(|name| (format!("agent/{name}"), "")));

    let dir = team();
    let p = dir.path();
    for (place, text) in &want {
        write(p, &format!("agents/my-bot/{}", &place[6..]), text);
    }
    new_env(p, "staging", "flux", &CANARY);
    ok(p, &["deploy", "my-bot", "staging"]);
    let Some(objects) = render(&p.join("deploy/staging/agents/my-bot")) else {
        return;
    };
    let mut maps = objects.iter().filter(|(n, _)| n.contains("-files-"));
    let data = &maps.next().unwrap().1["data"];
    let pod = &objects["Rollout/my-bot-agent"]["spec"]["template"]["spec"];
    let items = &pod["volumes"][0]["projected"]["sources"][0]["configMap"]["items"];
    let got: BTreeMap<_, _> = (items.as_array().unwrap().iter())
        .map(|item| {
            let text = &data[item["key"].as_str().unwrap()];
            (item["path"].as_str().unwrap(), text.as_str().unwrap())
        })
        .collect();
    for (place, text) in &want {
        assert_eq!(got.get(place.as_str()), Some(text), "{place:?}");
    }
}

#[test]
fn validate_names_what_was_changed_by_hand() {
    let dir = deployed();
    let p = dir.path();
    // Not an environment.
    write(
        p,
        "deploy/experiments/kustomization.yaml",
        "resources: []\n",
    );
    ok(p, &["validate"]);
    write(p, "deploy/Bad/environment.yaml", "gitops: flux\n");
    write(p, "agents/bad/agent.yaml", "nope: 1\n");
    let (code, _, err) = lab(p, &["validate"]);
    let named = err.contains("deploy/Bad") && err.contains("environment name");
    assert!(code == 1 && named && err.contains("agents/bad"), "{err}");
    std::fs::remove_dir_all(p.join("deploy/Bad")).unwrap();
    std::fs::remove_dir_all(p.join("agents/bad")).unwrap();
    let staging = "deploy/staging";
    for (path, want) in [
        (format!("{FILES}/agent/agent.yaml"), "was changed by hand"),
        (format!("{FILES}/patch.yaml"), "was changed by hand"),
        (
            format!("{staging}/base/rollout.yaml"),
            "run `lab env update staging`",
        ),
        (
            format!("{staging}/setup/flux.yaml"),
            "run `lab env update staging`",
        ),
        (
            format!("{staging}/gitops/agent-my-bot.yaml"),
            "run `lab env update staging`",
        ),
    ] {
        let old = read(p, &path);
        write(p, &path, &format!("{old}# by hand\n"));
        let (code, _, err) = lab(p, &["validate"]);
        assert_eq!(code, 1, "{path}");
        assert!(err.contains(&path) && err.contains(want), "{path}: {err}");
        std::fs::remove_file(p.join(&path)).unwrap();
        let (code, _, err) = lab(p, &["validate"]);
        assert!(
            code == 1 && err.contains(&path) && err.contains("missing"),
            "{path}: {err}"
        );
        write(p, &path, &old);
    }
    for path in [
        format!("{staging}/gitops/other.yaml"),
        format!("{staging}/base/other.yaml"),
        format!("{FILES}/other.yaml"),
    ] {
        write(p, &path, "a: 1\n");
        let (code, _, err) = lab(p, &["validate"]);
        assert!(
            code == 1 && err.contains(&path) && err.contains("is not from"),
            "{path}: {err}"
        );
        std::fs::remove_file(p.join(&path)).unwrap();
    }
    for (path, text, want) in [
        ("environment.yaml", "gitops: helm\n", "`gitops`"),
        ("platform.yaml", "{}", "auth: is required"),
        ("tools.yaml", "tools: 1\n", "tools.yaml"),
    ] {
        let path = format!("{staging}/{path}");
        let old = read(p, &path);
        write(p, &path, text);
        // An agent with a problem hides none in an environment.
        write(p, "agents/bad/agent.yaml", "nope: 1\n");
        let (code, _, err) = lab(p, &["validate"]);
        assert!(
            code == 1 && err.contains(want) && err.contains("agents/bad"),
            "{path}: {err}"
        );
        std::fs::remove_dir_all(p.join("agents/bad")).unwrap();
        write(p, &path, &old);
    }
    ok(p, &["validate"]);
}

#[test]
fn validate_asks_for_an_update_after_a_changed_setting() {
    let dir = team();
    let p = dir.path();
    new_env(
        p,
        "staging",
        "flux",
        &[&["--no-canary"], &CANARY[..]].concat(),
    );
    ok(p, &["deploy", "my-bot", "staging"]);
    ok(p, &["validate"]);
    edit(
        p,
        "deploy/staging/environment.yaml",
        "canary: false",
        "canary: true",
    );
    let before = tree(p);
    let (code, _, err) = lab(p, &["validate"]);
    assert_eq!(code, 1, "{err}");
    for path in ["base/canary.yaml", "base/rollout.yaml"] {
        let line = err.lines().find(|l| l.contains(path)).unwrap_or_default();
        assert!(line.contains("run `lab env update staging`"), "{err}");
    }
    assert!(tree(p) == before);
    ok(p, &["env", "update", "staging"]);
    ok(p, &["deploy", "my-bot", "staging", "--from", "staging"]);
    ok(p, &["validate"]);
}

#[test]
fn validate_says_how_to_get_each_file_back() {
    let dir = deployed();
    let p = dir.path();
    let again = "deploy the agent again";
    for (place, text, want, offers_deploy) in [
        ("agent/agent.yaml", None, "was changed by hand", true),
        ("agent/prompts/main.yaml", None, "lab prompt use", false),
        (
            "agent/prompts/main.yaml",
            Some("<<<<<<< HEAD\n"),
            "lab prompt use",
            false,
        ),
        ("lab.json", Some("<<<<<<< HEAD\n"), "from Git", true),
    ] {
        let path = format!("{FILES}/{place}");
        let old = read(p, &path);
        let text = text.map_or(format!("{old}# by hand\n"), str::to_owned);
        write(p, &path, &text);
        let (code, _, err) = lab(p, &["validate"]);
        let line = err.lines().find(|l| l.contains(&path)).unwrap_or_default();
        assert!(code == 1 && line.contains(want), "{path}: {err}");
        assert!(line.contains("from Git"), "{err}");
        assert_eq!(line.contains(again), offers_deploy, "{err}");
        if place != "lab.json" {
            assert!(line.contains("was changed by hand"), "{err}");
        }
        let lines: BTreeSet<_> = err.lines().collect();
        assert_eq!(lines.len(), err.lines().count(), "{err}");
        if offers_deploy {
            ok(p, &["deploy", "my-bot", "staging"]);
        } else {
            write(p, &path, &old);
        }
        ok(p, &["validate"]);
    }
}

#[test]
fn validate_names_every_folder_that_is_no_agent() {
    let dir = deployed();
    let p = dir.path();
    for name in ["Old Bot", "Other"] {
        std::fs::create_dir(p.join("deploy/staging/agents").join(name)).unwrap();
    }
    write(p, "deploy/staging/base/other.yaml", "a: 1\n");
    let (code, _, err) = lab(p, &["validate"]);
    assert_eq!(code, 1, "{err}");
    for want in ["\"Old Bot\"", "\"Other\"", "base/other.yaml"] {
        assert!(err.contains(want), "{err}");
    }
    // No update could write entries for them.
    assert!(!err.contains("gitops"), "{err}");
}

#[test]
fn prompt_use_refuses_files_that_lab_did_not_write() {
    let used = ["prompt", "use", "my-bot", "main", "2", "--in", "staging"];
    for (place, text, want) in [
        ("agent/agent.yaml", Some("name: x\n"), "was changed by hand"),
        ("agent/prompts/main.yaml", Some(""), "was changed by hand"),
        ("agent/deploy.yaml", None, "is missing"),
        ("agent/other.txt", Some(""), "is not from `lab deploy`"),
        ("lab.json", None, "is missing"),
        ("lab.json", Some("<<<<<<< HEAD\n"), "deploy the agent again"),
    ] {
        let dir = with_two_versions();
        let p = dir.path();
        let path = format!("{FILES}/{place}");
        match text {
            Some(text) => write(p, &path, text),
            None => std::fs::remove_file(p.join(&path)).unwrap(),
        }
        let before = tree(p);
        let (code, _, err) = lab(p, &used);
        assert!(
            code == 1 && err.contains(&path) && err.contains(want),
            "{path}: {code}: {err}"
        );
        assert!(tree(p) == before, "{path}");
    }
}

#[test]
fn prompt_use_changes_the_prompt_and_its_checksum_only() {
    let dir = with_two_versions();
    let p = dir.path();
    let used = |version| {
        let args = ["prompt", "use", "my-bot", "main", version, "--in"];
        ok(p, &[&args[..], &["staging"]].concat())
    };
    let mut before = tree(p);
    assert!(used("1").contains("production is version 1"));
    assert!(tree(p) == before);

    used("2");
    let mut after = tree(p);
    for place in ["agent/prompts/main.yaml", "lab.json"] {
        let path = format!("{FILES}/{place}");
        assert_ne!(before.remove(&path), after.remove(&path), "{path}");
    }
    assert!(after == before);
}

#[test]
fn prompt_use_sets_a_label_that_was_not_there() {
    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "flux", &CANARY);
    // No agent file uses it, so it needs no version in production.
    let text = prompt("spare", &["One."]).replace("labels:\n  production: 1", "labels: {}");
    write(p, "agents/my-bot/prompts/spare.yaml", &text);
    ok(p, &["deploy", "my-bot", "staging"]);
    let path = format!("{FILES}/agent/prompts/spare.yaml");
    assert!(!read(p, &path).contains("production"));
    let args = ["prompt", "use", "my-bot", "spare", "1", "--in", "staging"];
    let said = ok(p, &args);
    assert!(
        said.contains("version 1 in staging, before no version"),
        "{said}"
    );
    assert!(read(p, &path).contains("production: 1"));
    ok(p, &["validate"]);
}

/// Each case has one problem that only one of the checks finds.
#[test]
fn validate_makes_each_of_its_checks() {
    let bad_document = "openapi: [\n";
    let rollouts =
        |old: &str| format!("{old}rollouts: {{production: {{version: 1, percent: 10}}}}\n");
    // Only the check of the copy knows this limit.
    let too_long = |old: &str| format!("{old}# {}\n", "x".repeat(930_000));
    let main = "agent/prompts/main.yaml";
    for (what, path, want) in [
        (
            "specs",
            "deploy/staging/specs/orders.yaml",
            "specs/orders.yaml: ",
        ),
        ("gitops", "deploy/staging/gitops", "Argo CD does not use it"),
        (
            "team",
            "deploy/staging/agents/my-bot/kustomization.yaml",
            "is missing; it is the team's",
        ),
        ("files", FILES, "is missing; get it back from Git"),
        ("copy", "agent/prompts", "900 KiB"),
        (
            "rollouts",
            main,
            "rollouts: an environment cannot have any yet",
        ),
    ] {
        let dir = team();
        let p = dir.path();
        new_env(p, "staging", "argo-cd", &CANARY);
        ok(p, &["deploy", "my-bot", "staging"]);
        ok(p, &["validate"]);
        match what {
            "specs" => write(p, path, bad_document),
            "gitops" => write(p, &format!("{path}/kustomization.yaml"), "resources: []\n"),
            "team" => std::fs::remove_file(p.join(path)).unwrap(),
            "files" => std::fs::remove_dir_all(p.join(path)).unwrap(),
            "copy" => write_with_sum(p, main, too_long),
            _ => write_with_sum(p, path, rollouts),
        }
        let (code, _, err) = lab(p, &["validate"]);
        let line = err.lines().find(|l| l.contains(want)).unwrap_or_default();
        assert!(code == 1 && line.contains(path), "{what}: {code}: {err}");
    }
}

/// Changes a file in `files/` and its checksum, so that only its contents can be wrong.
fn write_with_sum(dir: &Path, place: &str, change: impl Fn(&str) -> String) {
    let sum = |text: &str| -> String {
        let digest = Sha256::digest(text.as_bytes());
        digest.iter().map(|b| format!("{b:02x}")).collect()
    };
    let path = format!("{FILES}/{place}");
    let old = read(dir, &path);
    let new = change(&old);
    assert_ne!(old, new);
    write(dir, &path, &new);
    edit(dir, &format!("{FILES}/lab.json"), &sum(&old), &sum(&new));
}

/// Moves `path` to `to` and puts a link in its place.
#[cfg(unix)]
fn replace_by_link(path: &Path, to: &Path) {
    std::fs::rename(path, to).unwrap();
    std::os::unix::fs::symlink(to, path).unwrap();
}

#[cfg(unix)]
#[test]
fn validate_takes_no_link_for_a_file_of_lab() {
    let staging = "deploy/staging";
    for tool in ["flux", "argo-cd"] {
        for (place, is_there) in [
            ("base", true),
            ("base/rollout.yaml", true),
            ("base/extra", false),
            ("setup", true),
            ("setup/namespace.yaml", true),
            ("setup/extra", false),
            ("gitops", tool == "flux"),
            ("gitops/kustomization.yaml", true),
        ] {
            // The rest is the same for both.
            if tool == "argo-cd" && place != "gitops" {
                continue;
            }
            for to in ["outside", "inside", "nowhere", "back"] {
                let dir = team();
                let p = dir.path();
                new_env(p, "staging", tool, &CANARY);
                ok(p, &["deploy", "my-bot", "staging"]);
                let outside = tempfile::tempdir().unwrap();
                let target = match to {
                    "outside" => outside.path().join("there"),
                    "inside" => p.join("there"),
                    "nowhere" => p.join("nowhere"),
                    _ => p.join(staging),
                };
                let path = p.join(staging).join(place);
                match (to, is_there) {
                    ("outside" | "inside", true) => replace_by_link(&path, &target),
                    (_, true) if path.is_dir() => std::fs::remove_dir_all(&path).unwrap(),
                    (_, true) => std::fs::remove_file(&path).unwrap(),
                    (_, false) if ["outside", "inside"].contains(&to) => {
                        std::fs::create_dir(&target).unwrap();
                    }
                    _ => {}
                }
                if !path.is_symlink() {
                    std::os::unix::fs::symlink(&target, &path).unwrap();
                }
                let case = format!("{tool}, {place}, {to}");
                if place != "base" {
                    write(p, "deploy/staging/base/names.yaml", "a: 1\n");
                }
                let (code, _, err) = lab(p, &["validate"]);
                let line = format!("{staging}/{place}: ");
                let line = err.lines().find(|l| l.contains(&line)).unwrap_or_default();
                assert!(
                    code == 1 && line.contains("run `lab env update staging`"),
                    "{case}: {code}: {err}"
                );
                if place != "base" {
                    assert!(err.contains("base/names.yaml"), "{case}: {err}");
                }
                // The update touches nothing where the link led.
                let behind = || match to {
                    "outside" | "inside" if target.is_file() => {
                        BTreeMap::from([(target.clone(), std::fs::read(&target).unwrap())])
                    }
                    "outside" | "inside" => tree_with_links(&target),
                    _ => BTreeMap::new(),
                };
                let before = behind();
                ok(p, &["env", "update", "staging"]);
                assert!(!path.is_symlink(), "{case}");
                ok(p, &["validate"]);
                assert!(behind() == before, "{case}");
                assert_eq!(target.exists(), to != "nowhere", "{case}");
            }
        }
    }
}

#[test]
fn validate_refuses_a_team_file_that_kustomize_would() {
    let own = "deploy/staging/agents/my-bot";
    let (file, second) = ("kustomization.yaml", "kustomization.yml");
    let good = "resources: [files]\n";
    for (name, text, want) in [
        (file, "resources:\n- ./files/\nnamePrefix: a-\n", None),
        (file, "<<<<<<< HEAD\nresources: [files]\n", Some("")),
        (file, "", Some("")),
        (file, "- files\n", Some("")),
        (file, "files\n", Some("")),
        // These give nothing, and Flux deletes what is no longer there.
        (file, "resources: []\n", Some("`resources` lacks `files`")),
        (file, "resources:\n", Some("`resources` lacks `files`")),
        (
            file,
            "kind: Kustomization\n",
            Some("`resources` lacks `files`"),
        ),
        (second, good, Some("remove it")),
        ("Kustomization", good, Some("remove it")),
    ] {
        let dir = deployed();
        let p = dir.path();
        write(p, &format!("{own}/{name}"), text);
        let out = Command::new("kubectl")
            .arg("kustomize")
            .arg(p.join(own))
            .output();
        if let Ok(out) = out {
            let is_good = out.status.success() && !out.stdout.is_empty();
            assert_eq!(is_good, want.is_none(), "{name}, {text:?}");
        }
        let (code, _, err) = lab(p, &["validate"]);
        assert_eq!(code == 0, want.is_none(), "{name}, {text:?}: {err}");
        if let Some(want) = want {
            let line = format!("{own}/{name}: ");
            let line = err.lines().find(|l| l.contains(&line)).unwrap_or_default();
            assert!(
                !line.is_empty() && line.contains(want),
                "{name}, {text:?}: {err}"
            );
        }
    }
}

#[test]
fn validate_refuses_what_a_deploy_would_not_take_from_the_environment() {
    let dir = deployed();
    let p = dir.path();
    let tools = read(p, "deploy/staging/tools.yaml");
    let orders = read(p, "documents/orders.yaml");
    write(p, "deploy/staging/.orders.yaml", &orders);
    for (spec, why) in [
        ("../../documents/orders.yaml", "outside the team folder"),
        (".orders.yaml", "which is hidden"),
    ] {
        let text = tools.replace("specs/orders.yaml", spec);
        write(p, "deploy/staging/tools.yaml", &text);
        for command in [&["deploy", "my-bot", "staging"][..], &["validate"]] {
            let (code, _, err) = lab(p, command);
            let line = format!("{spec}: leads to ");
            let line = err.lines().find(|l| l.contains(&line)).unwrap_or_default();
            assert!(
                code == 1 && line.contains(why),
                "{spec}, {command:?}: {err}"
            );
        }
    }
}

#[test]
fn a_problem_with_the_agents_hides_none_in_an_environment() {
    let dir = deployed();
    let p = dir.path();
    write(p, "deploy/staging/base/other.yaml", "a: 1\n");
    for name in ["Old Bot", "Other"] {
        std::fs::create_dir(p.join("agents").join(name)).unwrap();
    }
    write(p, "agents/bad/agent.yaml", "nope: 1\n");
    let (code, _, err) = lab(p, &["validate"]);
    assert_eq!(code, 1, "{err}");
    for want in [
        "\"Old Bot\"",
        "\"Other\"",
        "unknown key nope",
        "base/other.yaml",
    ] {
        assert!(err.contains(want), "{want}: {err}");
    }

    std::fs::remove_dir_all(p.join("agents")).unwrap();
    let (code, _, err) = lab(p, &["validate"]);
    assert_eq!(code, 1, "{err}");
    for want in ["agents: has no agents", "base/other.yaml"] {
        assert!(err.contains(want), "{want}: {err}");
    }
    std::fs::remove_dir_all(p.join("deploy")).unwrap();
    let (code, _, err) = lab(p, &["validate"]);
    let want = format!(
        "no agents in {}\n",
        p.canonicalize().unwrap().join("agents").display()
    );
    assert!(code == 1 && err == want, "{err}");
}

#[test]
fn an_update_writes_the_shared_files_again() {
    let dir = deployed();
    let p = dir.path();
    let environment = "deploy/staging/environment.yaml";
    let own = [
        FILES,
        "deploy/staging/platform.yaml",
        "deploy/staging/tools.yaml",
    ];
    let own = || own.map(|f| (tree(&p.join(f)), std::fs::read_to_string(p.join(f)).ok()));
    let before = own();
    let other = IMAGE.replace('1', "2");
    let said = ok(p, &["env", "update", "staging", "--image", &other]);
    assert!(
        !said.contains("operator") && !said.contains("new deploy"),
        "{said}"
    );
    assert!(read(p, "deploy/staging/base/rollout.yaml").contains(&other));
    let text = read(p, environment);
    assert!(
        text.contains(&other) && text.contains("# From the release notes."),
        "{text}"
    );
    let (code, _, err) = lab(p, &["env", "update", "staging", "--image", "r:latest"]);
    assert!(code == 1 && err.contains("`image`"), "{err}");
    assert_eq!(read(p, environment), text);

    edit(p, environment, "branch: \"main\"", "branch: live");
    let said = ok(p, &["env", "update", "staging"]);
    assert!(said.contains("operator must apply it again"), "{said}");

    // Its own files have the steps of the canary and the namespace.
    edit(p, environment, "canary: true", "canary: false");
    let said = ok(p, &["env", "update", "staging"]);
    assert!(
        said.contains("lab deploy my-bot staging --from staging"),
        "{said}"
    );
    assert_eq!(own(), before);
    let (code, _, err) = lab(p, &["validate"]);
    assert!(
        code == 1 && err.contains("lab deploy my-bot staging --from staging"),
        "{err}"
    );
    ok(p, &["deploy", "my-bot", "staging", "--from", "staging"]);
    ok(p, &["validate"]);

    // An agent that was removed loses its entry.
    std::fs::remove_dir_all(p.join("deploy/staging/agents/my-bot")).unwrap();
    assert_eq!(lab(p, &["validate"]).0, 1);
    ok(p, &["env", "update", "staging"]);
    ok(p, &["validate"]);
    assert!(!p.join("deploy/staging/gitops/agent-my-bot.yaml").exists());
}

#[test]
fn argo_cd_gets_a_warning_about_another_path() {
    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "argo-cd", &CANARY);
    ok(p, &["deploy", "my-bot", "staging"]);
    let update = ["env", "update", "staging"];
    assert!(!ok(p, &update).contains("warning"));
    edit(
        p,
        "deploy/staging/environment.yaml",
        "path: \".\"",
        "path: examples/team",
    );
    let said = ok(p, &update);
    assert!(
        said.contains("examples/team/deploy/staging/agents/*"),
        "{said}"
    );
    assert!(!p.join("deploy/staging/gitops").exists());
}

#[test]
fn a_new_environment_is_whole_or_absent() {
    let dir = team();
    let p = dir.path();
    let base = ["env", "new", "staging", "--gitops", "flux", "--repository"];
    let url = "https://git.example/team.git";
    for (more, want) in [
        (&[url, "--image", IMAGE][..], "--prometheus"),
        (&[url, "--image", "r:1", "--no-canary"], "`image`"),
        (
            &["git@host:a", "--image", IMAGE, "--no-canary"],
            "`repository`",
        ),
        (
            &[url, "--image", IMAGE, "--no-canary", "--path", "../x"],
            "`path`",
        ),
    ] {
        let (code, _, err) = lab(p, &[&base[..], more].concat());
        assert!(code == 1 && err.contains(want), "{more:?}: {err}");
        assert!(!p.join("deploy").exists(), "{more:?}");
    }
    let bad = [
        &["env", "new", "Staging"],
        &base[3..],
        &[url, "--image", IMAGE, "--no-canary"],
    ];
    let (code, _, err) = lab(p, &bad.concat());
    assert!(code == 1 && err.contains("environment name"), "{err}");
    // A tool file with a problem.
    edit(
        p,
        "tools.yaml",
        "documents/orders.yaml",
        "documents/none.yaml",
    );
    let good = [
        &base[..],
        &["http://git.test/a", "--image", IMAGE, "--no-canary"],
    ]
    .concat();
    assert_eq!(lab(p, &good).0, 1);
    assert!(!p.join("deploy").exists());
    edit(
        p,
        "tools.yaml",
        "documents/none.yaml",
        "documents/orders.yaml",
    );
    assert!(ok(p, &good).contains("http:// sends"));
    let before = tree(p);
    let (code, _, err) = lab(p, &good);
    assert!(code == 1 && err.contains("already exists"), "{err}");
    assert_eq!(tree(p), before);

    // Without a platform.yaml it starts with a template.
    std::fs::remove_file(p.join("platform.yaml")).unwrap();
    new_env(p, "other", "argo-cd", &["--no-canary"]);
    assert!(read(p, "deploy/other/platform.yaml").contains("SESSION_DATABASE_URL"));
    ok(p, &["validate"]);
    assert_eq!(lab(p, &["deploy", "my-bot", "nope"]).0, 1);
    assert_eq!(lab(p, &["deploy", "nope", "other"]).0, 1);
}

#[test]
fn documents_whose_names_differ_only_in_case_stay_apart() {
    let dir = team();
    let p = dir.path();
    let orders = read(p, "documents/orders.yaml");
    write(p, "other/Orders.yaml", &format!("{orders}# other\n"));
    write(
        p,
        "tools.yaml",
        "tools:\n  a: {type: openapi, spec: documents/orders.yaml, endpoints: {live: 'https://a.example'}}\n  b: {type: openapi, spec: other/Orders.yaml, endpoints: {live: 'https://b.example'}}\n",
    );
    new_env(p, "staging", "flux", &["--no-canary"]);
    let tools: Value = serde_saphyr::from_str(&read(p, "deploy/staging/tools.yaml")).unwrap();
    let spec = |tool: &str| tools["tools"][tool]["spec"].as_str().unwrap().to_owned();
    let (a, b) = (spec("a"), spec("b"));
    assert_ne!(a.to_lowercase(), b.to_lowercase());
    assert!(!read(p, &format!("deploy/staging/{a}")).contains("# other"));
    assert!(read(p, &format!("deploy/staging/{b}")).contains("# other"));
}

#[cfg(unix)]
#[test]
fn an_update_that_cannot_write_changes_nothing() {
    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "flux", &["--no-canary"]);
    // Only this file is larger than the limit.
    let path = "deploy/staging/environment.yaml";
    let text = read(p, path) + &"# A long comment.\n".repeat(10_000);
    write(p, path, &text);
    let before = tree(p);
    // The unit of the limit is 512 or 1024 bytes. Without the trap, the signal ends `lab`.
    let out = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 64; exec \"$0\" \"$@\""])
        .args([env!("CARGO_BIN_EXE_lab"), "env", "update", "staging"])
        .args(["--image", OTHER_IMAGE])
        .current_dir(p)
        .output()
        .unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        !out.status.success() && err.contains("environment.yaml"),
        "{err}"
    );
    assert!(tree(p) == before, "files changed: {err}");
}

#[cfg(unix)]
#[test]
fn a_new_image_keeps_the_permissions_of_the_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "flux", &["--no-canary"]);
    let path = "deploy/staging/environment.yaml";
    let file = p.join(path);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    ok(p, &["env", "update", "staging", "--image", OTHER_IMAGE]);
    assert!(read(p, path).contains(OTHER_IMAGE));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[cfg(unix)]
#[test]
fn an_update_that_cannot_remove_gitops_still_says_what_to_do() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "argo-cd", &["--no-canary"]);
    ok(p, &["deploy", "my-bot", "staging"]);
    edit(
        p,
        "deploy/staging/environment.yaml",
        "path: \".\"",
        "path: other",
    );
    edit(
        p,
        "deploy/staging/environment.yaml",
        "namespace: \"agents-staging\"",
        "namespace: other",
    );
    // As a switch from Flux leaves it.
    write(p, "deploy/staging/gitops/locked/file", "");
    let locked = p.join("deploy/staging/gitops/locked");
    let set = |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode));
    set(0o500).unwrap();
    // Root can write there all the same.
    let is_root = std::fs::write(locked.join("probe"), "").is_ok();
    let (code, out, err) = lab(p, &["env", "update", "staging"]);
    if is_root {
        return;
    }
    set(0o700).unwrap();
    assert!(code != 0 && err.contains("gitops"), "{code}: {err}");
    assert!(out.contains("setup/ changed"), "{out}{err}");
    assert!(out.contains("my-bot needs a new deploy"), "{out}{err}");
    assert!(err.contains("`path` changed"), "{err}");
}

/// After a change to the templates: `lab env update` and `lab deploy … --from <env>` in the folder.
#[test]
fn the_example_is_what_lab_writes() {
    let said = ok(&repository().join("examples/team"), &["validate"]);
    assert_eq!(
        said,
        "support-bot: ok\ndeploy/production: ok\ndeploy/staging: ok\n"
    );
}
