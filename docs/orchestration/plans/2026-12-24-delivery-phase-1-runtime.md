# Delivery, Phase 1: Runtime Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The runner labels its metrics with the version that is running, and the library offers what `lab deploy` and the delivery test need.

**Architecture:** Small changes in `crates/runtime`: one optional metric label, one strictly read file format, a few functions that become public or take less, and `serve_platform` split so that another program can run the same server with another sign-in. No behavior of `runner` changes without the variable `AGENT_REVISION`.

**Tech Stack:** Rust 1.100.1 (edition 2024), gadk 0.6.2, serde-saphyr, Kustomize in kubectl 1.38.0, Argo Rollouts, Argo CD, Flux, Prometheus, kind 0.33.0, bash, Python 3.13.

**Phases:** this is phase 1 of 3 for `docs/orchestration/specs/2026-12-24-delivery-design.md`: (1) runtime, (2) `lab`, (3) tests on a cluster and documents. Each needs the one before it.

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

**What was tried before.** On 2026-12-24 a second throwaway kind cluster ran the files that phase 2 writes, with both tools: the narrow accounts, Flux's four flags, the root objects, hostile agent folders, and the removal of the last agent. All worked as the spec says. One thing was added: `retry.refresh` in the `ApplicationSet`, without which Argo CD applies a merged fix only after the retries of the old commit, minutes later.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R2: `environment.yaml` is read strictly | Task 2 |
| R10: `fake` models and moved agent files, for an agent without an experiment | Task 3 |
| R16: the variables an agent needs | Task 3 |
| R22: the label `revision` | Task 1; the document in phase 3, Task 11 |
| R23: the server with a fixed token | Task 3 |

The other requirements belong to phases 2 and 3.

---

### Task 1: The label `revision`

**Implements:** R22

**Files:**
- Modify: `crates/runtime/src/metrics.rs`
- Modify: `crates/runtime/src/run.rs`

**Interfaces:**
- Consumes: `Metrics` in `crates/runtime/src/metrics.rs`, with its constructor for tests `Metrics::on(meter: &Meter, agent: &str)`; `MetricProbe` as the tests use it now.
- Produces: `Metrics::on(meter: &Meter, agent: &str, revision: Option<&str>)`; the variable `AGENT_REVISION`, read once in `Metrics::new`.

- [ ] **Step 1: Write the test and the change**

The test `every_metric_has_the_revision_when_there_is_one` is in the same file as the code. Apply the part in `mod tests` first.

Change `crates/runtime/src/metrics.rs`:

```diff
@@ -13,7 +13,8 @@ const RUN_SECONDS: [f64; 16] = [
 
 #[derive(Clone)]
 pub struct Metrics {
-    agent: KeyValue,
+    /// On every metric: the agent and, when it is known, its revision.
+    common: Vec<KeyValue>,
     runs: Counter<u64>,
     duration: Histogram<f64>,
     shed: Counter<u64>,
@@ -24,12 +25,19 @@ pub struct Metrics {
 impl Metrics {
     /// Create after the telemetry providers are installed.
     pub fn new(agent: &str) -> Self {
-        Self::on(&opentelemetry::global::meter("agent-runtime"), agent)
+        let revision = std::env::var("AGENT_REVISION").ok();
+        let meter = opentelemetry::global::meter("agent-runtime");
+        Self::on(&meter, agent, revision.as_deref())
     }
 
-    pub(crate) fn on(meter: &Meter, agent: &str) -> Self {
+    /// `revision` tells the pods of one version from those of another. An empty one is none.
+    pub(crate) fn on(meter: &Meter, agent: &str, revision: Option<&str>) -> Self {
+        let mut common = vec![KeyValue::new("agent", agent.to_owned())];
+        if let Some(revision) = revision.filter(|r| !r.is_empty()) {
+            common.push(KeyValue::new("revision", revision.to_owned()));
+        }
         Self {
-            agent: KeyValue::new("agent", agent.to_owned()),
+            common,
             runs: meter.u64_counter("agent.runs").build(),
             duration: meter
                 .f64_histogram("agent.run.duration")
@@ -46,29 +54,31 @@ impl Metrics {
     }
 
     pub fn run(&self, outcome: &'static str, took: Duration) {
-        let labels = [self.agent.clone(), KeyValue::new("outcome", outcome)];
+        let labels = self.labels("outcome", outcome);
         self.runs.add(1, &labels);
         self.duration.record(took.as_secs_f64(), &labels);
     }
 
     pub fn shed(&self) {
-        self.shed.add(1, std::slice::from_ref(&self.agent));
+        self.shed.add(1, &self.common);
     }
 
     pub fn limit_hit(&self, limit: &'static str) {
-        self.limit_hits
-            .add(1, &[self.agent.clone(), KeyValue::new("limit", limit)]);
+        self.limit_hits.add(1, &self.labels("limit", limit));
     }
 
     /// `kind` is `input` or `output`.
     pub fn tokens(&self, kind: &'static str, count: i32) {
         if let Ok(n) = u64::try_from(count) {
-            self.tokens.record(
-                n,
-                &[self.agent.clone(), KeyValue::new("gen_ai.token.type", kind)],
-            );
+            self.tokens
+                .record(n, &self.labels("gen_ai.token.type", kind));
         }
     }
+
+    fn labels(&self, key: &'static str, value: &'static str) -> Vec<KeyValue> {
+        let own = KeyValue::new(key, value);
+        self.common.iter().cloned().chain([own]).collect()
+    }
 }
 
 #[cfg(test)]
@@ -86,7 +96,7 @@ mod tests {
         let provider = SdkMeterProvider::builder()
             .with_periodic_exporter(exporter.clone())
             .build();
-        Metrics::on(&provider.meter("test"), "bot").run("ok", Duration::from_secs(51));
+        Metrics::on(&provider.meter("test"), "bot", None).run("ok", Duration::from_secs(51));
         provider.force_flush().unwrap();
         let exported = exporter.get_finished_metrics().unwrap();
         let duration = exported
@@ -105,4 +115,55 @@ mod tests {
         let bucket = point.bucket_counts().position(|n| n == 1).unwrap();
         assert!((bounds[bucket] - 60.0).abs() < f64::EPSILON);
     }
+
+    #[test]
+    fn every_metric_has_the_revision_when_there_is_one() {
+        for (revision, want) in [
+            (Some("ns.bot.5d9"), Some("ns.bot.5d9")),
+            (Some(""), None),
+            (None, None),
+        ] {
+            let exporter = InMemoryMetricExporter::default();
+            let provider = SdkMeterProvider::builder()
+                .with_periodic_exporter(exporter.clone())
+                .build();
+            let metrics = Metrics::on(&provider.meter("test"), "bot", revision);
+            metrics.run("ok", Duration::from_secs(1));
+            metrics.shed();
+            metrics.limit_hit("max_model_calls");
+            metrics.tokens("input", 3);
+            provider.force_flush().unwrap();
+            let exported = exporter.get_finished_metrics().unwrap();
+            let all = exported.iter().flat_map(|r| r.scope_metrics());
+            let mut seen = 0;
+            for metric in all.flat_map(|s| s.metrics()) {
+                let labels: Vec<KeyValue> = match metric.data() {
+                    AggregatedMetrics::U64(MetricData::Sum(d)) => d
+                        .data_points()
+                        .flat_map(|p| p.attributes())
+                        .cloned()
+                        .collect(),
+                    AggregatedMetrics::U64(MetricData::Histogram(d)) => d
+                        .data_points()
+                        .flat_map(|p| p.attributes())
+                        .cloned()
+                        .collect(),
+                    AggregatedMetrics::F64(MetricData::Histogram(d)) => d
+                        .data_points()
+                        .flat_map(|p| p.attributes())
+                        .cloned()
+                        .collect(),
+                    _ => panic!("{}: another kind of metric", metric.name()),
+                };
+                let value = |key: &str| {
+                    let found = labels.iter().find(|l| l.key.as_str() == key);
+                    found.map(|l| l.value.to_string())
+                };
+                assert_eq!(value("agent").as_deref(), Some("bot"), "{}", metric.name());
+                assert_eq!(value("revision").as_deref(), want, "{}", metric.name());
+                seen += 1;
+            }
+            assert_eq!(seen, 5);
+        }
+    }
 }
```

The caller in a test passes no revision.

Change `crates/runtime/src/run.rs`:

```diff
@@ -386,7 +386,7 @@ mod tests {
         let provider = SdkMeterProvider::builder()
             .with_periodic_exporter(exporter.clone())
             .build();
-        let metrics = Metrics::on(&provider.meter("test"), "bot");
+        let metrics = Metrics::on(&provider.meter("test"), "bot", None);
         let slots = Arc::new(Semaphore::new(1));
         let drive_all = {
             let slots = slots.clone();
```

- [ ] **Step 2: See the test fail without the change**

With only the test applied, the crate does not compile, because `Metrics::on` takes two arguments.

Run: `cargo test --package runtime --lib metrics`

Expected: an error that names `on`; after the whole change, every test passes.

- [ ] **Step 3: Run all tests of the crate**

Run: `cargo test --package runtime`

Expected: PASS.

- [ ] **Step 4: Commit**

```bash
cargo fmt --all
git add crates/runtime
git commit -m "feat(runtime): metrics name the revision"
```

---

### Task 2: `environment.yaml`

**Implements:** R2

**Files:**
- Modify: `crates/runtime/src/config.rs`
- Test: `crates/runtime/testdata/fuzz/environment/bad-scp-address.yaml`
- Test: `crates/runtime/testdata/fuzz/environment/bad-unknown-key.yaml`
- Test: `crates/runtime/testdata/fuzz/environment/ok-canary.yaml`
- Test: `crates/runtime/testdata/fuzz/environment/ok-short.yaml`
- Test: `crates/runtime/tests/seeds.rs`

**Interfaces:**
- Consumes: `parse_yaml`, `check_names` and the deserializers in `crates/runtime/src/config.rs`; `seeds.rs`'s function that replays a folder of seeds.
- Produces: `pub struct EnvironmentFile { gitops: GitopsTool, repository: String, branch: String, path: String, repository_secret: Option<String>, namespace: String, image: String, canary: bool, prometheus: Option<String>, env: BTreeMap<String, String> }` with `load(path: &Path) -> Result<Self, Problem>` and `parse(text: &str) -> Result<Self, String>`; `pub enum GitopsTool { ArgoCd, Flux }`. `path` comes without `./` at the start and `/` at the end, and is `.` for the root.

- [ ] **Step 1: Write the seeds and their test**

Create `crates/runtime/testdata/fuzz/environment/bad-scp-address.yaml`:

```yaml
gitops: flux
repository: git@git.example:team.git
namespace: a
image: r@sha256:0000000000000000000000000000000000000000000000000000000000000000
canary: false
```

Create `crates/runtime/testdata/fuzz/environment/bad-unknown-key.yaml`:

```yaml
gitops: flux
repository: https://git.example/team
namespace: a
image: r@sha256:0000000000000000000000000000000000000000000000000000000000000000
canary: false
replicas: 3
```

Create `crates/runtime/testdata/fuzz/environment/ok-canary.yaml`:

```yaml
gitops: flux
repository: ssh://git@git.example/team.git
branch: main
path: ./agents/
repository_secret: team-git
namespace: agents-production
image: registry.example/runner@sha256:0000000000000000000000000000000000000000000000000000000000000000
canary: true
prometheus: http://prometheus.monitoring:9090
env:
  GOOGLE_CLOUD_PROJECT: my-project
  OTEL_EXPORTER_OTLP_ENDPOINT: http://collector.monitoring:4318
```

Create `crates/runtime/testdata/fuzz/environment/ok-short.yaml`:

```yaml
{gitops: argo-cd, repository: "https://git.example/team", namespace: a, image: "r@sha256:0000000000000000000000000000000000000000000000000000000000000000", canary: false}
```

Change `crates/runtime/tests/seeds.rs`:

```diff
@@ -5,8 +5,8 @@
 use std::path::Path;
 
 use runtime::config::{
-    ClusterFile, DeployFile, ExperimentFile, ModelsFile, PlatformFile, PromptDoc, ToolsFile,
-    parse_yaml,
+    ClusterFile, DeployFile, EnvironmentFile, ExperimentFile, ModelsFile, PlatformFile, PromptDoc,
+    ToolsFile, parse_yaml,
 };
 use serde::de::DeserializeOwned;
 
@@ -68,3 +68,8 @@ fn prompt() {
 fn cluster() {
     replay::<ClusterFile>("cluster");
 }
+
+#[test]
+fn environment() {
+    replay::<EnvironmentFile>("environment");
+}
```

- [ ] **Step 2: See it fail**

Run: `cargo test --package runtime --test seeds`

Expected: FAIL: `EnvironmentFile` does not exist.

- [ ] **Step 3: Write the type and its unit test**

Change `crates/runtime/src/config.rs`:

```diff
@@ -632,6 +632,156 @@ fn cluster_env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Strin
     })
 }
 
+/// `deploy/<env>/environment.yaml`: where an environment's agents run, and which tool brings them
+/// there. Read it with [`EnvironmentFile::load`].
+#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
+#[serde(deny_unknown_fields)]
+pub struct EnvironmentFile {
+    pub gitops: GitopsTool,
+    /// The URL that the tool reads.
+    #[serde(deserialize_with = "repository")]
+    pub repository: String,
+    #[serde(default = "default_branch", deserialize_with = "branch")]
+    pub branch: String,
+    /// The team folder in the repository, without `./` at the start and `/` at the end.
+    #[serde(default = "default_path", deserialize_with = "team_path")]
+    pub path: String,
+    /// Flux only: the Secret with the credentials for the repository.
+    #[serde(default, deserialize_with = "repository_secret")]
+    pub repository_secret: Option<String>,
+    #[serde(deserialize_with = "namespace")]
+    pub namespace: String,
+    /// `<name>@sha256:<digest>`.
+    #[serde(deserialize_with = "image")]
+    pub image: String,
+    pub canary: bool,
+    /// The URL that Argo Rollouts asks.
+    #[serde(default, deserialize_with = "prometheus")]
+    pub prometheus: Option<String>,
+    /// Plain settings; keys belong in the Secret.
+    #[serde(default, deserialize_with = "environment_env")]
+    pub env: BTreeMap<String, String>,
+}
+
+#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
+#[serde(rename_all = "kebab-case")]
+pub enum GitopsTool {
+    ArgoCd,
+    Flux,
+}
+
+/// The settings `env` may have in an environment.
+const ENVIRONMENT_ENV: [&str; 3] = [
+    "GOOGLE_CLOUD_PROJECT",
+    OTLP_ENDPOINT,
+    "OTEL_EXPORTER_OTLP_PROTOCOL",
+];
+const OTLP_ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
+
+impl EnvironmentFile {
+    /// Reads and checks the file.
+    pub fn load(path: &Path) -> Result<Self, Problem> {
+        let text = std::fs::read_to_string(path).map_err(|e| Problem::new(path, e))?;
+        Self::parse(&text).map_err(|e| Problem::new(path, e))
+    }
+
+    /// Like [`load`](Self::load), for the text of a file.
+    pub fn parse(text: &str) -> Result<Self, String> {
+        let file: Self = parse_yaml(text)?;
+        if file.repository_secret.is_some() && file.gitops == GitopsTool::ArgoCd {
+            let why = "is only for Flux; Argo CD keeps the credentials for repositories itself";
+            return Err(format!("repository_secret: {why}"));
+        }
+        if file.canary && file.prometheus.is_none() {
+            return Err("prometheus: is required with a canary, which asks it".to_owned());
+        }
+        if file.canary && !file.env.contains_key(OTLP_ENDPOINT) {
+            let why = "is required with a canary, which compares the agents' metrics";
+            return Err(format!("env.{OTLP_ENDPOINT}: {why}"));
+        }
+        Ok(file)
+    }
+}
+
+fn default_branch() -> String {
+    "main".to_owned()
+}
+
+fn default_path() -> String {
+    ".".to_owned()
+}
+
+/// Whether a template or a pattern of the GitOps tool takes every character of `s` as it is.
+fn is_plain(s: &str, more: &[u8]) -> bool {
+    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b) || more.contains(&b);
+    !s.is_empty() && s.bytes().all(plain)
+}
+
+fn repository<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
+    let expected = "`repository` to be a URL with https://, ssh:// or http://, without a password";
+    checked(d, expected, |s: &String| {
+        // The parser alone would read `https:///x` as the host `x`.
+        let has_host = s
+            .split_once("://")
+            .is_some_and(|(_, r)| !r.starts_with('/'));
+        has_host
+            && is_plain(s, b"/:@%~+")
+            && url::Url::parse(s).is_ok_and(|u| {
+                ["https", "ssh", "http"].contains(&u.scheme())
+                    && u.host_str().is_some_and(|h| !h.is_empty())
+                    && u.password().is_none()
+                    && (u.scheme() == "ssh" || u.username().is_empty())
+            })
+    })
+}
+
+fn branch<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
+    let expected = "`branch` to be a branch of letters, digits, '-', '_', '.' and '/'";
+    checked(d, expected, |s: &String| {
+        is_plain(s, b"/") && !s.starts_with('-')
+    })
+}
+
+fn team_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
+    let expected = "`path` to be a folder in the repository: relative, without '..', and of \
+                    letters, digits, '-', '_', '.' and '/'";
+    let mut path = checked(d, expected, |s: &String| {
+        is_plain(s, b"/") && !s.starts_with('/') && !s.split('/').any(|part| part == "..")
+    })?;
+    path = path
+        .split('/')
+        .filter(|part| !matches!(*part, "" | "."))
+        .collect::<Vec<_>>()
+        .join("/");
+    Ok(if path.is_empty() {
+        default_path()
+    } else {
+        path
+    })
+}
+
+fn repository_secret<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
+    let expected = "`repository_secret` to be a Kubernetes name";
+    checked(d, expected, |s: &Option<String>| {
+        s.as_deref().is_none_or(is_resource_name)
+    })
+}
+
+fn prometheus<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
+    let expected = "`prometheus` to be an http or https URL with a host";
+    checked(d, expected, |s: &Option<String>| {
+        s.as_deref()
+            .is_none_or(|u| is_http_url(u) && is_plain(u, b"/:%~+"))
+    })
+}
+
+fn environment_env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
+    let expected = format!("`env` to have only {}", ENVIRONMENT_ENV.join(", "));
+    checked(d, &expected, |env: &BTreeMap<String, String>| {
+        env.keys().all(|k| ENVIRONMENT_ENV.contains(&k.as_str()))
+    })
+}
+
 /// An agent's `deploy.yaml`.
 #[derive(Debug, Clone, Default, Deserialize)]
 #[serde(default, deny_unknown_fields)]
@@ -1144,4 +1294,64 @@ mod tests {
             assert!(parse_yaml::<ClusterFile>(&text).is_err(), "{text}");
         }
     }
+
+    #[test]
+    fn an_environment_file_is_read_strictly() {
+        let image = format!("r.example/runner@sha256:{}", "0a".repeat(32));
+        let base = format!(
+            "gitops: flux\nrepository: https://git.example/team.git\nnamespace: agents-staging\nimage: '{image}'\n"
+        );
+        let read = |more: &str| EnvironmentFile::parse(&format!("{base}{more}\n"));
+        let f = read("canary: false").unwrap();
+        assert_eq!((f.branch.as_str(), f.path.as_str()), ("main", "."));
+        assert!(f.env.is_empty() && f.prometheus.is_none());
+        let canary = "canary: true\nprometheus: http://p.monitoring:9090\n";
+        let endpoint = "env: {OTEL_EXPORTER_OTLP_ENDPOINT: 'http://c:4318'}";
+        read(&format!("{canary}{endpoint}")).unwrap();
+        for (path, want) in [
+            (".", "."),
+            ("./", "."),
+            ("./examples/team/", "examples/team"),
+            ("a//b", "a/b"),
+        ] {
+            let f = read(&format!("canary: false\npath: {path}")).unwrap();
+            assert_eq!(f.path, want, "{path}");
+        }
+        for (bad, want) in [
+            ("canary: true", "prometheus: is required"),
+            (canary, "env.OTEL_EXPORTER_OTLP_ENDPOINT: is required"),
+            ("canary: false\nqueue: fast", "queue"),
+            ("canary: false\npath: /a", "`path`"),
+            ("canary: false\npath: a/../b", "`path`"),
+            ("canary: false\npath: 'a*'", "`path`"),
+            ("canary: false\nbranch: '{{ x }}'", "`branch`"),
+            ("canary: false\nprometheus: p:9090", "`prometheus`"),
+            (
+                "canary: false\nrepository_secret: a/b",
+                "`repository_secret`",
+            ),
+            ("canary: false\nenv: {OPENAI_API_KEY: k}", "`env`"),
+            ("canary: false\nenv: {STORAGE_EMULATOR_HOST: k}", "`env`"),
+        ] {
+            let e = read(bad).unwrap_err();
+            assert!(e.contains(want), "{bad}: {e}");
+        }
+        for url in [
+            "git@github.com:a/b.git",
+            "file:///a",
+            "https:///a",
+            "https://user:pass@git.example/a",
+            "https://token@git.example/a",
+            "https://git.example/{{a}}",
+        ] {
+            let text = base.replace("https://git.example/team.git", &format!("'{url}'"));
+            let e = EnvironmentFile::parse(&format!("{text}canary: false\n")).unwrap_err();
+            assert!(e.contains("`repository`"), "{url}: {e}");
+        }
+        let ssh = base.replace("https://", "ssh://git@");
+        EnvironmentFile::parse(&format!("{ssh}canary: false\n")).unwrap();
+        let argo = base.replace("flux", "argo-cd");
+        let e = EnvironmentFile::parse(&format!("{argo}canary: false\nrepository_secret: s\n"));
+        assert!(e.unwrap_err().contains("only for Flux"));
+    }
 }
```

- [ ] **Step 4: See it pass**

Run: `cargo test --package runtime --lib config && cargo test --package runtime --test seeds`

Expected: PASS, `an_environment_file_is_read_strictly` among them.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all
git add crates/runtime
git commit -m "feat(runtime): read environment.yaml"
```

---

### Task 3: What a deploy and the delivery test need

**Implements:** R10, R16, R23

**Files:**
- Modify: `Cargo.lock`
- Modify: `crates/runtime/Cargo.toml`
- Create: `crates/runtime/examples/test_server.rs`
- Modify: `crates/runtime/src/agent.rs`
- Modify: `crates/runtime/src/commands.rs`
- Modify: `crates/runtime/src/experiment.rs`
- Modify: `crates/runtime/src/inputs.rs`

**Interfaces:**
- Consumes: `ExperimentPlan::env_names`, `ExperimentPlan::moved_agent_files`, `serve_platform` and `refuse_fake_models` as they are; `Models::with_fallback`, `Models::entry`, `Tools::bearer_env`; `gadk_server::authn::{Authenticator, custom, Caller, AuthnError}`.
- Produces: `Team::env_names(&self, models, tools) -> BTreeSet<String>`; `experiment::moved_agent_files(agent_dir: &Path, files: impl IntoIterator<Item = &PathBuf>) -> Result<BTreeMap<PathBuf, PathBuf>, Error>`; `commands::required(platform: &Path, file: &PlatformFile) -> Result<(&AuthEntry, &SessionsEntry), Error>`; `commands::serve_authenticated(team, agent_dir, endpoints, platform: &Path, authenticator: Arc<dyn Authenticator>)`; `commands::refuse_fake_models` and `inputs::folder_files` are `pub`; the example `test_server`, which takes the arguments of `runner serve` and the header `Authorization: Bearer test-only`

- [ ] **Step 1: Run the tests that hold the behavior**

Run: `cargo test --package runtime && cargo test --package runner`

Expected: PASS. This task moves code: the same tests must pass after it.

- [ ] **Step 2: Move the functions**

A missing `auth` or `sessions` becomes a problem with a file (`Error::Invalid`) instead of `Error::Setup`, so that `lab validate` can report it beside others. The message and the exit code stay.

Change `crates/runtime/src/agent.rs`:

```diff
@@ -60,6 +60,23 @@ impl Team {
     }
 }
 
+impl Team {
+    /// The environment variables with the keys that these models, their fallbacks and these tools
+    /// need.
+    pub fn env_names<'a>(
+        &'a self,
+        models: impl IntoIterator<Item = &'a String>,
+        tools: impl IntoIterator<Item = &'a String>,
+    ) -> BTreeSet<String> {
+        let models = models
+            .into_iter()
+            .flat_map(|m| self.models.with_fallback(m))
+            .filter_map(|m| self.models.entry(m)?.key_env());
+        let tools = tools.into_iter().filter_map(|t| self.tools.bearer_env(t));
+        models.chain(tools).map(str::to_owned).collect()
+    }
+}
+
 /// How to build an agent.
 #[derive(Clone)]
 pub struct LoadOptions {
```

Change `crates/runtime/src/experiment.rs`:

```diff
@@ -242,12 +242,7 @@ impl ExperimentPlan {
 
     /// The environment variables with the keys that the experiment's models and tools need.
     pub fn env_names(&self, team: &Team) -> BTreeSet<String> {
-        let models = self
-            .prices
-            .keys()
-            .filter_map(|m| team.models.entry(m)?.key_env());
-        let tools = self.tools.iter().filter_map(|t| team.tools.bearer_env(t));
-        models.chain(tools).map(str::to_owned).collect()
+        team.env_names(self.prices.keys(), &self.tools)
     }
 
     /// Runs every variant and stores the report and its run record in the folder or bucket `out`.
@@ -419,24 +414,33 @@ impl ExperimentPlan {
         Ok(inputs)
     }
 
-    /// The agent files of the variants that are not where their name says, by that place, with where
-    /// they really are: a link leads there, or the disk ignores case. In a copy without links, such a
-    /// name, or what the file refers to, can be another file.
+    /// [`moved_agent_files`] of every variant.
     pub fn moved_agent_files(&self) -> Result<BTreeMap<PathBuf, PathBuf>, Error> {
-        // The agent folder itself may be a link.
-        let dir = self.agent_dir.canonicalize();
-        let dir = dir.map_err(|e| Problem::new(&self.agent_dir, e))?;
-        let mut moved = BTreeMap::new();
-        for variant in &self.variants {
-            for file in agent_files(&dir, &variant.file)? {
-                if file.place != file.real {
-                    let place = file.place.strip_prefix(&dir).unwrap_or(&file.place);
-                    moved.insert(self.agent_dir.join(place), file.real);
-                }
+        moved_agent_files(&self.agent_dir, self.variants.iter().map(|v| &v.file))
+    }
+}
+
+/// Those of the agent files `files`, and of the files they refer to, that are not where their name
+/// says, by that place, with where they really are: a link leads there, or the disk ignores case. In
+/// a copy without links, such a name, or what the file refers to, can be another file. The files must
+/// have been loaded once.
+pub fn moved_agent_files<'a>(
+    agent_dir: &Path,
+    files: impl IntoIterator<Item = &'a PathBuf>,
+) -> Result<BTreeMap<PathBuf, PathBuf>, Error> {
+    // The agent folder itself may be a link.
+    let dir = agent_dir.canonicalize();
+    let dir = dir.map_err(|e| Problem::new(agent_dir, e))?;
+    let mut moved = BTreeMap::new();
+    for file in files {
+        for file in agent_files(&dir, file)? {
+            if file.place != file.real {
+                let place = file.place.strip_prefix(&dir).unwrap_or(&file.place);
+                moved.insert(agent_dir.join(place), file.real);
             }
         }
-        Ok(moved)
     }
+    Ok(moved)
 }
 
 /// The conversations of an experiment. gadk's evaluator runs each one by itself, so that the
```

Change `crates/runtime/src/inputs.rs`:

```diff
@@ -81,7 +81,7 @@ impl Inputs {
 /// `.`: hidden files, and the copies `..data` and `..<timestamp>` in a Kubernetes ConfigMap volume,
 /// whose names change with every update. Links to folders are followed; one that leads back to a
 /// folder it is in is an error.
-pub(crate) fn folder_files(
+pub fn folder_files(
     name: &str,
     dir: &Path,
     skip: &[PathBuf],
```

Change `crates/runtime/src/commands.rs`:

```diff
@@ -11,15 +11,15 @@ use gadk_eval::{Outcome as ScoreOutcome, ScoreResult};
 use gadk_eval_monitor::ExperimentReport;
 use gadk_platform::env::{EnvProvider, ProcessEnv};
 use gadk_prompts::DEFAULT_REFRESH_INTERVAL;
-use gadk_server::authn::{GoogleOidcConfig, google_oidc};
+use gadk_server::authn::{Authenticator, GoogleOidcConfig, google_oidc};
 pub use gadk_server::lifecycle::shutdown_signal;
 use tokio::net::TcpListener;
 use tokio_util::sync::CancellationToken;
 
 use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team};
-use crate::config::{AuthType, PlatformFile, Provider, read_yaml};
+use crate::config::{AuthEntry, AuthType, PlatformFile, Provider, SessionsEntry, read_yaml};
 use crate::cost::{COST_CAP_REACHED, INTERRUPTED};
-use crate::error::Error;
+use crate::error::{Error, Problem};
 use crate::experiment::{ExperimentPlan, GitState, Outcome, RunOptions};
 use crate::output::Output;
 use crate::serve::{ServeConfig, serve};
@@ -90,26 +90,39 @@ pub async fn serve_platform(
     platform: &Path,
 ) -> Result<(), Error> {
     let file: PlatformFile = read_yaml(platform)?;
-    let missing = |what: &str| Error::Setup(format!("{}: {what}", platform.display()));
-    let auth = file
-        .auth
-        .ok_or_else(|| missing("auth: is required outside local mode"))?;
-    let url_env = file
-        .sessions
-        .ok_or_else(|| missing("sessions: is required outside local mode"))?
-        .url_env;
-    let url = ProcessEnv
-        .var(&url_env)
-        .filter(|v| !v.is_empty())
-        .ok_or_else(|| missing(&format!("environment variable {url_env} is not set")))?;
-    refuse_fake_models(team, agent_dir, endpoints).await?;
+    let (auth, _) = required(platform, &file)?;
     let authenticator = match auth.kind {
         AuthType::GoogleOidc => google_oidc(GoogleOidcConfig {
-            audience: auth.audience,
-            allowed_service_accounts: auth.allowed_service_accounts,
+            audience: auth.audience.clone(),
+            allowed_service_accounts: auth.allowed_service_accounts.clone(),
         })
-        .map_err(|e| missing(&format!("auth: {e}")))?,
+        .map_err(|e| missing(platform, &format!("auth: {e}")))?,
     };
+    serve_authenticated(team, agent_dir, endpoints, platform, authenticator).await
+}
+
+/// Like [`serve_platform`], with another sign-in than the one that `platform.yaml` names. For the
+/// delivery test, whose cluster has no Google accounts.
+pub async fn serve_authenticated(
+    team: &Team,
+    agent_dir: &Path,
+    endpoints: EndpointKind,
+    platform: &Path,
+    authenticator: Arc<dyn Authenticator>,
+) -> Result<(), Error> {
+    let file: PlatformFile = read_yaml(platform)?;
+    let (auth, sessions) = required(platform, &file)?;
+    let url_env = &sessions.url_env;
+    let url = ProcessEnv
+        .var(url_env)
+        .filter(|v| !v.is_empty())
+        .ok_or_else(|| {
+            missing(
+                platform,
+                &format!("environment variable {url_env} is not set"),
+            )
+        })?;
+    refuse_fake_models(team, agent_dir, endpoints).await?;
     let cfg = async {
         Ok(ServeConfig {
             sessions: sessions::postgres(&url).await?,
@@ -122,7 +135,25 @@ pub async fn serve_platform(
     start(team, agent_dir, endpoints, file.listen, cfg).await
 }
 
-async fn refuse_fake_models(
+fn missing(platform: &Path, what: &str) -> Error {
+    Problem::new(platform, what).into()
+}
+
+/// What `platform.yaml` must have outside local mode.
+pub fn required<'a>(
+    platform: &Path,
+    file: &'a PlatformFile,
+) -> Result<(&'a AuthEntry, &'a SessionsEntry), Error> {
+    let auth = file.auth.as_ref();
+    let auth = auth.ok_or_else(|| missing(platform, "auth: is required outside local mode"))?;
+    let sessions = file.sessions.as_ref();
+    let sessions =
+        sessions.ok_or_else(|| missing(platform, "sessions: is required outside local mode"))?;
+    Ok((auth, sessions))
+}
+
+/// Refuses an agent that uses a `fake` model, also as a fallback. It contacts nothing.
+pub async fn refuse_fake_models(
     team: &Team,
     agent_dir: &Path,
     endpoints: EndpointKind,
```

- [ ] **Step 3: Write the test server**

It is an example, so no release and no `--workspace` build of binaries contains it.

Change `crates/runtime/Cargo.toml`:

```diff
@@ -54,6 +54,7 @@ tracing-subscriber.workspace = true
 url.workspace = true
 
 [dev-dependencies]
+clap.workspace = true
 opentelemetry_sdk = { workspace = true, features = ["testing"] }
 reqwest = { workspace = true, features = ["json", "stream"] }
 sqlx.workspace = true
```

Create `crates/runtime/examples/test_server.rs`:

```rust
//! `runner serve` with one fixed token instead of Google's sign-in, for `scripts/delivery-test.sh`.
//! It is never released: the image is built from the package `runner` alone.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use gadk_server::authn::{AuthnError, Caller, custom};
use runtime::Error;
use runtime::commands::{load_team, print_note, serve_authenticated};
use runtime::tools::EndpointKind;

/// The arguments that the pods give to `runner`.
#[derive(Parser)]
enum Command {
    Serve {
        #[arg(long)]
        agent: PathBuf,
        #[arg(long)]
        models: PathBuf,
        #[arg(long)]
        tools: PathBuf,
        #[arg(long)]
        platform: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match serve(Command::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            print_note(&e);
            ExitCode::from(e.exit_code())
        }
    }
}

async fn serve(command: Command) -> Result<(), Error> {
    let Command::Serve {
        agent,
        models,
        tools,
        platform,
    } = command;
    let team = load_team(&models, &tools)?;
    let authenticator = custom(|request| {
        let token = request.headers.get("authorization");
        let is_known = token.is_some_and(|t| t.as_bytes() == b"Bearer test-only");
        async move {
            if !is_known {
                return Err(AuthnError::Unauthenticated(None));
            }
            Ok(Some(Caller {
                user_id: "test".to_owned(),
                claims: None,
            }))
        }
    });
    serve_authenticated(&team, &agent, EndpointKind::Live, &platform, authenticator).await
}
```

`Cargo.lock` changes by itself: `clap` is now a dependency of `runtime`, for its examples only.

- [ ] **Step 4: Run the tests again**

Run: `cargo test --package runtime && cargo test --package runner && cargo clippy --workspace --all-targets -- -D warnings`

Expected: PASS, without warnings.

- [ ] **Step 5: Commit**

```bash
cargo fmt --all
git add crates/runtime Cargo.lock
git commit -m "refactor(runtime): share what a deploy needs"
```
