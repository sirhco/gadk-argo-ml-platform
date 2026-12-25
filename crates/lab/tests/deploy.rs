//! Environments and deploys, as a team uses them. The Kubernetes files are also rendered with
//! `kubectl kustomize`, which contacts nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const IMAGE: &str =
    "r.example/runner@sha256:1111111111111111111111111111111111111111111111111111111111111111";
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
fn a_new_environment_does_not_follow_a_link_out_of_the_team_folder() {
    let dir = team();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("deploy")).unwrap();
    let args = "env new staging --gitops flux --repository https://git.example/a --no-canary";
    let args: Vec<&str> = args.split(' ').chain(["--image", IMAGE]).collect();
    let (code, _, err) = lab(dir.path(), &args);
    assert!(code == 1 && err.contains("leads out of"), "{code}: {err}");
    assert_eq!(tree(outside.path()), BTreeMap::new());
}

/// Another image than [`IMAGE`].
#[cfg(unix)]
fn other_image() -> String {
    IMAGE.replace('1', "2")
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
        .args(["--image", &other_image()])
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
fn a_new_image_keeps_the_link_and_the_permissions_of_the_file() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "flux", &["--no-canary"]);
    let (link, real) = (p.join("deploy/staging/environment.yaml"), p.join("shared"));
    std::fs::rename(&link, &real).unwrap();
    symlink("../../shared", &link).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
    let image = other_image();
    ok(p, &["env", "update", "staging", "--image", &image]);
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        Path::new("../../shared")
    );
    assert!(read(p, "shared").contains(&image));
    let mode = std::fs::metadata(&real).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[cfg(unix)]
#[test]
fn an_update_that_cannot_remove_gitops_still_says_what_to_do() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = team();
    let p = dir.path();
    new_env(p, "staging", "argo-cd", &["--no-canary"]);
    edit(
        p,
        "deploy/staging/environment.yaml",
        "path: \".\"",
        "path: other",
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
    assert!(err.contains("`path` changed"), "{err}");
}
