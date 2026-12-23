# Cluster Experiments, Phase 2: Runner Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let `runner experiment` store its inputs, report and run record in a bucket, stop at a time limit, and say which keys it needs.

**Architecture:** Two new modules in `crates/runtime`: `inputs` (which files an experiment depends on, their hash and a copy of them) and `output` (a folder or a bucket, with retries). `experiment` uses both, and `commands::experiment` gets the signal handling and the time limit.

**Tech Stack:** Rust 2024, tokio, gadk 0.6.2.

**Phases:** this is phase 2 of 4 for `docs/orchestration/specs/2026-12-22-cluster-experiments-design.md`. Tasks 1 to 3 need nothing from phase 1; Tasks 4 and 5 need gadk 0.6.2.

## Global Constraints

- `AGENTS.md` applies in full. In particular: unknown keys are rejected, files name environment variables and hold no secrets, experiments call tools only at their `test` endpoint, and message content, tool arguments and credentials are never logged.
- Rust edition 2024, `rust-version = "1.95"`; toolchain pinned to 1.100.1 in `mise.toml` and the `Dockerfile`.
- gadk crates come from crates.io, at `0.6.2` once its owner has published it. Until then a feature branch may pin a gadk commit. Only the owner publishes gadk.
- `lab` reaches a cluster only through the `kubectl` program. It never reads kubeconfig files, tokens or Secret values.
- Only built-in Kubernetes resources; no custom resource definitions and nothing specific to GKE except annotations in the guide.
- Kubernetes and `kubectl` 1.28 or later. CI tests the version that kind's pinned node image has.
- Nothing names Argo CD or Flux.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create.

Also: work on branch `feat/cluster-experiments`. Tests carry `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]` as their neighbours do. Run every command through `mise exec --` or an activated mise. Do not push.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R2: sent files are the hashed files | Task 1 (`Inputs`); phase 3 sends them |
| R3: hidden files | Task 1 |
| R15: only the named keys | Task 2 (`env_names`); phase 3 uses them |
| R17: time limit, early signal | Task 3 |
| R19: `gs://` output | Task 4, Task 5 |
| R20: inputs stored first | Task 5 |
| R21: retries | Task 5 |
| R22: Git state of the laptop | Task 3 |

The other requirements belong to phases 1, 3 and 4.

---

### Task 1: The inputs of an experiment, without hidden files

**Implements:** R2 (the list), R3

**Files:**
- Create: `crates/runtime/src/inputs.rs`
- Modify: `crates/runtime/src/lib.rs` — add `pub mod inputs;`
- Modify: `crates/runtime/src/experiment.rs` — `ExperimentPlan`, `load`, `run_until`, `variant_options`; remove `type Inputs`, `hash_inputs`, `read_input`, `collect_files`
- Modify: `Cargo.toml`, `crates/runtime/Cargo.toml` — `base64`
- Modify: `docs/DATA_CONTRACTS.md` — "Experiment" and the `inputs_sha256` paragraph
- Test: `crates/runtime/tests/experiment.rs`

**Interfaces:**
- Consumes: `Problem::new(file: impl AsRef<Path>, message: impl Display) -> Problem`; `crate::telemetry::hex`; `ToolsFile::load(path: &Path) -> Result<ToolsFile, Problems>`; `dir_of(path: &Path) -> &Path`; test helpers `team(models, experiment) -> TeamDir`, `plan(&TeamDir)`, `TeamDir::write(path, text)`, `main_model(replies)`, and the constant `SPEC`.
- Produces, in `runtime::inputs`: `pub struct Input { pub path: PathBuf, pub content: Vec<u8> }`; `pub struct Inputs` with `pub fn files(&self) -> impl Iterator<Item = &Input>`, `pub fn sha256(&self) -> String`, `pub fn to_json(&self) -> String`. In `runtime::experiment`: `pub fn ExperimentPlan::inputs(&self, team: &Team, written: &[PathBuf]) -> Result<Inputs, Error>`.

- [ ] **Step 1: Write the failing tests** in `crates/runtime/tests/experiment.rs`

```rust
#[tokio::test]
async fn hidden_files_are_not_inputs() {
    let t = team(&main_model(""), "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n");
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
        t.write("agents/bot/experiments/x.yaml", &format!("set: {set}\n{two}"));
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
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p runtime --test experiment hidden`
Expected: does not compile, `no method named inputs`.

- [ ] **Step 3: Write `crates/runtime/src/inputs.rs`.** In the root `Cargo.toml` add `base64 = "0.23.1"` to `[workspace.dependencies]`, and `base64.workspace = true` to `crates/runtime/Cargo.toml`.

```rust
//! The files an experiment depends on: their hash, and a copy to keep.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::error::Problem;
use crate::telemetry::hex;

/// One file, as it was when it was read.
#[derive(Debug, Clone)]
pub struct Input {
    pub path: PathBuf,
    pub content: Vec<u8>,
}

/// Files by a name that does not depend on where the checkout is.
#[derive(Debug, Clone, Default)]
pub struct Inputs(BTreeMap<String, Input>);

impl Inputs {
    pub(crate) fn add(&mut self, name: impl Into<String>, path: &Path) -> Result<(), Problem> {
        let input = Input {
            path: path.to_path_buf(),
            content: std::fs::read(path).map_err(|e| Problem::new(path, e))?,
        };
        self.0.insert(name.into(), input);
        Ok(())
    }

    /// Adds the files in `dir` and below, without the folders in `skip` and without names that start
    /// with a `.`: hidden files, and the copies `..data` and `..<timestamp>` in a Kubernetes
    /// ConfigMap volume, whose names change with every update.
    pub(crate) fn add_folder(
        &mut self,
        name: &str,
        dir: &Path,
        skip: &[PathBuf],
    ) -> Result<(), Problem> {
        let failed = |e| Problem::new(dir, e);
        if skip.contains(&dir.canonicalize().map_err(failed)?) {
            return Ok(());
        }
        for entry in std::fs::read_dir(dir).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            let file = path.file_name().and_then(|n| n.to_str());
            let file = file.ok_or_else(|| Problem::new(&path, "the file name must be UTF-8"))?;
            if file.starts_with('.') {
                continue;
            }
            let name = format!("{name}/{file}");
            if path.is_dir() {
                self.add_folder(&name, &path, skip)?;
            } else {
                self.add(name, &path)?;
            }
        }
        Ok(())
    }

    /// Every file, some more than once: an eval set in the agent folder has two names.
    pub fn files(&self) -> impl Iterator<Item = &Input> {
        self.0.values()
    }

    /// Hashes names, lengths and contents, so that moving bytes between files changes the result.
    pub fn sha256(&self) -> String {
        let mut hash = Sha256::new();
        for (name, input) in &self.0 {
            for bytes in [name.as_bytes(), &input.content] {
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
        }
        hex(&hash.finalize())
    }

    /// The hash and every file by name, as text or else as base64.
    pub fn to_json(&self) -> String {
        let content = |i: &Input| match std::str::from_utf8(&i.content) {
            Ok(text) => json!({ "text": text }),
            Err(_) => json!({ "base64": STANDARD.encode(&i.content) }),
        };
        let files: Map<String, Value> = self
            .0
            .iter()
            .map(|(name, input)| (name.clone(), content(input)))
            .collect();
        json!({ "inputs_sha256": self.sha256(), "files": files }).to_string()
    }
}

/// Whether a part of `path`, as it is written, starts with a `.`. The parts `.` and `..` do not
/// count.
pub(crate) fn is_hidden(path: &Path) -> bool {
    path.components().any(
        |c| matches!(c, Component::Normal(name) if name.as_encoded_bytes().starts_with(b".")),
    )
}

pub(crate) const HIDDEN: &str =
    "a hidden file (a name that starts with '.') cannot be part of an experiment";

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_keeps_every_byte() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "é\n").unwrap();
        std::fs::write(dir.path().join("b"), [0xff, 0x00]).unwrap();
        let mut inputs = Inputs::default();
        inputs.add_folder("agent", dir.path(), &[]).unwrap();
        let copy: Value = serde_json::from_str(&inputs.to_json()).unwrap();
        assert_eq!(copy["inputs_sha256"], inputs.sha256());
        assert_eq!(copy["files"]["agent/a"]["text"], "é\n");
        assert_eq!(copy["files"]["agent/b"]["base64"], "/wA=");
    }

    #[test]
    fn dots_alone_are_not_hidden() {
        for (path, want) in [
            ("../evals/s.yaml", false),
            ("./s.yaml", false),
            ("a/.b/c", true),
            (".s.yaml", true),
        ] {
            assert_eq!(is_hidden(Path::new(path)), want, "{path}");
        }
    }
}
```

- [ ] **Step 4: Use it in `experiment.rs`**

Remove `type Inputs`, `hash_inputs`, `read_input`, `collect_files` and the imports only they used (`OsString`, `Digest`, `Sha256`, `hex`). Import `use crate::inputs::{HIDDEN, Inputs, is_hidden};`. In `load`, replace the reading of the first files, and check for hidden ones:

```rust
        let mut inputs = Inputs::default();
        inputs.add("experiment", path)?;
        inputs.add("models.yaml", &team.models_path)?;
        inputs.add("tools.yaml", &team.tools_path)?;
        let file = ExperimentFile::load(path)?;
        let name = experiment_name(path)?;
        if is_hidden(&file.set) {
            return Err(Problem::new(path, format!("set: {HIDDEN}")).into());
        }
        let tools = ToolsFile::load(&team.tools_path).map_err(Error::Invalid)?;
        for (tool, entry) in &tools.tools {
            if entry.spec.as_deref().is_some_and(is_hidden) {
                let message = format!("tools.{tool}.spec: {HIDDEN}");
                return Err(Problem::new(&team.tools_path, message).into());
            }
        }
        let set_path = dir_of(path).join(&file.set);
        let set = EvalSet::load(&set_path)
            .map_err(|e| Problem::new(path, format!("set: {}: {e}", file.set.display())))?;
        inputs.add("set", &set_path)?;
```

In `variant_options`, at the start of `if let Some(file) = &v.agent`:

```rust
        if is_hidden(file) {
            return Err(Problem::new(agent_dir, format!("agent file {file:?}: {HIDDEN}")));
        }
```

Add to `impl ExperimentPlan`, and in `run_until` replace `self.hash_inputs(team, &written)?` by `self.inputs(team, &written)?.sha256()`:

```rust
    /// Every file the experiment depends on, without the folders in `written`. The experiment, its
    /// set and the team files are as they were when the plan was loaded.
    pub fn inputs(&self, team: &Team, written: &[PathBuf]) -> Result<Inputs, Error> {
        let mut inputs = self.inputs.clone();
        inputs.add_folder("agent", &self.agent_dir, written)?;
        let tools = ToolsFile::load(&team.tools_path).map_err(Error::Invalid)?;
        for spec in tools.tools.values().filter_map(|t| t.spec.as_ref()) {
            let name = spec
                .to_str()
                .ok_or_else(|| Problem::new(&team.tools_path, "spec: must be UTF-8"))?;
            inputs.add(format!("tools/{name}"), &dir_of(&team.tools_path).join(spec))?;
        }
        Ok(inputs)
    }
```

- [ ] **Step 5: Run the tests**

Run: `cargo test -p runtime`
Expected: all pass, `the_hash_covers_every_input_and_no_output` and the tests in `tests/validate.rs` included. `validate` loads a plan for each good experiment, so it refuses the same files.

- [ ] **Step 6: Contract and commit.** In `docs/DATA_CONTRACTS.md`, in "Experiment": "`set`, a variant's `agent` and the `spec` of a tool may not name a hidden file, one with a part that starts with `.`." In the `inputs_sha256` paragraph replace "except entries whose name starts with `..`" by "except entries whose name starts with `.`".

```bash
task fmt && task lint
git add -A && git commit -m "feat(runtime): hidden files are not part of an experiment"
```

---

### Task 2: The keys an experiment needs

**Implements:** R15 (which names)

**Files:**
- Modify: `crates/runtime/src/tools.rs` — `ToolCatalog::factory`, `ToolCatalog::build`; new `ToolCatalog::bearer_env`
- Modify: `crates/runtime/src/agent.rs` — `AgentBundle`
- Modify: `crates/runtime/src/config.rs` — new `ModelEntry::key_env`
- Modify: `crates/runtime/src/models.rs` — `openai_config`
- Modify: `crates/runtime/src/validate.rs` — the two calls of `factory`
- Modify: `crates/runtime/src/experiment.rs` — `ExperimentPlan`, `load`
- Test: `crates/runtime/tests/experiment.rs`

**Interfaces:**
- Consumes: `ToolCatalog::factory(self: &Arc<Self>, kind: EndpointKind, stand_ins: bool) -> ToolsetFactory`; `ModelCatalog::entry(&self, name: &str) -> Option<&ModelEntry>`; `ExperimentPlan.prices: BTreeMap<String, ModelPrice>`, whose keys are all models the experiment uses, fallbacks included.
- Produces: `pub type UsedTools = Arc<Mutex<BTreeSet<String>>>` in `runtime::tools` (`parking_lot::Mutex`); `factory(self: &Arc<Self>, kind, stand_ins, used: UsedTools)`; `pub fn ToolCatalog::bearer_env(&self, tool: &str) -> Option<&str>`; `pub fn ModelEntry::key_env(&self) -> Option<&str>`; field `pub tools: BTreeSet<String>` of `AgentBundle`; `pub fn ExperimentPlan::env_names(&self, team: &Team) -> BTreeSet<String>`.

- [ ] **Step 1: Write the failing test**

```rust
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
        format!("  {name}: {{type: mcp, endpoints: {{live: 'http://x', test: 'http://x'}}, auth: {{bearer_env: {}_TOKEN}}}}\n", name.to_uppercase())
    };
    t.write("tools.yaml", &format!("tools:\n{}{}", tool("used"), tool("idle")));
    t.write(
        "agents/bot/agent.yaml",
        &format!("{}tools: [{{name: RemoteTool, args: {{endpoint: used}}}}]\n", common::AGENT),
    );
    let names = plan(&t).await.unwrap().env_names(&t.team());
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    assert_eq!(names, ["JUDGE_KEY", "OPENAI_API_KEY", "SPARE_KEY", "USED_TOKEN", "USER_KEY"]);
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -p runtime --test experiment only_the_keys`
Expected: does not compile, `no method named env_names`.

- [ ] **Step 3: Implement**

`config.rs`, beside `ModelsFile`:

```rust
impl ModelEntry {
    /// The environment variable with this model's API key.
    pub fn key_env(&self) -> Option<&str> {
        let default = (self.provider == Provider::Openai).then_some("OPENAI_API_KEY");
        self.api_key_env.as_deref().or(default)
    }
}
```

`models.rs`, in `openai_config`: `let key = e.key_env().unwrap_or_default();`.

`tools.rs`:

```rust
/// The names of the tools that agents were given.
pub type UsedTools = Arc<Mutex<BTreeSet<String>>>;

    /// The factory registered as `RemoteTool`. With `stand_ins` it checks the arguments and
    /// contacts nothing. It adds the name of each tool it builds to `used`.
    pub fn factory(
        self: &Arc<Self>,
        kind: EndpointKind,
        stand_ins: bool,
        used: UsedTools,
    ) -> ToolsetFactory {
        let catalog = self.clone();
        Arc::new(move |_registry, _ctx, args| {
            let result = catalog
                .build(args.as_ref(), kind, stand_ins, &used)
                .map_err(ConfigError::msg);
            Box::pin(async move { result })
        })
    }

    /// The environment variable with the token of `tool`.
    pub fn bearer_env(&self, tool: &str) -> Option<&str> {
        let auth = self.entries.get(tool)?.auth.as_ref()?;
        Some(&auth.bearer_env)
    }
```

`build` gets the parameter `used: &UsedTools` and, right after `entry` is found, `used.lock().insert(name.clone());`. Import `BTreeSet` and `parking_lot::Mutex`. In `validate.rs` pass `UsedTools::default()` in both calls.

`agent.rs`, in `AgentBundle::load`: `let used_tools = UsedTools::default();`, pass `used_tools.clone()` to `factory`, and return `tools: used_tools.lock().clone()` in the new field, documented as "Every `tools.yaml` name the agent uses."

`experiment.rs`: a field `tools: BTreeSet<String>` in `ExperimentPlan`; in `load`, `let mut tools_used = BTreeSet::new();` and, beside `used.extend(b.models)`, `tools_used.extend(b.tools)`; then

```rust
    /// The environment variables with the keys that the experiment's models and tools need.
    pub fn env_names(&self, team: &Team) -> BTreeSet<String> {
        let models = self.prices.keys().filter_map(|m| team.models.entry(m)?.key_env());
        let tools = self.tools.iter().filter_map(|t| team.tools.bearer_env(t));
        models.chain(tools).map(str::to_owned).collect()
    }
```

- [ ] **Step 4: Run the tests**

Run: `cargo test -p runtime`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
task fmt && task lint
git add -A && git commit -m "feat(runtime): name the keys an experiment needs"
```

---

### Task 3: Time limit, early signals and a given Git state

**Implements:** R17, R22

**Files:**
- Modify: `crates/runtime/src/commands.rs` — `experiment`, `run_experiment`, `mod` constants
- Modify: `crates/runtime/src/experiment.rs` — `run`, `run_until`, `git_state`, `mod tests`
- Modify: `crates/runner/src/main.rs` — `Command::Experiment` and its arm in `run`
- Modify: `crates/lab/src/main.rs` — the arm `Command::Experiment` in `run`
- Modify: `crates/runtime/tests/experiment.rs` — the two calls of `run_until`
- Modify: `docs/DATA_CONTRACTS.md` — section 3
- Test: `crates/runner/tests/process.rs`

**Interfaces:**
- Consumes: `gadk_server::lifecycle::shutdown_signal() -> impl Future<Output = ()> + Send + 'static`, which catches signals from the call on; `INTERRUPT_GRACE: Duration` (10 s); test helpers `experiment(replies, max_cost_usd) -> TempDir`, `run_experiment(dir, name) -> Command`, `output(Command) -> Output`, `signal(pid, name)`, `text(Vec<u8>) -> String`.
- Produces, in `runtime::experiment`: `#[derive(Debug, Clone, PartialEq, Eq)] pub struct GitState { pub commit: Option<String>, pub dirty: Option<bool> }`; `pub fn git_state(program: &str, dir: &Path) -> (GitState, Vec<String>)`; `#[derive(Debug, Clone, Default)] pub struct RunOptions { pub grace: Duration, pub git: Option<GitState> }`; `run_until(&self, team: &Team, out: &Path, stop: &CancellationToken, options: &RunOptions)`. In `runtime::commands`: `pub struct ExperimentRun<'a> { pub models: &'a Path, pub tools: &'a Path, pub agent_dir: &'a Path, pub name: &'a str, pub out: &'a Path, pub time_limit: Option<Duration>, pub git: Option<GitState> }`, `pub async fn experiment(run: ExperimentRun<'_>) -> Result<u8, Error>`, `pub fn experiment_path(agent_dir: &Path, name: &str) -> Result<PathBuf, Error>`.

- [ ] **Step 1: Write the failing tests** in `crates/runner/tests/process.rs`

```rust
/// The only file in `out/<folder>`.
fn stored(dir: &Path, folder: &str) -> Value {
    let mut files = std::fs::read_dir(dir.join("out").join(folder)).unwrap();
    let path = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_time_limit_stops_an_experiment_like_a_signal() {
    let dir = experiment("{text: hi, delay_ms: 1500}", "1");
    std::fs::write(
        dir.path().join("bot/evals/s.yaml"),
        "name: s\ncases: [{id: long, turns: [hi, ho], expect: [{regex: '.'}]}]\n",
    )
    .unwrap();
    let mut c = run_experiment(dir.path(), "x");
    c.args(["--time-limit", "1", "--git-commit", "abc", "--git-dirty", "true"]);
    let ran = output(c);
    let stderr = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(4), "{stderr}");
    assert!(stderr.contains("the time limit of 1 seconds is reached"), "{stderr}");
    let record = stored(dir.path(), "runs");
    assert_eq!(record["interrupted"], true);
    assert_eq!((&record["git_commit"], &record["git_dirty"]), (&json!("abc"), &json!(true)));
}

#[test]
fn a_signal_while_the_files_are_loading_is_not_lost() {
    let dir = experiment("{text: hi}", "1");
    let models = dir.path().join("models.yaml");
    let content = std::fs::read(&models).unwrap();
    std::fs::remove_file(&models).unwrap();
    // Reading a named pipe waits until something is written to it.
    assert!(Command::new("mkfifo").arg(&models).status().unwrap().success());
    let child = run_experiment(dir.path(), "x").spawn().unwrap();
    // Opening it waits for the runner to read, and by then the runner catches signals.
    let mut pipe = std::fs::OpenOptions::new().write(true).open(&models).unwrap();
    signal(child.id(), "-TERM");
    std::thread::sleep(Duration::from_millis(200));
    pipe.write_all(&content).unwrap();
    drop(pipe);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        // Each reader gets the whole file; the pause lets it see the end.
        while std::fs::write(&models, &content).is_ok() {
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let ran = child.wait_with_output().unwrap();
    let (stdout, stderr) = (text(ran.stdout), text(ran.stderr));
    assert_eq!(ran.status.code(), Some(4), "{stdout}{stderr}");
    assert!(stdout.contains("cost: $0.0000\n"), "{stdout}");
    for variant in stored(dir.path(), "experiments")["report"]["variants"].as_array().unwrap() {
        assert_eq!(variant["runs"][0]["transcript"]["error"], "interrupted");
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p runner --test process -- a_time_limit a_signal_while`
Expected: the first fails with `unexpected argument '--time-limit'` (exit code 1), the second with exit code `None`: the signal killed the process.

- [ ] **Step 3: Change `experiment.rs`**

```rust
/// The state of the checkout the files came from; `None` where Git cannot say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitState {
    pub commit: Option<String>,
    /// Whether there were uncommitted changes.
    pub dirty: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// How long runs in progress may go on after `stop`.
    pub grace: Duration,
    /// Default: what Git says about the agent folder.
    pub git: Option<GitState>,
}
```

`git_state` becomes `pub` and ends with `(GitState { commit: commit.ok(), dirty: dirty.ok() }, warnings.into_iter().collect())`; its unit test compares `(state.commit, state.dirty)`. `run` calls `self.run_until(team, out, &never, &RunOptions::default())`. In `run_until` replace `grace: Duration` by `options: &RunOptions`, use `options.grace` in `interruption`, and get the state with

```rust
        let (git, warnings) = match &options.git {
            Some(git) => (git.clone(), Vec::new()),
            None => git_state("git", &self.agent_dir),
        };
```

The record gets `git_commit: git.commit, git_dirty: git.dirty`. In `tests/experiment.rs` the two calls keep their future in a variable, so bind the options before it: `let options = RunOptions::default();` in the first and `let options = RunOptions { grace, ..Default::default() };` in the second, and pass `&options`.

- [ ] **Step 4: Change `commands.rs`.** Replace `experiment` (its body up to the call of `run_experiment`), and move its check of the name into `experiment_path`:

```rust
/// One run of an experiment from the command line.
pub struct ExperimentRun<'a> {
    pub models: &'a Path,
    pub tools: &'a Path,
    pub agent_dir: &'a Path,
    /// A file in `experiments/`, without `.yaml`.
    pub name: &'a str,
    pub out: &'a Path,
    /// Counted from the call; then the experiment stops as after a first signal.
    pub time_limit: Option<Duration>,
    /// The state of the checkout, when the files are not in it.
    pub git: Option<GitState>,
}

/// The file of the experiment `name`.
pub fn experiment_path(agent_dir: &Path, name: &str) -> Result<PathBuf, Error> {
    let folder = agent_dir.join("experiments");
    if name.contains(['/', '\\']) || name.contains("..") {
        return Err(Error::Setup(format!(
            "experiment {name:?}: must be the name of a file in experiments/, without .yaml; {}",
            there_are(experiment_names(&folder))
        )));
    }
    let path = folder.join(format!("{name}.yaml"));
    if !path.is_file() {
        return Err(Error::Setup(format!(
            "no experiment {name:?}: {} does not exist; {}",
            path.display(),
            there_are(experiment_names(&folder))
        )));
    }
    Ok(path)
}

/// Runs an experiment, printing what it will do and what came out. Returns the exit code. The
/// first signal or the time limit stops it with a partial report, and a second signal ends the
/// process.
pub async fn experiment(run: ExperimentRun<'_>) -> Result<u8, Error> {
    let started = Instant::now();
    // From here on: in a container nothing else would react to a signal.
    let mut first_signal = Box::pin(shutdown_signal());
    let team = load_team(run.models, run.tools)?;
    let path = experiment_path(run.agent_dir, run.name)?;
    let plan = ExperimentPlan::load(run.agent_dir, &team, &path).await?;
    let header = RootHeader::load(&run.agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name, LogOutput::Stderr).await?;
    let stop = CancellationToken::new();
    let stored = CancellationToken::new();
    let early = first_signal.as_mut().now_or_never().is_some();
    if early {
        // Before the first run could start.
        stop.cancel();
    }
    // On a task of its own, so that work which blocks this one does not hold up the signal.
    tokio::spawn({
        let (stop, stored) = (stop.clone(), stored.clone());
        let time_limit = run.time_limit;
        async move {
            if !early {
                let limit = async {
                    match time_limit {
                        Some(limit) => tokio::time::sleep_until(started + limit).await,
                        None => std::future::pending().await,
                    }
                };
                let limit_reached = tokio::select! {
                    () = &mut first_signal => false,
                    () = limit => true,
                };
                if limit_reached {
                    if !stored.is_cancelled() {
                        stop.cancel();
                        print_note(format_args!(
                            "stopping: the time limit of {} seconds is reached; model calls in progress have {} seconds",
                            time_limit.unwrap_or_default().as_secs(),
                            INTERRUPT_GRACE.as_secs()
                        ));
                    }
                    first_signal.await;
                }
            }
            let second_signal = shutdown_signal();
            stop.cancel();
            if stored.is_cancelled() {
                print_note("sending telemetry, then stopping; press Ctrl-C again to end at once");
            } else {
                print_note(format_args!(
                    "stopping: no new model call starts, and those in progress have {} seconds; press Ctrl-C again to end at once, without a report",
                    INTERRUPT_GRACE.as_secs()
                ));
            }
            second_signal.await;
            std::process::exit(EXIT_KILLED);
        }
    });
    let options = RunOptions {
        grace: INTERRUPT_GRACE,
        git: run.git.clone(),
    };
    let done = run_experiment(&plan, &team, run.out, &stop, &options, &stored).await;
    telemetry::shutdown(&providers).await;
    done
}
```

`run_experiment` takes `options: &RunOptions` after `stop` and passes it to `run_until`. New imports: `futures::FutureExt as _`, `std::path::PathBuf`, `tokio::time::Instant`, `crate::experiment::{GitState, RunOptions}`.

- [ ] **Step 5: Change the two programs.** `crates/runner/src/main.rs`, in `Command::Experiment` after `out`:

```rust
        /// Stop after this many seconds, with a partial report.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        time_limit: Option<u64>,
        /// The commit of the checkout the files come from, when they are not in one.
        #[arg(long, requires = "git_dirty")]
        git_commit: Option<String>,
        /// Whether that checkout had uncommitted changes.
        #[arg(long, requires = "git_commit", action = clap::ArgAction::Set)]
        git_dirty: Option<bool>,
```

and its arm:

```rust
        Command::Experiment {
            files,
            name,
            out,
            time_limit,
            git_commit,
            git_dirty,
        } => {
            commands::experiment(ExperimentRun {
                models: &files.models,
                tools: &files.tools,
                agent_dir: &files.agent,
                name: &name,
                out: &out,
                time_limit: time_limit.map(Duration::from_secs),
                git: git_commit.map(|commit| GitState {
                    commit: Some(commit),
                    dirty: git_dirty,
                }),
            })
            .await
        }
```

`crates/lab/src/main.rs`, arm `Command::Experiment`:

```rust
        Command::Experiment { agent, name, out } => {
            let dir = agent_dir(&root, &agent)?;
            // Before the reports folder is made.
            team()?;
            let out = match out {
                Some(out) => out,
                // Git ignores the reports, so they do not mark the next run as changed.
                None => new::reports_folder(&root.join(".lab"))?,
            };
            commands::experiment(ExperimentRun {
                models: &root.join("models.yaml"),
                tools: &root.join("tools.yaml"),
                agent_dir: &dir,
                name: &name,
                out: &out,
                time_limit: None,
                git: None,
            })
            .await
        }
```

- [ ] **Step 6: Run the tests**

Run in parallel: `cargo test -p runner --test process` and, with another `CARGO_TARGET_DIR`, `cargo test -p runtime -p lab`
Expected: all pass, the existing signal tests included.

- [ ] **Step 7: Contract and commit.** In "Stopping" of `docs/DATA_CONTRACTS.md`: "`runner experiment --time-limit <seconds>` does the same when the time is over, counted from the start of the program. A signal that comes while the files are loading also counts: every run is then `interrupted`." At `git_commit`, `git_dirty`: "`runner experiment --git-commit <sha> --git-dirty <bool>` sets both, for files that are not in a checkout."

```bash
task fmt && task lint
git add -A && git commit -m "feat(runner): a time limit for experiments"
```

---

### Task 4: gadk 0.6.2

**Implements:** the Global Constraint on gadk's version; needed by R19

**Files:**
- Modify: `Cargo.toml` — the 20 `gadk-*` lines
- Modify: `Cargo.lock`

**Interfaces:**
- Consumes: gadk 0.6.2 on crates.io (phase 1). If it is not there yet, stop and tell the controller; never pin a path. The controller may allow a pushed gadk commit for this branch.
- Produces: `ReportStore::open_with_env(url: &str, env: &dyn EnvProvider)` and `ReportStore::put_file(&self, path: &str, json: &str) -> Result<bool, MonitorError>` for Task 5.

- [ ] **Step 1: Check that it is published**

Run: `cargo info gadk-eval-monitor@0.6.2 | head -3`
Expected: the crate's description and `version: 0.6.2`.

- [ ] **Step 2: Change the versions**

```bash
sed -i '' '/^gadk-/s/0\.6\.1/0.6.2/' Cargo.toml
cargo update $(sed -n 's/^\(gadk-[a-z-]*\) = .*/-p \1/p' Cargo.toml | tr '\n' ' ')
grep -c 'git+' Cargo.lock   # 0
grep -A1 'name = "gadk-' Cargo.lock | grep version | sort | uniq -c   # only 0.6.2
```

- [ ] **Step 3: Run the tests and commit**

Run: `cargo test --workspace && task sec`
Expected: all pass.

```bash
git add Cargo.toml Cargo.lock && git commit -m "build(deps): gadk 0.6.2"
```

---

### Task 5: Output in a bucket

**Implements:** R19, R20, R21

**Files:**
- Create: `crates/runtime/src/output.rs`
- Modify: `crates/runtime/src/lib.rs` — add `pub mod output;`
- Modify: `crates/runtime/src/experiment.rs` — `RunRecord`, `run`, `run_until`; remove `REPORTS`, `RUNS`, `open_output`
- Modify: `crates/runtime/src/commands.rs` — `experiment`, `run_experiment`
- Modify: `crates/runner/src/main.rs`, `crates/lab/src/main.rs` — the help text of `--out`
- Modify: `crates/runtime/tests/common/mod.rs` — new `Bucket`
- Modify: `crates/runtime/tests/experiment.rs` — `an_output_that_cannot_be_written_is_refused_before_any_call`, the two calls of `run_until`
- Modify: `docs/DATA_CONTRACTS.md` — section 3, `docs/ARCHITECTURE.md` — the module table, `README.md` — the `lab experiment` row
- Test: `crates/runtime/tests/output.rs`, `crates/runner/tests/process.rs`

**Interfaces:**
- Consumes: `Inputs::to_json(&self) -> String` and `ExperimentPlan::inputs(&self, team, written: &[PathBuf])` (Task 1); `RunOptions` (Task 3); `ReportStore::open_with_env`, `put_file` (Task 4); `ReportStore::put_experiment(&self, report: &ExperimentReport) -> Result<String, MonitorError>`; the public field `ExperimentReport.generated_at: jiff::Timestamp`.
- Produces: `pub struct Output` in `runtime::output` with `pub fn open(out: &Path, env: &dyn EnvProvider) -> Result<Output, Error>` and `pub fn with_retry(self, limit: Duration, pause: Duration) -> Output`; `run_until(&self, team: &Team, output: &Output, stop: &CancellationToken, options: &RunOptions)`; the field `pub inputs: Option<String>` in `RunRecord`, after `inputs_sha256`.

- [ ] **Step 1: Write the stand-in bucket** in `tests/common/mod.rs`

```rust
/// How a [`Bucket`] answers an upload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    /// Stores nothing.
    Refuse(u16),
    /// Stores the object but fails to say so.
    Lose,
}

/// A stand-in for Cloud Storage that only takes new objects.
#[derive(Clone, Default)]
pub struct Bucket {
    pub host: String,
    pub objects: Arc<Mutex<BTreeMap<String, String>>>,
    /// The answers to the next uploads whose name contains the text; then it works.
    pub script: Arc<Mutex<Vec<(&'static str, Answer)>>>,
}

impl Bucket {
    pub async fn start(script: &[(&'static str, Answer)]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bucket = Self {
            host: listener.local_addr().unwrap().to_string(),
            script: Arc::new(Mutex::new(script.to_vec())),
            ..Self::default()
        };
        let state = bucket.clone();
        let upload = move |uri: axum::http::Uri, body: String| async move { state.upload(&uri, body) };
        let app = axum::Router::new()
            .route("/upload/storage/v1/b/bucket/o", axum::routing::post(upload));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        bucket
    }

    fn upload(&self, uri: &axum::http::Uri, body: String) -> (StatusCode, &'static str) {
        let query = url::form_urlencoded::parse(uri.query().unwrap().as_bytes());
        let name = query.into_iter().find(|(k, _)| k == "name").unwrap().1.into_owned();
        let mut script = self.script.lock().unwrap();
        let next = script.iter().position(|(part, _)| name.contains(part));
        let answer = next.map(|i| script.remove(i).1);
        if let Some(Answer::Refuse(status)) = answer {
            return (StatusCode::from_u16(status).unwrap(), "{}");
        }
        let mut objects = self.objects.lock().unwrap();
        // What Cloud Storage says to an account that may only create objects.
        if objects.contains_key(&name) {
            return (StatusCode::FORBIDDEN, "{}");
        }
        objects.insert(name, body);
        match answer {
            Some(_) => (StatusCode::SERVICE_UNAVAILABLE, "{}"),
            None => (StatusCode::OK, "{}"),
        }
    }

    pub fn env(&self) -> MapEnv {
        MapEnv([("STORAGE_EMULATOR_HOST".to_owned(), self.host.clone())].into())
    }

    /// The objects under `lab/<folder>/`, by the rest of their name.
    pub fn folder(&self, folder: &str) -> Vec<(String, Value)> {
        let objects = self.objects.lock().unwrap();
        let prefix = format!("lab/{folder}/");
        let of_folder = objects.iter().filter_map(|(name, text)| {
            let rest = name.strip_prefix(&prefix)?;
            Some((rest.to_owned(), serde_json::from_str(text).unwrap()))
        });
        of_folder.collect()
    }
}
```

Add `use std::collections::BTreeMap;` to the imports.

- [ ] **Step 2: Write the failing tests** in the new file `crates/runtime/tests/output.rs`

```rust
//! Experiments that store their output in a bucket.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use common::{Answer, Bucket, TeamDir, main_model};
use runtime::Error;
use runtime::experiment::{ExperimentPlan, Outcome, RunOptions};
use runtime::output::Output;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

fn team() -> TeamDir {
    let t = TeamDir::new(&main_model("{text: hi}"));
    t.write(
        "agents/bot/evals/s.yaml",
        "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n",
    );
    t.write(
        "agents/bot/experiments/x.yaml",
        "set: ../evals/s.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n",
    );
    t
}

/// Runs the experiment with retries for `limit`. Also returns the number of model calls.
async fn run(t: &TeamDir, out: &Path, bucket: &Bucket, limit: Duration) -> (Result<Outcome, Error>, usize) {
    let team = t.team();
    let path = t.agent_dir().join("experiments/x.yaml");
    let plan = ExperimentPlan::load(&t.agent_dir(), &team, &path).await.unwrap();
    let output = Output::open(out, &bucket.env())
        .unwrap()
        .with_retry(limit, Duration::from_millis(10));
    let (stop, options) = (CancellationToken::new(), RunOptions::default());
    let done = plan.run_until(&team, &output, &stop, &options).await;
    (done, team.models.fake("main").unwrap().calls())
}

/// The hash of saved inputs, as docs/DATA_CONTRACTS.md describes it.
fn hash_of(files: &Value) -> String {
    use sha2::{Digest as _, Sha256};

    let files: BTreeMap<_, _> = files.as_object().unwrap().iter().collect();
    let mut hash = Sha256::new();
    for (name, content) in files {
        for text in [name.as_str(), content["text"].as_str().unwrap()] {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text);
        }
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(300);

async fn in_bucket(script: &[(&'static str, Answer)], limit: Duration) -> (Bucket, Result<Outcome, Error>, usize) {
    let bucket = Bucket::start(script).await;
    let (done, calls) = run(&team(), Path::new("gs://bucket/lab"), &bucket, limit).await;
    (bucket, done, calls)
}

#[tokio::test]
async fn a_bucket_gets_what_a_folder_gets_and_the_inputs() {
    let (bucket, done, calls) = in_bucket(&[], LONG).await;
    let record = done.unwrap().record;
    assert_eq!(calls, 2);
    let [(report, _)] = &bucket.folder("experiments")[..] else { panic!("one report") };
    let [(run_record, stored)] = &bucket.folder("runs")[..] else { panic!("one record") };
    let [(inputs, copy)] = &bucket.folder("inputs")[..] else { panic!("one copy") };
    assert_eq!((report, run_record), (&record.report, &record.report));
    assert_eq!(stored, &serde_json::to_value(&record).unwrap());
    assert_eq!(record.inputs.as_deref(), Some(inputs.as_str()));
    assert!(inputs.starts_with("x-"), "{inputs}");
    assert_eq!(copy["inputs_sha256"], *record.inputs_sha256);
    assert!(copy["files"]["agent/agent.yaml"]["text"].as_str().unwrap().contains("Be brief."));
    assert_eq!(hash_of(&copy["files"]), record.inputs_sha256);

    let t = team();
    let folder = t.dir.path().join("out");
    let local = run(&t, &folder, &bucket, LONG).await.0.unwrap().record;
    assert_eq!((local.inputs.as_ref(), &local.inputs_sha256), (None, &record.inputs_sha256));
    let read = |name: &str| -> Value {
        let path = folder.join(name).join(&local.report);
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&read("runs")), keys(stored));
    let variants = |v: &Value| v["variants"].clone();
    assert_eq!(variants(&read("experiments")), variants(&bucket.folder("experiments")[0].1));
}

#[tokio::test]
async fn without_the_inputs_no_model_is_called() {
    let twice = [("inputs/", Answer::Refuse(503)), ("inputs/", Answer::Lose)];
    let (bucket, done, calls) = in_bucket(&twice, LONG).await;
    let named = done.unwrap().record.inputs.unwrap();
    assert_eq!(calls, 2);
    let copies = bucket.folder("inputs");
    assert_eq!(copies.len(), 2, "each attempt has a name of its own");
    assert!(copies.iter().any(|(name, _)| *name == named));

    let (bucket, done, calls) = in_bucket(&[("inputs/", Answer::Refuse(403)); 100], SHORT).await;
    let e = done.err().unwrap();
    assert_eq!((e.exit_code(), calls), (1, 0), "{e}");
    assert!(e.to_string().contains("gs://bucket/lab") && e.to_string().contains("403"), "{e}");
    assert!(bucket.objects.lock().unwrap().is_empty());
}

#[tokio::test]
async fn storing_the_results_is_retried() {
    for script in [
        &[("experiments/", Answer::Refuse(503)), ("experiments/", Answer::Refuse(403))][..],
        // The first name is then taken, which this bucket reports as 403.
        &[("experiments/", Answer::Lose)],
        &[("runs/", Answer::Refuse(503))],
        &[("runs/", Answer::Lose)],
    ] {
        let (bucket, done, _) = in_bucket(script, LONG).await;
        let record = done.unwrap().record;
        let named = |folder: &str| bucket.folder(folder).into_iter().find(|(n, _)| *n == record.report);
        assert!(named("experiments").is_some(), "{script:?}");
        assert_eq!(named("runs").unwrap().1["report"], *record.report, "{script:?}");
    }
}

#[tokio::test]
async fn what_could_not_be_stored_is_named() {
    for (folder, want, stored) in [
        ("experiments/", "the results are lost", 0),
        ("runs/", "but not its run record", 1),
    ] {
        let (bucket, done, calls) = in_bucket(&[(folder, Answer::Refuse(500)); 100], SHORT).await;
        let e = done.err().unwrap();
        assert_eq!((e.exit_code(), calls), (2, 2), "{e}");
        assert!(e.to_string().contains(want), "{e}");
        assert!(bucket.folder("experiments").len() >= stored);
    }
}
```

- [ ] **Step 3: Run them to see them fail**

Run: `cargo test -p runtime --test output`
Expected: does not compile, `could not find output in runtime`.

- [ ] **Step 4: Write `crates/runtime/src/output.rs`**

```rust
//! Where an experiment's report, run record and inputs go: a folder or a bucket.

use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gadk_eval_monitor::{ExperimentReport, MonitorError, ReportStore};
use gadk_platform::env::EnvProvider;
use jiff::Timestamp;
use tokio::time::Instant;

use crate::error::Error;
use crate::experiment::RunRecord;
use crate::inputs::Inputs;

/// The folders in the output. gadk's reports go to the first.
const REPORTS: &str = "experiments";
const RUNS: &str = "runs";
const INPUTS: &str = "inputs";

/// How long uploads are tried, requests in progress included. A stopped pod has 60 seconds in all.
const RETRY_LIMIT: Duration = Duration::from_secs(30);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(8);

pub struct Output {
    store: ReportStore,
    /// As the user gave it.
    out: PathBuf,
    /// The folders that get written; none for a bucket.
    written: Vec<PathBuf>,
    in_bucket: bool,
    limit: Duration,
    pause: Duration,
}

impl Output {
    /// Opens `gs://<bucket>[/<prefix>]` or a folder. Checks that a folder can be written; for a
    /// bucket only storing something shows it, see [`put_inputs`](Self::put_inputs).
    pub fn open(out: &Path, env: &dyn EnvProvider) -> Result<Self, Error> {
        let setup = |path: &Path, e: &dyn std::fmt::Display| {
            Error::Setup(format!("output {}: {e}", path.display()))
        };
        let in_bucket = out.to_str().is_some_and(|s| s.starts_with("gs://"));
        let url = out
            .to_str()
            .filter(|s| in_bucket || !s.contains("://"))
            .ok_or_else(|| setup(out, &"must be a folder with a UTF-8 path, or a gs:// URL"))?;
        let mut written = Vec::new();
        for name in [REPORTS, RUNS].into_iter().filter(|_| !in_bucket) {
            let dir = out.join(name);
            let probe = dir.join(format!(".write-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&probe, "test"))
                .and_then(|()| std::fs::remove_file(&probe))
                .and_then(|()| dir.canonicalize())
                .map(|dir| written.push(dir))
                .map_err(|e| setup(&dir, &e))?;
        }
        Ok(Self {
            store: ReportStore::open_with_env(url, env).map_err(|e| setup(out, &e))?,
            out: out.to_path_buf(),
            written,
            in_bucket,
            limit: RETRY_LIMIT,
            pause: FIRST_PAUSE,
        })
    }

    /// Tries uploads for `limit`, with `pause` after the first failure and twice as long after each
    /// other one.
    #[must_use]
    pub fn with_retry(self, limit: Duration, pause: Duration) -> Self {
        Self {
            limit,
            pause,
            ..self
        }
    }

    pub(crate) fn written(&self) -> &[PathBuf] {
        &self.written
    }

    /// Where the report `name` is, for people.
    pub(crate) fn address(&self, name: &str) -> String {
        self.out.join(REPORTS).join(name).display().to_string()
    }

    /// Stores a copy of the inputs in a bucket and returns its name. A folder gets none, because the
    /// files are beside it. On GKE a new pod can sign in only after a few seconds.
    pub(crate) async fn put_inputs(
        &self,
        experiment: &str,
        inputs: &Inputs,
    ) -> Result<Option<String>, Error> {
        if !self.in_bucket {
            return Ok(None);
        }
        let json = inputs.to_json();
        let mut retry = Retry::new(self);
        loop {
            // A new name each time: after a lost answer the old one is taken.
            let time = Timestamp::now().strftime("%Y%m%dT%H%M%SZ");
            let name = format!("{experiment}-{time}-{}.json", random_hex());
            let path = format!("{INPUTS}/{name}");
            let Err(e) = retry.attempt(self.create(&path, &json)).await else {
                return Ok(Some(name));
            };
            if !retry.pause().await {
                return Err(Error::Setup(format!(
                    "output {}: storing the inputs: {e}; nothing was run",
                    self.out.display()
                )));
            }
        }
    }

    /// Stores the report and its run record, and names the report in both. Each retry stores both
    /// again under a new time: an account that may only create objects can get the same refusal for
    /// a name that is taken as for a missing permission.
    pub(crate) async fn put(
        &self,
        report: &mut ExperimentReport,
        record: &mut RunRecord,
    ) -> Result<(), Error> {
        if !self.in_bucket {
            record.report = self.store.put_experiment(report).await.map_err(Error::runtime)?;
            let path = self.out.join(RUNS).join(&record.report);
            return std::fs::write(path, to_json(record)?).map_err(Error::runtime);
        }
        let mut retry = Retry::new(self);
        let mut stored = None;
        loop {
            let pair = async {
                let put = self.store.put_experiment(report).await;
                record.report = put.map_err(|e| e.to_string())?;
                stored = Some(record.report.clone());
                let json = to_json(record).map_err(|e| e.to_string())?;
                self.create(&format!("{RUNS}/{}", record.report), &json).await
            };
            let Err(e) = retry.attempt(pair).await else {
                return Ok(());
            };
            if !retry.pause().await {
                return Err(Error::Runtime(match stored {
                    Some(name) => format!(
                        "the report is stored as {}, but not its run record: {e}",
                        self.address(&name)
                    ),
                    None => format!(
                        "the report could not be stored in {}, so the results are lost: {e}",
                        self.out.display()
                    ),
                }));
            }
            report.generated_at = Timestamp::now();
        }
    }

    async fn create(&self, path: &str, json: &str) -> Result<(), String> {
        match self.store.put_file(path, json).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("{path} exists already")),
            Err(MonitorError::Store(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn to_json(record: &RunRecord) -> Result<String, Error> {
    serde_json::to_string_pretty(record).map_err(Error::runtime)
}

/// Eight random hexadecimal digits, for names that must differ.
pub fn random_hex() -> String {
    let random = RandomState::new().build_hasher().finish();
    format!("{:08x}", random & 0xffff_ffff)
}

/// The time left for one thing to store.
struct Retry {
    deadline: Instant,
    pause: Duration,
}

impl Retry {
    fn new(output: &Output) -> Self {
        Self {
            deadline: Instant::now() + output.limit,
            pause: output.pause,
        }
    }

    async fn attempt<T>(
        &self,
        upload: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::time::timeout_at(self.deadline, upload)
            .await
            .unwrap_or_else(|_| Err("no answer in time".to_owned()))
    }

    /// Waits before the next attempt; `false` when there is no time for one.
    async fn pause(&mut self) -> bool {
        if Instant::now() + self.pause >= self.deadline {
            return false;
        }
        tokio::time::sleep(self.pause).await;
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        true
    }
}
```

- [ ] **Step 5: Use it in `experiment.rs`**

Remove `REPORTS`, `RUNS` and `open_output`. `RunRecord` gets, after `inputs_sha256`:

```rust
    /// The copy of the inputs in the bucket's `inputs/`; `null` for a folder.
    pub inputs: Option<String>,
```

`run` and the start and end of `run_until`:

```rust
    /// Runs every variant and stores the report and its run record in the folder or bucket `out`.
    pub async fn run(&self, team: &Team, out: &Path) -> Result<Outcome, Error> {
        let output = Output::open(out, &ProcessEnv)?;
        let never = CancellationToken::new();
        self.run_until(team, &output, &never, &RunOptions::default()).await
    }
```

In `run_until`, `out: &Path` becomes `output: &Output`; the first line (`open_output`) goes; the hash becomes

```rust
        let inputs = self.inputs(team, output.written())?;
```

After the judge and the simulator are built, and before `let turns`, so that a missing key is found first:

```rust
        // Before the first model call: this also shows that the bucket can be written.
        let stored_inputs = output.put_inputs(&self.name, &inputs).await?;
```

At the end, `report` becomes `mut`, the record is built with `report: String::new()`, `inputs_sha256: inputs.sha256()` and `inputs: stored_inputs`, and storing is `output.put(&mut report, &mut record).await?;` in place of `put_experiment` and the writing of the file. Add `use gadk_platform::env::ProcessEnv;`.

- [ ] **Step 6: Use it in `commands.rs`**

`run_experiment` takes `output: &Output` instead of `out: &Path`, and prints the address with `print_result(format_args!("report: {}", output.address(&record.report)))?;`. In `experiment`, open it after `telemetry::init`, so that the providers are still shut down on an error:

```rust
    let done = match Output::open(run.out, &ProcessEnv) {
        Ok(output) => run_experiment(&plan, &team, &output, &stop, &options, &stored).await,
        Err(e) => Err(e),
    };
```

The size line now comes after the output is opened. Help text of `--out` in `runner`: "Where to store the report: a folder or gs://<bucket>[/<prefix>]."; in `lab`: "Where to store the report: a folder or gs://<bucket>[/<prefix>] [default: .lab/reports in the team folder].".

In `tests/experiment.rs`: remove the row with `gs://bucket/reports` from `an_output_that_cannot_be_written_is_refused_before_any_call`, and in the two tests that call `run_until` bind `let output = Output::open(&out, &MapEnv::default()).unwrap();` before the call and pass `&output`.

- [ ] **Step 7: Test the program** in `crates/runner/tests/process.rs`

```rust
#[test]
fn an_experiment_stores_its_output_in_a_bucket() {
    let dir = experiment("{text: hi}", "1");
    let (host, uploads) = collector();
    let mut c = command(
        dir.path(),
        "experiment",
        &["--name", "x", "--out", "gs://evals/lab"],
    );
    c.env("STORAGE_EMULATOR_HOST", host);
    let ran = output(c);
    let (stdout, stderr) = (text(ran.stdout), text(ran.stderr));
    assert_eq!(ran.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("\nreport: gs://evals/lab/experiments/x-"), "{stdout}");
    let paths: Vec<_> = uploads.try_iter().map(|(path, _)| path).collect();
    let folders = ["inputs", "experiments", "runs"];
    assert_eq!(paths.len(), folders.len(), "{paths:?}");
    for (path, folder) in paths.iter().zip(folders) {
        assert!(path.contains(&format!("name=lab%2f{folder}%2fx-")), "{paths:?}");
    }
}
```

`collector()` answers every POST with 200, which is enough here, and gives paths in lowercase.

- [ ] **Step 8: Run the tests**

Run in parallel, each with its own `CARGO_TARGET_DIR`: `cargo test -p runtime`, `cargo test -p runner`, `cargo test -p lab`
Expected: all pass.

- [ ] **Step 9: Docs and commit**

`docs/DATA_CONTRACTS.md`, section 3: replace the sentence "The output must be a folder, not a URL. …" by:

```markdown
`--out` takes a folder or `gs://<bucket>[/<prefix>]`, with Google's default credentials. An experiment that cannot write there fails with exit code 1 before its first model call.

A bucket also gets `inputs/<experiment>-<time>-<random>.json`, a copy of the inputs, before the first model call. It has `inputs_sha256` and `files`: for each name that the hash covers, `text`, or `base64` for a file that is not UTF-8. Whoever can read the bucket can read these prompts and conversations. To get a file back:

    gcloud storage cat gs://<bucket>/<prefix>/inputs/<name> | jq -j '.files["agent/agent.yaml"].text'

To check the hash: for each name in byte order, hash the length of the name as 8 bytes, big-endian, the name, the length of the content in the same way, and the content, all in one SHA-256.

Uploads are tried for 30 seconds. Then the exit code is 2, and the message says whether the report or only its run record is missing. The account needs only the permission to create objects. When an answer is lost, a report can be stored a few times under different names.
```

Add a row for `inputs` after `inputs_sha256`: "The copy of the inputs in `inputs/`; `null` for a folder". `docs/ARCHITECTURE.md`, module table: `inputs` "The files an experiment depends on, and their hash"; `output` "Stores reports, run records and inputs in a folder or a bucket". `README.md`: `--out <folder or gs:// URL>`.

```bash
task fmt && task lint && task verify-handoff
git add -A && git commit -m "feat(runtime): experiments can store their output in a bucket"
```
