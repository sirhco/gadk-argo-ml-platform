# Cluster Experiments, Phase 3: Lab Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Submit an experiment from a laptop, follow it, list jobs and stop them.

**Architecture:** `lab` runs the `kubectl` program. `job` turns inputs into manifests and Kubernetes objects into states, without input or output. `follow` watches the pod, polls the Job until the container runs, and reads the output, all at once. `files` decides what is sent. `cluster` has the four commands.

**Tech Stack:** Rust 2024, tokio processes, serde_json, jiff, `kubectl` 1.28 or later.

**Phases:** this is phase 3 of 4 for `docs/orchestration/specs/2026-12-22-cluster-experiments-design.md`. It needs phase 2.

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

Also: work on branch `feat/cluster-experiments`. Run commands through `mise exec --` or an activated mise. No test contacts a cluster: tests put a script named `kubectl` on the `PATH`. Do not push.

The code of `job`, `kubectl`, `follow` and `cluster` below was compiled and tested as a draft, against the script and by hand on a kind cluster with Kubernetes 1.37. Copy it as it is; when a test fails, look first at what differs from the draft.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R1: `cluster.yaml` | Task 1 |
| R2: the hashed files are sent | Task 4 |
| R3: hidden files | Task 4 (checked in phase 2) |
| R4: size, files outside | Task 4 |
| R5: Job and ConfigMap | Task 2 (manifests), Task 4 |
| R6: context and namespace | Task 3 |
| R7: output and exit code | Task 3, Task 4 (`--detach`) |
| R8: Ctrl-C | Task 3, Task 4 |
| R9: broken connections | Task 3 |
| R10: cannot start | Task 2 (rules), Task 3, Task 4 (deletes) |
| R11: `lab jobs` | Task 2 (table), Task 3 |
| R12: `lab logs` | Task 3 |
| R13: `lab stop` | Task 3 |
| R14, R15, R16, R18: the Job | Task 2 |

R17 and R19 to R22 are in phase 2, R23 to R26 in phase 4, R27 and R28 in phase 1.

Two rules go beyond the spec's table of states, because the draft on a real cluster showed the need. A Job that is `Complete` but whose pod is gone, for example because its node was removed, is `done`. A pod that is deleted before its container exists can end as `Failed` with exit code 137; it counts as never started, not as `lost`.

---

### Task 1: `cluster.yaml`

**Implements:** R1

**Files:**
- Modify: `crates/runtime/src/config.rs` — new `ClusterFile`, after `PlatformFile`; `mod tests`
- Modify: `crates/runtime/src/validate.rs` — `validate`
- Create: `crates/runtime/testdata/fuzz/cluster/ok-full.yaml`, `ok-short.yaml`, `bad-key-in-env.yaml`, `bad-tag.yaml`
- Create: `examples/team/cluster.yaml`
- Modify: `docs/DATA_CONTRACTS.md` — a section after `platform.yaml`
- Test: `crates/runtime/tests/seeds.rs`, `crates/runtime/tests/validate.rs`

**Interfaces:**
- Consumes: in `config.rs`, `fn checked<'de, D, T>(d: D, expected: &str, ok: impl FnOnce(&T) -> bool) -> Result<T, D::Error>` and `pub fn read_yaml<T: DeserializeOwned>(path: &Path) -> Result<T, Problem>`; in `validate.rs`, `Problems::check<T>(&mut self, Result<T, Problem>) -> Option<T>` and `dir_of(&Path) -> &Path`; in `tests/seeds.rs`, `replay::<T>(kind)`.
- Produces: `pub struct runtime::config::ClusterFile` with the public fields `namespace, image, reports, service_account, keys_secret: String`, `google_credentials_secret: Option<String>`, `cpu, memory: String`, `time_limit_seconds: u64`, `env: BTreeMap<String, String>`.

- [ ] **Step 1: Write the failing tests.** In `mod tests` of `config.rs`:

```rust
    #[test]
    fn a_cluster_file_is_read_strictly() {
        let image = format!("r.example/runner@sha256:{}", "0a".repeat(32));
        let base = format!("namespace: team-a\nimage: '{image}'\nreports: gs://b/lab\n");
        let read = |more: &str| parse_yaml::<ClusterFile>(&format!("{base}{more}\n"));
        let f = read("").unwrap();
        assert_eq!((f.namespace.as_str(), f.image, f.reports.as_str()), ("team-a", image.clone(), "gs://b/lab"));
        assert_eq!((f.service_account.as_str(), f.keys_secret.as_str()), ("experiment", "experiment-keys"));
        assert_eq!((f.cpu.as_str(), f.memory.as_str(), f.time_limit_seconds), ("1", "1Gi", 3600));
        assert!(f.google_credentials_secret.is_none() && f.env.is_empty());
        for good in [
            "cpu: 2",
            "cpu: 0.5",
            "cpu: 500m",
            "memory: 512Mi",
            "google_credentials_secret: google",
            "env: {GOOGLE_CLOUD_PROJECT: p, STORAGE_EMULATOR_HOST: 'gcs:4443'}",
            "time_limit_seconds: 60",
            "time_limit_seconds: 86400",
        ] {
            read(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        for (bad, want) in [
            ("cpu: 0", "`cpu`"),
            ("cpu: fast", "`cpu`"),
            ("memory: 5", "`memory`"),
            ("keys_secret: My_Keys", "`keys_secret`"),
            ("service_account: ''", "`service_account`"),
            ("google_credentials_secret: a/b", "`google_credentials_secret`"),
            ("env: {OPENAI_API_KEY: k}", "`env`"),
            ("time_limit_seconds: 59", "`time_limit_seconds`"),
            ("time_limit_seconds: 86401", "`time_limit_seconds`"),
            ("queue: fast", "queue"),
        ] {
            let e = read(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
        for (from, to) in [
            ("team-a", "Team"),
            ("team-a", "a.b"),
            ("0a0a'", "'"),
            ("@sha256:", ":"),
            ("gs://b/lab", "s3://b"),
            ("gs://b/lab", "gs://"),
            ("gs://b/lab", "gs://b//lab"),
        ] {
            let text = base.replacen(from, to, 1);
            assert!(parse_yaml::<ClusterFile>(&text).is_err(), "{text}");
        }
    }
```

In `tests/validate.rs`, with its own helpers for a valid team (`TeamDir` from `common`):

```rust
#[tokio::test]
async fn a_broken_cluster_file_is_a_problem() {
    let t = TeamDir::new(&main_model(""));
    let check = async || {
        let root = t.dir.path();
        validate(&root.join("models.yaml"), &root.join("tools.yaml"), &[t.agent_dir()]).await
    };
    check().await.unwrap();
    t.write("cluster.yaml", "namespace: team-a\n");
    let e = check().await.unwrap_err().to_string();
    assert!(e.contains("cluster.yaml") && e.contains("image"), "{e}");
}
```

In `tests/seeds.rs`, with `ClusterFile` in the import:

```rust
#[test]
fn cluster() {
    replay::<ClusterFile>("cluster");
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p runtime cluster`
Expected: does not compile, `cannot find type ClusterFile`.

- [ ] **Step 3: Implement.** In `config.rs`:

```rust
/// `cluster.yaml`: where `lab submit` runs experiments.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterFile {
    #[serde(deserialize_with = "namespace")]
    pub namespace: String,
    /// `<name>@sha256:<digest>`.
    #[serde(deserialize_with = "image")]
    pub image: String,
    /// `gs://<bucket>[/<prefix>]`.
    #[serde(deserialize_with = "reports")]
    pub reports: String,
    #[serde(default = "default_service_account", deserialize_with = "service_account")]
    pub service_account: String,
    /// The Secret whose keys are the names of environment variables.
    #[serde(default = "default_keys_secret", deserialize_with = "keys_secret")]
    pub keys_secret: String,
    /// A Secret with the key `credentials.json`, for clusters without Workload Identity.
    #[serde(default, deserialize_with = "google_credentials_secret")]
    pub google_credentials_secret: Option<String>,
    #[serde(default = "default_cpu", deserialize_with = "cpu")]
    pub cpu: String,
    #[serde(default = "default_memory", deserialize_with = "memory")]
    pub memory: String,
    #[serde(default = "default_time_limit", deserialize_with = "time_limit")]
    pub time_limit_seconds: u64,
    /// Plain settings; keys belong in the Secret.
    #[serde(default, deserialize_with = "cluster_env")]
    pub env: BTreeMap<String, String>,
}

/// The settings `env` may have. A fixed list, so that no key ends up in the file.
const CLUSTER_ENV: [&str; 4] = [
    "GOOGLE_CLOUD_PROJECT",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "STORAGE_EMULATOR_HOST",
];

fn default_service_account() -> String {
    "experiment".to_owned()
}

fn default_keys_secret() -> String {
    "experiment-keys".to_owned()
}

fn default_cpu() -> String {
    "1".to_owned()
}

fn default_memory() -> String {
    "1Gi".to_owned()
}

fn default_time_limit() -> u64 {
    3600
}

/// Whether Kubernetes takes `name` for a resource: lowercase letters, digits, `-` and `.`.
fn is_resource_name(name: &str) -> bool {
    let word = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.len() <= 253
        && name.split('.').all(|part| {
            let bytes = part.as_bytes();
            bytes.first().is_some_and(|c| word(*c))
                && bytes.last().is_some_and(|c| word(*c))
                && bytes.iter().all(|c| word(*c) || *c == b'-')
        })
}

fn namespace<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`namespace` to be lowercase letters, digits and '-', at most 63";
    checked(d, expected, |s: &String| {
        is_resource_name(s) && !s.contains('.') && s.len() <= 63
    })
}

fn image<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(
        d,
        "`image` to be <name>@sha256:<64 hexadecimal digits>",
        |s: &String| {
            s.split_once("@sha256:").is_some_and(|(name, digest)| {
                let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_graphic() && b != b'@')
                    && digest.len() == 64
                    && digest.bytes().all(hex)
            })
        },
    )
}

fn reports<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(
        d,
        "`reports` to be gs://<bucket>[/<prefix>]",
        |s: &String| {
            s.strip_prefix("gs://").is_some_and(|rest| {
                let mut parts = rest.split('/');
                parts.next().is_some_and(|bucket| {
                    let ok = |b: u8| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)
                    };
                    !bucket.is_empty() && bucket.bytes().all(ok)
                }) && parts.all(|p| {
                    !matches!(p, "" | "." | "..") && p.bytes().all(|b| b.is_ascii_graphic())
                })
            })
        },
    )
}

fn service_account<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`service_account` to be a Kubernetes name";
    checked(d, expected, |s: &String| is_resource_name(s))
}

fn keys_secret<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`keys_secret` to be a Kubernetes name";
    checked(d, expected, |s: &String| is_resource_name(s))
}

fn google_credentials_secret<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let expected = "`google_credentials_secret` to be a Kubernetes name";
    checked(d, expected, |s: &Option<String>| {
        s.as_deref().is_none_or(is_resource_name)
    })
}

/// Whether `s` is a number above zero followed by one of `units`.
fn is_quantity(s: &str, units: &[&str]) -> bool {
    let end = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (number, unit) = s.split_at(end);
    number.starts_with(|c: char| c.is_ascii_digit())
        && number.parse::<f64>().is_ok_and(|n| n > 0.0)
        && units.contains(&unit)
}

fn cpu<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`cpu` to be a number of cores, such as 2 or 500m";
    checked(d, expected, |s: &String| is_quantity(s, &["", "m"]))
}

fn memory<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`memory` to be a number with Mi or Gi, such as 512Mi";
    checked(d, expected, |s: &String| is_quantity(s, &["Mi", "Gi"]))
}

fn time_limit<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let expected = "`time_limit_seconds` to be from 60 to 86400";
    checked(d, expected, |s| (60..=86_400).contains(s))
}

fn cluster_env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let expected = format!("`env` to have only {}", CLUSTER_ENV.join(", "));
    checked(d, &expected, |env: &BTreeMap<String, String>| {
        env.keys().all(|k| CLUSTER_ENV.contains(&k.as_str()))
    })
}
```

In `validate`, after the loop over `agents`, with `ClusterFile` and `read_yaml` added to `use crate::config::{…}`:

```rust
    let cluster = dir_of(&absolute(models)?).join("cluster.yaml");
    if cluster.exists() {
        let _: Option<ClusterFile> = problems.check(read_yaml(&cluster));
    }
```

- [ ] **Step 4: Write the seeds and the example**

`ok-full.yaml`:

```yaml
namespace: team-a
image: ghcr.io/sirhco/gadk-ml-platform/runner@sha256:0000000000000000000000000000000000000000000000000000000000000000
reports: gs://team-a-evals/lab
service_account: experiment
keys_secret: experiment-keys
google_credentials_secret: google
cpu: 500m
memory: 2Gi
time_limit_seconds: 7200
env:
  GOOGLE_CLOUD_PROJECT: my-project
  OTEL_EXPORTER_OTLP_ENDPOINT: http://collector.observability:4318
```

`ok-short.yaml` has the first three lines. `bad-key-in-env.yaml` has them and `env: { OPENAI_API_KEY: k }`. `bad-tag.yaml` has them with `:latest` in place of the digest.

`examples/team/cluster.yaml`:

```yaml
# Where `lab submit` runs experiments. The operator gives you these values: docs/CLUSTER.md.
namespace: experiments
# From the release notes. This digest is only an example.
image: ghcr.io/sirhco/gadk-ml-platform/runner@sha256:0000000000000000000000000000000000000000000000000000000000000000
reports: gs://my-bucket/lab
env:
  GOOGLE_CLOUD_PROJECT: my-project
```

- [ ] **Step 5: Run the tests**

Run: `cargo test -p runtime`
Expected: all pass.

- [ ] **Step 6: Contract and commit.** In `docs/DATA_CONTRACTS.md`, after `platform.yaml`, add `### cluster.yaml` with one sentence, "Optional, beside `models.yaml`. Says where `lab submit` runs experiments. `lab validate` checks it.", and the table of `cluster.yaml` from the spec's Design section, word for word.

```bash
task fmt && task lint && task verify-handoff
git add -A && git commit -m "feat(runtime): read cluster.yaml"
```

---

### Task 2: Manifests and states

**Implements:** R5 (manifests), R10 (rules), R11 (table), R14, R15, R16, R18

**Files:**
- Create: `crates/lab/src/job.rs`
- Modify: `crates/lab/src/main.rs` — `mod job;`
- Modify: `crates/lab/Cargo.toml` — `base64`, `jiff` and `serde_json` as dependencies; `serde_json` leaves the dev-dependencies

**Interfaces:**
- Consumes: `ClusterFile` (Task 1); `runtime::config::parse_yaml<T>(text: &str) -> Result<T, String>` in tests.
- Produces, in `lab::job`: `pub struct Submission<'a> { cluster: &'a ClusterFile, agent, experiment, user: &'a str, git: Option<(&'a str, bool)>, env_names: &'a BTreeSet<String>, files: &'a BTreeMap<String, Vec<u8>> }` with `job(&self, name: &str) -> Value` and `config_map(&self, name: &str, job_uid: &str) -> Value`; `job_name(agent, experiment, suffix: &str) -> String`; `enum State` with `exit_code(self) -> Option<u8>`; `struct Status { state: State, detail: String }`; `status(job: &Value, pod: Option<&Value>, events: &[Value], now: Timestamp) -> Status`; `final_status(pod: &Value) -> Option<Status>`; `has_started(pod: &Value) -> bool`; `newest(pods)`; `table(jobs, pods, events: &[Value], now: Timestamp) -> String`; the constants `MANAGED_BY`, `CONTAINER`, `JOB_NAME`.

- [ ] **Step 1: Write the tests.** Create `job.rs` with the module's first lines and its `mod tests` from Step 3, and add `mod job;` to `main.rs`.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lab --bins job`
Expected: does not compile, `cannot find function status`.

- [ ] **Step 3: Write the module.** The whole file, tests included:

```rust
//! The Kubernetes objects of an experiment, and what state they are in. No input or output.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
use runtime::config::ClusterFile;
use serde_json::{Map, Value, json};

/// The label that marks what `lab` made, and the name of the container.
pub const MANAGED_BY: &str = "app.kubernetes.io/managed-by";
pub const CONTAINER: &str = "runner";
const AGENT: &str = "lab/agent";
const EXPERIMENT: &str = "lab/experiment";
const SUBMITTED_BY: &str = "lab/submitted-by";
/// Kubernetes sets it on a Job's pods.
pub const JOB_NAME: &str = "batch.kubernetes.io/job-name";

/// How long a start problem may last before it counts, so that a registry can recover.
const START_PATIENCE: SignedDuration = SignedDuration::from_mins(2);
/// What a pod may take beyond the experiment's own time limit: the image and a runner that hangs.
const POD_MARGIN_SECONDS: u64 = 600;

/// One experiment to run on a cluster.
pub struct Submission<'a> {
    pub cluster: &'a ClusterFile,
    pub agent: &'a str,
    pub experiment: &'a str,
    /// Who sends it, for people. It must not reach the pod.
    pub user: &'a str,
    /// The commit of the checkout, and whether it had uncommitted changes.
    pub git: Option<(&'a str, bool)>,
    /// The keys the pod needs from the Secret.
    pub env_names: &'a BTreeSet<String>,
    /// By their path in the team folder, with `/` between its parts.
    pub files: &'a BTreeMap<String, Vec<u8>>,
}

/// `<agent>-<experiment>-<suffix>` as a Kubernetes name of at most 63 characters.
pub fn job_name(agent: &str, experiment: &str, suffix: &str) -> String {
    let name = |c: char| match c.to_ascii_lowercase() {
        c if c.is_ascii_alphanumeric() => c,
        _ => '-',
    };
    let first: String = format!("{agent}-{experiment}").chars().map(name).collect();
    let first = &first[..first.len().min(62 - suffix.len())];
    format!("{}-{suffix}", first.trim_end_matches('-'))
}

impl Submission<'_> {
    /// The Job. Its pod waits until the ConfigMap `name` exists.
    pub fn job(&self, name: &str) -> Value {
        let c = self.cluster;
        let mut args = vec![
            "experiment".to_owned(),
            format!("--agent=/team/agents/{}", self.agent),
            "--models=/team/models.yaml".to_owned(),
            "--tools=/team/tools.yaml".to_owned(),
            format!("--name={}", self.experiment),
            format!("--out={}", c.reports),
            format!("--time-limit={}", c.time_limit_seconds),
        ];
        if let Some((commit, dirty)) = self.git {
            args.push(format!("--git-commit={commit}"));
            args.push(format!("--git-dirty={dirty}"));
        }
        let keys = self.env_names.iter().map(|key| {
            json!({"name": key, "valueFrom": {"secretKeyRef": {"name": c.keys_secret, "key": key}}})
        });
        let settings = c.env.iter().map(|(k, v)| json!({"name": k, "value": v}));
        let mut env: Vec<Value> = keys.chain(settings).collect();
        let paths = self.files.keys().enumerate();
        let items: Vec<Value> = paths
            .map(|(i, path)| json!({"key": format!("f{i}"), "path": path}))
            .collect();
        let mut volumes =
            vec![json!({"name": "team", "configMap": {"name": name, "items": items}})];
        let mut mounts = vec![json!({"name": "team", "mountPath": "/team", "readOnly": true})];
        if let Some(secret) = &c.google_credentials_secret {
            let items = json!([{"key": "credentials.json", "path": "credentials.json"}]);
            volumes
                .push(json!({"name": "google", "secret": {"secretName": secret, "items": items}}));
            mounts.push(json!({"name": "google", "mountPath": "/google", "readOnly": true}));
            let path = "/google/credentials.json";
            env.push(json!({"name": "GOOGLE_APPLICATION_CREDENTIALS", "value": path}));
        }
        let size = json!({"cpu": c.cpu, "memory": c.memory});
        json!({
            "apiVersion": "batch/v1",
            "kind": "Job",
            "metadata": {
                "name": name,
                "labels": {MANAGED_BY: "lab"},
                "annotations": {
                    AGENT: self.agent,
                    EXPERIMENT: self.experiment,
                    SUBMITTED_BY: self.user,
                },
            },
            "spec": {
                "backoffLimit": 0,
                "ttlSecondsAfterFinished": 86400,
                "template": {
                    "metadata": {"labels": {MANAGED_BY: "lab"}},
                    "spec": {
                        "restartPolicy": "Never",
                        "serviceAccountName": c.service_account,
                        "automountServiceAccountToken": false,
                        "enableServiceLinks": false,
                        "terminationGracePeriodSeconds": 60,
                        // From before the image is pulled.
                        "activeDeadlineSeconds": c.time_limit_seconds + POD_MARGIN_SECONDS,
                        "securityContext": {
                            "runAsNonRoot": true,
                            "runAsUser": 65532,
                            "runAsGroup": 65532,
                            "seccompProfile": {"type": "RuntimeDefault"},
                        },
                        "containers": [{
                            "name": CONTAINER,
                            "image": c.image,
                            "args": args,
                            "env": env,
                            "resources": {"requests": size, "limits": size},
                            "securityContext": {
                                "allowPrivilegeEscalation": false,
                                "readOnlyRootFilesystem": true,
                                "capabilities": {"drop": ["ALL"]},
                            },
                            "volumeMounts": mounts,
                        }],
                        "volumes": volumes,
                    },
                },
            },
        })
    }

    /// The files, owned by the Job `name` so that they go with it. Keys cannot contain a `/`.
    pub fn config_map(&self, name: &str, job_uid: &str) -> Value {
        let data: Map<String, Value> = (self.files.values().enumerate())
            .map(|(i, content)| (format!("f{i}"), STANDARD.encode(content).into()))
            .collect();
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": name,
                "labels": {MANAGED_BY: "lab"},
                "ownerReferences": [
                    {"apiVersion": "batch/v1", "kind": "Job", "name": name, "uid": job_uid},
                ],
            },
            "binaryData": data,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Done,
    /// With the runner's exit code, 1 or 2.
    Failed(u8),
    OverBudget,
    Stopped,
    Lost,
    Stopping,
    Running,
    CannotStart,
    WaitingForRoom,
    WaitingForNode,
    Starting,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Done => "done",
            Self::Failed(_) => "failed",
            Self::OverBudget => "over budget",
            Self::Stopped => "stopped",
            Self::Lost => "lost",
            Self::Stopping => "stopping",
            Self::Running => "running",
            Self::CannotStart => "cannot start",
            Self::WaitingForRoom => "waiting for room",
            Self::WaitingForNode => "waiting for a node",
            Self::Starting => "starting",
        })
    }
}

impl State {
    /// The exit code of a run that ended like this; `None` while it can still go on.
    pub fn exit_code(self) -> Option<u8> {
        match self {
            Self::Done => Some(0),
            Self::Failed(code) => Some(code),
            Self::OverBudget => Some(3),
            Self::Stopped => Some(4),
            Self::Lost | Self::CannotStart => Some(2),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// The cause, on one line; empty when there is nothing to say.
    pub detail: String,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.state)?;
        if !self.detail.is_empty() {
            write!(f, ": {}", self.detail)?;
        }
        Ok(())
    }
}

/// The state of a Job from itself, its pod and the events of both.
pub fn status(job: &Value, pod: Option<&Value>, events: &[Value], now: Timestamp) -> Status {
    let is = |state, detail: String| Status { state, detail };
    if let Some(status) = pod.and_then(final_status) {
        return status;
    }
    let condition = |kind: &str| has_condition(job, kind);
    if pod.is_none() && condition("Complete") {
        return is(State::Done, "its pod and output are gone".to_owned());
    }
    if pod.is_none() && condition("Failed") {
        return is(State::Lost, "its pod is gone".to_owned());
    }
    if is_being_deleted(job) || pod.is_some_and(is_being_deleted) {
        return is(State::Stopping, String::new());
    }
    if pod.is_some_and(|p| !container_state(p, "running").is_null()) {
        return is(State::Running, String::new());
    }
    let quota = |e: &&Value| text(&e["message"]).contains("exceeded quota");
    let refusals = || events.iter().filter(|e| e["reason"] == "FailedCreate");
    let refusal = refusals().max_by_key(|e| event_time(e));
    let (since, problem) = match pod {
        Some(pod) => (scheduled_at(pod), start_problem(pod, events)),
        None => {
            let last_wait = refusals().filter(quota).filter_map(event_time).max();
            let problem = refusal.filter(|e| !quota(e)).map(|e| line(&e["message"]));
            (
                time(&job["metadata"]["creationTimestamp"]).max(last_wait),
                problem,
            )
        }
    };
    let long = since.is_some_and(|t| now.duration_since(t) >= START_PATIENCE);
    if let Some(problem) = problem.clone().filter(|_| long) {
        return is(State::CannotStart, problem);
    }
    if pod.is_none() && refusal.as_ref().is_some_and(quota) {
        return is(State::WaitingForRoom, String::new());
    }
    if pod.is_some() && since.is_none() {
        return is(State::WaitingForNode, String::new());
    }
    is(State::Starting, problem.unwrap_or_default())
}

/// How the pod's run ended; `None` while it has not.
pub fn final_status(pod: &Value) -> Option<Status> {
    let status = &pod["status"];
    let ended = container_state(pod, "terminated");
    let cause = |of: &Value| {
        let parts = [line(&of["reason"]), line(&of["message"])];
        parts
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(": ")
    };
    if has_started(pod) && !ended.is_null() {
        let state = match ended["exitCode"].as_i64() {
            Some(0) => State::Done,
            Some(1) => State::Failed(1),
            Some(2) => State::Failed(2),
            Some(3) => State::OverBudget,
            Some(4) => State::Stopped,
            _ => State::Lost,
        };
        let detail = match state {
            // The pod can say more, such as that its node was full.
            State::Lost => match (cause(ended), cause(status)) {
                (own, pod) if pod.is_empty() || pod == own => own,
                (own, pod) => format!("{own}; {pod}"),
            },
            _ => String::new(),
        };
        return Some(Status { state, detail });
    }
    // A pod that is deleted before its container starts also ends as `Failed`.
    let failed = status["phase"] == "Failed" && (has_started(pod) || !is_being_deleted(pod));
    failed.then(|| Status {
        state: State::Lost,
        detail: cause(status),
    })
}

/// Whether the pod's container ever existed. For one that did not, Kubernetes can still report an
/// exit code when the pod is deleted.
pub fn has_started(pod: &Value) -> bool {
    let id = &pod["status"]["containerStatuses"][0]["containerID"];
    let started = !container_state(pod, "terminated")["startedAt"].is_null();
    started || !container_state(pod, "running").is_null() || !text(id).is_empty()
}

fn start_problem(pod: &Value, events: &[Value]) -> Option<String> {
    let waiting = container_state(pod, "waiting");
    match text(&waiting["reason"]) {
        reason @ ("CreateContainerConfigError"
        | "CreateContainerError"
        | "ErrImagePull"
        | "ImagePullBackOff"
        | "InvalidImageName") => Some(format!("{reason}: {}", line(&waiting["message"]))),
        "ContainerCreating" => {
            let steps = ["FailedMount", "Pulling", "Pulled", "Created"];
            let of_start = events
                .iter()
                .filter(|e| steps.contains(&text(&e["reason"])));
            // Times have whole seconds: in the same one, the mount came before the image.
            let last = of_start.max_by_key(|e| (event_time(e), e["reason"] != "FailedMount"))?;
            (last["reason"] == "FailedMount").then(|| line(&last["message"]))
        }
        _ => None,
    }
}

/// When the pod got its node.
fn scheduled_at(pod: &Value) -> Option<Timestamp> {
    let conditions = pod["status"]["conditions"].as_array()?;
    let scheduled = |c: &&Value| c["type"] == "PodScheduled" && c["status"] == "True";
    time(&conditions.iter().find(scheduled)?["lastTransitionTime"])
}

fn has_condition(job: &Value, kind: &str) -> bool {
    let conditions = job["status"]["conditions"].as_array();
    conditions.is_some_and(|c| c.iter().any(|c| c["type"] == kind && c["status"] == "True"))
}

fn is_being_deleted(object: &Value) -> bool {
    !object["metadata"]["deletionTimestamp"].is_null()
}

/// `running`, `waiting` or `terminated` of the pod's only container.
fn container_state<'a>(pod: &'a Value, state: &str) -> &'a Value {
    &pod["status"]["containerStatuses"][0]["state"][state]
}

/// When an event last happened. Which field has it depends on who wrote the event.
fn event_time(event: &Value) -> Option<Timestamp> {
    [
        &event["series"]["lastObservedTime"],
        &event["lastTimestamp"],
        &event["eventTime"],
        &event["metadata"]["creationTimestamp"],
    ]
    .into_iter()
    .find_map(time)
}

fn time(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A message on one line.
fn line(value: &Value) -> String {
    text(value).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The table of `lab jobs`, newest first. `pods` and `events` are those of the namespace.
pub fn table(jobs: &[Value], pods: &[Value], events: &[Value], now: Timestamp) -> String {
    let mut jobs: Vec<_> = jobs.iter().collect();
    jobs.sort_by_key(|j| std::cmp::Reverse(time(&j["metadata"]["creationTimestamp"])));
    let mut rows = vec![["NAME", "AGENT", "EXPERIMENT", "BY", "AGE", "STATE"].map(str::to_owned)];
    for job in jobs {
        let meta = &job["metadata"];
        let pod = newest(
            pods.iter()
                .filter(|p| p["metadata"]["labels"][JOB_NAME] == meta["name"]),
        );
        let uids = [
            &meta["uid"],
            pod.map_or(&Value::Null, |p| &p["metadata"]["uid"]),
        ];
        let own = events.iter().filter(|e| {
            let uid = &e["involvedObject"]["uid"];
            !uid.is_null() && uids.contains(&uid)
        });
        let own: Vec<Value> = own.cloned().collect();
        let of = |key: &str| line(&meta["annotations"][key]);
        rows.push([
            line(&meta["name"]),
            of(AGENT),
            of(EXPERIMENT),
            of(SUBMITTED_BY),
            age(time(&meta["creationTimestamp"]), now),
            status(job, pod, &own, now).to_string(),
        ]);
    }
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..5).map(width).collect();
    let lines = rows.iter().map(|row| {
        let cells = row
            .iter()
            .zip(&widths)
            .map(|(cell, w)| format!("{cell:<w$}  "));
        cells.collect::<String>() + &row[5]
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The pod made last.
pub fn newest<'a>(pods: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    pods.max_by_key(|p| time(&p["metadata"]["creationTimestamp"]))
}

fn age(created: Option<Timestamp>, now: Timestamp) -> String {
    let Some(created) = created else {
        return "unknown".to_owned();
    };
    match now.duration_since(created).as_secs().max(0) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-22T10:10:00Z";
    /// Under and over two minutes before `NOW`.
    const RECENT: &str = "2026-12-22T10:08:30Z";
    const OLD: &str = "2026-12-22T10:07:30Z";

    fn cluster(more: &str) -> ClusterFile {
        let digest = "0".repeat(64);
        runtime::config::parse_yaml(&format!(
            "namespace: team-a\nimage: 'r.example/runner@sha256:{digest}'\nreports: gs://b/lab\n{more}"
        ))
        .unwrap()
    }

    fn job_and_map(cluster: &ClusterFile, env_names: &[&str]) -> (Value, Value) {
        let files = [
            ("agents/bot/agent.yaml", &b"name: bot"[..]),
            ("models.yaml", b"\xff"),
        ];
        let submission = Submission {
            cluster,
            agent: "bot",
            experiment: "x",
            user: "ada@example.com",
            git: Some(("abc", true)),
            env_names: &env_names.iter().map(|s| (*s).to_owned()).collect(),
            files: &files.map(|(k, v)| (k.to_owned(), v.to_vec())).into(),
        };
        (
            submission.job("bot-x-1"),
            submission.config_map("bot-x-1", "uid-1"),
        )
    }

    #[test]
    fn the_job_runs_once_and_is_locked_down() {
        let (job, _) = job_and_map(&cluster("cpu: 2\ntime_limit_seconds: 60\n"), &[]);
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 86400);
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["restartPolicy"], "Never");
        assert_eq!(pod["serviceAccountName"], "experiment");
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["terminationGracePeriodSeconds"], 60);
        assert_eq!(pod["activeDeadlineSeconds"], 660);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );
        let container = &pod["containers"][0];
        assert_eq!(
            container["securityContext"],
            json!({
                "allowPrivilegeEscalation": false,
                "readOnlyRootFilesystem": true,
                "capabilities": {"drop": ["ALL"]},
            })
        );
        let size = json!({"cpu": "2", "memory": "1Gi"});
        assert_eq!(
            container["resources"],
            json!({"requests": size, "limits": size})
        );
        let args: Vec<_> = container["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(text)
            .collect();
        assert_eq!(
            args,
            [
                "experiment",
                "--agent=/team/agents/bot",
                "--models=/team/models.yaml",
                "--tools=/team/tools.yaml",
                "--name=x",
                "--out=gs://b/lab",
                "--time-limit=60",
                "--git-commit=abc",
                "--git-dirty=true",
            ]
        );
    }

    #[test]
    fn the_pod_gets_the_named_keys_and_not_the_user() {
        let file = cluster("env: {GOOGLE_CLOUD_PROJECT: p}\ngoogle_credentials_secret: g\n");
        let (job, _) = job_and_map(&file, &["A_KEY", "B_TOKEN"]);
        let template = &job["spec"]["template"];
        let key = |k: &str| json!({"name": k, "valueFrom": {"secretKeyRef": {"name": "experiment-keys", "key": k}}});
        assert_eq!(
            template["spec"]["containers"][0]["env"],
            json!([
                key("A_KEY"),
                key("B_TOKEN"),
                {"name": "GOOGLE_CLOUD_PROJECT", "value": "p"},
                {"name": "GOOGLE_APPLICATION_CREDENTIALS", "value": "/google/credentials.json"},
            ])
        );
        assert_eq!(template["spec"]["volumes"][1]["secret"]["secretName"], "g");
        assert!(!template.to_string().contains("ada@"), "{template}");
        assert_eq!(
            job["metadata"]["annotations"][SUBMITTED_BY],
            "ada@example.com"
        );
    }

    #[test]
    fn the_files_go_with_the_job_and_keep_their_places() {
        let (job, map) = job_and_map(&cluster(""), &[]);
        assert_eq!(map["metadata"]["name"], job["metadata"]["name"]);
        assert_eq!(
            map["metadata"]["ownerReferences"],
            json!([{"apiVersion": "batch/v1", "kind": "Job", "name": "bot-x-1", "uid": "uid-1"}])
        );
        assert_eq!(
            map["binaryData"],
            json!({"f0": "bmFtZTogYm90", "f1": "/w=="})
        );
        assert_eq!(
            job["spec"]["template"]["spec"]["volumes"][0]["configMap"],
            json!({"name": "bot-x-1", "items": [
                {"key": "f0", "path": "agents/bot/agent.yaml"},
                {"key": "f1", "path": "models.yaml"},
            ]})
        );
    }

    #[test]
    fn job_names_are_valid() {
        assert_eq!(
            job_name("my-bot", "First_Try", "a1b2c3"),
            "my-bot-first-try-a1b2c3"
        );
        assert_eq!(job_name("bot", "__", "a1b2c3"), "bot-a1b2c3");
        let long = job_name(&"a".repeat(40), &"b".repeat(64), "a1b2c3");
        assert_eq!((long.len(), &long[55..]), (63, "b-a1b2c3"));
    }

    fn job(more: &Value) -> Value {
        let mut job = json!({"metadata": {"name": "j", "uid": "u", "creationTimestamp": OLD}});
        merge(&mut job, more);
        job
    }

    fn merge(into: &mut Value, more: &Value) {
        match (into, more) {
            (Value::Object(into), Value::Object(more)) => {
                for (k, v) in more {
                    merge(into.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
            (into, more) => *into = more.clone(),
        }
    }

    /// A pod that got its node at `scheduled`, with its container in `state`.
    fn pod(scheduled: &str, state: &Value) -> Value {
        json!({
            "metadata": {"name": "p"},
            "status": {
                "phase": "Pending",
                "conditions": [{"type": "PodScheduled", "status": "True", "lastTransitionTime": scheduled}],
                "containerStatuses": [{"state": state}],
            },
        })
    }

    fn event(reason: &str, message: &str, at: &str) -> Value {
        json!({"reason": reason, "message": message, "lastTimestamp": at})
    }

    fn seen(job: &Value, pod: Option<&Value>, events: &[Value]) -> (State, String) {
        let s = status(job, pod, events, NOW.parse().unwrap());
        (s.state, s.detail)
    }

    fn exited(code: i64) -> Value {
        pod(
            OLD,
            &json!({"terminated": {"exitCode": code, "reason": "Error", "startedAt": OLD}}),
        )
    }

    #[test]
    fn a_container_that_ended_decides_first() {
        let deleted = job(&json!({"metadata": {"deletionTimestamp": NOW}}));
        for (code, want, exit) in [
            (0, State::Done, 0),
            (1, State::Failed(1), 1),
            (2, State::Failed(2), 2),
            (3, State::OverBudget, 3),
            (4, State::Stopped, 4),
            (137, State::Lost, 2),
        ] {
            let (state, detail) = seen(&deleted, Some(&exited(code)), &[]);
            assert_eq!((state, state.exit_code()), (want, Some(exit)));
            assert_eq!(detail, if want == State::Lost { "Error" } else { "" });
        }
    }

    #[test]
    fn a_lost_run_has_its_cause() {
        let lost = |pod: Option<&Value>, more: &Value| {
            let (state, detail) = seen(&job(more), pod, &[]);
            assert_eq!(state, State::Lost, "{detail}");
            detail
        };
        let killed =
            json!({"terminated": {"exitCode": 137, "reason": "OOMKilled", "startedAt": OLD}});
        assert_eq!(lost(Some(&pod(OLD, &killed)), &json!({})), "OOMKilled");
        let evicted = json!({"status": {
            "phase": "Failed", "reason": "Evicted", "message": "The node was low on\nresource: memory."
        }});
        let detail = lost(Some(&evicted), &json!({}));
        assert_eq!(detail, "Evicted: The node was low on resource: memory.");
        let failed = json!({"status": {"conditions": [{"type": "Failed", "status": "True"}]}});
        assert_eq!(lost(None, &failed), "its pod is gone");
    }

    #[test]
    fn a_finished_job_whose_pod_is_gone_is_done() {
        let done = json!({"status": {"conditions": [{"type": "Complete", "status": "True"}]}});
        assert_eq!(seen(&job(&done), None, &[]).0, State::Done);
    }

    #[test]
    fn a_deleted_pod_that_never_started_is_not_lost() {
        let mut p = pod(
            OLD,
            &json!({"terminated": {"exitCode": 137, "reason": "ContainerStatusUnknown"}}),
        );
        merge(
            &mut p,
            &json!({"metadata": {"deletionTimestamp": NOW}, "status": {"phase": "Failed"}}),
        );
        assert!(!has_started(&p));
        assert_eq!(final_status(&p), None);
        assert_eq!(seen(&job(&json!({})), Some(&p), &[]).0, State::Stopping);
    }

    #[test]
    fn running_and_waiting() {
        let j = job(&json!({}));
        let running = pod(OLD, &json!({"running": {"startedAt": OLD}}));
        assert_eq!(seen(&j, Some(&running), &[]).0, State::Running);
        let no_node = json!({"status": {"phase": "Pending", "conditions": [
            {"type": "PodScheduled", "status": "False", "lastTransitionTime": OLD}
        ]}});
        assert_eq!(seen(&j, Some(&no_node), &[]).0, State::WaitingForNode);
        let full = event(
            "FailedCreate",
            "pods \"p\" is forbidden: exceeded quota: experiments",
            OLD,
        );
        assert_eq!(seen(&j, None, &[full]).0, State::WaitingForRoom);
        assert_eq!(seen(&j, None, &[]).0, State::Starting);
    }

    #[test]
    fn a_start_problem_counts_after_two_minutes() {
        let j = job(&json!({}));
        for reason in [
            "CreateContainerConfigError",
            "CreateContainerError",
            "ErrImagePull",
            "ImagePullBackOff",
            "InvalidImageName",
        ] {
            let waiting = json!({"waiting": {"reason": reason, "message": "why"}});
            for (scheduled, want) in [(RECENT, State::Starting), (OLD, State::CannotStart)] {
                let (state, detail) = seen(&j, Some(&pod(scheduled, &waiting)), &[]);
                assert_eq!((state, detail), (want, format!("{reason}: why")));
            }
        }
    }

    #[test]
    fn only_a_mount_that_still_fails_is_a_problem() {
        let j = job(&json!({}));
        let p = pod(OLD, &json!({"waiting": {"reason": "ContainerCreating"}}));
        let mount = |at| event("FailedMount", "secret \"g\" not found", at);
        let pulling = |at| event("Pulling", "Pulling image", at);
        let state = |events: &[Value]| seen(&j, Some(&p), events);
        let (cannot, cause) = state(&[mount(OLD)]);
        assert_eq!(
            (cannot, cause.as_str()),
            (State::CannotStart, "secret \"g\" not found")
        );
        // The pod was there before its ConfigMap; the image then takes three minutes.
        assert_eq!(state(&[mount(OLD), pulling(RECENT)]).0, State::Starting);
        assert_eq!(state(&[pulling(OLD), mount(OLD)]).0, State::Starting);
        assert_eq!(state(&[]).0, State::Starting);
    }

    #[test]
    fn a_pod_that_is_refused_is_a_problem_unless_the_quota_is_full() {
        let j = job(&json!({}));
        let refused = |at| event("FailedCreate", "violates PodSecurity", at);
        let full = |at| event("FailedCreate", "exceeded quota: experiments", at);
        assert_eq!(seen(&j, None, &[refused(RECENT)]).0, State::CannotStart);
        assert_eq!(
            seen(&j, None, &[refused(OLD), full(RECENT)]).0,
            State::WaitingForRoom
        );
        // The clock starts again after waiting for room.
        assert_eq!(
            seen(&j, None, &[full(RECENT), refused(NOW)]).0,
            State::Starting
        );
    }

    #[test]
    fn the_table_shows_each_job_with_its_own_pod() {
        let annotations = json!({AGENT: "bot", EXPERIMENT: "x", SUBMITTED_BY: "ada"});
        let one =
            job(&json!({"metadata": {"name": "one", "uid": "1", "annotations": annotations}}));
        let two = job(
            &json!({"metadata": {"name": "two", "uid": "2", "creationTimestamp": RECENT, "annotations": annotations}}),
        );
        let mut p = exited(3);
        merge(&mut p, &json!({"metadata": {"labels": {JOB_NAME: "one"}}}));
        let mut full = event("FailedCreate", "exceeded quota", RECENT);
        merge(&mut full, &json!({"involvedObject": {"uid": "2"}}));
        let table = table(&[one, two], &[p], &[full], NOW.parse().unwrap());
        assert_eq!(
            table,
            "NAME  AGENT  EXPERIMENT  BY   AGE  STATE\n\
             two   bot    x           ada  1m   waiting for room\n\
             one   bot    x           ada  2m   over budget"
        );
    }
}
```

Until Task 4 uses all of it, put `#[allow(dead_code)]` with the comment `// Used from the next commits on.` on `mod job;`. Task 4 removes it.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p lab --bins job`
Expected: 13 tests pass.

- [ ] **Step 5: Commit**

```bash
task fmt && task lint
git add -A && git commit -m "feat(lab): job manifests and states"
```

---

### Task 3: Follow, list and stop jobs

**Implements:** R6, R7 (output and exit code), R8, R9, R10, R11, R12, R13

**Files:**
- Create: `crates/lab/src/kubectl.rs`, `crates/lab/src/follow.rs`, `crates/lab/src/cluster.rs`
- Modify: `crates/lab/src/main.rs` — `Command`, `run`, new `ClusterArgs`, `cluster_file`, `connect`
- Modify: `crates/runtime/src/commands.rs` — `pub use gadk_server::lifecycle::shutdown_signal;` in place of the private import
- Modify: `Cargo.toml` — tokio's feature `process`
- Modify: `crates/lab/tests/cli.rs` — `help_explains_every_argument`
- Test: `crates/lab/tests/cluster.rs`

**Interfaces:**
- Consumes: everything in `lab::job` (Task 2); `runtime::commands::{print_note, print_result}`; `shutdown_signal() -> impl Future<Output = ()>`, which catches signals from the call on.
- Produces: `Kubectl::new(context: Option<String>, namespace: String) -> Result<Kubectl, Error>` (async) with the public fields `context`, `namespace` and the methods `json(&self, args: &[&str]) -> Result<Value, Failure>`, `create(&self, object: &Value) -> Result<Value, Failure>`, `delete_job(&self, name: &str) -> Result<(), Failure>`, `stream(&self, args: &[&str]) -> Result<Stream, Failure>`; `Failure { message: String, .. }`, which turns into `Error::Setup`; `Follower<'a> { kube: &'a Kubectl, job: &'a str, limit: Duration }` with `run(&self, stop: bool) -> Result<End, Error>`; `enum End { State(Status), NeverStarted, Unknown }`; in `cluster`, `jobs(&Kubectl)`, `logs(&Kubectl, name: &str, limit: Duration)`, `stop(&Kubectl, name: &str, limit: Duration)`, each `-> Result<u8, Error>`, and the private `left(name) -> u8`, `goes_on(name, &Error) -> Error`, `exit_code(&End) -> u8`, `INTERRUPTED`; in `main.rs`, `ClusterArgs { context: Option<String>, give_up_after: u64 }`, `cluster_file(root: &Path) -> Result<ClusterFile, Error>`, `connect(file: &ClusterFile, args: &ClusterArgs) -> Result<Kubectl, Error>`.

- [ ] **Step 1: Write the failing tests**, `crates/lab/tests/cluster.rs`

```rust
//! The commands that use a cluster, with a script in place of `kubectl`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Answers from the files `job`, `pod`, `events` and `logs` in its folder, a list or nothing when
/// one is missing. `$OWN` comes first and can answer a call itself.
const KUBECTL: &str = r#"#!/bin/sh
cd "$(dirname "$0")" || exit 9
echo "$*" >> calls
list() { printf '{"items":['; [ ! -f "$1" ] || cat "$1"; echo ']}'; }
missing() { echo "Error from server (NotFound): $1 not found" >&2; exit 1; }
offline() { echo "Unable to connect to the server: dial tcp: i/o timeout" >&2; exit 1; }
event() { printf '{"type":"%s","object":' "$1"; cat "$2"; echo '}'; }
count() { echo x >> "count-$1"; wc -l < "count-$1" | tr -d ' '; }
case " $* " in
  *" config current-context "*) echo laptop; exit ;;
  *" auth whoami "*) echo '{"status":{"userInfo":{"username":"ada@example.com"}}}'; exit ;;
esac
OWN
case " $* " in
  *" create "*)
    cat > body; kind=$(sed 's/.*"kind":"\(Job\|ConfigMap\)".*/\1/' body); mv body "created-$(count create)"
    echo '{"metadata":{"uid":"uid-1"}}' ;;
  *" delete job "*) ;;
  *" get job "*) [ -f job ] || missing job; cat job ;;
  *" get jobs "*) list job ;;
  *" get events "*) list events ;;
  *" --watch "*) [ ! -f pod ] || event ADDED pod; exec sleep 60 ;;
  *" get pods "*) list pod ;;
  *" logs "*) [ ! -f logs ] || cat logs ;;
  *) echo "unexpected call: $*" >&2; exit 9 ;;
esac
"#;

/// Holds the script and, in `team`, a team with the agent `my-bot`.
struct Cluster(tempfile::TempDir);

struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Cluster {
    /// `own` is shell code, a `case` on `" $* "` for most.
    fn new(own: &str) -> Self {
        // By default the name starts with a '.', as hidden files do.
        let dir = tempfile::Builder::new().prefix("lab").tempdir().unwrap();
        let program = dir.path().join("kubectl");
        std::fs::write(&program, KUBECTL.replace("OWN\n", &format!("{own}\n"))).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cluster = Self(dir);
        let team = cluster.team();
        std::fs::create_dir(&team).unwrap();
        let made = Command::new(env!("CARGO_BIN_EXE_lab"))
            .args(["new", "my-bot"])
            .current_dir(&team)
            .output();
        assert!(made.unwrap().status.success());
        let digest = "0".repeat(64);
        cluster.write(
            "team/cluster.yaml",
            format!("namespace: team-a\nimage: 'r.example/runner@sha256:{digest}'\nreports: gs://b/lab\n"),
        );
        cluster
    }

    fn team(&self) -> PathBuf {
        self.0.path().join("team")
    }

    fn write(&self, name: &str, content: impl std::fmt::Display) -> &Self {
        std::fs::write(self.0.path().join(name), content.to_string()).unwrap();
        self
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.path().join(name)).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lab"));
        let path = format!("{}:/usr/bin:/bin", self.0.path().display());
        c.args(args)
            .current_dir(self.team())
            .env("PATH", path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, args: &[&str]) -> Ran {
        let out = self.command(args).output().unwrap();
        Ran {
            code: out.status.code(),
            out: String::from_utf8(out.stdout).unwrap(),
            err: String::from_utf8(out.stderr).unwrap(),
        }
    }

    fn calls(&self, part: &str) -> usize {
        self.read("calls")
            .lines()
            .filter(|l| l.contains(part))
            .count()
    }
}

const LONG_AGO: &str = "2026-01-01T00:00:00Z";

fn job() -> Value {
    json!({"metadata": {
        "name": "j", "uid": "uid-1", "creationTimestamp": LONG_AGO,
        "labels": {"app.kubernetes.io/managed-by": "lab"},
    }})
}

fn pod(state: &Value) -> Value {
    json!({
        "kind": "Pod",
        "metadata": {"name": "j-1", "uid": "uid-2", "creationTimestamp": LONG_AGO,
            "labels": {"batch.kubernetes.io/job-name": "j"}},
        "status": {
            "phase": "Pending",
            "conditions": [{"type": "PodScheduled", "status": "True", "lastTransitionTime": LONG_AGO}],
            "containerStatuses": [{"state": state}],
        },
    })
}

fn running() -> Value {
    pod(&json!({"running": {"startedAt": LONG_AGO}}))
}

fn ended(code: i64, reason: &str) -> Value {
    pod(&json!({"terminated": {"exitCode": code, "reason": reason, "startedAt": LONG_AGO}}))
}

#[test]
fn a_finished_job_gives_its_output_and_exit_code() {
    for (code, reason, want) in [(0, "Completed", 0), (3, "Error", 3), (137, "OOMKilled", 2)] {
        let c = Cluster::new("");
        let log = r#"{"timestamp":"t","level":"INFO","message":"m"}"#;
        c.write("job", job()).write("pod", ended(code, reason));
        c.write("logs", format!("2026-01-01T00:00:01.5Z 2 runs\n2026-01-01T00:00:02Z {log}\n2026-01-01T00:00:03Z {{\"a\": 1}}\n"));
        let r = c.run(&["logs", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(want), "{}", r.err);
        assert_eq!(r.out, "2 runs\n{\"a\": 1}\n");
        assert!(
            r.err.starts_with("context laptop, namespace team-a\n"),
            "{}",
            r.err
        );
        assert!(r.err.contains(&format!("\n{log}\n")), "{}", r.err);
        assert_eq!(r.err.contains("OOMKilled"), code == 137, "{}", r.err);
        assert_eq!(
            c.calls("--context laptop --namespace team-a"),
            c.calls("") - 1
        );
    }
}

#[test]
fn a_broken_connection_repeats_no_line() {
    // The first watch and the first output end while the run goes on.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*)
    if [ "$(count watch)" = 1 ]; then event ADDED pod; exit; fi
    cp ended pod; event MODIFIED pod; exec sleep 60 ;;
  *" logs "*)
    case "$(count logs)" in
      1) printf '2026-01-01T00:00:01Z one\n2026-01-01T00:00:05.1Z two\n2026-01-01T00:00:05.2Z thr'; exit 1 ;;
      *) printf '2026-01-01T00:00:05.1Z two\n2026-01-01T00:00:05.2Z three\n2026-01-01T00:00:06Z four' ;;
    esac; exit ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("ended", ended(4, "Error"));
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (Some(4), "one\ntwo\nthree\nfour\n"),
        "{}",
        r.err
    );
    assert!(
        c.read("calls")
            .contains("--since-time=2026-01-01T00:00:03Z"),
        "{}",
        c.read("calls")
    );
    let states: Vec<_> = r.err.lines().filter(|l| l.starts_with("state")).collect();
    assert_eq!(states, ["state: running", "state: stopped"]);
}

#[test]
fn a_cluster_out_of_reach_ends_the_following() {
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*) event ADDED pod; touch down; exit ;;
  *) [ ! -f down ] || offline ;;
esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(
        r.err
            .contains("no connection to the cluster for 4 seconds: kubectl: Unable"),
        "{}",
        r.err
    );
    assert!(r.err.contains("job j goes on"), "{}", r.err);
}

/// A pod that has waited long for an image that is not there.
fn without_image(c: &Cluster) {
    let waiting = json!({"waiting": {"reason": "ErrImagePull", "message": "not\nfound"}});
    c.write("job", job()).write("pod", pod(&waiting));
}

#[test]
fn a_job_that_cannot_start_ends_the_following() {
    let c = Cluster::new("");
    without_image(&c);
    let r = c.run(&["logs", "j"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("state: cannot start: ErrImagePull: not found"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

/// Sends SIGINT once the file `name` is there.
fn interrupted(c: &Cluster, args: &[&str], name: &str) -> Ran {
    let child = c.command(args).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !c.0.path().join(name).exists() {
        assert!(Instant::now() < deadline, "no {name}: {}", c.read("calls"));
        std::thread::sleep(Duration::from_millis(20));
    }
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    assert!(sent.unwrap().success());
    let out = child.wait_with_output().unwrap();
    Ran {
        code: out.status.code(),
        out: String::from_utf8(out.stdout).unwrap(),
        err: String::from_utf8(out.stderr).unwrap(),
    }
}

#[test]
fn stopping_waits_for_the_last_status() {
    // The pod disappears with its last status, and then the Job.
    let c = Cluster::new(
        r#"case " $* " in
  *" --watch "*)
    event ADDED pod
    until [ -f deleted ]; do sleep 0.1; done
    rm pod job; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted ;;
  *" logs "*) echo "2026-01-01T00:00:01Z one"; [ -f pod ] || echo "unable to retrieve container logs"; exit ;;
esac"#,
    );
    c.write("job", job())
        .write("pod", running())
        .write("last", ended(4, "Error"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!((r.code, r.out.as_str()), (Some(4), "one\n"), "{}", r.err);
    assert_eq!(c.calls("delete job j --cascade=foreground --wait=false"), 1);
}

#[test]
fn a_job_that_never_started_is_stopped_with_nothing_run() {
    // Without a pod, and with one that Kubernetes gives an exit code although it never ran.
    let own = r#"case " $* " in
  *" --watch "*)
    [ -f pod ] || exec sleep 60
    event ADDED pod
    until [ -f deleted ]; do sleep 0.1; done
    rm pod; event DELETED last; exec sleep 60 ;;
  *" delete job "*) touch deleted; rm job ;;
esac"#;
    for with_pod in [false, true] {
        let c = Cluster::new(own);
        c.write("job", job());
        if with_pod {
            let mut last =
                pod(&json!({"terminated": {"exitCode": 137, "reason": "ContainerStatusUnknown"}}));
            last["metadata"]["deletionTimestamp"] = json!(LONG_AGO);
            last["status"]["phase"] = json!("Failed");
            c.write(
                "pod",
                pod(&json!({"waiting": {"reason": "ContainerCreating"}})),
            )
            .write("last", last);
        }
        let r = c.run(&["stop", "j", "--give-up-after", "4"]);
        assert_eq!(r.code, Some(0), "{with_pod}: {}", r.err);
        assert!(r.err.contains("nothing ran"), "{}", r.err);
    }
}

#[test]
fn a_missed_last_status_is_an_unknown_result() {
    let c = Cluster::new(
        r#"case " $* " in *" --watch "*) event ADDED pod; rm pod job; exit ;; *" logs "*) missing pod ;; esac"#,
    );
    c.write("job", job()).write("pod", running());
    let r = c.run(&["logs", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert!(r.err.contains("result is unknown"), "{}", r.err);
}

#[test]
fn only_unfinished_jobs_of_lab_can_be_stopped() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = c.run(&["stop", "j", "--give-up-after", "4"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("already ended: done"), "{}", r.err);
    c.write("job", json!({"metadata": {"name": "j", "uid": "uid-1"}}));
    for command in ["stop", "logs"] {
        let r = c.run(&[command, "j"]);
        assert_eq!(r.code, Some(1));
        assert!(r.err.contains("no job \"j\""), "{}", r.err);
    }
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn a_cluster_that_refuses_is_a_setup_error() {
    let c = Cluster::new(
        r#"echo "error: You must be logged in to the server (Unauthorized)" >&2; exit 1"#,
    );
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("You must be logged in"), "{}", r.err);
    std::fs::remove_file(c.0.path().join("kubectl")).unwrap();
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("kubectl is not on the PATH"), "{}", r.err);
}

#[test]
fn ctrl_c_leaves_a_job_alone() {
    let c = Cluster::new(r#"case " $* " in *" logs "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &["logs", "j"], "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(r.err.contains("goes on") && r.err.contains("lab stop j"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn another_context_reaches_every_call() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(0, "Completed"));
    let r = c.run(&["logs", "j", "--context", "other"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(r.err.starts_with("context other, namespace team-a\n"), "{}", r.err);
    assert_eq!(c.calls("--context other --namespace team-a"), c.calls(""));
}

#[test]
fn jobs_are_listed() {
    let c = Cluster::new("");
    let r = c.run(&["jobs"]);
    assert_eq!((r.code, r.out.as_str()), (Some(0), ""), "{}", r.err);
    c.write("job", job()).write("pod", running());
    let r = c.run(&["jobs"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(r.out.starts_with("NAME  AGENT") && r.out.contains("running"), "{}", r.out);
}

#[test]
fn a_team_without_a_cluster_is_told_so() {
    let c = Cluster::new("");
    std::fs::remove_file(c.team().join("cluster.yaml")).unwrap();
    let r = c.run(&["jobs"]);
    assert_eq!((r.code, c.calls("")), (Some(1), 0));
    assert!(r.err.contains("docs/CLUSTER.md"), "{}", r.err);
}
```

In `help_explains_every_argument` in `tests/cli.rs` add `&["logs"]` and `&["stop"]`.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lab --test cluster`
Expected: every test fails with exit code 1 and `unrecognized subcommand`.

- [ ] **Step 3: Write `kubectl.rs`**

```rust
//! Runs the `kubectl` program, which knows how to reach the cluster and as whom.

use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use runtime::Error;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::time::Instant;

/// Why a call failed, in `kubectl`'s own words.
#[derive(Debug, Clone)]
pub struct Failure {
    pub message: String,
    started: bool,
}

impl Failure {
    pub fn is_not_found(&self) -> bool {
        self.message.contains("(NotFound)")
    }

    /// Whether trying again cannot help.
    pub fn is_final(&self) -> bool {
        let answers = ["(NotFound)", "(Forbidden)", "(Unauthorized)"];
        !self.started || answers.iter().any(|a| self.message.contains(a))
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Self {
        Self::Setup(f.message)
    }
}

/// One namespace of one cluster.
pub struct Kubectl {
    pub context: String,
    pub namespace: String,
}

impl Kubectl {
    /// With kubectl's current context, unless `context` names one.
    pub async fn new(context: Option<String>, namespace: String) -> Result<Self, Error> {
        let context = match context {
            Some(context) => context,
            None => {
                let mut c = command();
                c.args(["config", "current-context"]);
                let name = answer(c, None).await?;
                String::from_utf8_lossy(&name).trim().to_owned()
            }
        };
        Ok(Self { context, namespace })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = command();
        c.args(["--context", &self.context, "--namespace", &self.namespace]);
        c.args(args);
        c
    }

    /// One request that answers with JSON.
    pub async fn json(&self, args: &[&str]) -> Result<Value, Failure> {
        self.request(args, None).await
    }

    // Used from the next commit on.
    #[allow(dead_code)]
    /// Creates `object` and returns it as the cluster has it. Not `apply`, which would copy the whole
    /// object into an annotation.
    pub async fn create(&self, object: &Value) -> Result<Value, Failure> {
        let input = object.to_string();
        self.request(&["create", "-f", "-"], Some(input.as_bytes()))
            .await
    }

    async fn request(&self, args: &[&str], input: Option<&[u8]>) -> Result<Value, Failure> {
        let mut c = self.command(args);
        c.args(["-o", "json", "--request-timeout=20s"]);
        let out = answer(c, input).await?;
        serde_json::from_slice(&out).map_err(|e| Failure {
            message: format!("kubectl {}: unexpected answer: {e}", args.join(" ")),
            started: true,
        })
    }

    /// Deletes the Job `name` without waiting. It stays until its pod is gone.
    pub async fn delete_job(&self, name: &str) -> Result<(), Failure> {
        let mut c = self.command(&["delete", "job", name]);
        c.args([
            "--cascade=foreground",
            "--wait=false",
            "--request-timeout=20s",
        ]);
        answer(c, None).await.map(drop)
    }

    /// Starts a call whose output goes on.
    pub fn stream(&self, args: &[&str]) -> Result<Stream, Failure> {
        let mut c = self.command(args);
        c.stdin(Stdio::null());
        let mut child = c.spawn().map_err(|e| not_started(&e))?;
        let out = child.stdout.take().map(BufReader::new);
        let err = child.stderr.take();
        Ok(Stream { child, out, err })
    }
}

fn command() -> Command {
    let mut c = Command::new("kubectl");
    c.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Ctrl-C in a terminal goes to a whole process group; `lab` decides itself what it ends.
    #[cfg(unix)]
    c.process_group(0);
    c
}

fn not_started(e: &std::io::Error) -> Failure {
    let message = match e.kind() {
        ErrorKind::NotFound => {
            "kubectl is not on the PATH; `mise install` has it, or see https://kubernetes.io/docs/tasks/tools/".to_owned()
        }
        _ => format!("kubectl: {e}"),
    };
    Failure {
        message,
        started: false,
    }
}

fn refused(stderr: &[u8], status: &str) -> Failure {
    let said = String::from_utf8_lossy(stderr).trim().to_owned();
    Failure {
        message: match said.as_str() {
            "" => format!("kubectl failed: {status}"),
            _ => format!("kubectl: {said}"),
        },
        started: true,
    }
}

async fn answer(mut c: Command, input: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    c.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = c.spawn().map_err(|e| not_started(&e))?;
    let stdin = child.stdin.take();
    let write = async {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // When kubectl does not read it all, its own message says why.
            let _ = stdin.write_all(input).await;
        }
    };
    let ((), done) = tokio::join!(write, child.wait_with_output());
    let done = done.map_err(|e| not_started(&e))?;
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(refused(&done.stderr, &done.status.to_string()))
    }
}

/// The running output of a call. Dropping it ends the call.
pub struct Stream {
    child: Child,
    out: Option<BufReader<ChildStdout>>,
    err: Option<ChildStderr>,
}

impl Stream {
    /// The next line with its line end, or what is left at the end of the output.
    pub async fn line(&mut self) -> Option<String> {
        let mut line = Vec::new();
        let read = self.out.as_mut()?.read_until(b'\n', &mut line).await;
        (read.is_ok() && !line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned())
    }

    /// The next of several JSON documents, each of which ends with its line.
    pub async fn json(&mut self) -> Option<Value> {
        let mut text = String::new();
        loop {
            let line = self.line().await?;
            // Printed over many lines, only the last starts with the closing brace.
            let may_end = text.is_empty() || line.starts_with('}');
            text.push_str(&line);
            if may_end && let Ok(value) = serde_json::from_str(&text) {
                return Some(value);
            }
        }
    }

    /// How the call ended, once its output has.
    pub async fn end(mut self) -> Result<(), Failure> {
        let mut said = Vec::new();
        if let Some(err) = &mut self.err {
            let _ = err.read_to_end(&mut said).await;
        }
        match self.child.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(refused(&said, &status.to_string())),
            Err(e) => Err(refused(&said, &e.to_string())),
        }
    }
}

/// How long calls may fail before `lab` gives up.
pub struct Patience {
    limit: Duration,
    failing_since: Option<Instant>,
}

impl Patience {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            failing_since: None,
        }
    }

    pub fn worked(&mut self) {
        self.failing_since = None;
    }

    /// An error when trying again cannot help, or has not for too long.
    pub fn failed(&mut self, f: Failure) -> Result<(), Error> {
        let since = *self.failing_since.get_or_insert_with(Instant::now);
        if f.is_final() {
            return Err(f.into());
        }
        if since.elapsed() < self.limit {
            return Ok(());
        }
        Err(Error::Runtime(format!(
            "no connection to the cluster for {} seconds: {}",
            self.limit.as_secs(),
            f.message
        )))
    }
}
```

- [ ] **Step 4: Write `follow.rs`**

```rust
//! Follows a Job to its end: its states, its output and how it ended.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use runtime::Error;
use runtime::commands::{print_note, print_result};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

use crate::job::{self, State, Status};
use crate::kubectl::{Failure, Kubectl, Patience};

/// Between two looks at a Job, and before a call that failed is tried again.
const PAUSE: Duration = Duration::from_secs(2);
/// How long the last status of a deleted pod may take to arrive.
const LAST_STATUS: Duration = Duration::from_secs(5);

/// How following a Job ended.
#[derive(Debug, PartialEq)]
pub enum End {
    /// `Done`, `Failed`, `OverBudget`, `Stopped`, `Lost` or `CannotStart`.
    State(Status),
    /// The Job or its pod was deleted before the container started.
    NeverStarted,
    /// The pod was deleted, and its last status was missed.
    Unknown,
}

/// What the watch has seen of the pod.
#[derive(Debug, Clone, Default)]
struct Seen {
    pod: Option<Value>,
    /// The pod was deleted.
    gone: bool,
    /// From now on no status is missed.
    watching: bool,
}

impl Seen {
    fn has_started(&self) -> bool {
        self.pod.as_ref().is_some_and(job::has_started)
    }

    fn is_over(&self) -> bool {
        self.gone || self.pod.as_ref().and_then(job::final_status).is_some()
    }
}

pub struct Follower<'a> {
    pub kube: &'a Kubectl,
    pub job: &'a str,
    /// How long the cluster may be out of reach.
    pub limit: Duration,
}

impl Follower<'_> {
    /// Prints each change of state to stderr and the output as the runner would, until the run is
    /// over. With `stop`, deletes the Job once no status can be missed.
    pub async fn run(&self, stop: bool) -> Result<End, Error> {
        let (tx, rx) = watch::channel(Seen::default());
        // A pod that is deleted disappears right after its last status, which only a watch delivers.
        tokio::select! {
            e = self.watch(&tx) => Err(e),
            end = self.read(rx, stop) => end,
        }
    }

    /// The Job, its pod and the events of both; `None` when there is no such Job.
    pub async fn look(&self) -> Result<Option<Look>, Failure> {
        let job = match self.kube.json(&["get", "job", self.job]).await {
            Ok(job) => job,
            Err(f) if f.is_not_found() => return Ok(None),
            Err(f) => return Err(f),
        };
        let pod = self.pod().await?;
        let mut events = Vec::new();
        for object in [Some(&job), pod.as_ref()].into_iter().flatten() {
            let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
            let of = format!("--field-selector=involvedObject.uid={uid}");
            let mut list = self.kube.json(&["get", "events", &of]).await?;
            if let Value::Array(items) = list["items"].take() {
                events.extend(items);
            }
        }
        Ok(Some(Look { job, pod, events }))
    }

    async fn pod(&self) -> Result<Option<Value>, Failure> {
        let pods = self.kube.json(&["get", "pods", &self.selector()]).await?;
        let items = pods["items"].as_array();
        Ok(items.and_then(|i| job::newest(i.iter())).cloned())
    }

    fn selector(&self) -> String {
        format!("--selector={}={}", job::JOB_NAME, self.job)
    }

    /// Keeps `tx` up to date until the run is over, and then waits. Kubernetes ends every watch after
    /// a while, so this starts it again.
    async fn watch(&self, tx: &watch::Sender<Seen>) -> Error {
        let mut patience = Patience::new(self.limit);
        loop {
            let started = Instant::now();
            match self.pod().await {
                Ok(pod) => {
                    patience.worked();
                    tx.send_modify(|seen| match pod {
                        Some(pod) => seen.pod = Some(pod),
                        // Deleted while nothing watched, or not there yet.
                        None => {
                            seen.gone = seen.pod.is_some();
                            seen.watching = true;
                        }
                    });
                }
                Err(f) => {
                    if let Err(e) = patience.failed(f) {
                        return e;
                    }
                    sleep(PAUSE).await;
                    continue;
                }
            }
            if !tx.borrow().is_over() {
                self.watch_once(tx).await;
            }
            if tx.borrow().is_over() {
                return std::future::pending().await;
            }
            sleep(PAUSE.saturating_sub(started.elapsed())).await;
        }
    }

    async fn watch_once(&self, tx: &watch::Sender<Seen>) {
        let args = [
            "get",
            "pods",
            &self.selector(),
            "--watch",
            "--output-watch-events",
            "-o",
            "json",
        ];
        // The request before this one shows whether the cluster can be reached.
        let Ok(mut events) = self.kube.stream(&args) else {
            return;
        };
        while let Some(mut event) = events.json().await {
            let pod = event["object"].take();
            if pod["kind"] != "Pod" {
                continue;
            }
            tx.send_modify(|seen| {
                seen.pod = Some(pod);
                seen.gone = event["type"] == "DELETED";
                seen.watching = true;
            });
            if tx.borrow().is_over() {
                return;
            }
        }
    }

    async fn read(&self, mut rx: watch::Receiver<Seen>, stop: bool) -> Result<End, Error> {
        if stop {
            // The sender lives as long as this does.
            let _ = rx.wait_for(|seen| seen.watching || seen.is_over()).await;
            self.kube.delete_job(self.job).await?;
        }
        if let Some(end) = self.wait_for_start(&mut rx).await? {
            return Ok(end);
        }
        self.output(&mut rx).await?;
        let seen = rx.borrow().clone();
        Ok(match seen.pod.as_ref().and_then(job::final_status) {
            Some(status) => {
                print_note(format_args!("state: {status}"));
                End::State(status)
            }
            None => End::Unknown,
        })
    }

    /// Returns `None` once the container has started, or how it ended without.
    async fn wait_for_start(&self, rx: &mut watch::Receiver<Seen>) -> Result<Option<End>, Error> {
        let mut patience = Patience::new(self.limit);
        let mut shown = None;
        let mut show = |status: &Status| {
            if shown != Some(status.state) {
                print_note(format_args!("state: {status}"));
                shown = Some(status.state);
            }
        };
        loop {
            let seen = rx.borrow_and_update().clone();
            if seen.has_started() {
                if !seen.is_over() {
                    show(&Status {
                        state: State::Running,
                        detail: String::new(),
                    });
                }
                return Ok(None);
            }
            if seen.gone {
                return Ok(Some(End::NeverStarted));
            }
            match self.look().await {
                Ok(Some(look)) => {
                    patience.worked();
                    let status = look.status();
                    let started = look.pod.as_ref().is_some_and(job::has_started);
                    if status.state.exit_code().is_some() && !started {
                        show(&status);
                        return Ok(Some(End::State(status)));
                    }
                    if !started {
                        show(&status);
                    }
                }
                Ok(None) => {
                    let _ = timeout(LAST_STATUS, rx.wait_for(Seen::is_over)).await;
                    let started = rx.borrow().has_started();
                    return Ok((!started).then_some(End::NeverStarted));
                }
                Err(f) => patience.failed(f)?,
            }
            let _ = timeout(PAUSE, rx.changed()).await;
        }
    }

    /// Prints the output until the run is over. The end of the output alone does not mean that: the
    /// connection can break.
    async fn output(&self, rx: &mut watch::Receiver<Seen>) -> Result<(), Error> {
        let mut lines = Lines::default();
        let mut patience = Patience::new(self.limit);
        loop {
            // Output read after the end is complete.
            let over = rx.borrow().is_over();
            match self.read_output(rx, &mut lines).await? {
                Ok(()) if over => break,
                Ok(()) => {}
                Err(f) if f.is_not_found() => {
                    let _ = timeout(LAST_STATUS, rx.wait_for(Seen::is_over)).await;
                    break;
                }
                // Until the end, the watch notices that the cluster is out of reach.
                Err(f) if over || f.is_final() => patience.failed(f)?,
                Err(_) => {}
            }
            let _ = timeout(PAUSE, rx.wait_for(Seen::is_over)).await;
            if over {
                sleep(PAUSE).await;
            }
        }
        lines.finish()
    }

    /// Reads the output once, from where `lines` is.
    async fn read_output(
        &self,
        rx: &watch::Receiver<Seen>,
        lines: &mut Lines,
    ) -> Result<Result<(), Failure>, Error> {
        let pod = rx.borrow().pod.clone().unwrap_or_default();
        let name = pod["metadata"]["name"].as_str().unwrap_or_default();
        let since = lines.since().map(|t| format!("--since-time={t}"));
        let mut args = vec![
            "logs",
            name,
            "--container",
            job::CONTAINER,
            "--follow",
            "--timestamps",
        ];
        args.extend(since.as_deref());
        let mut stream = match self.kube.stream(&args) {
            Ok(stream) => stream,
            Err(f) => return Ok(Err(f)),
        };
        lines.start();
        while let Some(line) = stream.line().await {
            lines.add(&line)?;
        }
        Ok(stream.end().await)
    }
}

/// A Job as it is now.
pub struct Look {
    pub job: Value,
    pub pod: Option<Value>,
    pub events: Vec<Value>,
}

impl Look {
    pub fn status(&self) -> Status {
        job::status(&self.job, self.pod.as_ref(), &self.events, Timestamp::now())
    }
}

/// Prints lines with timestamps once each, however often they are read.
#[derive(Default)]
struct Lines {
    last: Option<Timestamp>,
    /// The lines of the last seconds, which the next reading brings again.
    recent: Vec<(Timestamp, String)>,
    /// Those of `recent` that this reading has not brought yet.
    expected: Vec<String>,
    /// The start of a line whose end has not come.
    rest: String,
    /// What Kubernetes said in place of the output, such as that the container is gone.
    remark: Option<String>,
}

/// Kubernetes takes whole seconds, and stdout and stderr can be slightly out of order.
const OVERLAP: SignedDuration = SignedDuration::from_secs(2);

impl Lines {
    /// From when to read.
    fn since(&self) -> Option<Timestamp> {
        let since = self.last?.checked_sub(OVERLAP).ok()?;
        Timestamp::from_second(since.as_second()).ok()
    }

    /// Begins another reading.
    fn start(&mut self) {
        self.expected = self.recent.iter().map(|(_, line)| line.clone()).collect();
        self.rest.clear();
    }

    fn add(&mut self, line: &str) -> Result<(), Error> {
        let Some(line) = line.strip_suffix('\n') else {
            line.clone_into(&mut self.rest);
            return Ok(());
        };
        if let Some(i) = self.expected.iter().position(|l| l == line) {
            self.expected.remove(i);
            return Ok(());
        }
        let Some((time, text)) = with_time(line) else {
            self.remark = Some(line.to_owned());
            return Ok(());
        };
        let last = self.last.map_or(time, |last| last.max(time));
        self.last = Some(last);
        self.recent.push((time, line.to_owned()));
        // Longer than the overlap, because `since` cuts to a whole second.
        let keep = |t: Timestamp| last.duration_since(t) <= OVERLAP + SignedDuration::from_secs(1);
        self.recent.retain(|(t, _)| keep(*t));
        print_line(text)
    }

    /// Prints a last line that has no end. Without any output, says why.
    fn finish(self) -> Result<(), Error> {
        if let (None, Some(remark)) = (self.last, &self.remark) {
            print_note(remark);
        }
        match with_time(&self.rest) {
            Some((_, text)) if !self.expected.contains(&self.rest) => print_line(text),
            _ => Ok(()),
        }
    }
}

/// A line of the container: `--timestamps` puts the time before it.
fn with_time(line: &str) -> Option<(Timestamp, &str)> {
    let (time, text) = line.split_once(' ')?;
    Some((time.parse().ok()?, text))
}

/// Prints log lines, which are JSON, to stderr as the runner does, and others to stdout. A container
/// has only one output.
fn print_line(text: &str) -> Result<(), Error> {
    let is_log = text.starts_with('{')
        && serde_json::from_str::<Value>(text)
            .is_ok_and(|v| v.get("timestamp").is_some() && v.get("level").is_some());
    if is_log {
        print_note(text);
        return Ok(());
    }
    print_result(text).map(drop)
}
```

- [ ] **Step 5: Write `cluster.rs`**

```rust
//! The commands that use a cluster.

use std::time::Duration;

use jiff::Timestamp;
use runtime::Error;
use runtime::commands::{print_note, print_result, shutdown_signal};
use serde_json::Value;

use crate::follow::{End, Follower};
use crate::job::{self, State};
use crate::kubectl::{Failure, Kubectl};

/// The exit code after Ctrl-C.
const INTERRUPTED: u8 = 130;

/// Lists the jobs that `lab` made.
pub async fn jobs(kube: &Kubectl) -> Result<u8, Error> {
    let selector = format!("--selector={}=lab", job::MANAGED_BY);
    let of_lab = |kind| ["get", kind, selector.as_str()];
    let (jobs, pods) = (of_lab("jobs"), of_lab("pods"));
    let (jobs, pods, events) = tokio::try_join!(
        items(kube, &jobs),
        items(kube, &pods),
        items(kube, &["get", "events"]),
    )?;
    if jobs.is_empty() {
        print_note("no jobs");
    } else {
        print_result(job::table(&jobs, &pods, &events, Timestamp::now()))?;
    }
    Ok(0)
}

async fn items(kube: &Kubectl, args: &[&str]) -> Result<Vec<Value>, Failure> {
    match kube.json(args).await?["items"].take() {
        Value::Array(items) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

/// Prints the output of a Job from its start to its end.
pub async fn logs(kube: &Kubectl, name: &str, limit: Duration) -> Result<u8, Error> {
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    find(&follower).await?;
    let end = tokio::select! {
        end = follower.run(false) => end,
        () = shutdown_signal() => return Ok(left(name)),
    };
    Ok(exit_code(&end.map_err(|e| goes_on(name, &e))?))
}

/// Stops a Job that has not ended, and prints its output to the end.
pub async fn stop(kube: &Kubectl, name: &str, limit: Duration) -> Result<u8, Error> {
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    let status = find(&follower).await?;
    if status
        .state
        .exit_code()
        .is_some_and(|_| status.state != State::CannotStart)
    {
        return Err(Error::Setup(format!(
            "job {name} has already ended: {status}"
        )));
    }
    let end = tokio::select! {
        end = follower.run(true) => end?,
        () = shutdown_signal() => {
            print_note(format_args!("job {name} is stopping; `lab logs {name}` follows it"));
            return Ok(INTERRUPTED);
        }
    };
    if end == End::NeverStarted {
        print_note(format_args!("job {name} is deleted; nothing ran"));
        return Ok(0);
    }
    Ok(exit_code(&end))
}

/// The state of a Job that `lab` made.
async fn find(follower: &Follower<'_>) -> Result<job::Status, Error> {
    match follower.look().await? {
        Some(look) if look.job["metadata"]["labels"][job::MANAGED_BY] == "lab" => Ok(look.status()),
        _ => Err(Error::Setup(format!(
            "no job {:?} in namespace {}; `lab jobs` lists them",
            follower.job, follower.kube.namespace
        ))),
    }
}

fn left(name: &str) -> u8 {
    print_note(format_args!(
        "job {name} goes on; `lab logs {name}` follows it, and `lab stop {name}` stops it"
    ));
    INTERRUPTED
}

fn goes_on(name: &str, e: &Error) -> Error {
    let message = format!("{e}\njob {name} goes on; `lab logs {name}` follows it");
    match e.exit_code() {
        1 => Error::Setup(message),
        _ => Error::Runtime(message),
    }
}

fn exit_code(end: &End) -> u8 {
    match end {
        End::State(status) => {
            if status.state == State::Lost {
                print_note("the results are lost; the bucket has at most the inputs");
            }
            status.state.exit_code().unwrap_or(2)
        }
        End::NeverStarted => {
            print_note("the job was deleted before it started; nothing ran");
            2
        }
        End::Unknown => {
            print_note(
                "the job was deleted and its result is unknown; if it stored a report, it is in the bucket",
            );
            2
        }
    }
}
```

- [ ] **Step 6: Add the commands to `main.rs`**

```rust
    /// List the jobs on the cluster.
    Jobs {
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// Print a job's output, and follow it to its end. Ctrl-C ends only this command.
    Logs {
        /// The job's name, as `lab jobs` shows it.
        job: String,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
    /// Stop a job, which stores a partial report, and print its output to the end.
    Stop {
        /// The job's name, as `lab jobs` shows it.
        job: String,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
}

#[derive(clap::Args)]
struct ClusterArgs {
    /// The kubectl context to use instead of the current one.
    #[arg(long)]
    context: Option<String>,
    /// How many seconds the cluster may be out of reach. Tests shorten it.
    #[arg(long, hide = true, default_value_t = 300)]
    give_up_after: u64,
}

impl ClusterArgs {
    fn limit(&self) -> Duration {
        Duration::from_secs(self.give_up_after)
    }
}
```

The arms in `run`:

```rust
        Command::Jobs { cluster } => {
            cluster::jobs(&connect(&cluster_file(&root)?, &cluster).await?).await
        }
        Command::Logs { job, cluster } => {
            let kube = connect(&cluster_file(&root)?, &cluster).await?;
            cluster::logs(&kube, &job, cluster.limit()).await
        }
        Command::Stop { job, cluster } => {
            let kube = connect(&cluster_file(&root)?, &cluster).await?;
            cluster::stop(&kube, &job, cluster.limit()).await
        }
```

and, beside `endpoints`:

```rust
fn cluster_file(root: &Path) -> Result<ClusterFile, Error> {
    let path = root.join("cluster.yaml");
    if !path.exists() {
        return Err(Error::Setup(format!(
            "no {}, which says where experiments run; docs/CLUSTER.md in the platform's repository explains it",
            path.display()
        )));
    }
    Ok(read_yaml(&path)?)
}

/// Says which cluster is about to be used, before it is.
async fn connect(file: &ClusterFile, args: &ClusterArgs) -> Result<Kubectl, Error> {
    let kube = Kubectl::new(args.context.clone(), file.namespace.clone()).await?;
    print_note(format_args!("context {}, namespace {}", kube.context, kube.namespace));
    Ok(kube)
}
```

Add `mod cluster; mod follow; mod kubectl;` and the imports `std::time::Duration`, `runtime::config::{ClusterFile, read_yaml}`, `crate::kubectl::Kubectl`.

- [ ] **Step 7: Run the tests**

Run in parallel, each with its own `CARGO_TARGET_DIR`: `cargo test -p lab --test cluster` and `cargo test -p lab --test cli`
Expected: all pass; the first takes about 7 seconds.

- [ ] **Step 8: Commit**

```bash
task fmt && task lint
git add -A && git commit -m "feat(lab): follow, list and stop jobs on a cluster"
```

---

### Task 4: `lab submit`

**Implements:** R2, R3, R4, R5, R7 (`--detach`), R8, R10 (deletes)

**Files:**
- Create: `crates/lab/src/files.rs`
- Modify: `crates/lab/src/cluster.rs` — new `user`, `submit`, `remove`
- Modify: `crates/lab/src/kubectl.rs` — remove `allow(dead_code)` from `Kubectl::create`
- Modify: `crates/lab/src/main.rs` — `Command::Submit`, its arm; remove `allow(dead_code)` from `mod job;`
- Modify: `crates/lab/Cargo.toml` — `tempfile` moves to the dependencies
- Modify: `crates/lab/tests/cli.rs` — `help_explains_every_argument`
- Modify: `docs/DATA_CONTRACTS.md` — a section after "Experiment output"; `README.md` — the commands
- Test: `crates/lab/tests/cluster.rs`, `crates/runner/tests/process.rs`

**Interfaces:**
- Consumes: Tasks 1 to 3; from phase 2 `runtime::commands::{experiment_path(agent_dir: &Path, name: &str) -> Result<PathBuf, Error>, load_team(models: &Path, tools: &Path) -> Result<Team, Error>}`, `ExperimentPlan::{load, inputs(&self, &Team, written: &[PathBuf]) -> Result<Inputs, Error>, env_names(&self, &Team) -> BTreeSet<String>}`, `Inputs::files()` with `Input { path: PathBuf, content: Vec<u8> }`, `runtime::experiment::git_state(program: &str, dir: &Path) -> (GitState, Vec<String>)`, `runtime::output::random_hex() -> String` (8 digits).
- Produces: `lab::files::collect(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error>`; the command `lab submit <agent> <experiment> [--detach] [--context <name>]`.

- [ ] **Step 1: Write the failing tests** at the end of `crates/lab/tests/cluster.rs`, with `Path` added to the import of `std::path`

```rust
const SUBMIT: [&str; 5] = ["submit", "my-bot", "first", "--give-up-after", "4"];

#[test]
fn submitting_creates_the_job_and_then_its_files() {
    let c = Cluster::new("");
    std::fs::write(c.team().join("agents/my-bot/.env"), "KEY=secret").unwrap();
    let r = c.run(&["submit", "my-bot", "first", "--detach"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    let name = r.out.trim_end();
    assert!(name.starts_with("my-bot-first-") && !name.contains('\n'), "{name}");
    assert_eq!(c.calls("get"), 0);
    let object = |n: u8| serde_json::from_str::<Value>(&c.read(&format!("created-{n}"))).unwrap();
    let (job, map) = (object(1), object(2));
    assert_eq!((&job["kind"], &map["kind"]), (&json!("Job"), &json!("ConfigMap")));
    assert_eq!(map["metadata"]["ownerReferences"][0]["uid"], "uid-1");
    assert_eq!((&job["metadata"]["name"], &map["metadata"]["name"]), (&json!(name), &json!(name)));
    assert_eq!(job["metadata"]["annotations"]["lab/submitted-by"], "ada@example.com");
    let items = &job["spec"]["template"]["spec"]["volumes"][0]["configMap"]["items"];
    let places: Vec<_> = items.as_array().unwrap().iter().map(|i| i["path"].as_str().unwrap()).collect();
    for place in [
        "agents/my-bot/agent.yaml",
        "agents/my-bot/evals/smoke.yaml",
        "agents/my-bot/experiments/first.yaml",
        "agents/my-bot/prompts/main.yaml",
        "models.yaml",
        "tools.yaml",
    ] {
        assert!(places.contains(&place), "{place}: {places:?}");
    }
    assert!(!places.iter().any(|p| p.contains("/.")), "{places:?}");
    assert_eq!(map["binaryData"].as_object().unwrap().len(), places.len());
}

#[test]
fn submitting_follows_the_job() {
    let c = Cluster::new("");
    c.write("job", job()).write("pod", ended(3, "Error"));
    c.write("logs", "2026-01-01T00:00:01Z 2 runs\n");
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(r.out.starts_with("my-bot-first-") && r.out.ends_with("\n2 runs\n"), "{}", r.out);
}

#[test]
fn submitting_deletes_a_job_that_cannot_start() {
    let c = Cluster::new("");
    without_image(&c);
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(2), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);
}

#[test]
fn ctrl_c_removes_half_a_job_and_leaves_a_whole_one() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*) if [ "$(count n)" = 2 ]; then touch here; exec sleep 60; fi ;; esac"#,
    );
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!((r.code, r.out.as_str()), (Some(130), ""), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);

    let c = Cluster::new(r#"case " $* " in *" logs "*) touch here; exec sleep 60 ;; esac"#);
    c.write("job", job()).write("pod", running());
    let r = interrupted(&c, &SUBMIT, "here");
    assert_eq!(r.code, Some(130), "{}", r.err);
    assert!(r.err.contains("lab stop my-bot-first-"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

#[test]
fn a_config_map_that_is_refused_takes_the_job_with_it() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*)
  if [ "$(count refuse)" = 2 ]; then echo "Error from server (Forbidden): configmaps is forbidden" >&2; exit 1; fi ;;
esac"#,
    );
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("configmaps is forbidden"), "{}", r.err);
    assert_eq!(c.calls("delete job my-bot-first-"), 1);
}

#[test]
fn a_full_quota_is_explained() {
    let c = Cluster::new(
        r#"case " $* " in *" create "*) echo "Error from server (Forbidden): exceeded quota: experiments" >&2; exit 1 ;; esac"#,
    );
    let r = c.run(&SUBMIT);
    assert_eq!(r.code, Some(1), "{}", r.err);
    assert!(r.err.contains("ask the operator"), "{}", r.err);
    assert_eq!(c.calls("delete"), 0);
}

/// What `lab submit` says of a team that it must not send. It contacts nothing.
fn refused(change: impl Fn(&Path)) -> String {
    let c = Cluster::new("");
    change(&c.team());
    let r = c.run(&SUBMIT);
    assert_eq!((r.code, r.out.as_str(), c.calls("")), (Some(1), "", 0), "{}", r.err);
    r.err
}

const TWO: &str = "max_cost_usd: 1\nvariants: [{name: a}, {name: b}]\n";

#[test]
fn files_that_are_too_large_are_not_sent() {
    let err = refused(|team| {
        for i in 1..=6 {
            let path = team.join(format!("agents/my-bot/notes-{i}.txt"));
            std::fs::write(path, "x".repeat(i * 100_000)).unwrap();
        }
    });
    assert!(err.contains("1000000"), "{err}");
    assert!(err.contains("600000  agents/my-bot/notes-6.txt"), "{err}");
    assert!(err.contains("notes-2.txt") && !err.contains("notes-1.txt"), "{err}");
}

#[test]
fn files_outside_the_team_folder_are_not_sent() {
    let set = "name: s\ncases: [{id: c, turns: [hi], expect: [{regex: '.'}]}]\n";
    let experiment = "agents/my-bot/experiments/first.yaml";
    for absolute in [false, true] {
        let err = refused(|team| {
            std::fs::write(team.join("../set.yaml"), set).unwrap();
            let path = match absolute {
                false => "../../../../set.yaml".to_owned(),
                // Inside the folder, but in the pod it is somewhere else.
                true => team.join("agents/my-bot/evals/smoke.yaml").display().to_string(),
            };
            std::fs::write(team.join(experiment), format!("set: {path}\n{TWO}")).unwrap();
        });
        assert!(err.contains("outside the team folder"), "{absolute}: {err}");
    }
    let err = refused(|team| {
        let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
        std::fs::write(team.join("../spec.yaml"), spec).unwrap();
        let tools = "tools:\n  o: {type: openapi, spec: ../spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
        std::fs::write(team.join("tools.yaml"), tools).unwrap();
    });
    assert!(err.contains("outside the team folder") && err.contains("spec.yaml"), "{err}");
}

#[test]
fn hidden_files_are_refused_by_every_command() {
    let set = std::include_str!("../templates/smoke.yaml");
    let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
    for hidden in ["set", "agent", "spec"] {
        let c = Cluster::new("");
        let agent = c.team().join("agents/my-bot");
        let experiment = match hidden {
            "set" => {
                std::fs::write(agent.join("evals/.smoke.yaml"), set).unwrap();
                format!("set: ../evals/.smoke.yaml\n{TWO}")
            }
            "agent" => {
                std::fs::copy(agent.join("agent.yaml"), agent.join(".alt.yaml")).unwrap();
                "set: ../evals/smoke.yaml\nmax_cost_usd: 1\nvariants: [{name: a}, {name: b, agent: .alt.yaml}]\n".to_owned()
            }
            _ => {
                std::fs::write(c.team().join(".spec.yaml"), spec).unwrap();
                let tools = "tools:\n  o: {type: openapi, spec: .spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
                std::fs::write(c.team().join("tools.yaml"), tools).unwrap();
                format!("set: ../evals/smoke.yaml\n{TWO}")
            }
        };
        std::fs::write(agent.join("experiments/first.yaml"), experiment).unwrap();
        for args in [&["validate"][..], &["experiment", "my-bot", "first"], &SUBMIT] {
            let r = c.run(args);
            assert_eq!((r.code, c.calls("")), (Some(1), 0), "{hidden} {args:?}: {}", r.err);
            assert!(r.err.contains("hidden file"), "{hidden} {args:?}: {}", r.err);
        }
    }
}
```

In `crates/runner/tests/process.rs`:

```rust
#[test]
fn hidden_files_are_refused() {
    let spec = "openapi: 3.0.0\ninfo: {title: O, version: '1'}\npaths: {/x: {get: {operationId: x, responses: {}}}}\n";
    for hidden in ["set", "agent", "spec"] {
        let dir = experiment("{text: hi}", "1");
        let bot = dir.path().join("bot");
        let file = bot.join("experiments/x.yaml");
        let before = std::fs::read_to_string(&file).unwrap();
        match hidden {
            "set" => {
                std::fs::copy(bot.join("evals/s.yaml"), bot.join("evals/.s.yaml")).unwrap();
                std::fs::write(&file, before.replace("/s.yaml", "/.s.yaml")).unwrap();
            }
            "agent" => {
                std::fs::copy(bot.join("agent.yaml"), bot.join(".alt.yaml")).unwrap();
                std::fs::write(&file, before.replace("{name: b}", "{name: b, agent: .alt.yaml}")).unwrap();
            }
            _ => {
                std::fs::write(dir.path().join(".spec.yaml"), spec).unwrap();
                let tools = "tools:\n  o: {type: openapi, spec: .spec.yaml, endpoints: {live: 'http://x', test: 'http://x'}}\n";
                std::fs::write(dir.path().join("tools.yaml"), tools).unwrap();
            }
        }
        let ran = output(run_experiment(dir.path(), "x"));
        let stderr = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{hidden}: {stderr}");
        assert!(stderr.contains("hidden file"), "{hidden}: {stderr}");
    }
}
```

In `help_explains_every_argument` add `&["submit"]`.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lab --test cluster submit`
Expected: they fail with `unrecognized subcommand 'submit'`. The new test in `runner` passes already, because phase 2 does the check.

- [ ] **Step 3: Write `files.rs`**

```rust
//! What `lab submit` sends: the files that the input hash covers, by their place in the team folder.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use runtime::Error;
use runtime::commands::{experiment_path, load_team};
use runtime::experiment::ExperimentPlan;

/// A ConfigMap holds 1 MiB, its names included.
const MAX_BYTES: usize = 1_000_000;

pub struct TeamFiles {
    /// By path, with `/` between its parts.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The environment variables with the keys the experiment needs.
    pub env_names: BTreeSet<String>,
}

/// Checks an experiment and collects its files. Loading it again from a copy with the same layout
/// proves that nothing is missing, and that the pod will read what was checked here.
pub async fn collect(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error> {
    let sent = read(root, agent, experiment).await?;
    check_size(&sent.files)?;
    let copy = tempfile::tempdir().map_err(Error::runtime)?;
    for (place, content) in &sent.files {
        let path = copy.path().join(place);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(Error::runtime)?;
        }
        std::fs::write(&path, content).map_err(Error::runtime)?;
    }
    let again = read(copy.path(), agent, experiment)
        .await
        .map_err(|e| Error::Setup(format!("the files do not work in another folder: {e}")))?;
    if again.files != sent.files {
        return Err(Error::Setup("the files changed while they were read; try again".to_owned()));
    }
    Ok(sent)
}

async fn read(root: &Path, agent: &str, experiment: &str) -> Result<TeamFiles, Error> {
    let dir = root.join("agents").join(agent);
    let team = load_team(&root.join("models.yaml"), &root.join("tools.yaml"))?;
    let path = experiment_path(&dir, experiment)?;
    let plan = ExperimentPlan::load(&dir, &team, &path).await?;
    let mut files = BTreeMap::new();
    let mut outside = BTreeSet::new();
    for input in plan.inputs(&team, &[])?.files() {
        let Some(place) = place(root, &input.path) else {
            outside.insert(input.path.display().to_string());
            continue;
        };
        let before = files.insert(place, input.content.clone());
        if before.is_some_and(|b| b != input.content) {
            let path = input.path.display();
            return Err(Error::Setup(format!("{path} changed while it was read; try again")));
        }
    }
    if !outside.is_empty() {
        let list = outside.into_iter().collect::<Vec<_>>().join(", ");
        return Err(Error::Setup(format!(
            "outside the team folder {}, so it cannot be sent: {list}",
            root.display()
        )));
    }
    Ok(TeamFiles {
        files,
        env_names: plan.env_names(&team),
    })
}

/// The path of a file below `root`; `None` when it is outside.
fn place(root: &Path, path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.strip_prefix(root).ok()?.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str()?),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn check_size(files: &BTreeMap<String, Vec<u8>>) -> Result<(), Error> {
    let total: usize = files.values().map(Vec::len).sum();
    if total <= MAX_BYTES {
        return Ok(());
    }
    let mut largest: Vec<_> = files.iter().map(|(place, c)| (c.len(), place)).collect();
    largest.sort_by_key(|(size, _)| Reverse(*size));
    let lines = largest.iter().take(5).map(|(size, place)| format!("\n{size}  {place}"));
    Err(Error::Setup(format!(
        "the files have {total} bytes, and a cluster takes at most {MAX_BYTES}; the largest are:{}",
        lines.collect::<String>()
    )))
}
```

- [ ] **Step 4: Add to `cluster.rs`**, with `Submission` in the import of `crate::job`

```rust
/// Who the cluster takes the user for.
pub async fn user(kube: &Kubectl) -> String {
    let answer = kube.json(&["auth", "whoami"]).await.unwrap_or_default();
    let name = answer["status"]["userInfo"]["username"].as_str();
    name.unwrap_or("unknown").to_owned()
}

/// Creates the Job and its ConfigMap, and with `follow` prints its output to the end.
pub async fn submit(
    kube: &Kubectl,
    submission: &Submission<'_>,
    name: &str,
    follow: Option<Duration>,
) -> Result<u8, Error> {
    let mut interrupt = Box::pin(shutdown_signal());
    let job = kube.create(&submission.job(name)).await.map_err(|f| {
        let full = f.message.contains("exceeded quota");
        let advice = if full {
            "\nthe namespace has as many jobs as it may have, finished ones included; wait until some are removed, or ask the operator"
        } else {
            ""
        };
        Error::Setup(format!("{}{advice}", f.message))
    })?;
    let uid = job["metadata"]["uid"].as_str().unwrap_or_default();
    let map = submission.config_map(name, uid);
    let created = tokio::select! {
        biased;
        () = &mut interrupt => None,
        created = kube.create(&map) => Some(created),
    };
    match created {
        Some(Ok(_)) => {}
        Some(Err(f)) => {
            remove(kube, name).await;
            return Err(f.into());
        }
        None => {
            remove(kube, name).await;
            return Ok(INTERRUPTED);
        }
    }
    print_result(name)?;
    let Some(limit) = follow else {
        return Ok(0);
    };
    let follower = Follower {
        kube,
        job: name,
        limit,
    };
    let end = tokio::select! {
        end = follower.run(false) => end,
        () = &mut interrupt => return Ok(left(name)),
    };
    let end = end.map_err(|e| goes_on(name, &e))?;
    if matches!(&end, End::State(s) if s.state == State::CannotStart) {
        // Otherwise it could start later, with nobody watching.
        remove(kube, name).await;
    }
    Ok(exit_code(&end))
}

/// Deletes a Job that will not be followed.
async fn remove(kube: &Kubectl, name: &str) {
    print_note(match kube.delete_job(name).await {
        Ok(()) => format!("job {name} is deleted"),
        Err(f) => format!(
            "job {name} could not be deleted, try `lab stop {name}`: {}",
            f.message
        ),
    });
}
```

- [ ] **Step 5: Add the command to `main.rs`**

```rust
    /// Run an experiment on the cluster, with the files as they are now, and follow it. Ctrl-C ends
    /// only the following.
    Submit {
        /// The agent's folder in agents/.
        agent: String,
        /// A file in the agent's experiments/, without .yaml.
        name: String,
        /// Print the job's name and do not follow it.
        #[arg(long)]
        detach: bool,
        #[command(flatten)]
        cluster: ClusterArgs,
    },
```

```rust
        Command::Submit {
            agent,
            name,
            detach,
            cluster,
        } => {
            let dir = agent_dir(&root, &agent)?;
            let file = cluster_file(&root)?;
            let sent = files::collect(&root, &agent, &name).await?;
            // The image has no Git, and the pod no checkout.
            let (git, warnings) = git_state("git", &dir);
            warnings.iter().for_each(print_note);
            let kube = connect(&file, &cluster).await?;
            let submission = Submission {
                cluster: &file,
                agent: &agent,
                experiment: &name,
                user: &cluster::user(&kube).await,
                git: git.commit.as_deref().zip(git.dirty),
                env_names: &sent.env_names,
                files: &sent.files,
            };
            let job = job_name(&agent, &name, &random_hex()[..6]);
            let follow = (!detach).then(|| cluster.limit());
            cluster::submit(&kube, &submission, &job, follow).await
        }
```

- [ ] **Step 6: Run the tests**

Run in parallel, each with its own `CARGO_TARGET_DIR`: `cargo test -p lab` and `cargo test -p runner --test process hidden`
Expected: all pass.

- [ ] **Step 7: Docs and commit.** In `docs/DATA_CONTRACTS.md`, at the end of section 3:

```markdown
### On a cluster

`lab submit <agent> <experiment>` sends the files that `inputs_sha256` covers, at most 1,000,000 bytes and all inside the team folder, as a ConfigMap to one Kubernetes Job, which stores its output in the bucket of `cluster.yaml`. The hash is the same as for a local run. The Job and the ConfigMap are removed 24 hours after the end; the files in the bucket stay.

`lab submit`, `lab logs <job>` and `lab stop <job>` print the job's output and end with the exit code of the experiment, as above. Besides:

| Code | Meaning |
|---|---|
| 1 | The files or the setup are wrong, `kubectl` or the cluster refused, or `lab stop` found a job that had already ended |
| 2 | The job was lost, could not start or was deleted before it started, or the cluster was out of reach for 5 minutes. A job that is out of reach goes on. |
| 130 | Ctrl-C ended `lab`; the job goes on |

`lab stop` exits 0 when the job had not started. `lab submit --detach` exits 0 once the job exists, and `lab submit` deletes a job that cannot start.

Kubernetes joins a container's stdout and stderr. `lab` prints log lines, which are JSON, to stderr and everything else to stdout, so the runner's notes are on stdout, unlike in a local run.

| State | Meaning |
|---|---|
| `done`, `failed`, `over budget`, `stopped` | The experiment ended with 0, with 1 or 2, with 3, with 4 |
| `lost` | It was killed or its pod is gone; the results are lost |
| `stopping`, `running`, `starting` | |
| `waiting for room` | The namespace has as many unfinished jobs as it may have |
| `waiting for a node` | No node has room yet; the cluster may be adding one |
| `cannot start` | A cause that has lasted 2 minutes, such as a missing key or image |
```

In the `README.md` table of commands, after `lab experiment`:

```markdown
| `lab submit <agent> <name> [--detach]` | Run the experiment on a cluster and follow it. Ctrl-C ends only the following. |
| `lab jobs` | List the jobs on the cluster |
| `lab logs <job>` | Print a job's output and follow it |
| `lab stop <job>` | Stop a job, which keeps what has finished |
```

```bash
task fmt && task lint && task verify-handoff
git add -A && git commit -m "feat(lab): submit experiments to a cluster"
```
