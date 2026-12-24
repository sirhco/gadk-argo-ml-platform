# Delivery, Phase 2: `lab` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `lab env new`, `lab env update`, `lab deploy` and `lab prompt use` write complete Kustomize folders for Argo CD or Flux, and `lab validate` checks them.

**Architecture:** `render.rs` has pure functions from an environment and an agent to files, over templates with `@@name@@` places. `stage.rs` writes folders beside the old ones and swaps them all at once. `deploy.rs` collects an agent with the rules of `lab submit`, proves the copy by loading it, and derives the Kubernetes files from that copy, so `check.rs` can derive them again and compare. No command runs Git or `kubectl`.

**Tech Stack:** Rust 1.100.1 (edition 2024), gadk 0.6.2, serde-saphyr, Kustomize in kubectl 1.38.0, Argo Rollouts, Argo CD, Flux, Prometheus, kind 0.33.0, bash, Python 3.13.

**Phases:** this is phase 2 of 3 for `docs/orchestration/specs/2026-12-24-delivery-design.md`: (1) runtime, (2) `lab`, (3) tests on a cluster and documents. Each needs the one before it.

## Global Constraints

- `AGENTS.md` applies in full, including strict parsing, no secrets in files, and no weakened checks.
- Rust edition 2024, `rust-version = "1.95"`, toolchain 1.100.1. gadk 0.6.2 from crates.io; this stage needs no gadk change.
- Tested versions: Argo CD v3.6.7, Flux v2.10.2, Argo Rollouts v1.11.0, Prometheus v3.17.0, kind node v1.37.0. The delivery test pins them, images by digest.
- Kustomize merges lists of a Rollout by replacing them. So patches to a Rollout are JSON 6902 patches of single fields.
- Everything outside `gitops/` and `setup/` is the same for both tools, except the annotations of R14, which are set for both at once.
- The new commands write files only. They never run Git or `kubectl` and never contact a cluster.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create. The test-only server is never part of a release or of the runner image.

Also: work on branch `feat/delivery`, made from `docs/delivery-design`. Run commands through `mise exec --` or an activated mise. Use `kubectl` only as `kubectl kustomize`, which contacts nothing, or with the kubeconfig that a test makes, never with the user's. Remove only containers, images and clusters that a test made. Do not push, merge or tag. End every commit message with the attribution line that the session's instructions give, if they give one.

**About the code.** It was written and run before this plan: every task compiled, passed `cargo clippy -- -D warnings` and its tests in this order, in a scratch clone of `57ede56`. A `diff` block is the output of `git diff`: apply it as it is, and look at its context lines rather than its line numbers if a file has moved on. Run `cargo fmt --all` before each commit.

`kubectl` must be on the PATH for the tests that render folders. Without it they skip the rendering, except in CI.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R1, R3: `lab env new`, `lab env update` | Task 5; hints about agents in Task 8 |
| R4, R5, R6: `lab deploy`, `--from`, the team's file | Task 6 |
| R7, R8: merging prompts | Task 6 |
| R9: `lab prompt use` | Task 7 |
| R10: what is refused | Task 4, Task 6 |
| R11: `lab validate` | Task 8 |
| R12: a failure changes nothing | Task 5 (`stage.rs`), Task 6 |
| R13 to R16: ConfigMaps, objects, security, variables | Task 6 (files and test), Task 7 (test of new pods), Task 8 (stored files) |
| R17, R18: adapters for Argo CD and Flux | Task 5, Task 8 (stored files) |
| R19: one agent does not hold up another | Task 5 (templates); proof in phase 3, Task 10 |
| R20: the canary | Task 5 (templates), Task 6; proof in phase 3 |

The other requirements belong to phases 1 and 3.

---

### Task 4: One place for the rules on links

**Implements:** R10

**Files:**
- Modify: `crates/lab/src/files.rs`

**Interfaces:**
- Consumes: `read`, `allowed_place`, `check_size` in `crates/lab/src/files.rs`.
- Produces: `pub fn places(root: &Path, read: impl IntoIterator<Item = (PathBuf, Vec<u8>)>, moved: BTreeMap<PathBuf, PathBuf>) -> Result<BTreeMap<String, Vec<u8>>, Error>`; `pub fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error>`.

- [ ] **Step 1: Run the tests that hold the behavior**

Run: `cargo test --package lab`

Expected: PASS.

- [ ] **Step 2: Take the rules out of `read`**

Change `crates/lab/src/files.rs`:

```diff
@@ -1,9 +1,10 @@
-//! What `lab submit` sends: the files that the input hash covers, by their place in the team folder.
+//! The files that go to a cluster, by their place in the team folder, and what `lab submit` sends:
+//! those that the input hash covers.
 
 use std::cmp::Reverse;
 use std::collections::{BTreeMap, BTreeSet};
 use std::ffi::OsStr;
-use std::path::{Component, Path};
+use std::path::{Component, Path, PathBuf};
 
 use runtime::Error;
 use runtime::commands::{experiment_path, load_team};
@@ -60,12 +61,26 @@ async fn read(root: &Path, agent: &str, experiment: &str) -> Result<(TeamFiles,
     let path = experiment_path(&dir, experiment)?;
     let plan = ExperimentPlan::load(&dir, &team, &path).await?;
     let inputs = plan.inputs(&team, &[])?;
+    let read = inputs.files().map(|i| (i.path.clone(), i.content.clone()));
+    let files = places(root, read, plan.moved_agent_files()?)?;
+    let env_names = plan.env_names(&team);
+    Ok((TeamFiles { files, env_names }, inputs.sha256()))
+}
+
+/// Files that were read from the team folder `root`, by their place in it. Refuses those that must
+/// not leave it, or that would be other files in a pod, which has no links. `moved` has the agent
+/// files that are not where their name says.
+pub fn places(
+    root: &Path,
+    read: impl IntoIterator<Item = (PathBuf, Vec<u8>)>,
+    moved: BTreeMap<PathBuf, PathBuf>,
+) -> Result<BTreeMap<String, Vec<u8>>, Error> {
     let real_root = root.canonicalize().map_err(|e| Problem::new(root, e))?;
     let mut files = BTreeMap::new();
     let mut names: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
     let mut refused = BTreeSet::new();
-    for input in inputs.files() {
-        let path = &input.path;
+    for (path, content) in read {
+        let path = &path;
         let failed = |e| Problem::new(path, e);
         let real = path.canonicalize().map_err(failed)?;
         let place = match allowed_place(root, &real_root, path, &real) {
@@ -77,9 +92,9 @@ async fn read(root: &Path, agent: &str, experiment: &str) -> Result<(TeamFiles,
         };
         // The link may have led elsewhere when the content was read. What is sent is what the path
         // that was checked has.
-        let is_same = std::fs::read(&real).map_err(failed)? == input.content;
-        let before = files.insert(place.clone(), input.content.clone());
-        if !is_same || before.is_some_and(|b| b != input.content) {
+        let is_same = std::fs::read(&real).map_err(failed)? == content;
+        let before = files.insert(place.clone(), content.clone());
+        if !is_same || before.is_some_and(|b| b != content) {
             return Err(Problem::new(path, "changed while it was read; try again").into());
         }
         names.entry(real).or_default().insert(place);
@@ -95,7 +110,7 @@ async fn read(root: &Path, agent: &str, experiment: &str) -> Result<(TeamFiles,
     }
     // What an agent file refers to is looked for where a link leads, and in the pod where it is
     // written. Both can exist and differ.
-    for (path, real) in plan.moved_agent_files()? {
+    for (path, real) in moved {
         refused.insert(format!(
             "{}: leads to {}, and in the pod, which has no links, an agent file can then use others than here; put the file itself in the agent folder, and refer to it by its own name",
             path.display(),
@@ -104,12 +119,9 @@ async fn read(root: &Path, agent: &str, experiment: &str) -> Result<(TeamFiles,
     }
     if !refused.is_empty() {
         let list = refused.into_iter().collect::<Vec<_>>().join("\n");
-        return Err(Error::Setup(format!(
-            "not to be sent to a cluster:\n{list}"
-        )));
+        return Err(Error::Setup(format!("not for a cluster:\n{list}")));
     }
-    let env_names = plan.env_names(&team);
-    Ok((TeamFiles { files, env_names }, inputs.sha256()))
+    Ok(files)
 }
 
 /// The place of the file `path`, which leads to `real`, or why it is not sent.
@@ -165,7 +177,8 @@ fn place(root: &Path, path: &Path) -> Option<String> {
     Some(parts.join("/"))
 }
 
-fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
+/// Whether one ConfigMap and the object that names its files can hold them.
+pub fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
     let total: usize = files.values().map(Vec::len).sum();
     if total > MAX_BYTES {
         let mut largest: Vec<_> = files.iter().map(|(place, c)| (c.len(), place)).collect();
```

- [ ] **Step 3: Run the tests again**

Run: `cargo test --package lab`

Expected: PASS. The first line of the refusal is now `not for a cluster:`; if a test compares it, that is the only change it needs.

- [ ] **Step 4: Commit**

```bash
cargo fmt --all
git add crates/lab
git commit -m "refactor(lab): one place for the rules on links"
```

---

### Task 5: Environments

**Implements:** R1, R3, R12, R17, R18, R20

**Files:**
- Modify: `Cargo.lock`
- Modify: `Cargo.toml`
- Modify: `crates/lab/Cargo.toml`
- Create: `crates/lab/src/env.rs`
- Modify: `crates/lab/src/main.rs`
- Create: `crates/lab/src/render.rs`
- Create: `crates/lab/src/stage.rs`
- Create: `crates/lab/templates/deploy/` (15 files)
- Test: `crates/lab/tests/deploy.rs`

**Interfaces:**
- Consumes: `EnvironmentFile`, `GitopsTool` (phase 1, Task 2); `runtime::inputs::folder_files(name: &str, dir: &Path, skip: &[PathBuf]) -> Result<Vec<(String, PathBuf)>, …>`; `runtime::tools::check_specs`; `check_agent_name` in `crates/lab/src/new.rs`.
- Produces: `env::Environment { name: String, dir: PathBuf, file: EnvironmentFile }` with `load(root, name)` and `agents() -> Result<BTreeSet<String>, Error>`; `env::names(root)`; `env::check_name(name: &str) -> Result<(), Error>`; `env::shared(env, agents) -> Vec<(&'static str, Files)>`; `env::update(root, name, image)`; `render::Files = BTreeMap<String, Vec<u8>>`, `render::{base, setup, gitops, agents_pattern}`; `stage::Staged::{write, add, path}`, `stage::put_in_place(Vec<Staged>) -> Result<(), Error>`, `stage::read_folder(dir) -> Result<Files, Error>`

- [ ] **Step 1: Write the failing test**

The file gets more tests in Tasks 6 to 8 and 11.

Create `crates/lab/tests/deploy.rs`:

```rust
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
```

- [ ] **Step 2: See it fail**

Run: `cargo test --package lab --test deploy`

Expected: FAIL: `unrecognized subcommand 'env'`.

- [ ] **Step 3: Write the templates**

`@@name@@` is replaced by `render::fill`. There are no YAML anchors, because `kubectl kustomize` and people read these files too. `agent/` is used from Task 6 on.

Create `crates/lab/templates/deploy/agent/files.yaml` (no line break at the end of the file):

```yaml
# Written by `lab`. Change the agent and deploy it again instead.
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
namespace: @@namespace@@
namePrefix: @@agent@@-
resources: [../../../base]
patches:
  - { path: patch.yaml, target: { kind: Rollout } }
@@selectors@@configMapGenerator:
  # Its name has a hash, so that a change starts new pods. Old pods still need the old one during a
  # canary, so neither tool may delete it: scripts/clean-old-files.sh does.
  - name: files
    options:
      labels: { lab/files: hashed }
      annotations:
        argocd.argoproj.io/sync-options: Prune=false
        argocd.argoproj.io/compare-options: IgnoreExtraneous
        kustomize.toolkit.fluxcd.io/prune: disabled
    files:
@@files@@@@prompts@@
```

Create `crates/lab/templates/deploy/agent/team.yaml`:

```yaml
# Yours: `lab` writes this file with the first deploy and never changes it. To change a value,
# remove the `# ` before its lines and before those above it.
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
resources: [files]
# patches:
#   - target: { kind: Rollout }
#     patch: |
#       - { op: replace, path: /spec/replicas, value: 3 }
#       - op: replace
#         path: /spec/template/spec/containers/0/resources
#         value: { requests: { cpu: 250m, memory: 256Mi }, limits: { memory: 512Mi } }
```

Create `crates/lab/templates/deploy/agent/thresholds.yaml`:

```yaml
#   - target: { kind: AnalysisTemplate }
#     patch: |
#       # With fewer runs than this at a check, the canary pauses until a person decides.
#       - { op: replace, path: /spec/args/0/value, value: "20" }
#       # The canary goes back when the share of failed runs is above this ...
#       - { op: replace, path: /spec/args/1/value, value: "0.05" }
#       # ... and above this many times the share of the old pods.
#       - { op: replace, path: /spec/args/2/value, value: "2" }
#       # It goes back when the slowest runs (95th percentile) take this many times as long.
#       - { op: replace, path: /spec/args/3/value, value: "1.5" }
```

Create `crates/lab/templates/deploy/base/canary.yaml`:

```yaml
# Written by `lab`. Compares new pods with old ones. Every definition is in parentheses, because `/`
# and `*` bind tighter than `or` and `>=`.
apiVersion: argoproj.io/v1alpha1
kind: AnalysisTemplate
metadata: { name: canary }
spec:
  args:
    # Agents change the first four by their place in this list.
    - { name: min-runs, value: "20" }
    - { name: max-error-rate, value: "0.05" }
    - { name: max-error-ratio, value: "2" }
    - { name: max-time-ratio, value: "1.5" }
    - { name: namespace }
    - { name: agent }
    - { name: new }
    - { name: old }
  metrics:
    # Neither good nor bad below the minimum, which pauses the canary for a person.
    - name: enough-runs
      successCondition: result[0] >= {{args.min-runs}}
      failureCondition: "false"
      provider:
        prometheus:
          address: @@prometheus@@
          query: |
            sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"}) or vector(0)
    - name: errors
      successCondition: result[0] == 0
      failureCondition: result[0] > 0
      provider:
        prometheus:
          address: @@prometheus@@
          query: |
            (
              ((sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"})) >= bool {{args.min-runs}})
              * (((sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}",outcome="error"}) or vector(0)) / (sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"}))) > bool {{args.max-error-rate}})
              * (((sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}",outcome="error"}) or vector(0)) / (sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"}))) > bool {{args.max-error-ratio}} * ((sum(increase(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.old}}",outcome="error"}[10m])) or vector(0)) / ((sum(increase(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.old}}"}[10m]))) > 0) or vector(0)))
            ) or vector(0)
    - name: slowest-runs
      successCondition: result[0] == 0
      failureCondition: result[0] > 0
      provider:
        prometheus:
          address: @@prometheus@@
          query: |
            (
              ((sum(agent_runs_total{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"})) >= bool {{args.min-runs}})
              * ((histogram_quantile(0.95, sum by (le) (agent_run_duration_seconds_bucket{revision="{{args.namespace}}.{{args.agent}}.{{args.new}}"})))
                > bool {{args.max-time-ratio}} * (histogram_quantile(0.95, sum by (le) (increase(agent_run_duration_seconds_bucket{revision="{{args.namespace}}.{{args.agent}}.{{args.old}}"}[10m])))))
            ) or vector(0)
```

Create `crates/lab/templates/deploy/base/kustomization.yaml`:

```yaml
# Written by `lab`. Change environment.yaml and run `lab env update` instead.
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
resources: @@resources@@
configurations: [names.yaml]
```

Create `crates/lab/templates/deploy/base/names.yaml`:

```yaml
# Written by `lab`. Where a Rollout names other objects, so that Kustomize renames both.
nameReference:
  - kind: ConfigMap
    version: v1
    fieldSpecs:
      - { kind: Rollout, path: spec/template/spec/volumes/projected/sources/configMap/name }
  - kind: ServiceAccount
    version: v1
    fieldSpecs:
      - { kind: Rollout, path: spec/template/spec/serviceAccountName }
  - kind: AnalysisTemplate
    fieldSpecs:
      - { kind: Rollout, path: spec/strategy/canary/steps/analysis/templates/templateName }
```

Create `crates/lab/templates/deploy/base/objects.yaml`:

```yaml
# Written by `lab`. Each agent adds its own label to the selectors.
apiVersion: v1
kind: Service
metadata: { name: agent }
spec:
  type: ClusterIP
  selector: {}
  ports: [{ name: http, port: 80, targetPort: 8080 }]
---
apiVersion: v1
kind: ServiceAccount
metadata: { name: agent }
automountServiceAccountToken: false
---
apiVersion: policy/v1
kind: PodDisruptionBudget
metadata: { name: agent }
spec:
  maxUnavailable: 1
  selector: {}
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: agent }
spec:
  podSelector: {}
  policyTypes: [Ingress]
  ingress: [{ ports: [{ port: 8080 }] }]
```

Create `crates/lab/templates/deploy/base/rollout.yaml`:

```yaml
# Written by `lab`. Change environment.yaml and run `lab env update` instead.
apiVersion: argoproj.io/v1alpha1
kind: Rollout
metadata: { name: agent }
spec:
  replicas: 3
  revisionHistoryLimit: 3
  progressDeadlineSeconds: 600
  selector: { matchLabels: {} }
  strategy:
    canary:
      maxSurge: 1
      maxUnavailable: 0
@@steps@@  template:
    metadata: { labels: {} }
    spec:
      serviceAccountName: agent
      automountServiceAccountToken: false
      enableServiceLinks: false
      securityContext:
        runAsNonRoot: true
        runAsUser: 65532
        runAsGroup: 65532
        seccompProfile: { type: RuntimeDefault }
      topologySpreadConstraints:
        - maxSkew: 1
          topologyKey: kubernetes.io/hostname
          whenUnsatisfiable: ScheduleAnyway
          labelSelector: { matchLabels: {} }
      containers:
        - name: runner
          image: @@image@@
          args:
            - serve
            - --agent=/team/agent
            - --models=/team/models.yaml
            - --tools=/team/tools.yaml
            - --platform=/team/platform.yaml
          env:
            - { name: POD_NAME, valueFrom: { fieldRef: { fieldPath: metadata.name } } }
            - { name: POD_NAMESPACE, valueFrom: { fieldRef: { fieldPath: metadata.namespace } } }
            - { name: POD_AGENT, valueFrom: { fieldRef: { fieldPath: "metadata.labels['app.kubernetes.io/instance']" } } }
            - { name: POD_HASH, valueFrom: { fieldRef: { fieldPath: "metadata.labels['rollouts-pod-template-hash']" } } }
            # The canary compares the metrics of new and old pods by it.
            - { name: AGENT_REVISION, value: $(POD_NAMESPACE).$(POD_AGENT).$(POD_HASH) }
            # Keeps the metrics of pods apart.
            - { name: OTEL_RESOURCE_ATTRIBUTES, value: service.instance.id=$(POD_NAME) }
@@env@@          ports: [{ name: http, containerPort: 8080 }]
          startupProbe: { httpGet: { path: /healthz, port: 8080 }, periodSeconds: 2, failureThreshold: 60 }
          livenessProbe: { httpGet: { path: /healthz, port: 8080 } }
          readinessProbe: { httpGet: { path: /readyz, port: 8080 }, periodSeconds: 5 }
          resources:
            requests: { cpu: 250m, memory: 256Mi }
            limits: { memory: 512Mi }
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities: { drop: [ALL] }
          volumeMounts: [{ name: team, mountPath: /team, readOnly: true }]
```

Create `crates/lab/templates/deploy/base/steps.yaml`:

```yaml
      steps:
        - setWeight: 25
        - pause: { duration: 10m }
        - analysis:
            templates: [{ templateName: canary }]
            args:
              - { name: namespace, value: @@namespace@@ }
              - { name: new, valueFrom: { podTemplateHashValue: Latest } }
              - { name: old, valueFrom: { podTemplateHashValue: Stable } }
        - setWeight: 50
        - pause: { duration: 10m }
        - analysis:
            templates: [{ templateName: canary }]
            args:
              - { name: namespace, value: @@namespace@@ }
              - { name: new, valueFrom: { podTemplateHashValue: Latest } }
              - { name: old, valueFrom: { podTemplateHashValue: Stable } }
```

Create `crates/lab/templates/deploy/gitops/agent.yaml`:

```yaml
# Written by `lab`.
apiVersion: kustomize.toolkit.fluxcd.io/v1
kind: Kustomization
metadata: { name: agent-@@agent@@, namespace: @@namespace@@ }
spec:
  interval: 10m
  retryInterval: 1m
  prune: true
  wait: true
  # Longer than a canary. A pause for a person can outlast it, which does no harm.
  timeout: 45m
  path: @@path@@
  serviceAccountName: flux-agents
  sourceRef: { kind: GitRepository, name: agents }
  healthCheckExprs:
    - apiVersion: argoproj.io/v1alpha1
      kind: Rollout
      failed: "has(status.phase) && status.phase == 'Degraded' && status.observedGeneration == string(metadata.generation)"
      current: "has(status.phase) && status.phase == 'Healthy' && status.observedGeneration == string(metadata.generation)"
```

Create `crates/lab/templates/deploy/gitops/kustomization.yaml`:

```yaml
# Written by `lab`: one entry for each agent of this environment.
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
resources: @@entries@@
```

Create `crates/lab/templates/deploy/platform.yaml`:

```yaml
# How the runner serves in this environment. Set the values of this environment before you deploy.
auth:
  type: google_oidc
  audience: https://agents.example
  allowed_service_accounts: [gateway@my-project.iam.gserviceaccount.com]
sessions: { url_env: SESSION_DATABASE_URL }
```

Create `crates/lab/templates/deploy/setup/argo-cd.yaml`:

```yaml
# What the agents of this environment may be, and one Application for each folder in agents/.
apiVersion: argoproj.io/v1alpha1
kind: AppProject
metadata: { name: agents.@@ns@@, namespace: argocd }
spec:
  sourceRepos: [@@repository@@]
  destinations: [{ server: https://kubernetes.default.svc, namespace: @@namespace@@ }]
  clusterResourceWhitelist: []
  namespaceResourceWhitelist:
    - { group: "", kind: ConfigMap }
    - { group: "", kind: Service }
    - { group: "", kind: ServiceAccount }
    - { group: argoproj.io, kind: AnalysisTemplate }
    - { group: argoproj.io, kind: Rollout }
    - { group: networking.k8s.io, kind: NetworkPolicy }
    - { group: policy, kind: PodDisruptionBudget }
---
apiVersion: argoproj.io/v1alpha1
kind: ApplicationSet
metadata: { name: agents.@@ns@@, namespace: argocd }
spec:
  goTemplate: true
  goTemplateOptions: [missingkey=error]
  generators:
    - git:
        repoURL: @@repository@@
        revision: @@branch@@
        # Argo CD compares the text as it is. A path that matches nothing deletes every agent.
        directories: [{ path: @@agents@@ }]
  template:
    metadata:
      name: '@@ns@@.{{ .path.basename }}'
      finalizers: [resources-finalizer.argocd.argoproj.io]
    spec:
      project: agents.@@ns@@
      source:
        repoURL: @@repository@@
        targetRevision: @@branch@@
        path: '{{ .path.path }}'
      destination: { server: https://kubernetes.default.svc, namespace: @@namespace@@ }
      syncPolicy:
        automated: { prune: true, selfHeal: true }
        # Without `refresh`, a merged fix waits until the retries of the old commit end.
        retry: { limit: 5, refresh: true }
        # Without it, a ConfigMap over 256 KiB cannot be applied.
        syncOptions: [ServerSideApply=true]
```

Create `crates/lab/templates/deploy/setup/flux.yaml`:

```yaml
# Applies the agents. It may manage only what an agent consists of, and no Secret.
apiVersion: v1
kind: ServiceAccount
metadata: { name: flux-agents, namespace: @@namespace@@ }
automountServiceAccountToken: false
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: { name: flux-agents, namespace: @@namespace@@ }
rules:
  - apiGroups: [""]
    resources: [configmaps, services, serviceaccounts]
    verbs: [get, list, watch, create, update, patch, delete]
  - apiGroups: [argoproj.io]
    resources: [analysistemplates, rollouts]
    verbs: [get, list, watch, create, update, patch, delete]
  - apiGroups: [networking.k8s.io]
    resources: [networkpolicies]
    verbs: [get, list, watch, create, update, patch, delete]
  - apiGroups: [policy]
    resources: [poddisruptionbudgets]
    verbs: [get, list, watch, create, update, patch, delete]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata: { name: flux-agents, namespace: @@namespace@@ }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: Role, name: flux-agents }
subjects: [{ kind: ServiceAccount, name: flux-agents, namespace: @@namespace@@ }]
---
# Applies the list of agents in gitops/, and nothing else.
apiVersion: v1
kind: ServiceAccount
metadata: { name: flux-root, namespace: @@namespace@@ }
automountServiceAccountToken: false
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: { name: flux-root, namespace: @@namespace@@ }
rules:
  - apiGroups: [kustomize.toolkit.fluxcd.io]
    resources: [kustomizations]
    verbs: [get, list, watch, create, update, patch, delete]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata: { name: flux-root, namespace: @@namespace@@ }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: Role, name: flux-root }
subjects: [{ kind: ServiceAccount, name: flux-root, namespace: @@namespace@@ }]
---
apiVersion: source.toolkit.fluxcd.io/v1
kind: GitRepository
metadata: { name: agents, namespace: @@namespace@@ }
spec:
  interval: 1m
  url: @@repository@@
  ref: { branch: @@branch@@ }
@@secret@@---
apiVersion: kustomize.toolkit.fluxcd.io/v1
kind: Kustomization
metadata: { name: root, namespace: @@namespace@@ }
spec:
  interval: 10m
  retryInterval: 1m
  # Does not wait for the agents, so that one of them cannot hold up the others.
  wait: false
  prune: true
  path: @@gitops@@
  serviceAccountName: flux-root
  sourceRef: { kind: GitRepository, name: agents }
```

Create `crates/lab/templates/deploy/setup/kustomization.yaml`:

```yaml
# Written by `lab`. The operator applies it once, and again when `lab env update` says so:
# kubectl apply -k <this folder>
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
resources: [namespace.yaml, @@tool@@.yaml]
```

Create `crates/lab/templates/deploy/setup/namespace.yaml`:

```yaml
apiVersion: v1
kind: Namespace
metadata:
  name: @@namespace@@
  labels:
    pod-security.kubernetes.io/enforce: restricted
```

- [ ] **Step 4: Write the code**

Create `crates/lab/src/render.rs`:

```rust
//! The Kubernetes files of an environment and its agents. No input or output.

use std::collections::{BTreeMap, BTreeSet};

use runtime::config::GitopsTool;
use serde_json::{Value, json};

use crate::env::Environment;

/// Files by their path in a folder, with `/` between its parts.
pub type Files = BTreeMap<String, Vec<u8>>;

/// The template with the value of each `@@name@@`.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let parts = template.split("@@").enumerate();
    let filled = parts.map(|(i, part)| {
        let value = values.iter().find(|(name, _)| i % 2 == 1 && *name == part);
        value.map_or(part, |(_, value)| value)
    });
    filled.collect()
}

/// `s` as a string in YAML, whatever it holds.
fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

fn files<const N: usize>(all: [(&str, String); N]) -> Files {
    all.into_iter()
        .map(|(path, text)| (path.to_owned(), text.into_bytes()))
        .collect()
}

/// A path below the team folder, as the repository has it.
fn in_repository(env: &Environment, below: &str) -> String {
    let path = format!("deploy/{}/{below}", env.name);
    match env.file.path.as_str() {
        "." => path,
        team => format!("{team}/{path}"),
    }
}

/// The folders of the agents, as Argo CD looks for them.
pub fn agents_pattern(env: &Environment) -> String {
    in_repository(env, "agents/*")
}

/// `base/`: what the agents of an environment share.
pub fn base(env: &Environment) -> Files {
    let namespace = quoted(&env.file.namespace);
    let steps = include_str!("../templates/deploy/base/steps.yaml");
    let steps = match env.file.canary {
        true => fill(steps, &[("namespace", &namespace)]),
        false => String::new(),
    };
    // Kubernetes would expand `$(NAME)`.
    let setting = |(name, value): (&String, &String)| {
        let value = quoted(&value.replace('$', "$$"));
        format!("            - {{ name: {name}, value: {value} }}\n")
    };
    let settings: String = env.file.env.iter().map(setting).collect();
    let rollout = fill(
        include_str!("../templates/deploy/base/rollout.yaml"),
        &[
            ("steps", &steps),
            ("image", &quoted(&env.file.image)),
            ("env", &settings),
        ],
    );
    let names = include_str!("../templates/deploy/base/names.yaml");
    let objects = include_str!("../templates/deploy/base/objects.yaml");
    let resources = match env.file.canary {
        true => "[rollout.yaml, objects.yaml, canary.yaml]",
        false => "[rollout.yaml, objects.yaml]",
    };
    let list = include_str!("../templates/deploy/base/kustomization.yaml");
    let mut out = files([
        (
            "kustomization.yaml",
            fill(list, &[("resources", resources)]),
        ),
        ("names.yaml", names.to_owned()),
        ("objects.yaml", objects.to_owned()),
        ("rollout.yaml", rollout),
    ]);
    if let Some(prometheus) = env.file.prometheus.as_ref().filter(|_| env.file.canary) {
        let canary = include_str!("../templates/deploy/base/canary.yaml");
        let canary = fill(canary, &[("prometheus", &quoted(prometheus))]);
        out.extend(files([("canary.yaml", canary)]));
    }
    out
}

/// `setup/`: what the operator applies once.
pub fn setup(env: &Environment) -> Files {
    let file = &env.file;
    let (tool, objects) = match file.gitops {
        GitopsTool::ArgoCd => (
            "argo-cd",
            include_str!("../templates/deploy/setup/argo-cd.yaml"),
        ),
        GitopsTool::Flux => ("flux", include_str!("../templates/deploy/setup/flux.yaml")),
    };
    let secret = match &file.repository_secret {
        Some(name) => format!("  secretRef: {{ name: {} }}\n", quoted(name)),
        None => String::new(),
    };
    let gitops = format!("./{}", in_repository(env, "gitops"));
    let values = [
        ("tool", tool),
        ("ns", &file.namespace),
        ("namespace", &quoted(&file.namespace)),
        ("repository", &quoted(&file.repository)),
        ("branch", &quoted(&file.branch)),
        ("agents", &quoted(&agents_pattern(env))),
        ("gitops", &quoted(&gitops)),
        ("secret", &secret),
    ];
    let list = include_str!("../templates/deploy/setup/kustomization.yaml");
    let namespace = include_str!("../templates/deploy/setup/namespace.yaml");
    files([
        ("kustomization.yaml", fill(list, &values)),
        ("namespace.yaml", fill(namespace, &values)),
        (&format!("{tool}.yaml"), fill(objects, &values)),
    ])
}

/// `gitops/`: an entry for each agent. Argo CD needs none.
pub fn gitops(env: &Environment, agents: &BTreeSet<String>) -> Option<Files> {
    if env.file.gitops == GitopsTool::ArgoCd {
        return None;
    }
    // So that no agent has the name of the list.
    let names: Vec<String> = agents.iter().map(|a| format!("agent-{a}.yaml")).collect();
    let list = include_str!("../templates/deploy/gitops/kustomization.yaml");
    let entries = json!(names).to_string();
    let mut out = files([("kustomization.yaml", fill(list, &[("entries", &entries)]))]);
    for agent in agents {
        let path = format!("./{}", in_repository(env, &format!("agents/{agent}")));
        let entry = fill(
            include_str!("../templates/deploy/gitops/agent.yaml"),
            &[
                ("agent", agent),
                ("namespace", &quoted(&env.file.namespace)),
                ("path", &quoted(&path)),
            ],
        );
        out.insert(format!("agent-{agent}.yaml"), entry.into_bytes());
    }
    Some(out)
}
```

Create `crates/lab/src/stage.rs`:

```rust
//! Reads whole folders, and puts new contents of folders in place all at once or changes nothing.

use std::path::{Path, PathBuf};

use runtime::inputs::folder_files;
use runtime::{Error, Problem};
use tempfile::TempDir;

use crate::render::Files;

/// Every file in `dir` and below, without hidden ones.
pub fn read_folder(dir: &Path) -> Result<Files, Error> {
    let mut out = Files::new();
    for (name, path) in folder_files("", dir, &[])? {
        let content = std::fs::read(&path).map_err(|e| Problem::new(&path, e))?;
        out.insert(name.trim_start_matches('/').to_owned(), content);
    }
    Ok(out)
}

/// New contents for the folder `target`, in a folder beside it until [`put_in_place`].
pub struct Staged {
    target: PathBuf,
    /// Has `new`, and later `old`. `None` only while it is dropped.
    work: Option<TempDir>,
    /// The folders above `target` that did not exist.
    made: Vec<PathBuf>,
}

impl Staged {
    pub fn write(target: &Path, files: &Files) -> Result<Self, Error> {
        let parent = target.parent().unwrap_or(target);
        let missing = parent.ancestors().take_while(|d| !d.exists());
        let mut staged = Self {
            target: target.to_path_buf(),
            work: None,
            made: missing.map(Path::to_path_buf).collect(),
        };
        std::fs::create_dir_all(parent).map_err(|e| failed(parent, &e))?;
        let work = tempfile::Builder::new().prefix(".lab-").tempdir_in(parent);
        staged.work = Some(work.map_err(|e| failed(parent, &e))?);
        std::fs::create_dir(staged.path()).map_err(|e| failed(parent, &e))?;
        staged.add("", files)?;
        Ok(staged)
    }

    /// Writes more files to `folder` in the new contents.
    pub fn add(&self, folder: &str, files: &Files) -> Result<(), Error> {
        for (place, content) in files {
            let path = self.path().join(folder).join(place);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| failed(dir, &e))?;
            }
            std::fs::write(&path, content).map_err(|e| failed(&path, &e))?;
        }
        Ok(())
    }

    /// Where the new contents are until they are in place.
    pub fn path(&self) -> PathBuf {
        self.inside("new")
    }

    fn inside(&self, name: &str) -> PathBuf {
        let work = self.work.as_ref().map_or(Path::new(""), TempDir::path);
        work.join(name)
    }

    fn swap(&mut self) -> Result<(), Error> {
        let has_old = self.target.symlink_metadata().is_ok();
        if has_old {
            let moved = std::fs::rename(&self.target, self.inside("old"));
            moved.map_err(|e| failed(&self.target, &e))?;
        }
        std::fs::rename(self.path(), &self.target).map_err(|e| {
            let e = failed(&self.target, &e);
            self.restore().err().unwrap_or(e)
        })
    }

    fn undo(&mut self) -> Result<(), Error> {
        let removed = std::fs::rename(&self.target, self.path());
        removed.map_err(|e| failed(&self.target, &e))?;
        self.restore()
    }

    fn restore(&mut self) -> Result<(), Error> {
        let old = self.inside("old");
        if !old.exists() {
            return Ok(());
        }
        std::fs::rename(&old, &self.target).map_err(|e| {
            // The only copy.
            if let Some(work) = &mut self.work {
                work.disable_cleanup(true);
            }
            let (target, old) = (self.target.display(), old.display());
            Error::Runtime(format!("{target}: {e}; its old contents are in {old}"))
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.work = None;
        // One that has something in it stays.
        for dir in &self.made {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

/// Replaces every target by its new contents. When one cannot be replaced, all stay as they were.
pub fn put_in_place(mut all: Vec<Staged>) -> Result<(), Error> {
    for i in 0..all.len() {
        if let Err(e) = all[i].swap() {
            for done in all[..i].iter_mut().rev() {
                done.undo()?;
            }
            return Err(e);
        }
    }
    Ok(())
}

fn failed(path: &Path, e: &std::io::Error) -> Error {
    Error::Runtime(format!("{}: {e}", path.display()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn files(text: &str) -> Files {
        [("a/b".to_owned(), text.into())].into()
    }

    #[test]
    fn a_failure_at_the_last_step_leaves_every_folder_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name).join("a/b")).unwrap();
        let stage = |text: &str| {
            let one = ["first", "second"].map(|n| Staged::write(&dir.path().join(n), &files(text)));
            one.into_iter().collect::<Result<Vec<_>, _>>().unwrap()
        };
        put_in_place(stage("old")).unwrap();
        let mut staged = stage("new");
        staged.push(Staged::write(&dir.path().join("made/x"), &files("new")).unwrap());
        std::fs::remove_dir_all(staged[1].path()).unwrap();
        assert!(put_in_place(staged).is_err());
        assert_eq!([read("first"), read("second")], ["old", "old"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        put_in_place(stage("new")).unwrap();
        assert_eq!([read("first"), read("second")], ["new", "new"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
```

Create `crates/lab/src/env.rs`:

```rust
//! `lab env new` and `lab env update`: the files that the agents of an environment share.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use granit_parser::{Event, Parser};
use runtime::commands::{print_note, print_result, there_are};
use runtime::config::{EnvironmentFile, GitopsTool, ToolEntry, ToolsFile, parse_yaml};
use runtime::tools::check_specs;
use runtime::{Error, Problem};

use crate::new::check_agent_name;
use crate::render::{self, Files};
use crate::stage::{Staged, put_in_place, read_folder};

const PLATFORM: &str = include_str!("../templates/deploy/platform.yaml");

/// One folder in `deploy/`.
pub struct Environment {
    pub name: String,
    pub dir: PathBuf,
    pub file: EnvironmentFile,
}

impl Environment {
    pub fn load(root: &Path, name: &str) -> Result<Self, Error> {
        let deploy = root.join("deploy");
        let dir = deploy.join(name);
        let known = check_name(name).is_ok() && is_environment(&dir);
        if !known {
            return Err(Error::Setup(format!(
                "no environment {name:?} in {}; {}",
                deploy.display(),
                there_are(names(root)?)
            )));
        }
        Ok(Self {
            name: name.to_owned(),
            file: EnvironmentFile::load(&dir.join("environment.yaml"))?,
            dir,
        })
    }

    /// The agents deployed there.
    pub fn agents(&self) -> Result<BTreeSet<String>, Error> {
        folders(&self.dir.join("agents"))
    }
}

/// The environments: the folders in `deploy/` with an `environment.yaml`.
pub fn names(root: &Path) -> Result<Vec<String>, Error> {
    let deploy = root.join("deploy");
    let mut names: Vec<_> = folders(&deploy)?.into_iter().collect();
    names.retain(|name| is_environment(&deploy.join(name)));
    Ok(names)
}

/// A broken link counts, so that the problem is named.
fn is_environment(dir: &Path) -> bool {
    dir.join("environment.yaml").symlink_metadata().is_ok()
}

/// The folders in `dir`, without hidden ones; none when there is no `dir`.
fn folders(dir: &Path) -> Result<BTreeSet<String>, Error> {
    let mut out = BTreeSet::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir).map_err(|e| Problem::new(dir, e))? {
            let entry = entry.map_err(|e| Problem::new(dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() && !name.starts_with('.') {
                out.insert(name);
            }
        }
    }
    Ok(out)
}

pub fn check_name(name: &str) -> Result<(), Error> {
    check_agent_name(name)
        .map_err(|e| Error::Setup(e.to_string().replacen("agent name", "environment name", 1)))
}

/// What `lab env new` writes to `environment.yaml`.
pub struct NewEnvironment {
    pub name: String,
    pub gitops: GitopsTool,
    pub repository: String,
    pub branch: String,
    pub path: String,
    pub namespace: Option<String>,
    pub image: String,
    pub prometheus: Option<String>,
    pub otlp_endpoint: Option<String>,
    pub canary: bool,
}

impl NewEnvironment {
    fn to_yaml(&self) -> String {
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        let tool = match self.gitops {
            GitopsTool::ArgoCd => "argo-cd",
            GitopsTool::Flux => "flux",
        };
        let namespace = self.namespace.clone();
        let namespace = namespace.unwrap_or_else(|| format!("agents-{}", self.name));
        let mut out = format!(
            "# Where the agents of this environment run. After a change, run `lab env update {}`.\ngitops: {tool}\nrepository: {}\nbranch: {}\n# The folder with models.yaml in the repository.\npath: {}\n",
            self.name,
            quoted(&self.repository),
            quoted(&self.branch),
            quoted(&self.path),
        );
        if self.gitops == GitopsTool::Flux {
            out += "# The Secret with the credentials for a private repository.\n# repository_secret: team-git\n";
        }
        out += &format!(
            "namespace: {}\n# From the release notes. `lab env update {} --image` changes it.\nimage: {}\n# Whether new versions start with a few pods, which are compared with the old ones.\ncanary: {}\n",
            quoted(&namespace),
            self.name,
            quoted(&self.image),
            self.canary,
        );
        if let Some(url) = &self.prometheus {
            out += &format!("prometheus: {}\n", quoted(url));
        }
        match &self.otlp_endpoint {
            Some(url) => {
                out += &format!("env:\n  OTEL_EXPORTER_OTLP_ENDPOINT: {}\n", quoted(url));
            }
            None => out += "env: {}\n",
        }
        out
    }
}

/// Creates `deploy/<env>/`, or leaves nothing.
pub fn new_environment(root: &Path, new: &NewEnvironment) -> Result<(), Error> {
    check_name(&new.name)?;
    let dir = root.join("deploy").join(&new.name);
    if dir.symlink_metadata().is_ok() {
        return Err(Error::Setup(format!("{} already exists", dir.display())));
    }
    let text = new.to_yaml();
    let file = EnvironmentFile::parse(&text).map_err(|e| {
        let options = "from the options --repository, --branch, --path, --namespace, --image, --prometheus and --otlp-endpoint";
        Error::Setup(format!("environment.yaml, {options}: {e}"))
    })?;
    let is_plain_http = file.repository.starts_with("http://");
    let env = Environment {
        name: new.name.clone(),
        dir: dir.clone(),
        file,
    };
    let mut files = team_files(root)?;
    files.insert("environment.yaml".to_owned(), text.into_bytes());
    let staged = Staged::write(&dir, &files)?;
    for (folder, files) in shared(&env, &BTreeSet::new()) {
        staged.add(folder, &files)?;
    }
    put_in_place(vec![staged])?;
    if is_plain_http {
        print_note(
            "warning: http:// sends the repository without encryption; use it only in tests",
        );
    }
    print_result(format_args!("created {}", dir.display()))?;
    print_result(format_args!(
        "next: set this environment's addresses in platform.yaml and tools.yaml there, let the operator apply setup/, then: lab deploy <agent> {}",
        new.name
    ))?;
    Ok(())
}

/// What `lab` writes besides the agents.
pub fn shared(env: &Environment, agents: &BTreeSet<String>) -> Vec<(&'static str, Files)> {
    let mut out = vec![("base", render::base(env)), ("setup", render::setup(env))];
    out.extend(render::gitops(env, agents).map(|files| ("gitops", files)));
    out
}

/// The team's `platform.yaml` and `tools.yaml` to start with, and the OpenAPI documents, which go to
/// `specs/`.
fn team_files(root: &Path) -> Result<Files, Error> {
    let read = |path: &Path| std::fs::read(path).map_err(|e| Problem::new(path, e));
    let mut out = Files::new();
    let platform = root.join("platform.yaml");
    let platform = match platform.symlink_metadata() {
        Ok(_) => read(&platform)?,
        Err(_) => PLATFORM.into(),
    };
    out.insert("platform.yaml".to_owned(), platform);

    let path = root.join("tools.yaml");
    let tools = ToolsFile::load(&path).map_err(Error::Invalid)?;
    let problems = check_specs(&tools, root);
    problems.into_result()?;
    let mut moved = BTreeMap::new();
    for spec in tools.tools.values().filter_map(|t| t.spec.as_ref()) {
        let content = read(&root.join(spec))?;
        let name = spec.file_name().and_then(|n| n.to_str());
        let name = name.ok_or_else(|| Problem::new(&path, "spec: must be UTF-8"))?;
        // Two documents can have the same name.
        let place = (1..)
            .map(|i| match i {
                1 => format!("specs/{name}"),
                i => format!("specs/{i}-{name}"),
            })
            .find(|place| out.get(place).is_none_or(|c| *c == content))
            .unwrap_or_default();
        moved.insert(spec.to_string_lossy().into_owned(), place.clone());
        out.insert(place, content);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| Problem::new(&path, e))?;
    let text = replace_values(&text, "spec", &moved);
    // Every tool must have the copy of its own document.
    let is_right = parse_yaml::<ToolsFile>(&text).is_ok_and(|copied| {
        tools.tools.iter().all(|(name, tool)| {
            let spec = |t: &ToolEntry| Some(t.spec.as_ref()?.to_string_lossy().into_owned());
            let want = spec(tool).and_then(|s| moved.get(&s).cloned());
            copied.tools.get(name).is_some_and(|t| spec(t) == want)
        })
    });
    if !is_right {
        let why = "spec: write each path as a plain value beside its key, so that it can be changed in the copy";
        return Err(Problem::new(&path, why).into());
    }
    out.insert("tools.yaml".to_owned(), text.into_bytes());
    Ok(out)
}

/// `text` with other values of `key`: `new` has them by the old ones. The rest, comments included,
/// stays.
fn replace_values(text: &str, key: &str, new: &BTreeMap<String, String>) -> String {
    let mut found: Vec<(Range<usize>, &String)> = Vec::new();
    let mut after_key = false;
    for (event, span) in Parser::new_from_str(text).map_while(Result::ok) {
        let value = match &event {
            Event::Comment(..) => continue,
            Event::Scalar(value, ..) => Some(value.as_ref()),
            _ => None,
        };
        if let Some(new) = value.filter(|_| after_key).and_then(|old| new.get(old)) {
            found.extend(span.byte_range().map(|range| (range, new)));
        }
        after_key = value == Some(key);
    }
    let mut out = text.to_owned();
    for (range, new) in found.into_iter().rev() {
        out.replace_range(range, &serde_json::Value::from(new.as_str()).to_string());
    }
    out
}

/// Writes `base/`, `setup/` and `gitops/` again, with another image when there is one.
pub fn update(root: &Path, name: &str, image: Option<&str>) -> Result<(), Error> {
    let mut env = Environment::load(root, name)?;
    let path = env.dir.join("environment.yaml");
    let mut staged = Vec::new();
    let mut text = None;
    if let Some(image) = image.filter(|i| *i != env.file.image) {
        let old = std::fs::read_to_string(&path).map_err(|e| Problem::new(&path, e))?;
        let image_of = [(env.file.image.clone(), image.to_owned())].into();
        let new = replace_values(&old, "image", &image_of);
        env.file =
            EnvironmentFile::parse(&new).map_err(|e| Error::Setup(format!("--image: {e}")))?;
        if env.file.image != image {
            let why =
                "image: write it as a plain value beside its key, so that `lab` can change it";
            return Err(Problem::new(&path, why).into());
        }
        text = Some((old, new));
    }
    let agents = env.agents()?;
    for agent in &agents {
        check_agent_name(agent)?;
    }
    let setup = env.dir.join("setup");
    let old_setup = match setup.is_dir() {
        true => read_folder(&setup)?,
        false => Files::new(),
    };
    let folders = shared(&env, &agents);
    let is_new_setup = folders
        .iter()
        .any(|(f, new)| *f == "setup" && *new != old_setup);
    for (folder, files) in &folders {
        staged.push(Staged::write(&env.dir.join(folder), files)?);
    }
    if let Some((_, new)) = &text {
        std::fs::write(&path, new).map_err(|e| Problem::new(&path, e))?;
    }
    if let Err(e) = put_in_place(staged) {
        if let Some((old, _)) = text {
            std::fs::write(&path, old).map_err(|e| Problem::new(&path, e))?;
        }
        return Err(e);
    }
    let gitops = env.dir.join("gitops");
    if env.file.gitops == GitopsTool::ArgoCd && gitops.is_dir() {
        std::fs::remove_dir_all(&gitops).map_err(|e| Problem::new(&gitops, e))?;
    }
    print_result(format_args!("updated {}", env.dir.display()))?;
    if is_new_setup {
        print_result(format_args!(
            "setup/ changed; the operator must apply it again: kubectl apply -k {}",
            setup.display()
        ))?;
    }
    let pattern = format!("path: \"{}\"", render::agents_pattern(&env));
    let old_list = old_setup.get("argo-cd.yaml");
    let old_list = old_list.map(|c| String::from_utf8_lossy(c).into_owned());
    if env.file.gitops == GitopsTool::ArgoCd && old_list.is_some_and(|t| !t.contains(&pattern)) {
        print_note(format_args!(
            "warning: `path` changed; Argo CD deletes every agent of this environment if {} does not match their folders in the repository when setup/ is applied",
            render::agents_pattern(&env)
        ));
    }
    Ok(())
}
```

- [ ] **Step 5: Add the commands and dependencies**

Change `crates/lab/src/main.rs`:

```diff
@@ -2,6 +2,7 @@
 
 mod chat;
 mod cluster;
+mod env;
 mod files;
 mod follow;
 mod job;
@@ -9,6 +10,8 @@ mod known;
 mod kubectl;
 mod new;
 mod prompt;
+mod render;
+mod stage;
 
 use std::io::IsTerminal as _;
 use std::net::SocketAddr;
@@ -16,11 +19,11 @@ use std::path::{Path, PathBuf};
 use std::process::ExitCode;
 use std::time::Duration;
 
-use clap::{Parser, Subcommand};
+use clap::{Parser, Subcommand, ValueEnum};
 use runtime::agent::{AgentBundle, LoadOptions};
 use runtime::chat::Chat;
 use runtime::commands::{ExperimentRun, print_note, print_result, shutdown_signal, there_are};
-use runtime::config::{ClusterFile, read_yaml};
+use runtime::config::{ClusterFile, GitopsTool, read_yaml};
 use runtime::experiment::git_state;
 use runtime::output::random_hex;
 use runtime::tools::EndpointKind;
@@ -28,6 +31,7 @@ use runtime::validate::validate;
 use runtime::{Error, commands};
 use tokio::io::BufReader;
 
+use crate::env::NewEnvironment;
 use crate::job::Submission;
 use crate::kubectl::Kubectl;
 
@@ -114,6 +118,11 @@ enum Command {
         #[command(flatten)]
         cluster: ClusterArgs,
     },
+    /// Manage environments: the Kubernetes files in deploy/ that agents share.
+    Env {
+        #[command(subcommand)]
+        command: EnvCommand,
+    },
     /// Manage prompts.
     Prompt {
         #[command(subcommand)]
@@ -137,6 +146,59 @@ impl ClusterArgs {
     }
 }
 
+#[derive(Clone, Copy, ValueEnum)]
+enum Gitops {
+    ArgoCd,
+    Flux,
+}
+
+#[derive(clap::Args)]
+struct NewEnv {
+    /// Its name, by the rule for agent names.
+    env: String,
+    /// The tool that brings what is merged to the cluster.
+    #[arg(long)]
+    gitops: Gitops,
+    /// The URL of this repository, as the cluster reaches it.
+    #[arg(long)]
+    repository: String,
+    /// The runner: <name>@sha256:<digest>, from the release notes.
+    #[arg(long)]
+    image: String,
+    /// The folder with models.yaml in the repository.
+    #[arg(long, default_value = ".")]
+    path: String,
+    /// The branch that is deployed.
+    #[arg(long, default_value = "main")]
+    branch: String,
+    /// The Kubernetes namespace [default: agents-<env>].
+    #[arg(long)]
+    namespace: Option<String>,
+    /// The URL of Prometheus, which decides on a canary.
+    #[arg(long, required_unless_present = "no_canary")]
+    prometheus: Option<String>,
+    /// The URL of the OpenTelemetry collector that agents send metrics to.
+    #[arg(long, required_unless_present = "no_canary")]
+    otlp_endpoint: Option<String>,
+    /// Replace pods one after the other as new ones get ready, without comparing them.
+    #[arg(long)]
+    no_canary: bool,
+}
+
+#[derive(Subcommand)]
+enum EnvCommand {
+    /// Create an environment in deploy/.
+    New(NewEnv),
+    /// Write base/, setup/ and gitops/ again, after a change to environment.yaml or a new `lab`.
+    Update {
+        /// The environment's folder in deploy/.
+        env: String,
+        /// Another runner: <name>@sha256:<digest>.
+        #[arg(long)]
+        image: Option<String>,
+    },
+}
+
 #[derive(Subcommand)]
 enum PromptCommand {
     /// Add a version of a prompt.
@@ -299,6 +361,33 @@ async fn run(command: Command) -> Result<u8, Error> {
             let kube = connect(&cluster_file(&root)?, &cluster).await?;
             cluster::stop(&kube, &job, cluster.limit()).await
         }
+        Command::Env {
+            command: EnvCommand::New(new),
+        } => {
+            let new = NewEnvironment {
+                name: new.env,
+                gitops: match new.gitops {
+                    Gitops::ArgoCd => GitopsTool::ArgoCd,
+                    Gitops::Flux => GitopsTool::Flux,
+                },
+                repository: new.repository,
+                branch: new.branch,
+                path: new.path,
+                namespace: new.namespace,
+                image: new.image,
+                prometheus: new.prometheus,
+                otlp_endpoint: new.otlp_endpoint,
+                canary: !new.no_canary,
+            };
+            env::new_environment(&root, &new)?;
+            Ok(0)
+        }
+        Command::Env {
+            command: EnvCommand::Update { env, image },
+        } => {
+            env::update(&root, &env, image.as_deref())?;
+            Ok(0)
+        }
         Command::Prompt {
             command:
                 PromptCommand::Save {
```

Change `crates/lab/Cargo.toml`:

```diff
@@ -15,7 +15,10 @@ base64.workspace = true
 clap.workspace = true
 granit-parser.workspace = true
 jiff.workspace = true
+serde.workspace = true
+serde-saphyr.workspace = true
 serde_json.workspace = true
+sha2.workspace = true
 tempfile.workspace = true
 tokio.workspace = true
 gadk-prompts.workspace = true
```

Change `Cargo.toml`:

```diff
@@ -55,7 +55,7 @@ parking_lot = "0.13.0"
 reqwest = { version = "0.13.5", default-features = false, features = ["rustls"] }
 serde = { version = "1.0.230", features = ["derive"] }
 serde_json = "1.0.157"
-serde-saphyr = { version = "2.1.1", default-features = false, features = ["deserialize"] }
+serde-saphyr = { version = "2.1.1", default-features = false, features = ["deserialize", "serialize"] }
 sha2 = "0.11.1"
 sqlx = { version = "0.9.1", default-features = false, features = ["runtime-tokio", "postgres"] }
 tempfile = "3.27.0"
```

- [ ] **Step 6: See the tests pass**

Run: `cargo test --package lab && cargo clippy --workspace --all-targets -- -D warnings`

Expected: PASS, `a_failure_at_the_last_step_leaves_every_folder_as_it_was` among them, without warnings.

- [ ] **Step 7: Commit**

```bash
cargo fmt --all
git add crates/lab Cargo.toml Cargo.lock
git commit -m "feat(lab): environments"
```

---

### Task 6: `lab deploy`

**Implements:** R4, R5, R6, R7, R8, R10, R12, R13, R14, R15, R16

**Files:**
- Create: `crates/lab/src/deploy.rs`
- Modify: `crates/lab/src/env.rs`
- Modify: `crates/lab/src/main.rs`
- Modify: `crates/lab/src/prompt.rs`
- Modify: `crates/lab/src/render.rs`
- Test: `crates/lab/tests/deploy.rs`

**Interfaces:**
- Consumes: `files::{places, check_size}` (Task 4); `env`, `render`, `stage` (Task 5); `Team::env_names`, `moved_agent_files`, `refuse_fake_models`, `required` (phase 1, Task 3); `AgentBundle::load`, `LoadOptions`, `validate`.
- Produces: `deploy::deploy(root, agent, env: &Environment, from: Option<&str>)`; `deploy::generate(env, agent, dir, files) -> Result<Files, Error>`; `deploy::check_copy(dir)`; `deploy::read_platform(path)`; `render::{Agent, agent, prompt_key, team_kustomization, PROMPTS, OWN_VARIABLES}`; `prompt::{merge, refuse_rollouts, Merged}`; `Environment::agent_files(agent)`

- [ ] **Step 1: Write the failing tests**

Change `crates/lab/tests/deploy.rs`:

```diff
@@ -10,6 +10,13 @@ use serde_json::Value;
 
 const IMAGE: &str =
     "r.example/runner@sha256:1111111111111111111111111111111111111111111111111111111111111111";
+const CANARY: [&str; 4] = [
+    "--prometheus",
+    "http://prometheus.monitoring:9090",
+    "--otlp-endpoint",
+    "http://collector.monitoring:4318",
+];
+
 /// Runs `lab` and returns its exit code, stdout and stderr.
 fn lab(dir: &Path, args: &[&str]) -> (i32, String, String) {
     let out = Command::new(env!("CARGO_BIN_EXE_lab"))
@@ -156,6 +163,40 @@ fn new_env(dir: &Path, name: &str, tool: &str, more: &[&str]) {
     ok(dir, &[&args, more].concat());
 }
 
+/// A team with `my-bot` in the environment `staging`, with Flux and a canary.
+fn deployed() -> tempfile::TempDir {
+    let dir = team();
+    new_env(dir.path(), "staging", "flux", &CANARY);
+    ok(dir.path(), &["deploy", "my-bot", "staging"]);
+    dir
+}
+
+const FILES: &str = "deploy/staging/agents/my-bot/files";
+
+/// The objects of a Kustomize folder by kind and name; `None` without kubectl on a laptop.
+fn render(dir: &Path) -> Option<BTreeMap<String, Value>> {
+    let out = Command::new("kubectl").arg("kustomize").arg(dir).output();
+    let out = match out {
+        Ok(out) => out,
+        Err(e) if std::env::var_os("CI").is_none() => {
+            eprintln!("not rendered, without kubectl: {e}");
+            return None;
+        }
+        Err(e) => panic!("kubectl: {e}"),
+    };
+    let err = String::from_utf8_lossy(&out.stderr);
+    assert!(out.status.success(), "{}: {err}", dir.display());
+    let text = String::from_utf8(out.stdout).unwrap();
+    let docs = text.split("\n---\n").filter(|d| !d.trim().is_empty());
+    let objects = docs.map(|doc| {
+        let object: Value = serde_saphyr::from_str(doc).unwrap();
+        let (kind, name) = (&object["kind"], &object["metadata"]["name"]);
+        let name = format!("{}/{}", kind.as_str().unwrap(), name.as_str().unwrap());
+        (name, object)
+    });
+    Some(objects.collect())
+}
+
 #[test]
 fn documents_with_one_name_stay_apart() {
     let dir = team();
@@ -177,6 +218,421 @@ fn documents_with_one_name_stay_apart() {
     }
 }
 
+/// Every name that `lab new` allows works, those of `lab`'s own files too.
+#[test]
+fn an_agent_can_have_the_name_of_a_file() {
+    let dir = deployed();
+    let p = dir.path();
+    for name in ["kustomization", "setup", "files"] {
+        std::fs::create_dir(p.join("agents").join(name)).unwrap();
+        for (path, text) in tree(&p.join("agents/my-bot")) {
+            let text = text.replace("name: my_bot", &format!("name: {name}"));
+            let text = text.replace("name: refunds", &format!("name: {name}_refunds"));
+            write(p, &format!("agents/{name}/{path}"), &text);
+        }
+        ok(p, &["deploy", name, "staging"]);
+    }
+    let Some(entries) = render(&p.join("deploy/staging/gitops")) else {
+        return;
+    };
+    let names: Vec<_> = entries.keys().map(String::as_str).collect();
+    let want =
+        ["files", "kustomization", "my-bot", "setup"].map(|n| format!("Kustomization/agent-{n}"));
+    assert_eq!(names, want);
+}
+
+#[test]
+fn an_agent_has_the_objects_and_settings_of_the_contract() {
+    let dir = deployed();
+    let Some(objects) = render(&dir.path().join("deploy/staging/agents/my-bot")) else {
+        return;
+    };
+    let names: Vec<_> = objects.keys().map(String::as_str).collect();
+    let files = names
+        .iter()
+        .find(|n| n.starts_with("ConfigMap/my-bot-files-"));
+    let files = *files.unwrap();
+    assert_eq!(
+        names,
+        [
+            "AnalysisTemplate/my-bot-canary",
+            files,
+            "ConfigMap/my-bot-prompts",
+            "NetworkPolicy/my-bot-agent",
+            "PodDisruptionBudget/my-bot-agent",
+            "Rollout/my-bot-agent",
+            "Service/my-bot-agent",
+            "ServiceAccount/my-bot-agent",
+        ]
+    );
+    for (name, object) in &objects {
+        assert_eq!(object["metadata"]["namespace"], "agents-staging", "{name}");
+    }
+    let meta = &objects[files]["metadata"];
+    assert_eq!(meta["labels"]["lab/files"], "hashed");
+    for (key, value) in [
+        ("argocd.argoproj.io/sync-options", "Prune=false"),
+        ("argocd.argoproj.io/compare-options", "IgnoreExtraneous"),
+        ("kustomize.toolkit.fluxcd.io/prune", "disabled"),
+    ] {
+        assert_eq!(meta["annotations"][key], value);
+    }
+    let prompts = &objects["ConfigMap/my-bot-prompts"];
+    assert!(prompts["metadata"]["annotations"].is_null());
+    assert!(prompts["data"]["billing.SLASH.refund.yaml"].is_string());
+
+    let spec = &objects["Rollout/my-bot-agent"]["spec"];
+    let pod = &spec["template"]["spec"];
+    let instance = |v: &Value| v["app.kubernetes.io/instance"] == "my-bot";
+    assert!(instance(&spec["selector"]["matchLabels"]));
+    assert!(instance(&spec["template"]["metadata"]["labels"]));
+    assert!(instance(
+        &objects["Service/my-bot-agent"]["spec"]["selector"]
+    ));
+    for (object, path) in [
+        ("PodDisruptionBudget/my-bot-agent", "selector"),
+        ("NetworkPolicy/my-bot-agent", "podSelector"),
+    ] {
+        assert!(
+            instance(&objects[object]["spec"][path]["matchLabels"]),
+            "{object}"
+        );
+    }
+    assert_eq!(spec["replicas"], 3);
+    assert_eq!(pod["serviceAccountName"], "my-bot-agent");
+    assert_eq!(pod["automountServiceAccountToken"], false);
+    assert_eq!(pod["terminationGracePeriodSeconds"], 315);
+    let sources = pod["volumes"][0]["projected"]["sources"]
+        .as_array()
+        .unwrap();
+    let maps: Vec<_> = sources.iter().map(|s| &s["configMap"]["name"]).collect();
+    assert_eq!(
+        maps,
+        [files.strip_prefix("ConfigMap/").unwrap(), "my-bot-prompts"]
+    );
+
+    // Each key as a reference, and no other.
+    let env = pod["containers"][0]["env"].as_array().unwrap();
+    let secrets = env.iter().filter_map(|e| {
+        let from = &e["valueFrom"]["secretKeyRef"];
+        assert!(from.is_null() || (from["name"] == "my-bot-keys" && from["key"] == e["name"]));
+        from["key"].as_str()
+    });
+    let want = [
+        "MAIN_KEY",
+        "ORDERS_TOKEN",
+        "SESSION_DATABASE_URL",
+        "SPARE_KEY",
+    ];
+    assert_eq!(secrets.collect::<Vec<_>>(), want);
+    assert!(
+        env.iter()
+            .any(|e| e["name"] == "OTEL_EXPORTER_OTLP_ENDPOINT")
+    );
+
+    let steps = spec["strategy"]["canary"]["steps"].as_array().unwrap();
+    assert_eq!(steps.len(), 6);
+    for step in [2, 5] {
+        let analysis = &steps[step]["analysis"];
+        assert_eq!(analysis["templates"][0]["templateName"], "my-bot-canary");
+        let args = analysis["args"].as_array().unwrap();
+        let names: Vec<_> = args.iter().map(|a| a["name"].as_str().unwrap()).collect();
+        assert_eq!(names, ["namespace", "new", "old", "agent"]);
+        assert_eq!(args[3]["value"], "my-bot");
+    }
+}
+
+#[test]
+fn the_team_can_change_replicas_resources_and_thresholds() {
+    let dir = deployed();
+    let p = dir.path();
+    let path = "deploy/staging/agents/my-bot/kustomization.yaml";
+    let text = read(p, path);
+    let (head, patches) = text.split_once("# patches:").unwrap();
+    let patches = format!("# patches:{patches}").replace("\n# ", "\n");
+    let patches = patches.trim_start_matches("# ");
+    let changed = patches
+        .replace("replicas, value: 3", "replicas, value: 5")
+        .replace("cpu: 250m", "cpu: 2")
+        .replace("args/0/value, value: \"20\"", "args/0/value, value: \"7\"");
+    write(p, path, &format!("{head}{changed}"));
+    let Some(objects) = render(&p.join("deploy/staging/agents/my-bot")) else {
+        return;
+    };
+    let spec = &objects["Rollout/my-bot-agent"]["spec"];
+    assert_eq!(spec["replicas"], 5);
+    let container = &spec["template"]["spec"]["containers"][0];
+    assert_eq!(container["resources"]["requests"]["cpu"], 2);
+    assert_eq!(container["securityContext"]["readOnlyRootFilesystem"], true);
+    let args = &objects["AnalysisTemplate/my-bot-canary"]["spec"]["args"];
+    assert_eq!(
+        (&args[0]["name"], &args[0]["value"]),
+        (&"min-runs".into(), &"7".into())
+    );
+    assert_eq!(args.as_array().unwrap().len(), 8);
+    // It stays as it is in every later deploy.
+    ok(p, &["deploy", "my-bot", "staging"]);
+    assert!(read(p, path).contains("replicas, value: 5"));
+}
+
+#[test]
+fn a_deploy_copies_what_the_pod_needs() {
+    let dir = deployed();
+    let p = dir.path();
+    let files = tree(&p.join(FILES));
+    let names: Vec<_> = files.keys().map(String::as_str).collect();
+    assert_eq!(
+        names,
+        [
+            "agent/agent.yaml",
+            "agent/deploy.yaml",
+            "agent/parts/refunds.yaml",
+            "agent/prompts/billing/refund.yaml",
+            "agent/prompts/main.yaml",
+            "kustomization.yaml",
+            "lab.json",
+            "models.yaml",
+            "patch.yaml",
+            "platform.yaml",
+            "specs/orders.yaml",
+            "tools.yaml",
+        ]
+    );
+    let tools = read(p, "deploy/staging/tools.yaml");
+    assert!(
+        tools.contains("spec: \"specs/orders.yaml\" # ours"),
+        "{tools}"
+    );
+    assert!(tools.starts_with("# The team's tools."), "{tools}");
+    assert!(
+        read(p, "deploy/staging/gitops/kustomization.yaml").contains("[\"agent-my-bot.yaml\"]")
+    );
+}
+
+#[test]
+fn production_gets_what_staging_has() {
+    let dir = deployed();
+    let p = dir.path();
+    new_env(p, "production", "flux", &CANARY);
+    edit(
+        p,
+        "deploy/production/platform.yaml",
+        "audience: a",
+        "audience: production",
+    );
+    // The source goes on; staging is what was tested.
+    edit(p, "agents/my-bot/agent.yaml", "model: main", "model: other");
+    edit(p, "models.yaml", "model: m,", "model: m2,");
+    write(
+        p,
+        "agents/my-bot/prompts/main.yaml",
+        &prompt("main", &["One.", "Two."]),
+    );
+    ok(p, &["deploy", "my-bot", "production", "--from", "staging"]);
+    let staging = tree(&p.join(FILES));
+    let production = tree(&p.join("deploy/production/agents/my-bot/files"));
+    for (path, text) in &staging {
+        let same = !["platform.yaml", "kustomization.yaml", "lab.json"].contains(&path.as_str());
+        assert_eq!(production[path] == *text, same, "{path}");
+    }
+    assert_eq!(staging.len(), production.len());
+    assert!(production["platform.yaml"].contains("production"));
+    assert!(production["lab.json"].contains("\"source\": \"staging\""));
+
+    // From itself, it gets only the environment's own files.
+    edit(
+        p,
+        "deploy/staging/platform.yaml",
+        "audience: a",
+        "audience: b",
+    );
+    ok(p, &["deploy", "my-bot", "staging", "--from", "staging"]);
+    let after = tree(&p.join(FILES));
+    assert!(after["platform.yaml"].contains("audience: b"));
+    assert_eq!(after["agent/agent.yaml"], staging["agent/agent.yaml"]);
+    assert_eq!(after["models.yaml"], staging["models.yaml"]);
+}
+
+#[test]
+fn prompts_keep_the_labels_of_the_environment() {
+    let dir = deployed();
+    let p = dir.path();
+    let source = "agents/my-bot/prompts/main.yaml";
+    let there = format!("{FILES}/agent/prompts/main.yaml");
+    let deploy = ["deploy", "my-bot", "staging"];
+    let mut text = prompt("main", &["One.", "Two."]);
+    text = text.replace("production: 1", "production: 2\n  beta: 2");
+    text += "rollouts: {production: {version: 1, percent: 10}}\n";
+    // Only the notes on version 1 change.
+    text = text.replacen("message: ''", "message: 'why'", 1);
+    write(p, source, &text);
+    let said = ok(p, &deploy);
+    assert!(
+        said.contains("prompt main: production is version 1, the newest is 2"),
+        "{said}"
+    );
+    let got = read(p, &there);
+    assert!(
+        got.contains("production: 1") && got.contains("beta: 2"),
+        "{got}"
+    );
+    assert!(got.contains("Two.") && !got.contains("rollouts"), "{got}");
+    assert!(!got.contains("why"), "{got}");
+
+    // A version never changes.
+    let before = tree(p);
+    write(p, source, &text.replace("template: One.", "template: Uno."));
+    let (code, _, err) = lab(p, &deploy);
+    assert!(code == 1 && err.contains("version 1 differs"), "{err}");
+    assert!(err.contains("agents/my-bot/prompts/main.yaml"), "{err}");
+    write(p, source, &text);
+    assert_eq!(tree(p), before);
+
+    // A prompt that is gone stays, because old pods may still read it.
+    std::fs::remove_file(p.join("agents/my-bot/prompts/billing/refund.yaml")).unwrap();
+    let parts = "agents/my-bot/parts/refunds.yaml";
+    edit(
+        p,
+        parts,
+        "instruction_prompt: billing/refund",
+        "instruction: Refund.",
+    );
+    let said = ok(p, &deploy);
+    assert!(said.contains("prompt billing/refund stays"), "{said}");
+    read(p, &format!("{FILES}/agent/prompts/billing/refund.yaml"));
+
+    new_env(p, "production", "flux", &CANARY);
+    let rollout = "\nrollouts: {production: {version: 1, percent: 10}}\n";
+    write(p, &there, &(read(p, &there) + rollout));
+    let (code, _, err) = lab(p, &deploy);
+    assert!(code == 1 && err.contains("rollouts:"), "{err}");
+    let promote = ["deploy", "my-bot", "production", "--from", "staging"];
+    let (code, _, err) = lab(p, &promote);
+    assert!(code == 1 && err.contains("rollouts:"), "{err}");
+    assert!(!p.join("deploy/production/agents").exists());
+}
+
+#[test]
+fn a_refused_deploy_changes_nothing() {
+    let big = format!("# {}\n", "x".repeat(1_000_001));
+    let many = prompt("main", &["One.", "x".repeat(930_000).as_str()]);
+    let agent = "agents/my-bot/agent.yaml";
+    let env = "deploy/staging";
+    let models = MODELS.replace("api_key_env: SPARE_KEY", "api_key_env: POD_NAME");
+    let endpoint = MODELS.replace("SPARE_KEY", "OTEL_EXPORTER_OTLP_ENDPOINT");
+    let scripted = "name: my_bot\nmodel: scripted\ninstruction: Hi.\n";
+    let fallback = "models:\n  main: {provider: fake, model: m, fallback: spare}\n  spare: {provider: fake, model: s}\n";
+    let platform = read(team().path(), "platform.yaml");
+    let port = format!("listen: 0.0.0.0:9000\n{platform}");
+    let outside = "tools:\n  orders: {type: openapi, spec: ../../documents/orders.yaml, endpoints: {live: 'https://o.example'}}\n";
+    for (path, text, want) in [
+        (agent.to_owned(), scripted, "\"scripted\" is fake"),
+        ("models.yaml".to_owned(), fallback, "is fake"),
+        ("agents/my-bot/big.txt".to_owned(), big.as_str(), "1000000"),
+        ("agents/my-bot/a=b".to_owned(), "", "'='"),
+        (
+            "agents/my-bot/prompts/main.yaml".to_owned(),
+            &many,
+            "900 KiB",
+        ),
+        (
+            format!("{env}/platform.yaml"),
+            &port,
+            "listen: must be 0.0.0.0:8080",
+        ),
+        (format!("{env}/platform.yaml"), "{}", "auth: is required"),
+        (
+            format!("{env}/tools.yaml"),
+            outside,
+            "outside the team folder",
+        ),
+        ("models.yaml".to_owned(), &models, "POD_NAME is a variable"),
+        ("models.yaml".to_owned(), &endpoint, "ENDPOINT is set twice"),
+    ] {
+        for first in [true, false] {
+            let dir = team();
+            let p = dir.path();
+            new_env(p, "staging", "flux", &CANARY);
+            if !first {
+                ok(p, &["deploy", "my-bot", "staging"]);
+            }
+            write(p, &path, text);
+            let before = tree(p);
+            let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
+            assert_eq!(code, 1, "{path}: {err}");
+            let shown = &err[..err.len().min(900)];
+            assert!(err.contains(want), "{path} lacks {want:?}: {shown}");
+            assert_eq!(tree(p), before, "{path}");
+            assert_eq!(p.join("deploy/staging/agents").exists(), !first, "{path}");
+        }
+    }
+}
+
+#[cfg(unix)]
+#[test]
+fn a_deploy_takes_no_file_from_elsewhere() {
+    use std::os::unix::fs::symlink;
+    let outside = tempfile::tempdir().unwrap();
+    write(outside.path(), "secret.txt", "s");
+    std::fs::write(outside.path().join("bytes"), [0xff, 0xfe]).unwrap();
+    let dir = deployed();
+    let p = dir.path();
+    let agent = p.join("agents/my-bot");
+    let before = tree(&p.join("deploy"));
+    for (link, target, want) in [
+        (
+            "notes.txt",
+            outside.path().join("secret.txt"),
+            "outside the team folder",
+        ),
+        ("notes.txt", agent.join(".notes"), "which is hidden"),
+        (
+            "parts/refunds.yaml",
+            agent.join("real.yaml"),
+            "has no links",
+        ),
+    ] {
+        let old = std::fs::read_to_string(agent.join(link)).ok();
+        write(&agent, "real.yaml", &read(&agent, "parts/refunds.yaml"));
+        let _ = std::fs::remove_file(agent.join(link));
+        symlink(&target, agent.join(link)).unwrap();
+        let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
+        assert!(code == 1 && err.contains(want), "{link}: {err}");
+        assert_eq!(tree(&p.join("deploy")), before);
+        std::fs::remove_file(agent.join(link)).unwrap();
+        std::fs::remove_file(agent.join("real.yaml")).unwrap();
+        if let Some(old) = old {
+            write(&agent, link, &old);
+        }
+    }
+    std::fs::copy(outside.path().join("bytes"), agent.join("bytes")).unwrap();
+    let (code, _, err) = lab(p, &["deploy", "my-bot", "staging"]);
+    assert!(code == 1 && err.contains("is not UTF-8"), "{err}");
+    assert_eq!(tree(&p.join("deploy")), before);
+}
+
+#[test]
+fn argo_cd_gets_a_warning_about_another_path() {
+    let dir = team();
+    let p = dir.path();
+    new_env(p, "staging", "argo-cd", &CANARY);
+    ok(p, &["deploy", "my-bot", "staging"]);
+    let update = ["env", "update", "staging"];
+    assert!(!ok(p, &update).contains("warning"));
+    edit(
+        p,
+        "deploy/staging/environment.yaml",
+        "path: \".\"",
+        "path: examples/team",
+    );
+    let said = ok(p, &update);
+    assert!(
+        said.contains("examples/team/deploy/staging/agents/*"),
+        "{said}"
+    );
+    assert!(!p.join("deploy/staging/gitops").exists());
+}
+
 #[test]
 fn a_new_environment_is_whole_or_absent() {
     let dir = team();
@@ -236,4 +692,7 @@ fn a_new_environment_is_whole_or_absent() {
     std::fs::remove_file(p.join("platform.yaml")).unwrap();
     new_env(p, "other", "argo-cd", &["--no-canary"]);
     assert!(read(p, "deploy/other/platform.yaml").contains("SESSION_DATABASE_URL"));
+    ok(p, &["validate"]);
+    assert_eq!(lab(p, &["deploy", "my-bot", "nope"]).0, 1);
+    assert_eq!(lab(p, &["deploy", "nope", "other"]).0, 1);
 }
```

- [ ] **Step 2: See them fail**

Run: `cargo test --package lab --test deploy`

Expected: FAIL: `unrecognized subcommand 'deploy'`.

- [ ] **Step 3: Render an agent**

Change `crates/lab/src/render.rs`:

```diff
@@ -10,6 +10,22 @@ use crate::env::Environment;
 /// Files by their path in a folder, with `/` between its parts.
 pub type Files = BTreeMap<String, Vec<u8>>;
 
+/// The prompts of an agent in the folder that its pods mount.
+pub const PROMPTS: &str = "agent/prompts/";
+/// The label with which the pods of an agent are found.
+const INSTANCE: &str = "app.kubernetes.io/instance";
+/// What the pods get in their environment besides keys and settings.
+pub const OWN_VARIABLES: [&str; 6] = [
+    "POD_NAME",
+    "POD_NAMESPACE",
+    "POD_AGENT",
+    "POD_HASH",
+    "AGENT_REVISION",
+    "OTEL_RESOURCE_ATTRIBUTES",
+];
+/// The analyses in `base/steps.yaml`.
+const ANALYSIS_STEPS: [usize; 2] = [2, 5];
+
 /// The template with the value of each `@@name@@`.
 fn fill(template: &str, values: &[(&str, &str)]) -> String {
     let parts = template.split("@@").enumerate();
@@ -149,3 +165,138 @@ pub fn gitops(env: &Environment, agents: &BTreeSet<String>) -> Option<Files> {
     }
     Some(out)
 }
+
+/// The team's own `kustomization.yaml` of an agent, to start with.
+pub fn team_kustomization(env: &Environment) -> String {
+    let mut out = include_str!("../templates/deploy/agent/team.yaml").to_owned();
+    if env.file.canary {
+        out.push_str(include_str!("../templates/deploy/agent/thresholds.yaml"));
+    }
+    out
+}
+
+/// What the Kubernetes files of an agent depend on.
+pub struct Agent<'a> {
+    pub name: &'a str,
+    /// The files that its pods mount.
+    pub files: &'a Files,
+    /// The variables it gets from its Secret.
+    pub keys: &'a BTreeSet<String>,
+    pub grace_seconds: u64,
+}
+
+/// The key of a prompt file in its ConfigMap, which cannot have a `/`. It does not depend on the
+/// other prompts: during a canary, old and new pods read the same ConfigMap.
+pub fn prompt_key(path: &str) -> Option<String> {
+    let name = path.strip_prefix(PROMPTS)?;
+    name.ends_with(".yaml")
+        .then(|| name.replace('/', ".SLASH."))
+}
+
+/// `kustomization.yaml` and `patch.yaml` in the agent's `files/`.
+pub fn agent(env: &Environment, agent: &Agent<'_>) -> Files {
+    let (mut plain, mut prompts) = (Vec::new(), Vec::new());
+    for path in agent.files.keys() {
+        match prompt_key(path) {
+            Some(key) => prompts.push((key, path)),
+            None => plain.push((format!("f{}", plain.len()), path)),
+        }
+    }
+    files([
+        (
+            "kustomization.yaml",
+            kustomization(env, agent.name, &plain, &prompts),
+        ),
+        ("patch.yaml", patch(env, agent, &plain, &prompts)),
+    ])
+}
+
+fn kustomization(
+    env: &Environment,
+    agent: &str,
+    plain: &[(String, &String)],
+    prompts: &[(String, &String)],
+) -> String {
+    let labels = json!({ INSTANCE: agent });
+    let select = |kind: &str, path: &str, value: &Value| {
+        let patch = json!([{"op": "replace", "path": path, "value": value}]);
+        format!("  - target: {{ kind: {kind} }}\n    patch: '{patch}'\n")
+    };
+    let of_pods = json!({ "matchLabels": labels });
+    let selectors = [
+        select("Service", "/spec/selector", &labels),
+        select("PodDisruptionBudget", "/spec/selector", &of_pods),
+        select("NetworkPolicy", "/spec/podSelector", &of_pods),
+    ]
+    .concat();
+    let list = |files: &[(String, &String)]| -> String {
+        let line = |(key, path): &(String, &String)| {
+            format!("      - {}\n", quoted(&format!("{key}={path}")))
+        };
+        files.iter().map(line).collect()
+    };
+    let prompts = match prompts {
+        [] => String::new(),
+        some => format!(
+            "  # Its name stays the same, so that a change reaches running pods.\n  - name: prompts\n    options: {{ disableNameSuffixHash: true }}\n    files:\n{}",
+            list(some)
+        ),
+    };
+    fill(
+        include_str!("../templates/deploy/agent/files.yaml"),
+        &[
+            ("namespace", &quoted(&env.file.namespace)),
+            ("agent", agent),
+            ("selectors", &selectors),
+            ("files", &list(plain)),
+            ("prompts", &prompts),
+        ],
+    )
+}
+
+fn patch(
+    env: &Environment,
+    agent: &Agent<'_>,
+    plain: &[(String, &String)],
+    prompts: &[(String, &String)],
+) -> String {
+    let labels = json!({ INSTANCE: agent.name });
+    let op = |op: &str, path: &str, value: &Value| {
+        format!("- {{ op: {op}, path: {path}, value: {value} }}\n")
+    };
+    let pod = "/spec/template/spec";
+    let mut out = "# Written by `lab`. Change the agent and deploy it again instead.\n".to_owned();
+    out += &op("replace", "/spec/selector/matchLabels", &labels);
+    out += &op("replace", "/spec/template/metadata/labels", &labels);
+    let spread = format!("{pod}/topologySpreadConstraints/0/labelSelector/matchLabels");
+    out += &op("replace", &spread, &labels);
+    let grace = format!("{pod}/terminationGracePeriodSeconds");
+    out += &op("add", &grace, &agent.grace_seconds.into());
+    let secret = format!("{}-keys", agent.name);
+    for key in agent.keys {
+        let from = json!({"secretKeyRef": {"name": secret, "key": key}});
+        let variable = json!({"name": key, "valueFrom": from});
+        out += &op("add", &format!("{pod}/containers/0/env/-"), &variable);
+    }
+    if env.file.canary {
+        for step in ANALYSIS_STEPS {
+            let path = format!("/spec/strategy/canary/steps/{step}/analysis/args/-");
+            out += &op("add", &path, &json!({"name": "agent", "value": agent.name}));
+        }
+    }
+    out += &format!(
+        "- op: add\n  path: {pod}/volumes\n  value:\n    - name: team\n      projected:\n        sources:\n"
+    );
+    for (name, files) in [("files", plain), ("prompts", prompts)] {
+        if files.is_empty() {
+            continue;
+        }
+        out +=
+            &format!("          - configMap:\n              name: {name}\n              items:\n");
+        for (key, path) in files {
+            let item = json!({"key": key, "path": path});
+            out += &format!("                - {item}\n");
+        }
+    }
+    out
+}
```

Change `crates/lab/src/env.rs`:

```diff
@@ -46,6 +46,19 @@ impl Environment {
     pub fn agents(&self) -> Result<BTreeSet<String>, Error> {
         folders(&self.dir.join("agents"))
     }
+
+    /// The `files/` of an agent that is deployed there.
+    pub fn agent_files(&self, agent: &str) -> Result<PathBuf, Error> {
+        let dir = self.dir.join("agents").join(agent).join("files");
+        if check_agent_name(agent).is_ok() && dir.is_dir() {
+            return Ok(dir);
+        }
+        let names = there_are(self.agents()?.into_iter().collect());
+        Err(Error::Setup(format!(
+            "no agent {agent:?} in the environment {}; {names}",
+            self.name
+        )))
+    }
 }
 
 /// The environments: the folders in `deploy/` with an `environment.yaml`.
```

- [ ] **Step 4: Merge prompts**

Change `crates/lab/src/prompt.rs`:

```diff
@@ -1,12 +1,16 @@
-//! `lab prompt save`.
+//! `lab prompt save`, and the prompts of a deploy.
 
+use std::collections::{BTreeMap, BTreeSet};
 use std::path::Path;
 
-use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _, validate_name};
+use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _, PromptVersion, validate_name};
 use granit_parser::{Event, Parser};
 use runtime::commands::{print_note, print_result};
-use runtime::config::{PromptDoc, check_names};
-use runtime::{Error, Problem};
+use runtime::config::{PromptDoc, check_names, parse_yaml};
+use runtime::{Error, Problem, Problems};
+use serde::{Deserialize, Serialize};
+
+use crate::render::{Files, PROMPTS};
 
 /// Adds the text in `file` as a version of `prompt` in the agent's folder `dir`.
 pub async fn save(
@@ -88,6 +92,138 @@ pub async fn save(
     Ok(())
 }
 
+/// A prompt file in an environment, in the form in which gadk writes it. It has no `rollouts`:
+/// until a later version of the platform handles them, an environment must not have any.
+#[derive(Clone, Serialize, Deserialize)]
+struct PromptFile {
+    name: String,
+    #[serde(default)]
+    labels: BTreeMap<String, u32>,
+    #[serde(default)]
+    versions: Vec<PromptVersion>,
+}
+
+impl PromptFile {
+    /// `path` names the file in a message.
+    fn parse(path: &Path, content: &[u8]) -> Result<Self, Problem> {
+        let bad = |e: &dyn std::fmt::Display| Problem::new(path, e);
+        let text = std::str::from_utf8(content).map_err(|e| bad(&e))?;
+        parse_yaml(text).map_err(|e| bad(&e))
+    }
+
+    fn to_yaml(&self) -> Result<Vec<u8>, Error> {
+        let text = serde_saphyr::to_string(self).map_err(Error::runtime)?;
+        Ok(text.into_bytes())
+    }
+
+    fn newest(&self) -> Option<u32> {
+        self.versions.last().map(|v| v.version)
+    }
+}
+
+/// Refuses `rollouts` in a prompt file of an environment.
+pub fn refuse_rollouts(path: &Path, content: &[u8]) -> Result<(), Problem> {
+    let text = String::from_utf8_lossy(content);
+    let doc: PromptDoc = parse_yaml(&text).map_err(|e| Problem::new(path, e))?;
+    if doc.rollouts.is_empty() {
+        return Ok(());
+    }
+    let why = "rollouts: an environment cannot have any yet; remove the key";
+    Err(Problem::new(path, why))
+}
+
+/// The prompts of a deploy, and what to tell about them.
+pub struct Merged {
+    pub files: Files,
+    pub notes: Vec<String>,
+}
+
+/// Adds the versions in `source` to the prompt files that the environment has in `current`, whose
+/// labels stay. Both are by the place in `files/`, and come with the agent folder they are in, for
+/// messages.
+pub fn merge(
+    (source_dir, source): (&Path, &Files),
+    (current_dir, current): (&Path, &Files),
+) -> Result<Merged, Error> {
+    let mut out = Merged {
+        files: Files::new(),
+        notes: Vec::new(),
+    };
+    let mut problems = Problems::default();
+    for place in source.keys().chain(current.keys()).collect::<BTreeSet<_>>() {
+        let new = source.get(place);
+        let old = current.get(place);
+        let below = place.strip_prefix("agent/").unwrap_or(place);
+        let (new_path, old_path) = (source_dir.join(below), current_dir.join(below));
+        let new = new.map(|c| PromptFile::parse(&new_path, c)).transpose()?;
+        let old = match old {
+            Some(content) => {
+                refuse_rollouts(&old_path, content)?;
+                Some(PromptFile::parse(&old_path, content)?)
+            }
+            None => None,
+        };
+        let name = place.strip_prefix(PROMPTS).unwrap_or(place);
+        let name = name.trim_end_matches(".yaml");
+        let merged = match (new, old) {
+            (Some(new), None) => new,
+            (Some(new), Some(old)) => {
+                let mut changed = Vec::new();
+                let merged = merge_one(new, old, &mut changed);
+                for version in changed {
+                    let why = format!(
+                        "version {version} differs from the one in the environment, and versions never change; save the text as a new version"
+                    );
+                    problems.push(&new_path, why);
+                }
+                merged
+            }
+            (None, Some(old)) => {
+                out.notes.push(format!(
+                    "prompt {name} stays in the environment, although the agent no longer has it"
+                ));
+                old
+            }
+            (None, None) => continue,
+        };
+        if let (Some(live), Some(newest)) = (merged.labels.get("production"), merged.newest())
+            && *live != newest
+        {
+            out.notes.push(format!(
+                "prompt {name}: production is version {live}, the newest is {newest}"
+            ));
+        }
+        out.files.insert(place.clone(), merged.to_yaml()?);
+    }
+    problems.into_result()?;
+    Ok(out)
+}
+
+/// `old` with the versions and labels that only `new` has. Puts the versions with another text or
+/// config into `changed`.
+fn merge_one(new: PromptFile, old: PromptFile, changed: &mut Vec<u32>) -> PromptFile {
+    let mut versions: BTreeMap<u32, PromptVersion> =
+        old.versions.into_iter().map(|v| (v.version, v)).collect();
+    for version in new.versions {
+        match versions.get(&version.version) {
+            Some(v) if v.template != version.template || v.config != version.config => {
+                changed.push(version.version);
+            }
+            Some(_) => {}
+            None => {
+                versions.insert(version.version, version);
+            }
+        }
+    }
+    let mut labels = new.labels;
+    labels.extend(old.labels);
+    PromptFile {
+        name: old.name,
+        labels,
+        versions: versions.into_values().collect(),
+    }
+}
+
 /// `s` as one word of a shell command.
 fn shell_word(s: &str) -> String {
     let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./".contains(&b);
```

- [ ] **Step 5: Write the deploy and its command**

Create `crates/lab/src/deploy.rs`:

```rust
//! `lab deploy`: an agent's files for an environment.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use runtime::agent::{AgentBundle, LoadOptions};
use runtime::commands::{load_team, print_note, print_result, refuse_fake_models, required};
use runtime::config::{PlatformFile, ToolsFile, read_yaml};
use runtime::experiment::moved_agent_files;
use runtime::inputs::folder_files;
use runtime::tools::EndpointKind;
use runtime::validate::validate;
use runtime::{Error, Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::env::{Environment, shared};
use crate::files::{check_size, places};
use crate::prompt::{self, Merged};
use crate::render::{self, Files, OWN_VARIABLES, prompt_key};
use crate::stage::{Staged, put_in_place, read_folder};

/// What `lab` knows about an agent's `files/`, which holds this file.
const RECORD: &str = "lab.json";
/// What pods mount, and what is only for Kustomize.
const GENERATED: [&str; 3] = ["kustomization.yaml", "patch.yaml", RECORD];
/// A key of a ConfigMap has at most this many characters.
const MAX_KEY: usize = 253;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// The version of `lab`.
    lab: String,
    /// `agents`, or the environment the files came from.
    source: String,
    /// The SHA-256 of every other file.
    files: BTreeMap<String, String>,
}

/// Where the files of a deploy come from.
struct Source {
    name: String,
    /// The folder that the files may not leave.
    root: PathBuf,
    /// The agent folder, relative to `root`.
    agent: String,
}

/// Writes the agent's files to the environment, from `agents/` or from another environment.
pub async fn deploy(
    root: &Path,
    agent: &str,
    env: &Environment,
    from: Option<&str>,
) -> Result<(), Error> {
    let source = match from {
        None => Source {
            name: "agents".to_owned(),
            root: root.to_path_buf(),
            agent: format!("agents/{agent}"),
        },
        Some(other) => Source {
            name: other.to_owned(),
            root: Environment::load(root, other)?.agent_files(agent)?,
            agent: "agent".to_owned(),
        },
    };
    let own = env.dir.join("agents").join(agent);
    let target = own.join("files");
    let is_first = own.symlink_metadata().is_err();
    if !is_first && !own.join("kustomization.yaml").is_file() {
        return Err(Error::Setup(format!(
            "{} has no kustomization.yaml, which is the team's; get it back from Git, or remove the folder to deploy anew",
            own.display()
        )));
    }

    let mut files = collect(&source, env).await?;
    let new = split_prompts(&mut files);
    if from.is_some() {
        for (place, content) in &new {
            prompt::refuse_rollouts(&source.root.join(place), content)?;
        }
    }
    let mut current = match target.is_dir() {
        true => read_folder(&target)?,
        false => Files::new(),
    };
    let current = split_prompts(&mut current);
    let Merged {
        files: prompts,
        notes,
    } = prompt::merge(
        (&source.root.join(&source.agent), &new),
        (&target.join("agent"), &current),
    )?;
    check(&files, &prompts, &own)?;
    files.extend(prompts);

    // The first deploy makes the whole folder, a later one only `files/`.
    let (staged, below) = match is_first {
        true => {
            let own_file = render::team_kustomization(env).into_bytes();
            let first = [("kustomization.yaml".to_owned(), own_file)].into();
            (Staged::write(&own, &first)?, "files")
        }
        false => (Staged::write(&target, &Files::new())?, ""),
    };
    staged.add(below, &files)?;
    let copy = staged.path().join(below);
    let elsewhere = |e: Error| match e {
        Error::Runtime(_) => e,
        e => Error::Setup(format!("the files do not work in the environment: {e}")),
    };
    check_copy(&copy).await.map_err(elsewhere)?;
    let mut generated = generate(env, agent, &copy, &files)
        .await
        .map_err(elsewhere)?;
    let sums = files.iter().chain(&generated);
    let record = Record {
        lab: env!("CARGO_PKG_VERSION").to_owned(),
        source: source.name,
        files: sums.map(|(p, c)| (p.clone(), sha256(c))).collect(),
    };
    generated.insert(RECORD.to_owned(), to_json(&record)?);
    staged.add(below, &generated)?;

    let mut all = vec![staged];
    let mut agents = env.agents()?;
    agents.insert(agent.to_owned());
    for (folder, files) in shared(env, &agents) {
        if folder == "gitops" {
            all.push(Staged::write(&env.dir.join(folder), &files)?);
        }
    }
    put_in_place(all)?;
    print_result(format_args!("wrote {}", target.display()))?;
    for note in notes {
        print_note(note);
    }
    print_result("next: commit it and open a pull request")?;
    Ok(())
}

/// The agent's files, `models.yaml`, and the environment's `platform.yaml`, `tools.yaml` and OpenAPI
/// documents, by their place in `files/`. The agent works with them where they are.
async fn collect(source: &Source, env: &Environment) -> Result<Files, Error> {
    let models = source.root.join("models.yaml");
    let tools = env.dir.join("tools.yaml");
    let dir = source.root.join(&source.agent);
    let team = load_team(&models, &tools)?;
    AgentBundle::load(&dir, &team, &stand_ins()).await?;
    let read = |path: PathBuf| match std::fs::read(&path) {
        Ok(content) => Ok((path, content)),
        Err(e) => Err(Problem::new(&path, e)),
    };

    let skipped = ["evals", "experiments"].map(|n| dir.join(n).canonicalize());
    let skipped: Vec<PathBuf> = skipped.into_iter().flatten().collect();
    let mut found = Vec::new();
    for (_, path) in folder_files("agent", &dir, &skipped)? {
        found.push(read(path)?);
    }
    found.push(read(models)?);
    let moved = moved_agent_files(&dir, [&PathBuf::from("agent.yaml")])?;
    let prefix = format!("{}/", source.agent);
    let mut files: Files = places(&source.root, found, moved)?
        .into_iter()
        .map(|(place, content)| match place.strip_prefix(&prefix) {
            Some(rest) => (format!("agent/{rest}"), content),
            None => (place, content),
        })
        .collect();

    let mut found = vec![read(env.dir.join("platform.yaml"))?, read(tools.clone())?];
    let file = ToolsFile::load(&tools).map_err(Error::Invalid)?;
    for spec in file.tools.values().filter_map(|t| t.spec.as_ref()) {
        found.push(read(env.dir.join(spec))?);
    }
    for (place, content) in places(&env.dir, found, BTreeMap::new())? {
        if GENERATED.contains(&place.as_str()) || files.contains_key(&place) {
            let path = env.dir.join(&place);
            let why = "an agent's files already have this name; move it to specs/";
            return Err(Problem::new(path, why).into());
        }
        files.insert(place, content);
    }
    Ok(files)
}

fn stand_ins() -> LoadOptions {
    LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(EndpointKind::Live)
    }
}

/// Takes the prompt files out of `files`.
fn split_prompts(files: &mut Files) -> Files {
    let (prompts, rest) = std::mem::take(files)
        .into_iter()
        .partition(|(place, _)| prompt_key(place).is_some());
    *files = rest;
    prompts
}

/// What Kustomize and ConfigMaps can hold.
fn check(files: &Files, prompts: &Files, own: &Path) -> Result<(), Error> {
    check_size(files)?;
    let mut problems = Problems::default();
    for (place, content) in files.iter().chain(prompts) {
        let path = own.join("files").join(place);
        if std::str::from_utf8(content).is_err() {
            problems.push(&path, "is not UTF-8 text, and only text can be deployed");
        }
        if place.contains('=') {
            problems.push(&path, "Kustomize does not take a '=' in the name of a file");
        }
        if prompt_key(place).is_some_and(|key| key.len() > MAX_KEY) {
            problems.push(&path, "the prompt's name is too long for a ConfigMap");
        }
    }
    problems.into_result()
}

/// Checks an agent's `files/` as the pod will find them.
pub async fn check_copy(dir: &Path) -> Result<(), Error> {
    let agent = [dir.join("agent")];
    validate(&dir.join("models.yaml"), &dir.join("tools.yaml"), &agent).await
}

/// `kustomization.yaml` and `patch.yaml` for the files in `dir`, which are `files`. Refuses what
/// `runner serve` would refuse in the pod.
pub async fn generate(
    env: &Environment,
    agent: &str,
    dir: &Path,
    files: &Files,
) -> Result<Files, Error> {
    let team = load_team(&dir.join("models.yaml"), &dir.join("tools.yaml"))?;
    let folder = dir.join("agent");
    let bundle = AgentBundle::load(&folder, &team, &stand_ins()).await?;
    refuse_fake_models(&team, &folder, EndpointKind::Live).await?;
    let path = dir.join("platform.yaml");
    let platform = read_platform(&path)?;
    let mut keys = team.env_names(&bundle.models, &bundle.tools);
    let (_, sessions) = required(&path, &platform)?;
    keys.insert(sessions.url_env.clone());
    check_variables(env, &keys)?;
    let agent = render::Agent {
        name: agent,
        files,
        keys: &keys,
        grace_seconds: platform.drain_delay_seconds + platform.drain_timeout_seconds + 10,
    };
    Ok(render::agent(env, &agent))
}

/// Reads an environment's `platform.yaml`, which must fit the pods.
pub fn read_platform(path: &Path) -> Result<PlatformFile, Error> {
    let file: PlatformFile = read_yaml(path)?;
    required(path, &file)?;
    if file.listen != SocketAddr::from(([0, 0, 0, 0], 8080)) {
        let why = "listen: must be 0.0.0.0:8080, where the pod's probes and its Service look";
        return Err(Problem::new(path, why).into());
    }
    Ok(file)
}

/// Kubernetes takes the last value of a variable that is there twice.
fn check_variables(env: &Environment, keys: &BTreeSet<String>) -> Result<(), Error> {
    let mut twice = Vec::new();
    for key in keys {
        if env.file.env.contains_key(key) {
            twice.push(format!(
                "{key} is set twice: as a key in models.yaml, tools.yaml or platform.yaml and in `env` in environment.yaml"
            ));
        } else if OWN_VARIABLES.contains(&key.as_str()) {
            twice.push(format!("{key} is a variable that the platform sets itself"));
        }
    }
    if twice.is_empty() {
        return Ok(());
    }
    Err(Error::Setup(twice.join("\n")))
}

fn to_json(record: &Record) -> Result<Vec<u8>, Error> {
    let mut text = serde_json::to_vec_pretty(record).map_err(Error::runtime)?;
    text.push(b'\n');
    Ok(text)
}

fn sha256(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
```

Change `crates/lab/src/main.rs`:

```diff
@@ -2,6 +2,7 @@
 
 mod chat;
 mod cluster;
+mod deploy;
 mod env;
 mod files;
 mod follow;
@@ -31,7 +32,7 @@ use runtime::validate::validate;
 use runtime::{Error, commands};
 use tokio::io::BufReader;
 
-use crate::env::NewEnvironment;
+use crate::env::{Environment, NewEnvironment};
 use crate::job::Submission;
 use crate::kubectl::Kubectl;
 
@@ -123,6 +124,17 @@ enum Command {
         #[command(subcommand)]
         command: EnvCommand,
     },
+    /// Write an agent's files for an environment to deploy/. Nothing reaches the cluster until they
+    /// are merged.
+    Deploy {
+        /// The agent's folder in agents/.
+        agent: String,
+        /// The environment's folder in deploy/.
+        env: String,
+        /// Take the agent as it is in this environment, for example to promote it from staging.
+        #[arg(long)]
+        from: Option<String>,
+    },
     /// Manage prompts.
     Prompt {
         #[command(subcommand)]
@@ -388,6 +400,14 @@ async fn run(command: Command) -> Result<u8, Error> {
             env::update(&root, &env, image.as_deref())?;
             Ok(0)
         }
+        Command::Deploy { agent, env, from } => {
+            if from.is_none() {
+                agent_dir(&root, &agent)?;
+            }
+            let env = Environment::load(&root, &env)?;
+            deploy::deploy(&root, &agent, &env, from.as_deref()).await?;
+            Ok(0)
+        }
         Command::Prompt {
             command:
                 PromptCommand::Save {
```

- [ ] **Step 6: See the tests pass**

Run: `cargo test --package lab && cargo clippy --workspace --all-targets -- -D warnings`

Expected: PASS, without warnings.

- [ ] **Step 7: Commit**

```bash
cargo fmt --all
git add crates/lab
git commit -m "feat(lab): deploy an agent to an environment"
```

---

### Task 7: `lab prompt use`

**Implements:** R9, R13

**Files:**
- Modify: `crates/lab/src/deploy.rs`
- Modify: `crates/lab/src/main.rs`
- Modify: `crates/lab/src/prompt.rs`
- Test: `crates/lab/tests/deploy.rs`

**Interfaces:**
- Consumes: `prompt::PromptFile`, `Environment::agent_files`, `stage::read_folder`, `deploy::{Record, sha256, to_json}` (Tasks 5 and 6).
- Produces: `prompt::use_version(env: &Environment, agent: &str, prompt: &str, version: u32) -> Result<(), Error>`; `deploy::check_sums(dir: &Path, files: &Files) -> Problems`; `deploy::set_sum(dir, files, place, content) -> Result<(), Error>`.

- [ ] **Step 1: Write the failing tests**

The second one also shows which changes start new pods.

Change `crates/lab/tests/deploy.rs`:

```diff
@@ -197,6 +197,10 @@ fn render(dir: &Path) -> Option<BTreeMap<String, Value>> {
     Some(objects.collect())
 }
 
+fn rollout(dir: &Path) -> Option<Value> {
+    render(&dir.join("deploy/staging/agents/my-bot"))?.remove("Rollout/my-bot-agent")
+}
+
 #[test]
 fn documents_with_one_name_stay_apart() {
     let dir = team();
@@ -375,6 +379,82 @@ fn the_team_can_change_replicas_resources_and_thresholds() {
     assert!(read(p, path).contains("replicas, value: 5"));
 }
 
+#[test]
+fn everything_but_a_prompt_version_starts_new_pods() {
+    let dir = deployed();
+    let p = dir.path();
+    let template = || rollout(p).map(|r| r["spec"]["template"].clone());
+    let Some(mut before) = template() else { return };
+    let deploy = ["deploy", "my-bot", "staging"];
+    let update = ["env", "update", "staging"];
+    let other = IMAGE.replace('1', "2");
+    for (path, from, to, command, is_new) in [
+        (
+            "agents/my-bot/agent.yaml",
+            "model: main",
+            "model: spare",
+            &deploy[..],
+            true,
+        ),
+        (
+            "agents/my-bot/deploy.yaml",
+            "calls: 5",
+            "calls: 6",
+            &deploy,
+            true,
+        ),
+        ("models.yaml", "model: m,", "model: m2,", &deploy, true),
+        (
+            "deploy/staging/platform.yaml",
+            "auth:",
+            "drain_delay_seconds: 9\nauth:",
+            &deploy,
+            true,
+        ),
+        (
+            "deploy/staging/environment.yaml",
+            "collector.",
+            "other.",
+            &update,
+            true,
+        ),
+        (
+            "deploy/staging/environment.yaml",
+            IMAGE,
+            &other,
+            &update,
+            true,
+        ),
+        (
+            "agents/my-bot/prompts/main.yaml",
+            "template: One.",
+            "template: One.",
+            &deploy,
+            false,
+        ),
+    ] {
+        edit(p, path, from, to);
+        ok(p, command);
+        let after = template().unwrap();
+        assert_eq!(after != before, is_new, "{path}");
+        before = after;
+    }
+    write(
+        p,
+        "agents/my-bot/prompts/main.yaml",
+        &prompt("main", &["One.", "Two."]),
+    );
+    ok(p, &deploy);
+    assert!(read(p, &format!("{FILES}/agent/prompts/main.yaml")).contains("Two."));
+    assert_eq!(template().unwrap(), before);
+    ok(
+        p,
+        &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
+    );
+    assert_eq!(template().unwrap(), before);
+    ok(p, &["validate"]);
+}
+
 #[test]
 fn a_deploy_copies_what_the_pod_needs() {
     let dir = deployed();
@@ -512,6 +592,42 @@ fn prompts_keep_the_labels_of_the_environment() {
     assert!(!p.join("deploy/production/agents").exists());
 }
 
+#[test]
+fn prompt_use_moves_only_the_production_label() {
+    let dir = team();
+    let p = dir.path();
+    new_env(p, "staging", "flux", &CANARY);
+    let two = prompt("main", &["One.", "Two."]);
+    write(p, "agents/my-bot/prompts/main.yaml", &two);
+    ok(p, &["deploy", "my-bot", "staging"]);
+    let there = format!("{FILES}/agent/prompts/main.yaml");
+    let old = read(p, &there);
+    let said = ok(
+        p,
+        &["prompt", "use", "my-bot", "main", "2", "--in", "staging"],
+    );
+    assert!(
+        said.contains("production is now version 2 in staging, before version 1"),
+        "{said}"
+    );
+    assert_eq!(
+        read(p, &there),
+        old.replace("production: 1", "production: 2")
+    );
+    ok(p, &["validate"]);
+    for (args, want) in [
+        (["my-bot", "main", "3"], "no version 3; there are: 1, 2"),
+        (["my-bot", "nope", "1"], "there are: billing/refund, main"),
+        (["nope", "main", "1"], "there are: my-bot"),
+    ] {
+        let (code, _, err) = lab(
+            p,
+            &[&["prompt", "use"], &args[..], &["--in", "staging"]].concat(),
+        );
+        assert!(code == 1 && err.contains(want), "{args:?}: {err}");
+    }
+}
+
 #[test]
 fn a_refused_deploy_changes_nothing() {
     let big = format!("# {}\n", "x".repeat(1_000_001));
```

- [ ] **Step 2: See them fail**

Run: `cargo test --package lab --test deploy prompt`

Expected: FAIL: `unrecognized subcommand 'use'`.

- [ ] **Step 3: Write the command**

Change `crates/lab/src/deploy.rs`:

```diff
@@ -287,6 +287,41 @@ fn check_variables(env: &Environment, keys: &BTreeSet<String>) -> Result<(), Err
     Err(Error::Setup(twice.join("\n")))
 }
 
+/// Compares an agent's `files/` in `dir` with their checksums.
+pub fn check_sums(dir: &Path, files: &Files) -> Problems {
+    let mut problems = Problems::default();
+    let path = dir.join(RECORD);
+    let Some(record) = problems.check(read_record(&path, files)) else {
+        return problems;
+    };
+    let again = "was changed by hand; deploy the agent again, or get the file back from Git";
+    for (place, content) in files.iter().filter(|(place, _)| *place != RECORD) {
+        match record.files.get(place) {
+            Some(sum) if *sum == sha256(content) => {}
+            Some(_) => problems.push(dir.join(place), again),
+            None => problems.push(dir.join(place), "is not from `lab deploy`; remove it"),
+        }
+    }
+    for place in record.files.keys().filter(|p| !files.contains_key(*p)) {
+        problems.push(dir.join(place), "is missing; get it back from Git");
+    }
+    problems
+}
+
+fn read_record(path: &Path, files: &Files) -> Result<Record, Problem> {
+    let content = files.get(RECORD);
+    let content = content.ok_or_else(|| Problem::new(path, "is missing; get it back from Git"))?;
+    serde_json::from_slice(content).map_err(|e| Problem::new(path, e))
+}
+
+/// Stores the checksum of new contents for `place` in the record of `files`.
+pub fn set_sum(dir: &Path, files: &mut Files, place: &str, content: &[u8]) -> Result<(), Error> {
+    let mut record = read_record(&dir.join(RECORD), files)?;
+    record.files.insert(place.to_owned(), sha256(content));
+    files.insert(RECORD.to_owned(), to_json(&record)?);
+    Ok(())
+}
+
 fn to_json(record: &Record) -> Result<Vec<u8>, Error> {
     let mut text = serde_json::to_vec_pretty(record).map_err(Error::runtime)?;
     text.push(b'\n');
```

Change `crates/lab/src/prompt.rs`:

```diff
@@ -1,16 +1,19 @@
-//! `lab prompt save`, and the prompts of a deploy.
+//! `lab prompt save`, `lab prompt use`, and the prompts of a deploy.
 
 use std::collections::{BTreeMap, BTreeSet};
 use std::path::Path;
 
 use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _, PromptVersion, validate_name};
 use granit_parser::{Event, Parser};
-use runtime::commands::{print_note, print_result};
+use runtime::commands::{print_note, print_result, there_are};
 use runtime::config::{PromptDoc, check_names, parse_yaml};
 use runtime::{Error, Problem, Problems};
 use serde::{Deserialize, Serialize};
 
+use crate::deploy;
+use crate::env::Environment;
 use crate::render::{Files, PROMPTS};
+use crate::stage::{Staged, put_in_place, read_folder};
 
 /// Adds the text in `file` as a version of `prompt` in the agent's folder `dir`.
 pub async fn save(
@@ -224,6 +227,58 @@ fn merge_one(new: PromptFile, old: PromptFile, changed: &mut Vec<u32>) -> Prompt
     }
 }
 
+/// `lab prompt use`: points the `production` label of a prompt in an environment at `version`.
+pub fn use_version(
+    env: &Environment,
+    agent: &str,
+    prompt: &str,
+    version: u32,
+) -> Result<(), Error> {
+    let dir = env.agent_files(agent)?;
+    let mut files = read_folder(&dir)?;
+    deploy::check_sums(&dir, &files).into_result()?;
+    let place = format!("{PROMPTS}{prompt}.yaml");
+    let Some(content) = files.get(&place) else {
+        let names = files.keys().filter_map(|p| {
+            let name = p.strip_prefix(PROMPTS)?;
+            name.strip_suffix(".yaml").map(str::to_owned)
+        });
+        return Err(Error::Setup(format!(
+            "no prompt {prompt:?} in {}; {}",
+            dir.display(),
+            there_are(names.collect())
+        )));
+    };
+    let path = dir.join(&place);
+    refuse_rollouts(&path, content)?;
+    let mut file = PromptFile::parse(&path, content)?;
+    if !file.versions.iter().any(|v| v.version == version) {
+        let have: Vec<_> = file
+            .versions
+            .iter()
+            .map(|v| v.version.to_string())
+            .collect();
+        let have = have.join(", ");
+        let why = format!("no version {version}; there are: {have}");
+        return Err(Problem::new(&path, why).into());
+    }
+    let before = file.labels.insert("production".to_owned(), version);
+    if before == Some(version) {
+        print_result(format_args!("{prompt}: production is version {version}"))?;
+        return Ok(());
+    }
+    let content = file.to_yaml()?;
+    deploy::set_sum(&dir, &mut files, &place, &content)?;
+    files.insert(place, content);
+    put_in_place(vec![Staged::write(&dir, &files)?])?;
+    let was = before.map_or("no version".to_owned(), |v| format!("version {v}"));
+    print_result(format_args!(
+        "{prompt}: production is now version {version} in {}, before {was}",
+        env.name
+    ))?;
+    Ok(())
+}
+
 /// `s` as one word of a shell command.
 fn shell_word(s: &str) -> String {
     let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./".contains(&b);
```

Change `crates/lab/src/main.rs`:

```diff
@@ -227,6 +227,18 @@ enum PromptCommand {
         #[arg(long)]
         label: Option<String>,
     },
+    /// Use another version of a prompt in an environment.
+    Use {
+        /// The agent's folder in deploy/<env>/agents/.
+        agent: String,
+        /// The prompt's name, with its folder if it is in one.
+        prompt: String,
+        /// A version that the environment has. `lab deploy` brings new ones.
+        version: u32,
+        /// The environment's folder in deploy/.
+        #[arg(long = "in", value_name = "ENV")]
+        env: String,
+    },
 }
 
 #[tokio::main]
@@ -408,6 +420,18 @@ async fn run(command: Command) -> Result<u8, Error> {
             deploy::deploy(&root, &agent, &env, from.as_deref()).await?;
             Ok(0)
         }
+        Command::Prompt {
+            command:
+                PromptCommand::Use {
+                    agent,
+                    prompt,
+                    version,
+                    env,
+                },
+        } => {
+            prompt::use_version(&Environment::load(&root, &env)?, &agent, &prompt, version)?;
+            Ok(0)
+        }
         Command::Prompt {
             command:
                 PromptCommand::Save {
```

- [ ] **Step 4: See the tests pass**

Run: `cargo test --package lab && cargo clippy --workspace --all-targets -- -D warnings`

Expected: PASS, without warnings.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all
git add crates/lab
git commit -m "feat(lab): use another prompt version in an environment"
```

---

### Task 8: `lab validate` checks `deploy/`

**Implements:** R3, R11, R13 to R18, R20

**Files:**
- Create: `crates/lab/src/check.rs`
- Modify: `crates/lab/src/deploy.rs`
- Modify: `crates/lab/src/env.rs`
- Modify: `crates/lab/src/main.rs`
- Test: `crates/lab/tests/cli.rs`
- Test: `crates/lab/tests/deploy.rs`
- Test: `crates/lab/tests/expected/` (102 files, written by the test itself)

**Interfaces:**
- Consumes: everything from Tasks 5 to 7.
- Produces: `check::environments(root) -> Result<Vec<String>, Error>`; `check::is_outdated(env, agent) -> bool`; `deploy::mounted(all: &Files) -> Files`; the stored files in `crates/lab/tests/expected/{argo-cd,argo-cd-no-canary,flux,flux-no-canary}/staging/`, which phase 3 reads.

- [ ] **Step 1: Write the failing tests**

Change `crates/lab/tests/deploy.rs`:

```diff
@@ -201,6 +201,52 @@ fn rollout(dir: &Path) -> Option<Value> {
     render(&dir.join("deploy/staging/agents/my-bot"))?.remove("Rollout/my-bot-agent")
 }
 
+/// The files are compared with those in `tests/expected/`. To write them again after a change, set
+/// `UPDATE_EXPECTED=1`, and read the difference.
+#[test]
+fn the_written_files_are_the_stored_ones() {
+    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/expected");
+    for (name, tool, more) in [
+        ("argo-cd", "argo-cd", &CANARY[..]),
+        (
+            "flux",
+            "flux",
+            &[&CANARY[..], &["--path", "./examples/team/"]].concat(),
+        ),
+        ("flux-no-canary", "flux", &["--no-canary"]),
+        (
+            "argo-cd-no-canary",
+            "argo-cd",
+            &["--no-canary", "--path", "a/b", "--branch", "live"],
+        ),
+    ] {
+        let dir = team();
+        let p = dir.path();
+        new_env(p, "staging", tool, more);
+        ok(p, &["deploy", "my-bot", "staging"]);
+        let got = tree(&p.join("deploy"));
+        let want = expected.join(name);
+        if std::env::var_os("UPDATE_EXPECTED").is_some() {
+            let _ = std::fs::remove_dir_all(&want);
+            got.iter().for_each(|(path, text)| write(&want, path, text));
+        }
+        let stored = tree(&want);
+        for path in got.keys().chain(stored.keys()) {
+            // It has the version of `lab`.
+            if !path.ends_with("lab.json") {
+                assert_eq!(got.get(path), stored.get(path), "{name}: {path}");
+            }
+        }
+        assert_eq!(ok(p, &["validate"]), "my-bot: ok\ndeploy/staging: ok\n");
+        for folder in ["setup", "agents/my-bot", "gitops"] {
+            let folder = p.join("deploy/staging").join(folder);
+            if folder.exists() {
+                render(&folder);
+            }
+        }
+    }
+}
+
 #[test]
 fn documents_with_one_name_stay_apart() {
     let dir = team();
@@ -727,6 +773,144 @@ fn a_deploy_takes_no_file_from_elsewhere() {
     assert_eq!(tree(&p.join("deploy")), before);
 }
 
+#[test]
+fn validate_names_what_was_changed_by_hand() {
+    let dir = deployed();
+    let p = dir.path();
+    // Not an environment.
+    write(
+        p,
+        "deploy/experiments/kustomization.yaml",
+        "resources: []\n",
+    );
+    ok(p, &["validate"]);
+    write(p, "deploy/Bad/environment.yaml", "gitops: flux\n");
+    write(p, "agents/bad/agent.yaml", "nope: 1\n");
+    let (code, _, err) = lab(p, &["validate"]);
+    let named = err.contains("deploy/Bad") && err.contains("environment name");
+    assert!(code == 1 && named && err.contains("agents/bad"), "{err}");
+    std::fs::remove_dir_all(p.join("deploy/Bad")).unwrap();
+    std::fs::remove_dir_all(p.join("agents/bad")).unwrap();
+    let staging = "deploy/staging";
+    for (path, want) in [
+        (format!("{FILES}/agent/agent.yaml"), "was changed by hand"),
+        (format!("{FILES}/patch.yaml"), "was changed by hand"),
+        (
+            format!("{staging}/base/rollout.yaml"),
+            "run `lab env update staging`",
+        ),
+        (
+            format!("{staging}/setup/flux.yaml"),
+            "run `lab env update staging`",
+        ),
+        (
+            format!("{staging}/gitops/agent-my-bot.yaml"),
+            "run `lab env update staging`",
+        ),
+    ] {
+        let old = read(p, &path);
+        write(p, &path, &format!("{old}# by hand\n"));
+        let (code, _, err) = lab(p, &["validate"]);
+        assert_eq!(code, 1, "{path}");
+        assert!(err.contains(&path) && err.contains(want), "{path}: {err}");
+        std::fs::remove_file(p.join(&path)).unwrap();
+        let (code, _, err) = lab(p, &["validate"]);
+        assert!(
+            code == 1 && err.contains(&path) && err.contains("missing"),
+            "{path}: {err}"
+        );
+        write(p, &path, &old);
+    }
+    for path in [
+        format!("{staging}/gitops/other.yaml"),
+        format!("{staging}/base/other.yaml"),
+        format!("{FILES}/other.yaml"),
+    ] {
+        write(p, &path, "a: 1\n");
+        let (code, _, err) = lab(p, &["validate"]);
+        assert!(
+            code == 1 && err.contains(&path) && err.contains("is not from"),
+            "{path}: {err}"
+        );
+        std::fs::remove_file(p.join(&path)).unwrap();
+    }
+    for (path, text, want) in [
+        ("environment.yaml", "gitops: helm\n", "`gitops`"),
+        ("platform.yaml", "{}", "auth: is required"),
+        ("tools.yaml", "tools: 1\n", "tools.yaml"),
+    ] {
+        let path = format!("{staging}/{path}");
+        let old = read(p, &path);
+        write(p, &path, text);
+        // An agent with a problem hides none in an environment.
+        write(p, "agents/bad/agent.yaml", "nope: 1\n");
+        let (code, _, err) = lab(p, &["validate"]);
+        assert!(
+            code == 1 && err.contains(want) && err.contains("agents/bad"),
+            "{path}: {err}"
+        );
+        std::fs::remove_dir_all(p.join("agents/bad")).unwrap();
+        write(p, &path, &old);
+    }
+    ok(p, &["validate"]);
+}
+
+#[test]
+fn an_update_writes_the_shared_files_again() {
+    let dir = deployed();
+    let p = dir.path();
+    let environment = "deploy/staging/environment.yaml";
+    let own = [
+        FILES,
+        "deploy/staging/platform.yaml",
+        "deploy/staging/tools.yaml",
+    ];
+    let own = || own.map(|f| (tree(&p.join(f)), std::fs::read_to_string(p.join(f)).ok()));
+    let before = own();
+    let other = IMAGE.replace('1', "2");
+    let said = ok(p, &["env", "update", "staging", "--image", &other]);
+    assert!(
+        !said.contains("operator") && !said.contains("new deploy"),
+        "{said}"
+    );
+    assert!(read(p, "deploy/staging/base/rollout.yaml").contains(&other));
+    let text = read(p, environment);
+    assert!(
+        text.contains(&other) && text.contains("# From the release notes."),
+        "{text}"
+    );
+    let (code, _, err) = lab(p, &["env", "update", "staging", "--image", "r:latest"]);
+    assert!(code == 1 && err.contains("`image`"), "{err}");
+    assert_eq!(read(p, environment), text);
+
+    edit(p, environment, "branch: \"main\"", "branch: live");
+    let said = ok(p, &["env", "update", "staging"]);
+    assert!(said.contains("operator must apply it again"), "{said}");
+
+    // Its own files have the steps of the canary and the namespace.
+    edit(p, environment, "canary: true", "canary: false");
+    let said = ok(p, &["env", "update", "staging"]);
+    assert!(
+        said.contains("lab deploy my-bot staging --from staging"),
+        "{said}"
+    );
+    assert_eq!(own(), before);
+    let (code, _, err) = lab(p, &["validate"]);
+    assert!(
+        code == 1 && err.contains("lab deploy my-bot staging --from staging"),
+        "{err}"
+    );
+    ok(p, &["deploy", "my-bot", "staging", "--from", "staging"]);
+    ok(p, &["validate"]);
+
+    // An agent that was removed loses its entry.
+    std::fs::remove_dir_all(p.join("deploy/staging/agents/my-bot")).unwrap();
+    assert_eq!(lab(p, &["validate"]).0, 1);
+    ok(p, &["env", "update", "staging"]);
+    ok(p, &["validate"]);
+    assert!(!p.join("deploy/staging/gitops/agent-my-bot.yaml").exists());
+}
+
 #[test]
 fn argo_cd_gets_a_warning_about_another_path() {
     let dir = team();
```

Change `crates/lab/tests/cli.rs`:

```diff
@@ -980,6 +980,10 @@ fn help_explains_every_argument() {
         &["logs"],
         &["stop"],
         &["prompt", "save"],
+        &["env", "new"],
+        &["env", "update"],
+        &["deploy"],
+        &["prompt", "use"],
     ] {
         let out = ok(dir.path(), &[args, &["--help"]].concat());
         let arguments = out.split("Arguments:\n").nth(1).unwrap();
```

- [ ] **Step 2: See them fail**

Run: `cargo test --package lab --test deploy`

Expected: FAIL: `lab validate` does not name `deploy/staging`, and there are no stored files.

- [ ] **Step 3: Write the checks**

Create `crates/lab/src/check.rs`:

```rust
//! The checks of `deploy/` in `lab validate`. They contact nothing.

use std::path::Path;

use runtime::config::{ToolsFile, dir_of};
use runtime::tools::check_specs;
use runtime::{Error, Problem, Problems};

use crate::deploy::{check_copy, check_sums, generate, mounted, read_platform};
use crate::env::{self, Environment, shared};
use crate::new::check_agent_name;
use crate::prompt::refuse_rollouts;
use crate::render::{Files, prompt_key};
use crate::stage::read_folder;

/// Checks every environment and returns their names.
pub async fn environments(root: &Path) -> Result<Vec<String>, Error> {
    let names = env::names(root)?;
    let mut problems = Problems::default();
    for name in &names {
        if let Err(e) = env::check_name(name) {
            problems.push(root.join("deploy").join(name), e);
        } else if let Some(env) = add(&mut problems, Environment::load(root, name))? {
            check(&env, &mut problems).await?;
        }
    }
    problems.into_result()?;
    Ok(names)
}

/// The value, or `None` after recording what is wrong with the files.
fn add<T>(problems: &mut Problems, result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Invalid(found)) => {
            problems.0.extend(found.0);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

async fn check(env: &Environment, problems: &mut Problems) -> Result<(), Error> {
    add(problems, read_platform(&env.dir.join("platform.yaml")))?;
    let path = env.dir.join("tools.yaml");
    match ToolsFile::load(&path) {
        Ok(tools) => problems.0.extend(check_specs(&tools, dir_of(&path)).0),
        Err(found) => problems.0.extend(found.0),
    }

    let agents = env.agents()?;
    for agent in &agents {
        let dir = env.dir.join("agents").join(agent);
        if let Err(e) = check_agent_name(agent) {
            problems.push(&dir, e);
        } else {
            check_agent(env, agent, &dir, problems).await?;
        }
    }
    let update = format!("run `lab env update {}`", env.name);
    let written = shared(env, &agents);
    for (folder, want) in &written {
        compare(&env.dir.join(folder), want, &update, problems)?;
    }
    let gitops = env.dir.join("gitops");
    if gitops.exists() && !written.iter().any(|(folder, _)| *folder == "gitops") {
        problems.push(&gitops, format!("Argo CD does not use it; {update}"));
    }
    Ok(())
}

/// Names each file in `dir` that is not as `lab` would write it.
fn compare(dir: &Path, want: &Files, fix: &str, problems: &mut Problems) -> Result<(), Error> {
    let have = match dir.is_dir() {
        true => read_folder(dir)?,
        false => Files::new(),
    };
    for place in want
        .keys()
        .chain(have.keys().filter(|p| !want.contains_key(*p)))
    {
        let why = match (have.get(place), want.get(place)) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(_), Some(_)) => "is not what this `lab` writes",
            (None, _) => "is missing",
            (_, None) => "is not from `lab`",
        };
        problems.push(dir.join(place), format!("{why}; {fix}"));
    }
    Ok(())
}

async fn check_agent(
    env: &Environment,
    agent: &str,
    dir: &Path,
    problems: &mut Problems,
) -> Result<(), Error> {
    if !dir.join("kustomization.yaml").is_file() {
        let why = "is missing; it is the team's, so get it back from Git";
        problems.push(dir.join("kustomization.yaml"), why);
    }
    let dir = dir.join("files");
    if !dir.is_dir() {
        problems.push(
            &dir,
            "is missing; deploy the agent again, or get it back from Git",
        );
        return Ok(());
    }
    let files = read_folder(&dir)?;
    let before = problems.0.len();
    problems.0.extend(check_sums(&dir, &files).0);
    add(problems, check_copy(&dir).await)?;
    for (place, content) in files.iter().filter(|(p, _)| prompt_key(p).is_some()) {
        problems.check(refuse_rollouts(&dir.join(place), content));
    }
    // Only good files can be compared with what they would give now.
    if problems.0.len() == before {
        let made = generate(env, agent, &dir, &mounted(&files)).await;
        let made = match made {
            Err(Error::Setup(why)) => Err(Problem::new(&dir, why).into()),
            made => made,
        };
        if let Some(made) = add(problems, made)?
            && made
                .iter()
                .any(|(place, content)| files.get(place) != Some(content))
        {
            problems.push(&dir, outdated(env, agent));
        }
    }
    Ok(())
}

fn outdated(env: &Environment, agent: &str) -> String {
    let env = &env.name;
    format!(
        "does not fit environment.yaml or this `lab` any more; run `lab deploy {agent} {env} --from {env}`"
    )
}

/// Whether the agent's own Kubernetes files would be others now. What cannot be read is not: `lab
/// validate` says what is wrong with it.
pub async fn is_outdated(env: &Environment, agent: &str) -> bool {
    let dir = env.dir.join("agents").join(agent).join("files");
    let Ok(files) = read_folder(&dir) else {
        return false;
    };
    let made = generate(env, agent, &dir, &mounted(&files)).await;
    made.is_ok_and(|made| made.iter().any(|(p, c)| files.get(p) != Some(c)))
}
```

Change `crates/lab/src/deploy.rs`:

```diff
@@ -287,6 +287,13 @@ fn check_variables(env: &Environment, keys: &BTreeSet<String>) -> Result<(), Err
     Err(Error::Setup(twice.join("\n")))
 }
 
+/// The files that pods mount, out of everything in `files/`.
+pub fn mounted(all: &Files) -> Files {
+    let mut files = all.clone();
+    files.retain(|place, _| !GENERATED.contains(&place.as_str()));
+    files
+}
+
 /// Compares an agent's `files/` in `dir` with their checksums.
 pub fn check_sums(dir: &Path, files: &Files) -> Problems {
     let mut problems = Problems::default();
```

Change `crates/lab/src/env.rs`:

```diff
@@ -266,7 +266,7 @@ fn replace_values(text: &str, key: &str, new: &BTreeMap<String, String>) -> Stri
 }
 
 /// Writes `base/`, `setup/` and `gitops/` again, with another image when there is one.
-pub fn update(root: &Path, name: &str, image: Option<&str>) -> Result<(), Error> {
+pub async fn update(root: &Path, name: &str, image: Option<&str>) -> Result<(), Error> {
     let mut env = Environment::load(root, name)?;
     let path = env.dir.join("environment.yaml");
     let mut staged = Vec::new();
@@ -329,5 +329,12 @@ pub fn update(root: &Path, name: &str, image: Option<&str>) -> Result<(), Error>
             render::agents_pattern(&env)
         ));
     }
+    for agent in &agents {
+        if crate::check::is_outdated(&env, agent).await {
+            print_result(format_args!(
+                "{agent} needs a new deploy to fit these settings: lab deploy {agent} {name} --from {name}"
+            ))?;
+        }
+    }
     Ok(())
 }
```

Change `crates/lab/src/main.rs`:

```diff
@@ -1,6 +1,7 @@
 //! `lab`: create, check, try, compare and serve agents from a team folder.
 
 mod chat;
+mod check;
 mod cluster;
 mod deploy;
 mod env;
@@ -51,9 +52,9 @@ enum Command {
         /// In agent.yaml each '-' becomes '_'.
         agent: String,
     },
-    /// Check one agent, or all of them.
+    /// Check one agent, or all of them and the environments in deploy/.
     Validate {
-        /// A folder in agents/; without it, all of them.
+        /// A folder in agents/; without it, all of them, and every environment.
         agent: Option<String>,
     },
     /// Send one message, or chat until end of input.
@@ -272,6 +273,7 @@ async fn run(command: Command) -> Result<u8, Error> {
     match command {
         Command::New { .. } => Ok(0),
         Command::Validate { agent } => {
+            let all = agent.is_none();
             let agents = match agent {
                 Some(a) => vec![a],
                 None => {
@@ -287,10 +289,29 @@ async fn run(command: Command) -> Result<u8, Error> {
                 .iter()
                 .map(|a| agent_dir(&root, a))
                 .collect::<Result<Vec<_>, _>>()?;
-            validate(&root.join("models.yaml"), &root.join("tools.yaml"), &dirs).await?;
+            let checked =
+                validate(&root.join("models.yaml"), &root.join("tools.yaml"), &dirs).await;
+            // A problem with an agent must not hide one in an environment.
+            let environments = match all {
+                true => check::environments(&root).await,
+                false => Ok(Vec::new()),
+            };
+            let environments = match (checked, environments) {
+                (Err(Error::Invalid(mut a)), Err(Error::Invalid(b))) => {
+                    a.0.extend(b.0);
+                    return Err(Error::Invalid(a));
+                }
+                (checked, environments) => {
+                    checked?;
+                    environments?
+                }
+            };
             for agent in agents {
                 print_result(format_args!("{agent}: ok"))?;
             }
+            for env in environments {
+                print_result(format_args!("deploy/{env}: ok"))?;
+            }
             Ok(0)
         }
         Command::Run {
@@ -409,7 +430,7 @@ async fn run(command: Command) -> Result<u8, Error> {
         Command::Env {
             command: EnvCommand::Update { env, image },
         } => {
-            env::update(&root, &env, image.as_deref())?;
+            env::update(&root, &env, image.as_deref()).await?;
             Ok(0)
         }
         Command::Deploy { agent, env, from } => {
```

- [ ] **Step 4: Store the written files, and read them**

```bash
UPDATE_EXPECTED=1 cargo test --package lab --test deploy the_written_files
git add crates/lab/tests/expected && git diff --cached --stat
```

Expected: 102 files in four folders. Read `flux/staging/` and `argo-cd/staging/` once in full, and compare them with "Files of an agent", "Setup by the operator" and "Canary" in the spec. From now on the test compares with them, so what is wrong here stays wrong.

- [ ] **Step 5: See the tests pass**

Run: `cargo test --package lab && cargo clippy --workspace --all-targets -- -D warnings`

Expected: PASS, without warnings.

- [ ] **Step 6: Commit**

```bash
cargo fmt --all
git add crates/lab
git commit -m "feat(lab): validate checks the environments"
```
