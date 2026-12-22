# Agent Runtime, Phase 3: Runtime, Runner and Lab Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A researcher creates, tries, compares and serves an agent without writing Rust, and the same runner works from a container.

**Architecture:** `crates/runtime` holds all behavior. `runner` and `lab` only parse arguments and call it. gadk does the agent work; the runtime adds strict files, named models and tools, limits, authentication order, draining, and experiment records.

**Tech Stack:** Rust 2024, gadk 0.6.1, axum, tokio, clap, OpenTelemetry, Postgres, Docker.

**Status:** carried out on 2026-12-21 and 22. Reviews changed much of the code shown here, so read the
spec, `docs/DATA_CONTRACTS.md` and the code for what holds now.

**Phases:** this is phase 3 of 3 for `docs/orchestration/specs/2026-12-21-agent-runtime-design.md`. It needs phase 2 on this branch, and phase 1 pushed to GitHub by the owner of gadk (Task 1, Step 1 checks).

## Global Constraints

- Rust edition 2024; `rust-version = "1.95"`; toolchain pinned to 1.99.1 in `mise.toml` and CI.
- gadk crates from crates.io at `0.6.1` or later within `0.6`. Until 0.6.1 is published, a git
  dependency pinned to a full commit SHA is allowed on the feature branch, never on `main`.
- gadk changes for 0.6.1 are additive: no public item removed, renamed or changed in signature,
  and no public field added to a struct that callers can build with a literal. `gadk-configurable`
  and `gadk-goyaml` are exempt, because they have never been published.
- Only the owner publishes gadk, pushes to its remote or merges to its `main`.
- This repository stays MIT licensed. gadk is Apache-2.0.
- `unsafe_code = "forbid"` in every crate here; `cargo clippy -- -D warnings` passes.
- GitHub Actions is the only CI system.
- Tests and CI need no cloud credentials and make no model calls.
- Docs describe gadk as a community Rust ADK, never as a Google product.
- `lab` is the CLI name; the image and binary are named `runner`.
- No secret values in any config file; files name environment variables instead.

`mise.toml` pins the tools. In every new shell, run `eval "$(mise env -s bash)"` from the repository root before any other command, so that `cargo`, `task`, `shellcheck` and `gitleaks` are the pinned ones. Work on branch `feat/agent-platform`. The code in this plan was compiled and tested commit by commit, so if a step fails, first check that the text was copied exactly. Run `mise trust && mise install` once before Task 1. Several tests use `fake` models, whose replies `models.yaml` scripts.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R10: `validate` names every bad file, contacts nothing | Task 5, Task 6 |
| R11: unknown model or tool names fail | Task 2, Task 6 |
| R12: providers | Task 1 |
| R13: no `fake` model outside local mode | Task 5 |
| R14: routes and health checks | Task 3 |
| R15: local mode and required platform settings | Task 5 |
| R16: 401 before the body and the slot | Task 3 |
| R17: run slots | Task 3 |
| R18: run limits | Task 3 (served), Task 4 (experiments) |
| R19: fallback | Task 1, Task 3 |
| R20: drain on SIGTERM | Task 3, Task 5 |
| R21: prompt reload | Task 2, Task 3 |
| R22: logs, traces and metrics | Task 3, Task 5 |
| R23: live sessions off by default | Task 3 |
| R24: variants and stored report | Task 4 |
| R25: run count and prices | Task 4, Task 5, Task 6 |
| R26: cost cap | Task 1, Task 4, Task 6 |
| R27: run record | Task 4 |
| R28: test endpoints only | Task 2, Task 4 |
| R29: `lab new` | Task 6 |
| R30: `lab run` | Task 5, Task 6 |
| R31: `lab prompt save` | Task 6 |
| R32: image | Task 7 |
| R34: output cap | Task 1, Task 3 |

Phase 1 covers R1 to R7 and R33; phase 2 covers R8 and R9.

---
### Task 1: Models by name, with fallback, output cap and cost

**Implements:** R12, R19, R26, R34

**Files:**
- Modify: `Cargo.toml`
- Modify: `crates/runtime/Cargo.toml`
- Create: `crates/runtime/src/cost.rs`
- Modify: `crates/runtime/src/lib.rs`
- Create: `crates/runtime/src/models.rs`

**Interfaces:**
- Consumes: `runtime::config::{ModelsFile, ModelEntry, Provider, FakeReply}` (phase 2). From gadk: `ModelResolver`, `FallbackLlm::{new, with_fallback, with_labels}`, `MODEL_LABEL_KEY`, `ModelPrice::new`, `TokenUsage::{new, cost}`.
- Produces: `CostMeter::{new(max_usd, prices), record(model, usage), total_usd(), reached()}`; `ModelOptions { max_output_tokens, meter, stand_ins }`; `ModelCatalog::{new(file, env), entry(name), fake(name), with_fallback(name), build(name, &options)}`; `CatalogResolver { catalog, options, root_model, used }`; `FakeModel::{calls(), max_output_tokens()}`.

- [ ] **Step 1: Check that the gadk commit is on GitHub**

```bash
GADK_SHA=$(git -C ../adk-rust rev-parse feat/agent-platform-support)
git ls-remote https://github.com/sirhco/gadk-rust | grep "$GADK_SHA"
```

Expected: one line with that commit. If there is none, stop and ask the owner to push `feat/agent-platform-support`; do not push it yourself. Cargo, CI and the image build all fetch it from there.

- [ ] **Step 2: Declare the dependencies**

Replace `Cargo.toml` with:

````toml
[workspace]
resolver = "3"
members = ["crates/runtime"]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.95"
license = "MIT"
publish = false

[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.lints.clippy]
unwrap_used = "deny"
expect_used = "deny"
panic = "deny"

[workspace.dependencies]
gadk-agent = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-anthropic = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-auth = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-configurable = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-engine = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-gemini = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-eval = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-eval-monitor = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-server = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-session = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-telemetry = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-session-database = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA", default-features = false, features = ["postgres"] }
gadk-genai = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-guard = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-mcp = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-model = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-openai = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-openapi = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-platform = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
gadk-prompts = { git = "https://github.com/sirhco/gadk-rust", rev = "GADK_SHA" }
axum = { version = "0.8.9", default-features = false, features = ["http1", "json", "tokio"] }
async-trait = "0.1.92"
clap = { version = "4.6.7", features = ["derive"] }
futures = "0.3.34"
jiff = "1.1.1"
opentelemetry = { version = "0.33.1", default-features = false, features = ["metrics", "trace"] }
opentelemetry_sdk = { version = "0.33.1", default-features = false, features = ["metrics", "trace"] }
percent-encoding = "2.3.2"
parking_lot = "0.13.0"
reqwest = { version = "0.13.5", default-features = false, features = ["rustls"] }
serde = { version = "1.0.230", features = ["derive"] }
serde_json = "1.0.157"
serde-saphyr = { version = "2.1.1", default-features = false, features = ["deserialize"] }
sha2 = "0.11.1"
tempfile = "3.27.0"
thiserror = "2.0.21"
tokio = { version = "1.54.1", features = ["rt-multi-thread", "macros", "sync", "time", "net", "signal", "io-util", "io-std"] }
tracing = "0.1.44"
tracing-subscriber = { version = "0.3.23", default-features = false, features = ["registry", "std"] }

[profile.release]
strip = true
````

Replace `crates/runtime/Cargo.toml` with:

````toml
[package]
name = "runtime"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
gadk-anthropic.workspace = true
gadk-configurable.workspace = true
gadk-gemini.workspace = true
gadk-genai.workspace = true
gadk-guard.workspace = true
gadk-model.workspace = true
gadk-openai.workspace = true
gadk-platform.workspace = true
futures.workspace = true
parking_lot.workspace = true
serde.workspace = true
serde-saphyr.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio.workspace = true

[dev-dependencies]
tempfile.workspace = true
````

Replace `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod config;
pub mod cost;
pub mod error;
pub mod models;
mod yaml_error;

pub use error::{Error, Problem, Problems};
````

Then put the commit in place:

```bash
GADK_SHA=$(git -C ../adk-rust rev-parse feat/agent-platform-support)
sed -i.bak "s/GADK_SHA/$GADK_SHA/" Cargo.toml && rm Cargo.toml.bak
```

- [ ] **Step 3: Write the cost meter and its test**

Create `crates/runtime/src/cost.rs` with:

````rust
//! What an experiment has spent, shared by all its models.

use std::collections::BTreeMap;

use gadk_genai::GenerateContentResponseUsageMetadata;
use gadk_guard::{ModelPrice, TokenUsage};
use parking_lot::Mutex;

/// Adds up the cost of model calls and says when the cap is reached.
pub struct CostMeter {
    max_usd: f64,
    prices: BTreeMap<String, ModelPrice>,
    spent: Mutex<f64>,
}

impl CostMeter {
    /// `prices` by `models.yaml` name.
    pub fn new(max_usd: f64, prices: BTreeMap<String, ModelPrice>) -> Self {
        Self {
            max_usd,
            prices,
            spent: Mutex::new(0.0),
        }
    }

    pub fn total_usd(&self) -> f64 {
        *self.spent.lock()
    }

    pub fn reached(&self) -> bool {
        self.total_usd() >= self.max_usd
    }

    /// Records one reply of `model`. Fails when the model has no price.
    pub fn record(
        &self,
        model: &str,
        usage: &GenerateContentResponseUsageMetadata,
    ) -> Result<(), String> {
        let price = self
            .prices
            .get(model)
            .ok_or_else(|| format!("model {model:?} has no price"))?;
        *self.spent.lock() += token_usage(usage).cost(price);
        Ok(())
    }
}

fn token_usage(u: &GenerateContentResponseUsageMetadata) -> TokenUsage {
    let n = |v: i32| u64::try_from(v).unwrap_or(0);
    TokenUsage::new(
        n(u.prompt_token_count) + n(u.tool_use_prompt_token_count),
        n(u.cached_content_token_count),
        n(u.candidates_token_count),
        n(u.thoughts_token_count),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn cost_adds_up_to_the_cap() {
        let prices = BTreeMap::from([("m".to_owned(), ModelPrice::new(1.0, 2.0))]);
        let meter = CostMeter::new(0.000_04, prices);
        let usage = GenerateContentResponseUsageMetadata {
            prompt_token_count: 10,
            candidates_token_count: 5,
            ..Default::default()
        };
        meter.record("m", &usage).unwrap();
        assert!((meter.total_usd() - 0.000_02).abs() < 1e-12);
        assert!(!meter.reached());
        meter.record("m", &usage).unwrap();
        assert!(meter.reached());
        assert!(meter.record("other", &usage).is_err());
    }
}
````

Run: `cargo test -p runtime cost`
Expected: FAIL to compile: `file not found for module `models``.

- [ ] **Step 4: Write the model catalog and its tests**

Create `crates/runtime/src/models.rs` with:

````rust
//! `ModelCatalog`: the models of `models.yaml`, by name.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::StreamExt as _;
use futures::future::BoxFuture;
use futures::stream::{self, BoxStream};
use gadk_configurable::{ConfigError, ModelResolver};
use gadk_genai::{
    Content, GenerateContentResponseUsageMetadata, LiveConnectConfig, Part, ROLE_MODEL,
};
use gadk_model::{
    Backend, FallbackLlm, LiveConnection, Llm, LlmRequest, LlmResponse, MODEL_LABEL_KEY, ModelError,
};
use gadk_platform::env::EnvProvider;
use parking_lot::Mutex;

use crate::config::{FakeReply, ModelEntry, ModelsFile, Provider};
use crate::cost::CostMeter;

/// Builds models by their `models.yaml` name.
pub struct ModelCatalog {
    entries: BTreeMap<String, ModelEntry>,
    env: Arc<dyn EnvProvider>,
    fakes: BTreeMap<String, Arc<FakeModel>>,
}

/// How to wrap the models of one agent.
#[derive(Clone)]
pub struct ModelOptions {
    pub max_output_tokens: i32,
    /// Set in experiments.
    pub meter: Option<Arc<CostMeter>>,
    /// Build stand-ins that never connect, to validate an agent.
    pub stand_ins: bool,
}

impl ModelCatalog {
    pub fn new(file: ModelsFile, env: Arc<dyn EnvProvider>) -> Self {
        let fakes = file
            .models
            .iter()
            .filter(|(_, m)| m.provider == Provider::Fake)
            .map(|(name, m)| {
                (
                    name.clone(),
                    Arc::new(FakeModel::new(name, m.replies.clone())),
                )
            })
            .collect();
        Self {
            entries: file.models,
            env,
            fakes,
        }
    }

    pub fn entry(&self, name: &str) -> Option<&ModelEntry> {
        self.entries.get(name)
    }

    /// The fake model `name`, to inspect in tests.
    pub fn fake(&self, name: &str) -> Option<Arc<FakeModel>> {
        self.fakes.get(name).cloned()
    }

    /// `name` and its fallback.
    pub fn with_fallback<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        let fallback = self.entry(name).and_then(|e| e.fallback.as_deref());
        std::iter::once(name).chain(fallback)
    }

    /// The model `name`: outermost the cost meter, then the output cap, then the fallback.
    pub async fn build(&self, name: &str, options: &ModelOptions) -> Result<Arc<dyn Llm>, String> {
        let entry = self
            .entry(name)
            .ok_or_else(|| format!("unknown model {name:?} (not in models.yaml)"))?;
        if options.stand_ins {
            return Ok(Arc::new(FakeModel::new(name, Vec::new())));
        }
        let mut chain = FallbackLlm::new(self.client(name, entry).await?);
        for backup in self.with_fallback(name).skip(1) {
            if let Some(e) = self.entry(backup) {
                chain = chain.with_fallback(self.client(backup, e).await?);
            }
        }
        let chain = chain.with_labels(self.with_fallback(name));
        let capped = Arc::new(Capped {
            inner: Arc::new(chain),
            max: options.max_output_tokens,
        });
        Ok(match &options.meter {
            Some(meter) => Arc::new(Metered {
                inner: capped,
                meter: meter.clone(),
            }),
            None => capped,
        })
    }

    async fn client(&self, name: &str, e: &ModelEntry) -> Result<Arc<dyn Llm>, String> {
        let project = e
            .project
            .clone()
            .or_else(|| self.env.var("GOOGLE_CLOUD_PROJECT"));
        match e.provider {
            Provider::Fake => self
                .fake(name)
                .map(|m| m as Arc<dyn Llm>)
                .ok_or_else(|| format!("unknown model {name:?}")),
            Provider::GeminiVertex => {
                gadk_gemini::GeminiModel::new(&e.model, self.gemini_config(e, project))
                    .await
                    .map_err(|err| format!("model {name:?}: {err}"))
            }
            Provider::AnthropicVertex => {
                gadk_anthropic::AnthropicModel::new(&e.model, self.anthropic_config(e, project))
                    .await
                    .map_err(|err| format!("model {name:?}: {err}"))
            }
            Provider::Openai => gadk_openai::new_model(&e.model, self.openai_config(e)?)
                .map_err(|err| format!("model {name:?}: {err}")),
        }
    }

    fn gemini_config(&self, e: &ModelEntry, project: Option<String>) -> gadk_gemini::ClientConfig {
        gadk_gemini::ClientConfig {
            backend: Some(Backend::VertexAi),
            project,
            location: e.location.clone(),
            env: self.env.clone(),
            ..Default::default()
        }
    }

    fn anthropic_config(
        &self,
        e: &ModelEntry,
        project: Option<String>,
    ) -> gadk_anthropic::ClientConfig {
        gadk_anthropic::ClientConfig {
            backend: gadk_anthropic::Backend::Vertex,
            project,
            location: e.location.clone(),
            env: self.env.clone(),
            ..Default::default()
        }
    }

    /// A custom `base_url` speaks Chat Completions, which most compatible servers implement.
    fn openai_config(&self, e: &ModelEntry) -> Result<gadk_openai::ClientConfig, String> {
        let key = e.api_key_env.as_deref().unwrap_or("OPENAI_API_KEY");
        let api_key = self
            .env
            .var(key)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("environment variable {key} is not set"))?;
        Ok(gadk_openai::ClientConfig {
            api_key,
            base_url: e.base_url.clone().unwrap_or_default(),
            api: if e.base_url.is_some() {
                gadk_openai::Api::ChatCompletions
            } else {
                gadk_openai::Api::Responses
            },
            env: self.env.clone(),
            ..Default::default()
        })
    }
}

/// Resolves the `model` text of agent files, with an optional other model for the root agent.
pub struct CatalogResolver {
    pub catalog: Arc<ModelCatalog>,
    pub options: ModelOptions,
    /// (root agent's name, model name)
    pub root_model: Option<(String, String)>,
    /// The `models.yaml` names resolved so far.
    pub used: Arc<Mutex<BTreeSet<String>>>,
}

impl ModelResolver for CatalogResolver {
    fn resolve<'a>(
        &'a self,
        model: &'a str,
        agent_name: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn Llm>, ConfigError>> {
        Box::pin(async move {
            let model = match &self.root_model {
                Some((root, other)) if root == agent_name => other,
                _ => model,
            };
            self.used.lock().insert(model.to_owned());
            self.catalog
                .build(model, &self.options)
                .await
                .map_err(|e| ConfigError::msg(format!("model: {e}")))
        })
    }
}

/// Lowers a request's `max_output_tokens` to `max`.
struct Capped {
    inner: Arc<dyn Llm>,
    max: i32,
}

impl Llm for Capped {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn generate_content(
        &self,
        mut req: LlmRequest,
        stream: bool,
    ) -> BoxStream<'static, Result<LlmResponse, ModelError>> {
        let config = req.config.get_or_insert_default();
        if config.max_output_tokens <= 0 || config.max_output_tokens > self.max {
            config.max_output_tokens = self.max;
        }
        self.inner.generate_content(req, stream)
    }

    fn google_variant(&self) -> Option<Backend> {
        self.inner.google_variant()
    }

    fn connect_live<'a>(
        &'a self,
        cfg: LiveConnectConfig,
    ) -> BoxFuture<'a, Result<Box<dyn LiveConnection>, ModelError>> {
        self.inner.connect_live(cfg)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The error a model call gets once the experiment's cost cap is reached.
pub const COST_CAP_REACHED: &str = "cost cap reached: max_cost_usd";

/// Records what each reply cost, and starts no call once the cap is reached.
struct Metered {
    inner: Arc<dyn Llm>,
    meter: Arc<CostMeter>,
}

impl Llm for Metered {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn generate_content(
        &self,
        req: LlmRequest,
        stream: bool,
    ) -> BoxStream<'static, Result<LlmResponse, ModelError>> {
        let (inner, meter) = (self.inner.clone(), self.meter.clone());
        stream::once(async move {
            if meter.reached() {
                return stream::iter([Err(ModelError::Other(COST_CAP_REACHED.into()))]).boxed();
            }
            inner
                .generate_content(req, stream)
                .map(move |item| {
                    let resp = item?;
                    // Streamed chunks can repeat the counts of the final reply.
                    if resp.partial {
                        return Ok(resp);
                    }
                    let label = resp
                        .custom_metadata
                        .get(MODEL_LABEL_KEY)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    let usage = resp.usage_metadata.as_ref().ok_or_else(|| {
                        ModelError::Other(
                            format!("model {label:?} replied without token counts, so its cost is unknown")
                                .into(),
                        )
                    })?;
                    meter
                        .record(label, usage)
                        .map_err(|e| ModelError::Other(e.into()))?;
                    Ok(resp)
                })
                .boxed()
        })
        .flatten()
        .boxed()
    }

    fn google_variant(&self) -> Option<Backend> {
        self.inner.google_variant()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A model that answers from a script, for tests and for trying the platform without a cloud.
pub struct FakeModel {
    name: String,
    replies: Vec<FakeReply>,
    calls: AtomicUsize,
    max_output_tokens: Mutex<Vec<i32>>,
}

impl FakeModel {
    fn new(name: &str, replies: Vec<FakeReply>) -> Self {
        Self {
            name: name.to_owned(),
            replies,
            calls: AtomicUsize::new(0),
            max_output_tokens: Mutex::new(Vec::new()),
        }
    }

    /// How many calls were started.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// The `max_output_tokens` of each call.
    pub fn max_output_tokens(&self) -> Vec<i32> {
        self.max_output_tokens.lock().clone()
    }
}

impl Llm for FakeModel {
    fn name(&self) -> &str {
        &self.name
    }

    fn generate_content(
        &self,
        req: LlmRequest,
        stream: bool,
    ) -> BoxStream<'static, Result<LlmResponse, ModelError>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        self.max_output_tokens
            .lock()
            .push(req.config.as_ref().map_or(0, |c| c.max_output_tokens));
        let mut reply = self
            .replies
            .get(n)
            .or(self.replies.last())
            .cloned()
            .unwrap_or_else(|| FakeReply {
                text: "ok".to_owned(),
                ..Default::default()
            });
        if reply.echo_instruction {
            let instruction = req.config.and_then(|c| c.system_instruction);
            reply.text = instruction
                .iter()
                .flat_map(|c| c.parts.iter().map(|p| p.text.as_str()))
                .collect();
        }
        stream::once(async move {
            if reply.hang {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_millis(reply.delay_ms)).await;
            stream::iter(reply.responses(stream))
        })
        .flatten()
        .boxed()
    }

    /// Hangs when the first reply does; live sessions are otherwise not supported.
    fn connect_live<'a>(
        &'a self,
        _cfg: LiveConnectConfig,
    ) -> BoxFuture<'a, Result<Box<dyn LiveConnection>, ModelError>> {
        Box::pin(async {
            if self.replies.first().is_some_and(|r| r.hang) {
                std::future::pending::<()>().await;
            }
            Err(ModelError::Config(
                "a fake model has no live sessions".to_owned(),
            ))
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl FakeReply {
    fn responses(self, stream: bool) -> Vec<Result<LlmResponse, ModelError>> {
        if let Some(e) = self.error {
            return vec![Err(ModelError::Api {
                code: e.code,
                status: String::new(),
                message: e.message,
                details: Vec::new(),
            })];
        }
        let mut out = Vec::new();
        let content = match self.call {
            Some(c) => Content {
                role: ROLE_MODEL.to_owned(),
                parts: vec![Part::from_function_call(&c.name, c.args)],
            },
            None => {
                if stream {
                    out.push(Ok(LlmResponse {
                        content: Some(Content::from_text(self.text.clone(), ROLE_MODEL)),
                        partial: true,
                        ..Default::default()
                    }));
                }
                Content::from_text(self.text, ROLE_MODEL)
            }
        };
        let usage = GenerateContentResponseUsageMetadata {
            prompt_token_count: self.tokens.input,
            candidates_token_count: self.tokens.output,
            total_token_count: self.tokens.input + self.tokens.output,
            ..Default::default()
        };
        out.push(Ok(LlmResponse {
            content: Some(content),
            usage_metadata: (!self.no_tokens).then_some(usage),
            turn_complete: true,
            ..Default::default()
        }));
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use gadk_platform::env::MapEnv;

    use super::*;
    use crate::config::parse_yaml;

    fn catalog(yaml: &str, env: &[(&str, &str)]) -> ModelCatalog {
        let env = env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
        ModelCatalog::new(parse_yaml(yaml).unwrap(), Arc::new(MapEnv(env.collect())))
    }

    #[test]
    fn vertex_clients_use_the_entry_then_the_environment() {
        let c = catalog(
            "models:\n  g: {provider: gemini_vertex, model: gm, location: us}\n  a: {provider: anthropic_vertex, model: am, location: global, project: mine}\n",
            &[("GOOGLE_CLOUD_PROJECT", "from-env")],
        );
        let project = |e: &ModelEntry| {
            e.project
                .clone()
                .or_else(|| c.env.var("GOOGLE_CLOUD_PROJECT"))
        };
        let e = c.entry("g").unwrap();
        let g = c.gemini_config(e, project(e));
        assert_eq!(g.backend, Some(Backend::VertexAi));
        assert_eq!(
            (g.project.as_deref(), g.location.as_deref()),
            (Some("from-env"), Some("us"))
        );
        let e = c.entry("a").unwrap();
        let a = c.anthropic_config(e, project(e));
        assert_eq!(a.backend, gadk_anthropic::Backend::Vertex);
        assert_eq!(
            (a.project.as_deref(), a.location.as_deref()),
            (Some("mine"), Some("global"))
        );
    }

    #[tokio::test]
    async fn openai_clients_need_a_key_and_may_have_a_base_url() {
        let yaml = "models:\n  o: {provider: openai, model: m}\n  l: {provider: openai, model: m, base_url: 'http://x/v1', api_key_env: LOCAL}\n";
        let c = catalog(yaml, &[("OPENAI_API_KEY", "k1"), ("LOCAL", "k2")]);
        let o = c.openai_config(c.entry("o").unwrap()).unwrap();
        assert_eq!((o.api_key.as_str(), o.base_url.as_str()), ("k1", ""));
        assert_eq!(o.api, gadk_openai::Api::Responses);
        let l = c.openai_config(c.entry("l").unwrap()).unwrap();
        assert_eq!(
            (l.api_key.as_str(), l.base_url.as_str()),
            ("k2", "http://x/v1")
        );
        assert_eq!(l.api, gadk_openai::Api::ChatCompletions);
        let options = ModelOptions {
            max_output_tokens: 1,
            meter: None,
            stand_ins: false,
        };
        c.build("l", &options).await.unwrap();
        let missing = catalog(yaml, &[]).build("l", &options).await.err().unwrap();
        assert!(missing.contains("LOCAL is not set"), "{missing}");
    }
}
````

The wrappers are, outermost first: cost meter, output cap, fallback, client. The meter reads token counts only from replies that are not partial, because streamed chunks can repeat them.

- [ ] **Step 5: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 25 passed.

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "feat(runtime): build models by name"
```

### Task 2: Tools by name, and loading an agent

**Implements:** R11, R21, R28

**Files:**
- Modify: `crates/runtime/Cargo.toml`
- Create: `crates/runtime/src/agent.rs`
- Modify: `crates/runtime/src/lib.rs`
- Create: `crates/runtime/src/tools.rs`
- Test: `crates/runtime/tests/agent.rs`

**Interfaces:**
- Consumes: `ModelCatalog`, `CatalogResolver`, `ModelOptions`, `CostMeter` (Task 1). From gadk: `Registry::builder()`, `InstructionResolver`, `ToolsetFactory`, `FileStore`, `PromptRegistry`.
- Produces: `EndpointKind::{Live, Test}`, `ALLOWED_TOOLS`, `ToolCatalog::{new(file, dir, env), factory(kind, stand_ins), specs()}`; `check_specs(&file, dir) -> Problems`; `Team::load(models, tools, env) -> Result<Team, Error>`; `LoadOptions::new(endpoints)` with fields `file, endpoints, stand_ins, root_model, prompt, meter, prompt_refresh`; `RootHeader::load(path)`; `AgentBundle::load(dir, &team, &options)` with fields `agent, limits, models, prompts`; `config_problem(path, &ConfigError)`.

- [ ] **Step 1: Write the failing test**

Create `crates/runtime/tests/agent.rs` with:

````rust
//! Building an agent from its folder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use gadk_platform::env::MapEnv;
use runtime::Error;
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::tools::EndpointKind;

const TOOL: &str = "tools: [{name: RemoteTool, args: {endpoint: orders}}]\n";

async fn load(agent: &str, change: impl Fn(&mut LoadOptions)) -> Result<AgentBundle, Error> {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f}\n  other: {provider: fake, model: g}\n",
    );
    write(
        "tools.yaml",
        "tools:\n  orders: {type: mcp, endpoints: {live: 'http://127.0.0.1:9'}}\n",
    );
    write("agent.yaml", agent);
    write("sub.yaml", "name: sub\nmodel: main\ninstruction: Hi.\n");
    let p: &Path = dir.path();
    let env = Arc::new(MapEnv::default());
    let team = Team::load(&p.join("models.yaml"), &p.join("tools.yaml"), env)?;
    let mut options = LoadOptions::new(EndpointKind::Live);
    change(&mut options);
    AgentBundle::load(p, &team, &options).await
}

#[tokio::test]
async fn a_model_change_reaches_only_the_root() {
    let agent = "name: bot\nmodel: main\ninstruction: Hi.\nsub_agents: [{config_path: sub.yaml}]\n";
    let b = load(agent, |_| {}).await.unwrap();
    assert_eq!(b.agent.name(), "bot");
    assert_eq!(b.models.iter().collect::<Vec<_>>(), ["main"]);
    let b = load(agent, |o| o.root_model = Some("other".into()))
        .await
        .unwrap();
    assert_eq!(b.models.iter().collect::<Vec<_>>(), ["main", "other"]);
}

#[tokio::test]
async fn problems_name_the_file_and_the_cause() {
    let base = "name: bot\ninstruction: Hi.\n";
    for (extra, want) in [
        ("", "'model' is required"),
        ("model: nope\n", "unknown model \"nope\""),
        ("model: main\nmodle: x\n", "unknown key modle"),
        (
            "model: main\ntools: [{name: AgentTool}]\n",
            "tool 'AgentTool' is not allowed",
        ),
        (
            "model: main\ntools: [{name: RemoteTool, args: {endpoint: nope}}]\n",
            "unknown tool \"nope\"",
        ),
        (
            "model: main\ntools: [{name: RemoteTool, args: {url: x}}]\n",
            "unknown key args.url",
        ),
    ] {
        let e = load(&format!("{base}{extra}"), |_| {}).await.err().unwrap();
        assert_eq!(e.exit_code(), 1);
        let e = e.to_string();
        assert!(
            e.contains("agent.yaml: ") && e.contains(want),
            "{extra}: {e}"
        );
    }
}

#[tokio::test]
async fn a_test_endpoint_is_required_only_for_tests() {
    let agent = format!("name: bot\nmodel: main\ninstruction: Hi.\n{TOOL}");
    load(&agent, |_| {}).await.unwrap();
    let e = load(&agent, |o| o.endpoints = EndpointKind::Test)
        .await
        .err()
        .unwrap();
    assert!(
        e.to_string().contains("\"orders\" has no test endpoint"),
        "{e}"
    );
}
````

Replace `crates/runtime/Cargo.toml` with:

````toml
[package]
name = "runtime"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
gadk-agent.workspace = true
gadk-anthropic.workspace = true
gadk-auth.workspace = true
gadk-configurable.workspace = true
gadk-engine.workspace = true
gadk-gemini.workspace = true
gadk-genai.workspace = true
gadk-guard.workspace = true
gadk-mcp.workspace = true
gadk-model.workspace = true
gadk-openai.workspace = true
gadk-openapi.workspace = true
gadk-platform.workspace = true
gadk-prompts.workspace = true
async-trait.workspace = true
futures.workspace = true
parking_lot.workspace = true
serde.workspace = true
serde-saphyr.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio.workspace = true

[dev-dependencies]
tempfile.workspace = true
````

Replace `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod agent;
pub mod config;
pub mod cost;
pub mod error;
pub mod models;
pub mod tools;
mod yaml_error;

pub use error::{Error, Problem, Problems};
````

Run: `cargo test -p runtime --test agent`
Expected: FAIL to compile: `file not found for module` for `agent` and `tools`.

- [ ] **Step 2: Write the tool catalog**

Create `crates/runtime/src/tools.rs` with:

````rust
//! `ToolCatalog`: the remote tools of `tools.yaml`, and the `RemoteTool` factory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gadk_agent::Toolset;
use gadk_agent::tool::ToolPredicate;
use gadk_configurable::{ConfigError, GoMap, GoValue, ToolsetFactory};
use gadk_platform::env::EnvProvider;

use crate::config::{ToolEntry, ToolType, ToolsFile};
use crate::error::{Problem, Problems};

/// The built-in tools an agent may use. The others would start programs (`McpToolset`), escape
/// the run limits (`AgentTool`) or need functions compiled in (`LongRunningFunctionTool`).
pub const ALLOWED_TOOLS: [&str; 6] = [
    "RemoteTool",
    "exit_loop",
    "google_search",
    "url_context",
    "google_maps_grounding",
    "ExampleTool",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Live,
    Test,
}

/// Builds toolsets by their `tools.yaml` name.
pub struct ToolCatalog {
    entries: BTreeMap<String, ToolEntry>,
    /// The directory of `tools.yaml`.
    dir: PathBuf,
    env: Arc<dyn EnvProvider>,
}

/// Reads the OpenAPI documents, so that a broken one is found before a tool is used.
pub fn check_specs(file: &ToolsFile, dir: &Path) -> Problems {
    let mut problems = Problems::default();
    for tool in file.tools.values() {
        let Some(spec) = &tool.spec else { continue };
        let path = dir.join(spec);
        let checked = gadk_openapi::OpenApiSpec::from_file(&path).and_then(|doc| {
            let cfg = gadk_openapi::OpenApiConfig::new().base_url(tool.endpoints.live.clone());
            gadk_openapi::OpenApiToolset::new(&doc, cfg)
        });
        problems.check(checked.map_err(|e| Problem::new(&path, e)));
    }
    problems
}

/// The arguments of a `RemoteTool`.
struct RemoteArgs {
    endpoint: String,
    tools: Option<Vec<String>>,
}

fn remote_args(args: Option<&GoMap>) -> Result<RemoteArgs, String> {
    let args = args.ok_or("RemoteTool: args.endpoint is required")?;
    if let Some(key) = args.keys().find(|k| *k != "endpoint" && *k != "tools") {
        return Err(format!("RemoteTool: unknown key args.{key}"));
    }
    let Some(GoValue::String(endpoint)) = args.get("endpoint") else {
        return Err("RemoteTool: args.endpoint must be the name of a tool in tools.yaml".into());
    };
    let tools = match args.get("tools") {
        None => None,
        Some(GoValue::Seq(items)) => Some(
            items
                .iter()
                .map(|v| match v {
                    GoValue::String(s) => Ok(s.clone()),
                    _ => Err("RemoteTool: args.tools must be a list of names".to_owned()),
                })
                .collect::<Result<_, _>>()?,
        ),
        Some(_) => return Err("RemoteTool: args.tools must be a list of names".into()),
    };
    Ok(RemoteArgs {
        endpoint: endpoint.clone(),
        tools,
    })
}

impl ToolCatalog {
    pub fn new(file: ToolsFile, dir: PathBuf, env: Arc<dyn EnvProvider>) -> Self {
        Self {
            entries: file.tools,
            dir,
            env,
        }
    }

    /// The factory registered as `RemoteTool`. With `stand_ins` it checks the arguments and
    /// contacts nothing.
    pub fn factory(self: &Arc<Self>, kind: EndpointKind, stand_ins: bool) -> ToolsetFactory {
        let catalog = self.clone();
        Arc::new(move |_registry, _ctx, args| {
            let result = catalog
                .build(args.as_ref(), kind, stand_ins)
                .map_err(ConfigError::msg);
            Box::pin(async move { result })
        })
    }

    fn build(
        &self,
        args: Option<&GoMap>,
        kind: EndpointKind,
        stand_ins: bool,
    ) -> Result<Arc<dyn Toolset>, String> {
        let RemoteArgs {
            endpoint: name,
            tools,
        } = remote_args(args)?;
        let entry = self
            .entries
            .get(&name)
            .ok_or_else(|| format!("unknown tool {name:?} (not in tools.yaml)"))?;
        let url = match kind {
            EndpointKind::Live => &entry.endpoints.live,
            EndpointKind::Test => entry.endpoints.test.as_ref().ok_or_else(|| {
                format!("tool {name:?} has no test endpoint (tools.{name}.endpoints.test)")
            })?,
        };
        if stand_ins {
            return Ok(Arc::new(NoTools(name)));
        }
        let auth = match &entry.auth {
            None => None,
            Some(a) => Some(gadk_auth::static_token(
                self.env
                    .var(&a.bearer_env)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("environment variable {} is not set", a.bearer_env))?,
            )),
        };
        let filter = tools.map(|names| -> ToolPredicate {
            Arc::new(move |_ctx, tool| names.iter().any(|n| n == tool.name()))
        });
        let failed = |e: String| format!("tool {name:?}: {e}");
        match entry.kind {
            ToolType::Mcp => {
                let mut cfg = gadk_mcp::Config::new(gadk_mcp::McpTransport::Endpoint(url.clone()));
                cfg.auth = auth;
                cfg.tool_filter = filter;
                let set = gadk_mcp::new(cfg).map_err(|e| failed(e.to_string()))?;
                Ok(Arc::new(set))
            }
            ToolType::Openapi => {
                let path = self.dir.join(entry.spec.clone().unwrap_or_default());
                let spec = gadk_openapi::OpenApiSpec::from_file(path)
                    .map_err(|e| failed(e.to_string()))?;
                let mut cfg = gadk_openapi::OpenApiConfig::new().base_url(url.clone());
                if let Some(a) = auth {
                    cfg = cfg.auth(a);
                }
                if let Some(f) = filter {
                    cfg = cfg.tool_filter(f);
                }
                let set = gadk_openapi::OpenApiToolset::new(&spec, cfg)
                    .map_err(|e| failed(e.to_string()))?;
                Ok(Arc::new(set))
            }
        }
    }

    /// The OpenAPI documents, for the folder hash.
    pub fn specs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.entries
            .values()
            .filter_map(|t| t.spec.as_ref().map(|s| self.dir.join(s)))
    }
}

/// The stand-in for a remote toolset.
struct NoTools(String);

#[async_trait::async_trait]
impl Toolset for NoTools {
    fn name(&self) -> &str {
        &self.0
    }

    async fn tools(
        &self,
        _ctx: &gadk_agent::ReadonlyContext,
    ) -> Result<Vec<Arc<dyn gadk_agent::Tool>>, gadk_agent::ToolError> {
        Ok(Vec::new())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
````



- [ ] **Step 3: Write the agent loader**

Create `crates/runtime/src/agent.rs` with:

````rust
//! `AgentBundle`: one agent built from its folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gadk_agent::Agent;
use gadk_configurable::{ConfigError, InstructionResolver, Registry};
use gadk_engine::llm::InstructionProvider;
use gadk_platform::env::EnvProvider;
use gadk_prompts::{
    FileStore, Label, NewVersion, PromptRegistry, PromptSnapshot, PromptStore, PromptVersion,
    RolloutSnapshot, Selector, StoreError,
};
use parking_lot::Mutex;
use serde::Deserialize;

use crate::config::{DeployFile, Limits, ModelsFile, ToolsFile, dir_of, read_yaml};
use crate::cost::CostMeter;
use crate::error::{Error, Problem, Problems};
use crate::models::{CatalogResolver, ModelCatalog, ModelOptions};
use crate::tools::{ALLOWED_TOOLS, EndpointKind, ToolCatalog, check_specs};

/// The files agents of a team share.
pub struct Team {
    pub models: Arc<ModelCatalog>,
    pub tools: Arc<ToolCatalog>,
    pub models_path: PathBuf,
    pub tools_path: PathBuf,
}

impl Team {
    pub fn load(models: &Path, tools: &Path, env: Arc<dyn EnvProvider>) -> Result<Self, Error> {
        let tools_file = ToolsFile::load(tools).and_then(|file| {
            let problems = check_specs(&file, dir_of(tools));
            if problems.0.is_empty() {
                Ok(file)
            } else {
                Err(problems)
            }
        });
        match (ModelsFile::load(models), tools_file) {
            (Ok(m), Ok(t)) => Ok(Self {
                models: Arc::new(ModelCatalog::new(m, env.clone())),
                tools: Arc::new(ToolCatalog::new(t, dir_of(tools).to_path_buf(), env)),
                models_path: models.to_path_buf(),
                tools_path: tools.to_path_buf(),
            }),
            (m, t) => {
                let mut all = Problems::default();
                all.0.extend(m.err().into_iter().flat_map(|p| p.0));
                all.0.extend(t.err().into_iter().flat_map(|p| p.0));
                Err(Error::Invalid(all))
            }
        }
    }
}

/// How to build an agent.
#[derive(Clone)]
pub struct LoadOptions {
    /// The agent file, relative to the agent folder.
    pub file: PathBuf,
    pub endpoints: EndpointKind,
    /// Check everything but contact nothing; the agent cannot run.
    pub stand_ins: bool,
    /// Replaces the root agent's model.
    pub root_model: Option<String>,
    /// Uses this version of this prompt instead of its `production` label.
    pub prompt: Option<(String, u32)>,
    pub meter: Option<Arc<CostMeter>>,
    /// How often to reread prompts; zero reads them once.
    pub prompt_refresh: Duration,
}

impl LoadOptions {
    pub fn new(endpoints: EndpointKind) -> Self {
        Self {
            file: PathBuf::from("agent.yaml"),
            endpoints,
            stand_ins: false,
            root_model: None,
            prompt: None,
            meter: None,
            prompt_refresh: Duration::ZERO,
        }
    }
}

/// What the runtime reads from the root agent's file before gadk loads it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RootHeader {
    pub name: String,
    pub model: Option<String>,
    pub instruction_prompt: Option<String>,
}

impl RootHeader {
    pub fn load(path: &Path) -> Result<Self, Problem> {
        read_yaml(path)
    }
}

pub struct AgentBundle {
    pub agent: Arc<dyn Agent>,
    pub limits: Limits,
    /// Every `models.yaml` name the agent uses, without fallbacks.
    pub models: BTreeSet<String>,
    /// Every prompt the agent uses, with the version in use at load.
    pub prompts: BTreeMap<String, u32>,
}

type UsedPrompts = Arc<Mutex<Vec<(String, Selector)>>>;

impl AgentBundle {
    pub async fn load(dir: &Path, team: &Team, options: &LoadOptions) -> Result<Self, Error> {
        let path = dir.join(&options.file);
        let header = RootHeader::load(&path)?;
        let limits = DeployFile::load(dir)?.limits;
        if options.root_model.is_some() && header.model.is_none() {
            return Err(
                Problem::new(&path, "model: the root agent has no model to replace").into(),
            );
        }

        let used_prompts = UsedPrompts::default();
        let store = CheckedStore {
            files: FileStore::new(dir.join("prompts")),
            used: used_prompts.clone(),
        };
        let prompts = PromptRegistry::builder(Arc::new(store))
            .refresh_interval(options.prompt_refresh)
            .load()
            .await
            .map_err(|e| Problem::new(dir.join("prompts"), e))?;

        let used_models = Arc::new(Mutex::new(BTreeSet::new()));
        let registry = Registry::builder()
            .model_resolver(Arc::new(CatalogResolver {
                catalog: team.models.clone(),
                options: ModelOptions {
                    max_output_tokens: limits.max_output_tokens_per_call,
                    meter: options.meter.clone(),
                    stand_ins: options.stand_ins,
                },
                root_model: options.root_model.clone().map(|m| (header.name, m)),
                used: used_models.clone(),
            }))
            .instruction_resolver(Arc::new(PromptResolver {
                prompts: prompts.clone(),
                pinned: options.prompt.clone(),
                used: used_prompts.clone(),
            }))
            .allowed_tools(ALLOWED_TOOLS)
            .strict(true)
            .build();
        registry
            .register_toolset_factory(
                "RemoteTool",
                team.tools.factory(options.endpoints, options.stand_ins),
            )
            .map_err(Error::runtime)?;
        let agent = registry
            .from_config(&path)
            .await
            .map_err(|e| config_problem(&path, &e))?;

        let mut versions = BTreeMap::new();
        for (name, sel) in used_prompts.lock().iter() {
            let v = prompts.get(name, sel).map_err(Error::runtime)?;
            versions.insert(name.clone(), v.version);
        }
        if let Some((name, _)) = &options.prompt
            && !versions.contains_key(name)
        {
            return Err(
                Problem::new(&path, format!("the agent does not use prompt {name:?}")).into(),
            );
        }
        let models = used_models.lock().clone();
        Ok(Self {
            agent,
            limits,
            models,
            prompts: versions,
        })
    }
}

/// gadk's loader errors start with the file they are about. For a sub-agent's file that is the
/// root agent's, and the message names the other one.
pub(crate) fn config_problem(path: &Path, e: &ConfigError) -> Problem {
    let text = e.to_string();
    match text.split_once(": ") {
        Some((file, message)) if Path::new(file).is_absolute() => Problem::new(file, message),
        _ => Problem::new(path, text),
    }
}

/// Resolves `instruction_prompt: <name>`.
struct PromptResolver {
    prompts: PromptRegistry,
    pinned: Option<(String, u32)>,
    used: UsedPrompts,
}

impl InstructionResolver for PromptResolver {
    fn resolve(&self, prompt: &str) -> Result<InstructionProvider, ConfigError> {
        let sel = match &self.pinned {
            Some((name, version)) if name == prompt => Selector::Version(*version),
            _ => Selector::Label(Label::production()),
        };
        self.prompts
            .get(prompt, &sel)
            .map_err(|e| ConfigError::msg(format!("instruction_prompt: {e}")))?;
        self.used.lock().push((prompt.to_owned(), sel.clone()));
        Ok(self.prompts.instruction(prompt, sel).into_provider())
    }
}

/// A `FileStore` that fails to load when a prompt in use is missing, so that the registry keeps
/// its last good snapshot.
struct CheckedStore {
    files: FileStore,
    used: UsedPrompts,
}

#[async_trait::async_trait]
impl PromptStore for CheckedStore {
    async fn load_all(&self) -> Result<PromptSnapshot, StoreError> {
        Ok(self.load_all_with_rollouts().await?.0)
    }

    async fn load_all_with_rollouts(
        &self,
    ) -> Result<(PromptSnapshot, RolloutSnapshot), StoreError> {
        let loaded = self.files.load_all_with_rollouts().await?;
        for (name, sel) in self.used.lock().iter() {
            loaded.0.resolve(name, sel)?;
        }
        Ok(loaded)
    }

    async fn create_version(&self, new: NewVersion) -> Result<PromptVersion, StoreError> {
        self.files.create_version(new).await
    }

    async fn set_label(
        &self,
        name: &str,
        label: &Label,
        version: u32,
        expected: Option<Option<u32>>,
    ) -> Result<(), StoreError> {
        self.files.set_label(name, label, version, expected).await
    }

    async fn remove_label(&self, name: &str, label: &Label) -> Result<(), StoreError> {
        self.files.remove_label(name, label).await
    }
}
````

`CheckedStore` makes a load fail when a prompt in use is missing, so that gadk keeps its last good prompts (R21). Task 3 tests that through a server.

- [ ] **Step 4: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 28 passed.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(runtime): load an agent from its folder"
```

### Task 3: Serve an agent within limits

**Implements:** R14, R16 to R23, R34

**Files:**
- Modify: `crates/runtime/Cargo.toml`
- Modify: `crates/runtime/src/lib.rs`
- Create: `crates/runtime/src/limits.rs`
- Create: `crates/runtime/src/metrics.rs`
- Create: `crates/runtime/src/serve.rs`
- Create: `crates/runtime/src/sessions.rs`
- Create: `crates/runtime/src/telemetry.rs`
- Test: `crates/runtime/tests/common/mod.rs`
- Test: `crates/runtime/tests/prompts.rs`
- Test: `crates/runtime/tests/serve.rs`
- Test: `crates/runtime/tests/sessions.rs`

**Interfaces:**
- Consumes: `AgentBundle`, `Team`, `LoadOptions` (Task 2). From gadk: `Server`, `ServerConfig`, `Readiness`, `authn::middleware`, `authz::{noop, strict}`, `DatabaseSessionService`.
- Produces: `Metrics::{new(agent), run, shed, limit_hit, tokens}`; `limits::{plugin(&limits, check_time, metrics) -> Plugin, limit_message(name, value)}`; `sessions::{in_memory(), postgres(url)}`; `telemetry::{init(agent), shutdown(&providers), hex(bytes)}`; `ServeConfig { sessions, authenticator, act_as_users, drain_delay, drain_timeout }`, `ServeConfig::local()`; `serve(listener, &bundle, cfg, shutdown)`; for tests, `common::{TeamDir, TestServer, main_model, save_prompt, token_auth}`.

- [ ] **Step 1: Write the failing tests**

Create `crates/runtime/tests/common/mod.rs` with:

````rust
//! A team folder in a temporary directory, and a server for it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gadk_platform::env::MapEnv;
use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use gadk_server::authn::{Authenticator, AuthnError, Caller, custom};
use runtime::agent::{AgentBundle, LoadOptions, Team};
use runtime::serve::{ServeConfig, serve};
use runtime::tools::EndpointKind;
use serde_json::{Value, json};
use tokio::sync::oneshot;

pub const AGENT: &str =
    "name: bot\ndescription: A test agent.\nmodel: main\ninstruction: Be brief.\n";

/// A `models.yaml` whose `main` model has these replies.
pub fn main_model(replies: &str) -> String {
    format!(
        "models:\n  main: {{provider: fake, model: f, price: {{input: 1, output: 1}}, replies: [{replies}]}}\n"
    )
}

pub struct TeamDir {
    pub dir: tempfile::TempDir,
}

impl TeamDir {
    pub fn new(models: &str) -> Self {
        let t = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        t.write("models.yaml", models);
        t.write("tools.yaml", "tools: {}\n");
        t.write("agents/bot/agent.yaml", AGENT);
        t
    }

    pub fn write(&self, path: &str, text: &str) -> &Self {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        self
    }

    pub fn agent_dir(&self) -> PathBuf {
        self.dir.path().join("agents/bot")
    }

    pub fn team(&self) -> Team {
        let p = self.dir.path();
        let env = Arc::new(MapEnv::default());
        Team::load(&p.join("models.yaml"), &p.join("tools.yaml"), env).unwrap()
    }

    pub async fn prompt(&self, name: &str, text: &str, production: bool) -> u32 {
        save_prompt(&self.agent_dir().join("prompts"), name, text, production).await
    }

    pub async fn start(&self) -> TestServer {
        self.start_with(ServeConfig::local(), Duration::ZERO).await
    }

    pub async fn start_with(&self, cfg: ServeConfig, prompt_refresh: Duration) -> TestServer {
        let team = self.team();
        let options = LoadOptions {
            prompt_refresh,
            ..LoadOptions::new(EndpointKind::Test)
        };
        let bundle = AgentBundle::load(&self.agent_dir(), &team, &options)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            serve(listener, &bundle, cfg, async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        });
        let server = TestServer {
            addr,
            team,
            stop: Some(stop),
            task,
            http: reqwest::Client::new(),
        };
        while server
            .http
            .get(server.url("/healthz"))
            .send()
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        server
    }
}

pub async fn save_prompt(dir: &Path, name: &str, text: &str, production: bool) -> u32 {
    std::fs::create_dir_all(dir).unwrap();
    let store = FileStore::new(dir);
    let new = NewVersion {
        name: name.into(),
        template: text.into(),
        config: None,
        author: String::new(),
        message: String::new(),
    };
    let version = store.create_version(new).await.unwrap().version;
    if production {
        store
            .set_label(name, &Label::production(), version, None)
            .await
            .unwrap();
    }
    version
}

pub struct TestServer {
    pub addr: SocketAddr,
    pub team: Team,
    pub stop: Option<oneshot::Sender<()>>,
    pub task: tokio::task::JoinHandle<()>,
    pub http: reqwest::Client,
}

impl TestServer {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub async fn session(&self, id: &str) {
        let r = self
            .http
            .post(self.url(&format!("/apps/bot/users/u/sessions/{id}")))
            .bearer_auth("good")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    }

    pub async fn run(&self, path: &str, session: &str) -> reqwest::Response {
        self.http
            .post(self.url(path))
            .bearer_auth("good")
            .json(&run_body(session))
            .send()
            .await
            .unwrap()
    }

    /// The status and body of a run in a new session.
    pub async fn run_text(&self, path: &str, session: &str) -> (u16, String) {
        self.session(session).await;
        let r = self.run(path, session).await;
        (r.status().as_u16(), r.text().await.unwrap())
    }

    pub fn calls(&self, model: &str) -> usize {
        self.team.models.fake(model).unwrap().calls()
    }
}

pub fn run_body(session: &str) -> Value {
    json!({
        "appName": "bot", "userId": "u", "sessionId": session, "streaming": true,
        "newMessage": {"role": "user", "parts": [{"text": "hello"}]}
    })
}

/// Accepts the bearer token `good` as user `u`.
pub fn token_auth() -> Arc<dyn Authenticator> {
    custom(|parts| {
        let ok = parts
            .headers
            .get("authorization")
            .is_some_and(|v| v == "Bearer good");
        async move {
            if ok {
                Ok(Some(Caller {
                    user_id: "u".into(),
                    claims: None,
                }))
            } else {
                Err(AuthnError::Unauthenticated(None))
            }
        }
    })
}
````

Create `crates/runtime/tests/prompts.rs` with:

````rust
//! Prompts changed on disk, the way a Kubernetes ConfigMap volume changes them.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fmt::{Debug, Write as _};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{TeamDir, main_model, save_prompt};
use runtime::serve::ServeConfig;
use tracing::field::Field;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;

/// Collects the messages of warnings.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<String>>);

impl<S: Subscriber> Layer<S> for Warnings {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() == Level::WARN {
            event.record(&mut |field: &Field, value: &dyn Debug| {
                write!(self.0.lock().unwrap(), "{field}={value:?} ").unwrap();
            });
        }
    }
}

/// Points `prompts/..data` at `prompts/<version>`, atomically.
fn publish(prompts: &Path, version: &str) {
    let tmp = prompts.join("..tmp");
    symlink(version, &tmp).unwrap();
    std::fs::rename(&tmp, prompts.join("..data")).unwrap();
}

#[tokio::test]
async fn a_new_prompt_is_used_and_a_bad_one_is_not() {
    let warnings = Warnings::default();
    tracing_subscriber::registry().with(warnings.clone()).init();
    let t = TeamDir::new(&main_model("{echo_instruction: true}"));
    t.write(
        "agents/bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction_prompt: greet\n",
    );
    let prompts = t.agent_dir().join("prompts");
    save_prompt(&prompts.join("..v1"), "greet", "Say one.", true).await;
    save_prompt(&prompts.join("..v2"), "greet", "Say two.", true).await;
    std::fs::create_dir_all(prompts.join("..v3")).unwrap();
    std::fs::write(prompts.join("..v3/greet.yaml"), "name: [").unwrap();
    save_prompt(&prompts.join("..v4"), "greet", "Say four.", false).await;
    publish(&prompts, "..v1");
    symlink("..data/greet.yaml", prompts.join("greet.yaml")).unwrap();

    let refresh = Duration::from_millis(50);
    let s = t.start_with(ServeConfig::local(), refresh).await;
    assert!(s.run_text("/run", "a").await.1.contains("Say one."));
    for (i, (version, want, warns)) in [
        ("..v2", "Say two.", false),
        ("..v3", "Say two.", true),
        ("..v4", "Say two.", true),
    ]
    .into_iter()
    .enumerate()
    {
        warnings.0.lock().unwrap().clear();
        publish(&prompts, version);
        tokio::time::sleep(refresh * 6).await;
        let (_, body) = s.run_text("/run", &format!("s{i}")).await;
        assert!(body.contains(want), "{version}: {body}");
        let log = warnings.0.lock().unwrap().clone();
        let warned = log.contains("prompt registry refresh failed");
        assert_eq!(warned, warns, "{version}: {log}");
    }
}
````

Create `crates/runtime/tests/serve.rs` with:

````rust
//! The server, over HTTP, with scripted models.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{TeamDir, main_model, token_auth};
use futures::StreamExt as _;
use runtime::serve::ServeConfig;

#[tokio::test]
async fn sessions_runs_and_health_checks_work() {
    let s = TeamDir::new(&main_model("{text: hi there}")).start().await;
    for path in ["/healthz", "/readyz"] {
        assert_eq!(s.http.get(s.url(path)).send().await.unwrap().status(), 200);
    }
    let (status, body) = s.run_text("/run", "a").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hi there"), "{body}");
    let (status, body) = s.run_text("/run_sse", "b").await;
    assert_eq!(status, 200);
    assert!(
        body.starts_with("data: ") && body.contains("hi there"),
        "{body}"
    );
    let got = s
        .http
        .get(s.url("/apps/bot/users/u/sessions/a"))
        .send()
        .await
        .unwrap();
    assert!(got.text().await.unwrap().contains("hi there"));
}

#[tokio::test]
async fn credentials_are_checked_before_slots_and_bodies() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1}\n",
    );
    let cfg = ServeConfig {
        authenticator: Some(token_auth()),
        act_as_users: false,
        ..ServeConfig::local()
    };
    let s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    let _busy = s.run("/run_sse", "a").await;
    let bad = s
        .http
        .post(s.url("/run"))
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 401);
    // The slot is taken, so a valid caller is turned away.
    assert_eq!(s.run("/run", "a").await.status(), 503);
    // A caller may name only itself.
    let other = s
        .http
        .get(s.url("/apps/bot/users/other/sessions/a"))
        .bearer_auth("good");
    assert_eq!(other.send().await.unwrap().status(), 403);
}

#[tokio::test]
async fn a_full_server_sheds_until_a_client_leaves() {
    let t = TeamDir::new(&main_model("{hang: true}, {text: done}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1}\n",
    );
    let s = t.start().await;
    s.session("a").await;
    s.session("b").await;
    let first = s.run("/run_sse", "a").await;
    for path in ["/run", "/run/"] {
        let second = s.run(path, "b").await;
        assert_eq!(second.status(), 503, "{path}");
        assert_eq!(second.headers()["retry-after"], "1");
    }
    // Let the hanging call start, then disconnect.
    while s.calls("main") == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(first);
    let started = Instant::now();
    loop {
        let third = s.run("/run", "b").await;
        if third.status() == 200 {
            assert!(third.text().await.unwrap().contains("done"));
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the slot was not released"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Runs both routes against an agent that never stops, and returns the bodies and the call count.
async fn looping(limits: &str) -> (String, String, usize) {
    let t = TeamDir::new(&main_model("{text: again}"));
    t.write(
        "agents/bot/agent.yaml",
        "agent_class: LoopAgent\nname: bot\nsub_agents: [{config_path: worker.yaml}]\n",
    );
    t.write(
        "agents/bot/worker.yaml",
        "name: worker\nmodel: main\ninstruction: Go on.\n",
    );
    t.write("agents/bot/deploy.yaml", &format!("limits: {{{limits}}}\n"));
    let s = t.start().await;
    let (status, run) = s.run_text("/run", "a").await;
    assert_eq!(status, 500, "{run}");
    let calls = s.calls("main");
    let (status, sse) = s.run_text("/run_sse", "b").await;
    assert_eq!(status, 200);
    assert_eq!(s.calls("main"), calls * 2);
    (run, sse, calls)
}

fn last_frame(sse: &str) -> &str {
    sse.trim_end().rsplit("\n\n").next().unwrap()
}

#[tokio::test]
async fn model_calls_are_limited() {
    let (run, sse, calls) = looping("max_model_calls: 3").await;
    assert_eq!(calls, 3);
    let want = "limit reached: max_model_calls (3)";
    assert!(run.contains(want), "{run}");
    let last = last_frame(&sse);
    assert!(
        last.starts_with("event: error") && last.contains(want),
        "{sse}"
    );
}

#[tokio::test]
async fn tokens_are_limited() {
    // 15 tokens a call: the third call would start at 30.
    let (run, sse, calls) = looping("max_total_tokens: 30").await;
    assert_eq!(calls, 2);
    let want = "limit reached: max_total_tokens (30)";
    assert!(run.contains(want), "{run}");
    assert!(last_frame(&sse).contains(want), "{sse}");
}

#[tokio::test]
async fn time_is_limited_even_when_a_model_hangs() {
    let t = TeamDir::new(&main_model("{hang: true}"));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {run_timeout_seconds: 1}\n",
    );
    let s = t.start().await;
    let want = "limit reached: run_timeout_seconds (1)";
    let ((status, run), (sse_status, sse)) =
        tokio::join!(s.run_text("/run", "a"), s.run_text("/run_sse", "b"));
    assert_eq!((status, run.as_str()), (504, want));
    assert_eq!(sse_status, 200);
    let last = last_frame(&sse);
    assert!(
        last.starts_with("event: error") && last.contains(want),
        "{sse}"
    );
    assert_eq!(s.calls("main"), 2);
}

#[tokio::test]
async fn output_tokens_are_capped() {
    for (config, want) in [
        ("", 100),
        ("generate_content_config: {maxoutputtokens: 500}\n", 100),
        ("generate_content_config: {maxoutputtokens: 7}\n", 7),
    ] {
        let t = TeamDir::new(&main_model("{text: hi}"));
        t.write(
            "agents/bot/agent.yaml",
            &format!("{}{config}", common::AGENT),
        );
        t.write(
            "agents/bot/deploy.yaml",
            "limits: {max_output_tokens_per_call: 100}\n",
        );
        let s = t.start().await;
        let (status, body) = s.run_text("/run", "a").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            s.team.models.fake("main").unwrap().max_output_tokens(),
            [want]
        );
    }
}

#[tokio::test]
async fn a_failing_model_falls_back_once() {
    let s = TeamDir::new(
        "models:\n  main: {provider: fake, model: f, fallback: spare, replies: [{error: {code: 429}}]}\n  \
         spare: {provider: fake, model: g, replies: [{text: from the spare}]}\n",
    )
    .start()
    .await;
    let (status, body) = s.run_text("/run", "a").await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("from the spare"));
    assert_eq!((s.calls("main"), s.calls("spare")), (1, 1));
}

#[tokio::test]
async fn live_sessions_are_off_unless_allowed() {
    async fn upgrade(s: &common::TestServer) -> reqwest::Response {
        s.http
            .get(s.url("/run_live?app_name=bot&user_id=u&session_id=a"))
            .header("connection", "upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap()
    }
    let t = TeamDir::new(&main_model("{hang: true}"));
    let s = t.start().await;
    assert_eq!(upgrade(&s).await.status(), 404);
    t.write("agents/bot/deploy.yaml", "limits: {max_live_sessions: 1}\n");
    let s = t.start().await;
    s.session("a").await;
    let first = upgrade(&s).await;
    assert_eq!(first.status(), 101);
    let second = upgrade(&s).await.status();
    assert!(
        second.is_client_error() || second.is_server_error(),
        "{second}"
    );
}

#[tokio::test]
async fn draining_finishes_active_streams() {
    let t = TeamDir::new(&main_model("{text: slow answer, delay_ms: 700}"));
    let cfg = ServeConfig {
        drain_delay: Duration::from_millis(300),
        ..ServeConfig::local()
    };
    let mut s = t.start_with(cfg, Duration::ZERO).await;
    s.session("a").await;
    let mut stream = s.run("/run_sse", "a").await.bytes_stream();
    s.stop.take().unwrap().send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ready = s.http.get(s.url("/readyz")).send().await.unwrap();
    assert_eq!(ready.status(), 503);
    // New requests are still served during the delay.
    assert_eq!(
        s.http.get(s.url("/healthz")).send().await.unwrap().status(),
        200
    );
    let mut body = String::new();
    while let Some(chunk) = stream.next().await {
        body.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert!(body.contains("slow answer"), "{body}");
    tokio::time::timeout(Duration::from_secs(3), s.task)
        .await
        .unwrap()
        .unwrap();
}
````

Create `crates/runtime/tests/sessions.rs` with:

````rust
//! Postgres sessions. Runs when `TEST_DATABASE_URL` is set, as it is in CI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{TeamDir, main_model};
use runtime::serve::ServeConfig;
use runtime::sessions;

#[tokio::test]
async fn conversations_survive_a_restart() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        assert!(
            std::env::var("CI").is_err(),
            "CI must set TEST_DATABASE_URL"
        );
        println!("skipped: TEST_DATABASE_URL is not set");
        return;
    };
    let t = TeamDir::new(&main_model("{text: remembered}"));
    let id = format!("s{}", std::process::id());
    let start = || async {
        let cfg = ServeConfig {
            sessions: sessions::postgres(&url).await.unwrap(),
            ..ServeConfig::local()
        };
        t.start_with(cfg, Duration::ZERO).await
    };
    let s = start().await;
    assert_eq!(s.run_text("/run", &id).await.0, 200);
    drop(s);
    let s = start().await;
    let path = format!("/apps/bot/users/u/sessions/{id}");
    let got = s
        .http
        .get(s.url(&path))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(got.contains("remembered"), "{got}");
}

#[tokio::test]
async fn only_postgres_urls_are_accepted() {
    let e = sessions::postgres("sqlite::memory:").await.err().unwrap();
    assert_eq!(e.exit_code(), 1);
}
````

Replace `crates/runtime/Cargo.toml` with:

````toml
[package]
name = "runtime"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
gadk-agent.workspace = true
gadk-anthropic.workspace = true
gadk-auth.workspace = true
gadk-configurable.workspace = true
gadk-engine.workspace = true
gadk-gemini.workspace = true
gadk-genai.workspace = true
gadk-guard.workspace = true
gadk-mcp.workspace = true
gadk-model.workspace = true
gadk-openai.workspace = true
gadk-openapi.workspace = true
gadk-platform.workspace = true
gadk-prompts.workspace = true
gadk-server.workspace = true
gadk-session.workspace = true
gadk-session-database.workspace = true
gadk-telemetry.workspace = true
async-trait.workspace = true
axum.workspace = true
futures.workspace = true
jiff.workspace = true
opentelemetry.workspace = true
opentelemetry_sdk.workspace = true
parking_lot.workspace = true
percent-encoding.workspace = true
serde.workspace = true
serde-saphyr.workspace = true
serde_json.workspace = true
thiserror.workspace = true
tokio.workspace = true
tracing.workspace = true
tracing-subscriber.workspace = true

[dev-dependencies]
opentelemetry_sdk = { workspace = true, features = ["testing"] }
reqwest = { workspace = true, features = ["json", "stream"] }
tempfile.workspace = true
````

Replace `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod agent;
pub mod config;
pub mod cost;
pub mod error;
pub mod limits;
pub mod metrics;
pub mod models;
pub mod serve;
pub mod sessions;
pub mod telemetry;
pub mod tools;
mod yaml_error;

pub use error::{Error, Problem, Problems};
````

Run: `cargo test -p runtime`
Expected: FAIL to compile: `file not found for module` for `limits`, `metrics`, `serve`, `sessions` and `telemetry`.

- [ ] **Step 2: Write metrics, limits and sessions**

Create `crates/runtime/src/metrics.rs` with:

````rust
//! The runtime's own metrics, on the global meter provider.

use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, Meter};

/// The default boundaries suit milliseconds. These suit runs that take from
/// under a second to several minutes, and 60 is the alert's threshold.
const RUN_SECONDS: [f64; 16] = [
    0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 20.0, 30.0, 45.0, 60.0, 90.0, 120.0, 180.0, 300.0, 600.0,
];

#[derive(Clone)]
pub struct Metrics {
    agent: KeyValue,
    runs: Counter<u64>,
    duration: Histogram<f64>,
    shed: Counter<u64>,
    limit_hits: Counter<u64>,
    tokens: Histogram<u64>,
}

impl Metrics {
    /// Create after the telemetry providers are installed.
    pub fn new(agent: &str) -> Self {
        Self::on(&opentelemetry::global::meter("agent-runtime"), agent)
    }

    fn on(meter: &Meter, agent: &str) -> Self {
        Self {
            agent: KeyValue::new("agent", agent.to_owned()),
            runs: meter.u64_counter("agent.runs").build(),
            duration: meter
                .f64_histogram("agent.run.duration")
                .with_unit("s")
                .with_boundaries(RUN_SECONDS.to_vec())
                .build(),
            shed: meter.u64_counter("agent.requests.shed").build(),
            limit_hits: meter.u64_counter("agent.limit.hits").build(),
            tokens: meter
                .u64_histogram("gen_ai.client.token.usage")
                .with_unit("{token}")
                .build(),
        }
    }

    pub fn run(&self, outcome: &'static str, took: Duration) {
        let labels = [self.agent.clone(), KeyValue::new("outcome", outcome)];
        self.runs.add(1, &labels);
        self.duration.record(took.as_secs_f64(), &labels);
    }

    pub fn shed(&self) {
        self.shed.add(1, std::slice::from_ref(&self.agent));
    }

    pub fn limit_hit(&self, limit: &'static str) {
        self.limit_hits
            .add(1, &[self.agent.clone(), KeyValue::new("limit", limit)]);
    }

    /// `kind` is `input` or `output`.
    pub fn tokens(&self, kind: &'static str, count: i32) {
        if let Ok(n) = u64::try_from(count) {
            self.tokens.record(
                n,
                &[self.agent.clone(), KeyValue::new("gen_ai.token.type", kind)],
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use opentelemetry::metrics::MeterProvider;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, SdkMeterProvider};

    use super::*;

    #[test]
    fn run_durations_use_buckets_in_seconds() {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        Metrics::on(&provider.meter("test"), "bot").run("ok", Duration::from_secs(51));
        provider.force_flush().unwrap();
        let exported = exporter.get_finished_metrics().unwrap();
        let duration = exported
            .iter()
            .flat_map(|r| r.scope_metrics())
            .flat_map(|s| s.metrics())
            .find(|m| m.name() == "agent.run.duration")
            .unwrap();
        let AggregatedMetrics::F64(MetricData::Histogram(h)) = duration.data() else {
            panic!("not a histogram of f64");
        };
        let point = h.data_points().next().unwrap();
        let bounds: Vec<f64> = point.bounds().collect();
        assert_eq!(bounds, RUN_SECONDS);
        // 51 s must count as under the alert's 60 s.
        let bucket = point.bucket_counts().position(|n| n == 1).unwrap();
        assert!((bounds[bucket] - 60.0).abs() < f64::EPSILON);
    }
}
````

Create `crates/runtime/src/limits.rs` with:

````rust
//! Per-run limits on model calls, tokens and time, as a gadk plugin.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gadk_agent::{AgentError, Plugin, PluginConfig};
use gadk_genai::GenerateContentResponseUsageMetadata;
use parking_lot::Mutex;

use crate::config::Limits;
use crate::metrics::Metrics;

/// A run idle this long has ended without saying so (its client left).
const FORGET_AFTER: Duration = Duration::from_secs(3600);

struct Run {
    calls: u32,
    tokens: u64,
    started: Instant,
    used: Instant,
}

struct RunLimits {
    max_calls: u32,
    max_tokens: u64,
    timeout: Option<Duration>,
    runs: Mutex<HashMap<String, Run>>,
    metrics: Metrics,
}

/// `limit reached: max_model_calls (20)`.
pub fn limit_message(name: &str, value: impl std::fmt::Display) -> String {
    format!("limit reached: {name} ({value})")
}

impl RunLimits {
    /// Counts a model call about to start, or says which limit forbids it.
    fn start_call(&self, invocation: &str) -> Result<(), String> {
        let now = Instant::now();
        let mut runs = self.runs.lock();
        if !runs.contains_key(invocation) {
            runs.retain(|_, r| now.duration_since(r.used) < FORGET_AFTER);
        }
        let run = runs.entry(invocation.to_owned()).or_insert(Run {
            calls: 0,
            tokens: 0,
            started: now,
            used: now,
        });
        run.used = now;
        let reached = if run.calls >= self.max_calls {
            Some(("max_model_calls", u64::from(self.max_calls)))
        } else if run.tokens >= self.max_tokens {
            Some(("max_total_tokens", self.max_tokens))
        } else {
            self.timeout
                .filter(|t| now.duration_since(run.started) >= *t)
                .map(|t| ("run_timeout_seconds", t.as_secs()))
        };
        match reached {
            Some((name, value)) => {
                self.metrics.limit_hit(name);
                Err(limit_message(name, value))
            }
            None => {
                run.calls += 1;
                Ok(())
            }
        }
    }

    fn add_tokens(&self, invocation: &str, tokens: i32) {
        if let Some(run) = self.runs.lock().get_mut(invocation) {
            run.tokens += u64::try_from(tokens).unwrap_or(0);
        }
    }
}

/// The plugin enforcing `limits` on every run. `check_time` is off in experiments, where the
/// evaluator bounds a whole case.
pub fn plugin(limits: &Limits, check_time: bool, metrics: Metrics) -> Plugin {
    let state = Arc::new(RunLimits {
        max_calls: limits.max_model_calls,
        max_tokens: limits.max_total_tokens,
        timeout: check_time.then(|| limits.run_timeout()),
        runs: Mutex::new(HashMap::new()),
        metrics,
    });
    let (before, after, done) = (state.clone(), state.clone(), state);
    Plugin::new(PluginConfig {
        name: "run-limits".to_owned(),
        before_model_callback: Some(Arc::new(move |ctx, req| {
            let result = before
                .start_call(ctx.invocation_id())
                .map(|()| None)
                .map_err(AgentError::Config);
            Box::pin(async move { (req, result) })
        })),
        after_model_callback: Some(Arc::new(move |ctx, resp, _err| {
            // Streamed chunks can repeat the counts of the final reply.
            if !resp.partial
                && let Some(u) = &resp.usage_metadata
            {
                after.add_tokens(ctx.invocation_id(), u.total_token_count);
                after.metrics.tokens("input", u.prompt_token_count);
                after.metrics.tokens("output", output_tokens(u));
            }
            Box::pin(async move { (resp, Ok(None)) })
        })),
        after_run_callback: Some(Arc::new(move |ctx| {
            done.runs.lock().remove(ctx.invocation_id());
            Box::pin(async {})
        })),
        ..Default::default()
    })
}

/// Thinking tokens are billed as output, and count towards the token limit.
fn output_tokens(u: &GenerateContentResponseUsageMetadata) -> i32 {
    u.candidates_token_count
        .saturating_add(u.thoughts_token_count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn thinking_counts_as_output() {
        let usage = GenerateContentResponseUsageMetadata {
            candidates_token_count: 5,
            thoughts_token_count: 7,
            ..Default::default()
        };
        assert_eq!(output_tokens(&usage), 12);
    }

    fn limits(max_calls: u32, max_tokens: u64, timeout: Option<Duration>) -> RunLimits {
        RunLimits {
            max_calls,
            max_tokens,
            timeout,
            runs: Mutex::new(HashMap::new()),
            metrics: Metrics::new("test"),
        }
    }

    #[test]
    fn each_limit_is_named_and_runs_are_separate() {
        let l = limits(2, 100, None);
        l.start_call("a").unwrap();
        l.start_call("a").unwrap();
        assert_eq!(
            l.start_call("a").unwrap_err(),
            "limit reached: max_model_calls (2)"
        );
        l.start_call("b").unwrap();
        l.add_tokens("b", 100);
        assert_eq!(
            l.start_call("b").unwrap_err(),
            "limit reached: max_total_tokens (100)"
        );
        let l = limits(2, 100, Some(Duration::ZERO));
        assert_eq!(
            l.start_call("c").unwrap_err(),
            "limit reached: run_timeout_seconds (0)"
        );
    }
}
````

Create `crates/runtime/src/sessions.rs` with:

````rust
//! Where conversations are kept.

use std::sync::Arc;

use gadk_session::{InMemorySessionService, SessionService};
use gadk_session_database::DatabaseSessionService;

use crate::error::Error;

pub fn in_memory() -> Arc<dyn SessionService> {
    Arc::new(InMemorySessionService::new())
}

/// Connects to Postgres and creates or updates the tables.
pub async fn postgres(url: &str) -> Result<Arc<dyn SessionService>, Error> {
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(Error::Setup(
            "the session database URL must start with postgres://".to_owned(),
        ));
    }
    let service = DatabaseSessionService::connect(url)
        .await
        .map_err(|e| Error::Setup(format!("session database: {e}")))?;
    service
        .auto_migrate()
        .await
        .map_err(|e| Error::Setup(format!("session database migration: {e}")))?;
    Ok(Arc::new(service))
}
````



- [ ] **Step 3: Write telemetry**

Create `crates/runtime/src/telemetry.rs` with:

````rust
//! JSON logs on stdout, and OTLP traces and metrics.

use std::fmt::Write as _;
use std::io::Write as _;

use gadk_engine::telemetry::LOG_TARGET;
use gadk_engine::telemetry::d6::SpanIds;
use gadk_telemetry::Providers;
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::error::Error;

/// Installs the global providers and the log output. Pass the result to [`shutdown`] at exit.
pub async fn init(agent: &str) -> Result<Providers, Error> {
    let exports_traces = [
        "OTEL_EXPORTER_OTLP_ENDPOINT",
        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    ]
    .iter()
    .any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty()));
    let mut options = Vec::new();
    if !exports_traces {
        // Without an exporter, spans still need IDs so that log lines carry a trace_id.
        options.push(gadk_telemetry::with_tracer_provider(
            opentelemetry_sdk::trace::SdkTracerProvider::default(),
        ));
    }
    let providers = gadk_telemetry::new(&options)
        .await
        .map_err(|e| Error::Runtime(format!("telemetry: {e}")))?;
    providers.set_global_otel_providers();
    tracing_subscriber::registry()
        .with(providers.layer())
        .with(JsonLogs::new(agent))
        .try_init()
        .map_err(Error::runtime)?;
    Ok(providers)
}

/// Sends everything recorded so far.
pub async fn shutdown(providers: &Providers) {
    // gadk's metric reader does not export on shutdown, which would lose the last minute.
    if let Some(metrics) = providers.meter_provider.clone() {
        match tokio::task::spawn_blocking(move || metrics.force_flush()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("flushing metrics: {e}"),
            Err(e) => tracing::warn!("flushing metrics: {e}"),
        }
    }
    if let Err(e) = providers.shutdown().await {
        tracing::warn!("flushing telemetry: {e}");
    }
}

/// One JSON object per event, at level INFO and above.
struct JsonLogs {
    agent: String,
    git_sha: String,
    build_id: String,
}

impl JsonLogs {
    fn new(agent: &str) -> Self {
        let var = |k| std::env::var(k).unwrap_or_else(|_| "unknown".to_owned());
        Self {
            agent: agent.to_owned(),
            git_sha: var("GIT_SHA"),
            build_id: var("BUILD_ID"),
        }
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for JsonLogs {
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        // gadk's own records of model calls hold message content when capture is turned on.
        if *meta.level() > Level::INFO || meta.target() == LOG_TARGET {
            return;
        }
        let mut line = Map::new();
        event.record(&mut JsonFields(&mut line));
        if meta.target() == "adk" || meta.target().starts_with("gadk_engine") {
            // Errors of tools and models can quote tool arguments. Traces keep them.
            line.remove("otel.status_description");
            line.remove("error");
        }
        for (key, value) in [
            ("timestamp", jiff::Timestamp::now().to_string()),
            ("level", meta.level().to_string()),
            ("target", meta.target().to_owned()),
            ("agent", self.agent.clone()),
            ("git_sha", self.git_sha.clone()),
            ("build_id", self.build_id.clone()),
        ] {
            line.insert(key.to_owned(), Value::String(value));
        }
        let ids = ctx
            .event_scope(event)
            .and_then(|mut scope| scope.find_map(|s| s.extensions().get::<SpanIds>().copied()));
        if let Some(ids) = ids {
            line.insert("trace_id".to_owned(), Value::String(hex(&ids.trace_id)));
        }
        let mut text = Value::Object(line).to_string();
        text.push('\n');
        // Nothing useful can be done when stdout is gone.
        let _ = std::io::stdout().lock().write_all(text.as_bytes());
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

struct JsonFields<'a>(&'a mut Map<String, Value>);

impl JsonFields<'_> {
    fn put(&mut self, f: &Field, v: impl Into<Value>) {
        self.0.insert(f.name().to_owned(), v.into());
    }
}

impl Visit for JsonFields<'_> {
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.put(f, format!("{v:?}"));
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        self.put(f, v);
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.put(f, v);
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.put(f, v);
    }
    fn record_f64(&mut self, f: &Field, v: f64) {
        self.put(f, v);
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.put(f, v);
    }
}
````

`shutdown` flushes metrics itself: gadk's metric reader deliberately does not export on shutdown, so without this the last minute of metrics is lost on every restart. The log layer drops the error text of gadk's spans, because it can quote tool arguments; Task 5 tests that.

- [ ] **Step 4: Write the server**

Create `crates/runtime/src/serve.rs` with:

````rust
//! The HTTP server around one agent.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures::{StreamExt as _, stream};
use gadk_agent::SingleLoader;
use gadk_engine::runner::PluginConfig;
use gadk_server::authn::{self, Authenticator};
use gadk_server::authz;
use gadk_server::lifecycle::Readiness;
use gadk_server::rest::{LocalAddr, Server, ServerConfig, Timeout};
use gadk_session::SessionService;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tracing::Instrument as _;

use crate::agent::AgentBundle;
use crate::error::Error;
use crate::limits::{self, limit_message};
use crate::metrics::Metrics;

pub struct ServeConfig {
    pub sessions: Arc<dyn SessionService>,
    /// `None` only in local mode.
    pub authenticator: Option<Arc<dyn Authenticator>>,
    /// Whether a caller may name any `user_id`.
    pub act_as_users: bool,
    pub drain_delay: Duration,
    pub drain_timeout: Duration,
}

impl ServeConfig {
    /// No authentication, sessions in memory and a short drain.
    pub fn local() -> Self {
        Self {
            sessions: crate::sessions::in_memory(),
            authenticator: None,
            act_as_users: true,
            drain_delay: Duration::from_secs(1),
            drain_timeout: Duration::from_secs(5),
        }
    }
}

/// Serves until `shutdown` completes and active requests end or run out of time.
pub async fn serve(
    listener: TcpListener,
    bundle: &AgentBundle,
    cfg: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Error> {
    let addr = listener.local_addr().map_err(Error::runtime)?;
    let readiness = Readiness::new();
    let app = router(bundle, &cfg, addr, &readiness)?;

    let (stop, stopped) = oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<LocalAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let mut server = tokio::spawn(server.into_future());
    readiness.set_ready(true);
    tracing::info!(%addr, "serving");

    tokio::select! {
        ended = &mut server => {
            return Err(Error::Runtime(format!("the server stopped: {ended:?}")));
        }
        () = shutdown => {}
    }
    readiness.set_ready(false);
    tracing::info!("draining");
    // Load balancers need time to see the readiness change; keep accepting until they do.
    tokio::time::sleep(cfg.drain_delay).await;
    let _ = stop.send(());
    if tokio::time::timeout(cfg.drain_timeout, &mut server)
        .await
        .is_err()
    {
        tracing::warn!("drain timed out; closing active requests");
        server.abort();
    }
    Ok(())
}

/// The routes: health checks outside everything; then authentication, limits and gadk's API.
fn router(
    bundle: &AgentBundle,
    cfg: &ServeConfig,
    addr: SocketAddr,
    readiness: &Readiness,
) -> Result<Router, Error> {
    let limits = &bundle.limits;
    let metrics = Metrics::new(bundle.agent.name());
    let mut api = ServerConfig::new(cfg.sessions.clone());
    api.agent_loader = Some(Arc::new(SingleLoader::new(bundle.agent.clone())));
    // The guard below ends a run at its deadline and tells the client why.
    api.sse_write_timeout = Timeout::Disabled;
    api.plugin_config = PluginConfig {
        plugins: vec![limits::plugin(limits, true, metrics.clone())],
        ..Default::default()
    };
    api.bind_host = addr.ip().to_string();
    api.max_live_sessions = i32::from(limits.max_live_sessions);
    api.authenticator.clone_from(&cfg.authenticator);
    api.authorizer = Some(if cfg.act_as_users {
        authz::noop()
    } else {
        authz::strict()
    });
    let guard = Guard {
        slots: Arc::new(Semaphore::new(limits.max_concurrent_runs)),
        timeout: limits.run_timeout(),
        live: limits.max_live_sessions > 0,
        metrics,
    };
    let mut app = Server::new(api)
        .map_err(Error::runtime)?
        .router()
        .layer(from_fn_with_state(guard, guard_run));
    if let Some(a) = &cfg.authenticator {
        app = app.layer(authn::middleware(a.clone()));
    }
    Ok(Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(readiness.router("/readyz"))
        .fallback_service(app))
}

#[derive(Clone)]
struct Guard {
    slots: Arc<Semaphore>,
    timeout: Duration,
    live: bool,
    metrics: Metrics,
}

/// The first path segment when it is the only one. gadk also serves `/run/` as `/run`, so
/// comparing whole paths would let a request around the limits.
fn single_segment(path: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let mut parts = decoded.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?.to_owned();
    parts.next().is_none().then_some(first)
}

/// Bounds how many runs are active and how long each lasts.
async fn guard_run(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let streams = match single_segment(req.uri().path()).as_deref() {
        Some("run") => false,
        Some("run_sse") => true,
        Some("run_live") if !guard.live => return StatusCode::NOT_FOUND.into_response(),
        _ => return next.run(req).await,
    };
    let Ok(permit) = guard.slots.clone().try_acquire_owned() else {
        guard.metrics.shed();
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
            "too many active runs\n",
        )
            .into_response();
    };
    // `otel.name` makes this the root of the trace, so log lines and gadk's spans share its ID.
    let span = tracing::info_span!("run", otel.name = "run");
    let deadline = tokio::time::Instant::now() + guard.timeout;
    let mut run = ActiveRun {
        outcome: "cancelled",
        started: Instant::now(),
        metrics: guard.metrics.clone(),
        span: span.clone(),
        _permit: permit,
    };
    let message = limit_message("run_timeout_seconds", guard.timeout.as_secs());
    let answered = tokio::time::timeout_at(deadline, next.run(req).instrument(span)).await;
    let Ok(response) = answered else {
        run.time_limit();
        return if streams {
            let content_type = [(header::CONTENT_TYPE, "text/event-stream")];
            (content_type, error_frame(&message)).into_response()
        } else {
            (StatusCode::GATEWAY_TIMEOUT, message).into_response()
        };
    };
    run.outcome = if response.status().is_success() {
        "ok"
    } else if response.status().is_client_error() {
        "rejected"
    } else {
        "error"
    };
    if !streams || run.outcome != "ok" {
        // The run is over; the slot is kept until the body is sent.
        return response.map(|body| Body::from_stream(hold(body.into_data_stream(), run)));
    }
    run.outcome = "cancelled";
    response.map(|body| Body::from_stream(until(body.into_data_stream(), run, deadline, message)))
}

/// Holds a concurrency slot, and reports the run when dropped.
struct ActiveRun {
    outcome: &'static str,
    started: Instant,
    metrics: Metrics,
    span: tracing::Span,
    _permit: OwnedSemaphorePermit,
}

impl ActiveRun {
    fn time_limit(&mut self) {
        self.outcome = "error";
        self.metrics.limit_hit("run_timeout_seconds");
    }
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        self.metrics.run(self.outcome, took);
        let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
        self.span
            .in_scope(|| tracing::info!(outcome = self.outcome, duration_ms = ms, "run finished"));
    }
}

type Chunk = Result<Bytes, axum::Error>;

fn hold(body: BodyDataStream, run: ActiveRun) -> impl futures::Stream<Item = Chunk> {
    stream::unfold((body, run), |(mut body, run)| async move {
        let chunk = body.next().await?;
        Some((chunk, (body, run)))
    })
}

/// The body's events, ending with an error event if `deadline` passes first.
fn until(
    body: BodyDataStream,
    run: ActiveRun,
    deadline: tokio::time::Instant,
    message: String,
) -> impl futures::Stream<Item = Chunk> {
    stream::unfold(Some((body, run, message)), move |state| async move {
        let (mut body, mut run, message) = state?;
        let next = body.next().instrument(run.span.clone());
        match tokio::time::timeout_at(deadline, next).await {
            Ok(Some(chunk)) => {
                // gadk sends one event per chunk.
                if chunk
                    .as_ref()
                    .is_ok_and(|c| c.starts_with(b"event: error\n"))
                {
                    run.outcome = "error";
                }
                Some((chunk, Some((body, run, message))))
            }
            Ok(None) => {
                if run.outcome == "cancelled" {
                    run.outcome = "ok";
                }
                None
            }
            Err(_) => {
                run.time_limit();
                Some((Ok(error_frame(&message).into()), None))
            }
        }
    })
}

fn error_frame(message: &str) -> String {
    format!(
        "event: error\ndata: {}\n\n",
        serde_json::json!({ "error": message })
    )
}

#[cfg(test)]
mod tests {
    use super::single_segment;

    #[test]
    fn paths_gadk_treats_alike_are_guarded_alike() {
        for path in ["/run", "/run/", "/%72un", "//run"] {
            assert_eq!(single_segment(path).as_deref(), Some("run"), "{path}");
        }
        assert_eq!(single_segment("/apps/run"), None);
        assert_eq!(single_segment("/"), None);
    }
}
````

`single_segment` matters: gadk also serves `/run/` as `/run`, so a guard that compares whole paths could be bypassed.

- [ ] **Step 5: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 45 passed. Without `TEST_DATABASE_URL`, the Postgres test passes without testing anything, and prints that it was skipped.

- [ ] **Step 6: Run the Postgres test**

```bash
docker run --detach --rm --name runtime-test-db --env POSTGRES_HOST_AUTH_METHOD=trust --publish 127.0.0.1:55432:5432 postgres:17-alpine
until docker exec runtime-test-db pg_isready --host 127.0.0.1 --quiet; do sleep 0.5; done
TEST_DATABASE_URL=postgres://postgres@127.0.0.1:55432/postgres cargo test -p runtime --test sessions
docker stop runtime-test-db
```

Expected: PASS, 2 passed.

- [ ] **Step 7: Commit**

```bash
git add -A
git commit -m "feat(runtime): serve an agent within limits"
```

### Task 4: Experiments

**Implements:** R18, R24 to R28

**Files:**
- Modify: `crates/runtime/Cargo.toml`
- Create: `crates/runtime/src/experiment.rs`
- Modify: `crates/runtime/src/lib.rs`
- Test: `crates/runtime/tests/experiment.rs`

**Interfaces:**
- Consumes: `AgentBundle`, `LoadOptions`, `RootHeader`, `Team` (Task 2); `CostMeter`, `ModelOptions` (Task 1); `limits::plugin`, `Metrics`, `telemetry::hex` (Task 3). From gadk: `run_experiment`, `ReportStore`, `Evaluator::plugin_config`.
- Produces: `ExperimentPlan::{load(agent_dir, &team, path), runs(), max_cost_usd(), run(&team, out) -> Outcome}`; `Outcome { report, record }`; `RunRecord`, `VariantRecord`, `ModelRecord`.

- [ ] **Step 1: Write the failing test**

Create `crates/runtime/tests/experiment.rs` with:

````rust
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
````

Save as `step.patch` outside the repository, then run `git apply step.patch`:

````diff
diff --git a/crates/runtime/Cargo.toml b/crates/runtime/Cargo.toml
index a68bbe6..16d206c 100644
--- a/crates/runtime/Cargo.toml
+++ b/crates/runtime/Cargo.toml
@@ -15,6 +15,8 @@ gadk-anthropic.workspace = true
 gadk-auth.workspace = true
 gadk-configurable.workspace = true
 gadk-engine.workspace = true
+gadk-eval.workspace = true
+gadk-eval-monitor.workspace = true
 gadk-gemini.workspace = true
 gadk-genai.workspace = true
 gadk-guard.workspace = true
@@ -39,6 +41,7 @@ percent-encoding.workspace = true
 serde.workspace = true
 serde-saphyr.workspace = true
 serde_json.workspace = true
+sha2.workspace = true
 thiserror.workspace = true
 tokio.workspace = true
 tracing.workspace = true
````

Replace `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod agent;
pub mod config;
pub mod cost;
pub mod error;
pub mod experiment;
pub mod limits;
pub mod metrics;
pub mod models;
pub mod serve;
pub mod sessions;
pub mod telemetry;
pub mod tools;
mod yaml_error;

pub use error::{Error, Problem, Problems};
````

Run: `cargo test -p runtime --test experiment`
Expected: FAIL to compile: `file not found for module `experiment``.

- [ ] **Step 2: Write experiments**

Create `crates/runtime/src/experiment.rs` with:

````rust
//! Compares variants of an agent on an eval set.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gadk_agent::Agent;
use gadk_engine::runner::PluginConfig;
use gadk_eval::{EvalSet, Evaluator, Variant};
use gadk_eval_monitor::{ExperimentReport, ReportStore, run_experiment};
use gadk_guard::ModelPrice;
use gadk_prompts::Selector;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::agent::{AgentBundle, LoadOptions, RootHeader, Team};
use crate::config::{DeployFile, ExperimentFile, Limits, VariantEntry, dir_of};
use crate::cost::CostMeter;
use crate::error::{Error, Problem, Problems};
use crate::limits;
use crate::metrics::Metrics;
use crate::models::ModelOptions;
use crate::telemetry::hex;
use crate::tools::EndpointKind;

/// A checked experiment, ready to run.
pub struct ExperimentPlan {
    name: String,
    agent: String,
    agent_dir: PathBuf,
    file: ExperimentFile,
    set: EvalSet,
    judge: String,
    simulator: String,
    limits: Limits,
    prices: BTreeMap<String, ModelPrice>,
    variants: Vec<(LoadOptions, VariantRecord)>,
}

/// Written beside each stored report, so a result can be traced to its inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub report: String,
    pub experiment: String,
    pub agent: String,
    /// SHA-256 of the agent folder, `models.yaml`, `tools.yaml` and the OpenAPI specs.
    pub inputs_sha256: String,
    pub git_commit: Option<String>,
    pub git_dirty: Option<bool>,
    pub runner_version: String,
    pub total_cost_usd: f64,
    pub cost_cap_reached: bool,
    pub variants: Vec<VariantRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantRecord {
    pub name: String,
    pub agent_file: PathBuf,
    pub prompts: BTreeMap<String, u32>,
    /// By `models.yaml` name, fallbacks included.
    pub models: BTreeMap<String, ModelRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRecord {
    pub provider: String,
    pub model: String,
}

pub struct Outcome {
    pub report: ExperimentReport,
    pub record: RunRecord,
}

impl ExperimentPlan {
    /// Loads and checks the experiment at `path`, contacting nothing.
    pub async fn load(agent_dir: &Path, team: &Team, path: &Path) -> Result<Self, Error> {
        let file = ExperimentFile::load(path)?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if !(1..=64).contains(&name.len()) || !name.bytes().all(ok) {
            return Err(Problem::new(path, "the file name must match [A-Za-z0-9_-]{1,64}").into());
        }
        let set_path = dir_of(path).join(&file.set);
        let set = EvalSet::load(&set_path)
            .map_err(|e| Problem::new(path, format!("set: {}: {e}", file.set.display())))?;

        let mut problems = Problems::default();
        let mut variants = Vec::new();
        let mut used = BTreeSet::new();
        let mut agent = String::new();
        for (i, entry) in file.variants.iter().enumerate() {
            let at = |e: &dyn std::fmt::Display| format!("variants[{i}] ({}): {e}", entry.name);
            let options = match variant_options(agent_dir, entry) {
                Ok(o) => o,
                Err(e) => {
                    problems.push(path, at(&e));
                    continue;
                }
            };
            match AgentBundle::load(agent_dir, team, &options).await {
                Ok(b) => {
                    used.extend(b.models.iter().cloned());
                    if i == 0 {
                        agent = b.agent.name().to_owned();
                    }
                    let record = VariantRecord {
                        name: entry.name.clone(),
                        agent_file: options.file.clone(),
                        models: model_records(team, &b.models),
                        prompts: b.prompts,
                    };
                    variants.push((options, record));
                }
                Err(Error::Invalid(p)) => {
                    for problem in p.0 {
                        problems.push(path, at(&problem));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        problems.into_result()?;

        let first = &file.variants[0];
        let judge = match &file.judge {
            Some(j) => j.clone(),
            None => {
                let root = RootHeader::load(&agent_dir.join(&variants[0].0.file))?;
                first.model.clone().or(root.model).ok_or_else(|| {
                    Problem::new(
                        path,
                        "judge: is required, because the first variant's root agent has no model",
                    )
                })?
            }
        };
        let simulator = file.simulator.clone().unwrap_or_else(|| judge.clone());

        let mut prices = BTreeMap::new();
        let mut problems = Problems::default();
        for (key, model) in [("judge", &judge), ("simulator", &simulator)] {
            if team.models.entry(model).is_none() {
                problems.push(
                    path,
                    format!("{key}: unknown model {model:?} (not in models.yaml)"),
                );
            }
            used.insert(model.clone());
        }
        for name in used.iter().flat_map(|m| team.models.with_fallback(m)) {
            match team.models.entry(name).map(|e| e.price) {
                Some(Some(p)) => {
                    prices.insert(name.to_owned(), ModelPrice::new(p.input, p.output));
                }
                Some(None) => problems.push(
                    &team.models_path,
                    format!(
                        "models.{name}.price: is required, because an experiment uses the model"
                    ),
                ),
                None => {}
            }
        }
        problems.into_result()?;
        Ok(Self {
            name,
            agent,
            agent_dir: agent_dir.to_path_buf(),
            limits: DeployFile::load(agent_dir)?.limits,
            file,
            set,
            judge,
            simulator,
            prices,
            variants,
        })
    }

    /// How many conversations it will run.
    pub fn runs(&self) -> usize {
        self.set.cases.len() * self.variants.len() * self.file.runs as usize
    }

    pub fn max_cost_usd(&self) -> f64 {
        self.file.max_cost_usd
    }

    /// Runs every variant and stores the report and its run record in `out`.
    pub async fn run(&self, team: &Team, out: &Path) -> Result<Outcome, Error> {
        std::fs::create_dir_all(out).map_err(|e| Error::runtime(Problem::new(out, e)))?;
        let store = ReportStore::open(&out.to_string_lossy()).map_err(Error::runtime)?;
        let meter = Arc::new(CostMeter::new(self.file.max_cost_usd, self.prices.clone()));
        let (commit, dirty) = git_state(&self.agent_dir);
        let inputs_sha256 = hash_inputs(&self.agent_dir, team)?;

        let mut agents: BTreeMap<&str, Arc<dyn Agent>> = BTreeMap::new();
        let mut variants = Vec::new();
        for ((options, _), entry) in self.variants.iter().zip(&self.file.variants) {
            let options = LoadOptions {
                stand_ins: false,
                meter: Some(meter.clone()),
                ..options.clone()
            };
            let bundle = AgentBundle::load(&self.agent_dir, team, &options).await?;
            agents.insert(&entry.name, bundle.agent);
            let mut v = match &entry.prompt {
                Some(p) => Variant::prompt(&entry.name, Selector::Version(p.version)),
                None => Variant::new(&entry.name),
            };
            if let Some(m) = &entry.model {
                v = v.with_model(m);
            }
            variants.push(v);
        }

        let model_options = ModelOptions {
            max_output_tokens: self.limits.max_output_tokens_per_call,
            meter: Some(meter.clone()),
            stand_ins: false,
        };
        let build = |name| team.models.build(name, &model_options);
        let judge = build(&self.judge).await.map_err(Error::Runtime)?;
        let simulator = build(&self.simulator).await.map_err(Error::Runtime)?;
        let turns = self.set.cases.iter().map(|c| match &c.simulation {
            Some(s) => s.max_turns,
            None => u32::try_from(c.turns.len()).unwrap_or(u32::MAX),
        });
        let evaluator = Evaluator::new(judge)
            .user_simulator(simulator)
            .runs_per_case(self.file.runs)
            .run_timeout(
                self.limits
                    .run_timeout()
                    .saturating_mul(turns.max().unwrap_or(1)),
            )
            .plugin_config(PluginConfig {
                plugins: vec![limits::plugin(
                    &self.limits,
                    false,
                    Metrics::new(&self.agent),
                )],
                ..Default::default()
            });
        let report = run_experiment(&self.name, &evaluator, &self.set, &variants, |v| {
            agents
                .get(v.name())
                .cloned()
                .ok_or_else(|| format!("no variant {:?}", v.name()))
        })
        .await
        .map_err(Error::runtime)?;

        let stored = store
            .put_experiment(&report)
            .await
            .map_err(Error::runtime)?;
        let record = RunRecord {
            report: stored.clone(),
            experiment: self.name.clone(),
            agent: self.agent.clone(),
            inputs_sha256,
            git_commit: commit,
            git_dirty: dirty,
            runner_version: env!("CARGO_PKG_VERSION").to_owned(),
            total_cost_usd: meter.total_usd(),
            cost_cap_reached: meter.reached(),
            variants: self.variants.iter().map(|(_, r)| r.clone()).collect(),
        };
        let runs = out.join("runs");
        std::fs::create_dir_all(&runs).map_err(Error::runtime)?;
        let text = serde_json::to_string_pretty(&record).map_err(Error::runtime)?;
        std::fs::write(runs.join(&stored), text).map_err(Error::runtime)?;
        Ok(Outcome { report, record })
    }
}

fn variant_options(agent_dir: &Path, v: &VariantEntry) -> Result<LoadOptions, Problem> {
    let mut options = LoadOptions::new(EndpointKind::Test);
    options.stand_ins = true;
    if let Some(file) = &v.agent {
        options.file.clone_from(file);
    }
    options.root_model.clone_from(&v.model);
    if let Some(p) = &v.prompt {
        let path = agent_dir.join(&options.file);
        let name = match &p.name {
            Some(n) => n.clone(),
            None => RootHeader::load(&path)?.instruction_prompt.ok_or_else(|| {
                Problem::new(
                    &path,
                    "prompt.name: is required, because the root agent has no instruction_prompt",
                )
            })?,
        };
        options.prompt = Some((name, p.version));
    }
    Ok(options)
}

fn model_records(team: &Team, used: &BTreeSet<String>) -> BTreeMap<String, ModelRecord> {
    used.iter()
        .flat_map(|m| team.models.with_fallback(m))
        .filter_map(|name| {
            let e = team.models.entry(name)?;
            let record = ModelRecord {
                provider: e.provider.as_str().to_owned(),
                model: e.model.clone(),
            };
            Some((name.to_owned(), record))
        })
        .collect()
}

/// The commit and whether there are uncommitted changes; `None` outside a Git checkout.
fn git_state(dir: &Path) -> (Option<String>, Option<bool>) {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    (
        git(&["rev-parse", "HEAD"]),
        git(&["status", "--porcelain"]).map(|s| !s.is_empty()),
    )
}

/// Hashes names, lengths and contents, so that moving bytes between files changes the result.
fn hash_inputs(agent_dir: &Path, team: &Team) -> Result<String, Error> {
    let mut files = BTreeMap::new();
    collect_files(agent_dir, Path::new("agent"), &mut files)?;
    files.insert(PathBuf::from("models.yaml"), team.models_path.clone());
    files.insert(PathBuf::from("tools.yaml"), team.tools_path.clone());
    let tools_dir = dir_of(&team.tools_path);
    for spec in team.tools.specs() {
        let name = spec.strip_prefix(tools_dir).unwrap_or(&spec);
        files.insert(Path::new("tools").join(name), spec.clone());
    }
    let mut hash = Sha256::new();
    for (name, path) in files {
        let content = std::fs::read(&path).map_err(|e| Error::runtime(Problem::new(&path, e)))?;
        let name = name.to_string_lossy();
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        hash.update((content.len() as u64).to_be_bytes());
        hash.update(&content);
    }
    Ok(hex(&hash.finalize()))
}

fn collect_files(
    dir: &Path,
    name: &Path,
    out: &mut BTreeMap<PathBuf, PathBuf>,
) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::runtime(Problem::new(dir, e)))? {
        let entry = entry.map_err(Error::runtime)?;
        let (path, name) = (entry.path(), name.join(entry.file_name()));
        if path.is_dir() {
            collect_files(&path, &name, out)?;
        } else {
            out.insert(name, path);
        }
    }
    Ok(())
}
````

`load` builds every variant with stand-ins, so a mistake is found before any model call. `run` builds them again with real models that share one cost meter.

- [ ] **Step 3: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 52 passed.

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "feat(runtime): compare variants of an agent"
```

### Task 5: Validation, chat and the `runner` binary

**Implements:** R10, R13, R15, R20, R22, R25, R30

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/runner/Cargo.toml`
- Create: `crates/runner/src/main.rs`
- Create: `crates/runtime/src/chat.rs`
- Create: `crates/runtime/src/commands.rs`
- Modify: `crates/runtime/src/lib.rs`
- Create: `crates/runtime/src/validate.rs`
- Test: `crates/runner/tests/process.rs`

**Interfaces:**
- Consumes: `ExperimentPlan` (Task 4); `serve`, `ServeConfig`, `sessions`, `telemetry` (Task 3); `AgentBundle`, `Team`, `config_problem` (Task 2).
- Produces: `validate(team: Result<Team, Error>, agents: &[PathBuf]) -> Result<(), Error>`; `Chat::{new(&bundle), send(text) -> Result<String, Error>}`; `commands::{load_team(models, tools), serve_local(team, dir, endpoints, addr), serve_platform(team, dir, endpoints, platform), experiment(team, dir, name, out) -> Result<u8, Error>, EXIT_COST_CAP}`; the `runner` binary.

- [ ] **Step 1: Write the failing test**

Create `crates/runner/Cargo.toml` with:

````toml
[package]
name = "runner"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
runtime.workspace = true
clap.workspace = true
tokio.workspace = true

[dev-dependencies]
reqwest = { workspace = true, features = ["json", "stream"] }
serde_json.workspace = true
tempfile.workspace = true
````

Create `crates/runner/tests/process.rs` with:

````rust
//! The `runner` binary: startup checks, signals, logs and traces.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn team(replies: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    std::fs::create_dir(dir.path().join("bot")).unwrap();
    write(
        "models.yaml",
        &format!("models:\n  main: {{provider: fake, model: f, replies: [{replies}]}}\n"),
    );
    write("tools.yaml", "tools: {}\n");
    write(
        "bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Hi.\n",
    );
    dir
}

fn runner(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_runner"));
    c.current_dir(dir)
        .args([
            "serve",
            "--agent",
            "bot",
            "--models",
            "models.yaml",
            "--tools",
            "tools.yaml",
        ])
        .args(args)
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

#[test]
fn an_unsafe_or_incomplete_setup_does_not_start() {
    let dir = team("");
    let auth =
        "auth: {type: google_oidc, audience: a, allowed_service_accounts: [x@example.com]}\n";
    let sessions = "sessions: {url_env: TEST_DB}\n";
    for (name, text) in [
        ("no-auth.yaml", sessions.to_owned()),
        ("no-sessions.yaml", auth.to_owned()),
        ("full.yaml", format!("{auth}{sessions}")),
    ] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let db = Some("postgres://127.0.0.1:1/x");
    for (args, db, want) in [
        (&[][..], db, "--platform"),
        (&["--platform", "no-auth.yaml"], db, "auth: is required"),
        (
            &["--platform", "no-sessions.yaml"],
            db,
            "sessions: is required",
        ),
        (&["--platform", "full.yaml"], None, "TEST_DB is not set"),
        (&["--platform", "full.yaml"], db, "\"main\" is fake"),
        (&["--local", "--listen", "0.0.0.0:8080"], db, "loopback"),
    ] {
        let mut c = runner(dir.path(), args);
        c.env_remove("TEST_DB");
        if let Some(url) = db {
            c.env("TEST_DB", url);
        }
        let out = c.output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
    }
}

/// Accepts OTLP posts and sends each request's path and body.
fn collector() -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while let Some(request) = read_request(&stream) {
                    // Record it first: the runner exits once its last post is answered.
                    let _ = tx.send(request);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
                }
            });
        }
    });
    (url, rx)
}

fn read_request(mut s: &TcpStream) -> Option<(String, Vec<u8>)> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap().to_lowercase();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    s.read_exact(&mut body).ok()?;
    Some((head.split(' ').nth(1).unwrap().to_owned(), body))
}

/// An address that was free a moment ago.
fn free_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

async fn ready(addr: &str) -> u16 {
    let r = reqwest::get(format!("http://{addr}/readyz")).await;
    r.map(|r| r.status().as_u16()).unwrap_or(0)
}

/// Waits until the runner serves, then creates session `s` of user `u`.
async fn open_session(addr: &str) {
    let started = Instant::now();
    while ready(addr).await != 200 {
        assert!(started.elapsed() < Duration::from_secs(20), "not ready");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let create = reqwest::Client::new()
        .post(format!("http://{addr}/apps/bot/users/u/sessions/s"))
        .json(&json!({}));
    assert_eq!(create.send().await.unwrap().status(), 200);
}

fn message(text: &str) -> Value {
    json!({
        "appName": "bot", "userId": "u", "sessionId": "s",
        "newMessage": {"role": "user", "parts": [{"text": text}]}
    })
}

/// Sends SIGTERM.
fn terminate(child: &Running) {
    let killed = Command::new("kill")
        .args(["-TERM", &child.0.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
}

/// The log until the runner exits.
fn logs(child: &mut Running) -> String {
    let mut logs = String::new();
    let mut out = child.0.stdout.take().unwrap();
    out.read_to_string(&mut logs).unwrap();
    assert_eq!(child.0.wait().unwrap().code(), Some(0), "{logs}");
    logs
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[tokio::test]
async fn sigterm_drains_flushes_and_exits_cleanly() {
    let dir = team("{text: a slow answer, delay_ms: 1500}");
    let addr = free_addr();
    let (otlp, posts) = collector();
    let child = runner(dir.path(), &["--local", "--listen", &addr])
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", otlp)
        .env("GIT_SHA", "abc123")
        .env("BUILD_ID", "build-7")
        .spawn()
        .unwrap();
    let mut child = Running(child);
    open_session(&addr).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run_sse"))
        .bearer_auth("secret-token")
        .json(&message("private-question"))
        .send()
        .await
        .unwrap();
    terminate(&child);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ready(&addr).await, 503);
    assert!(run.text().await.unwrap().contains("a slow answer"));

    let logs = logs(&mut child);
    let lines: Vec<Value> = logs
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect();
    let line = lines
        .iter()
        .find(|l| l["message"] == "run finished")
        .unwrap_or_else(|| panic!("{logs}"));
    assert_eq!(
        (&line["agent"], &line["outcome"]),
        (&json!("bot"), &json!("ok"))
    );
    assert_eq!(
        (&line["git_sha"], &line["build_id"]),
        (&json!("abc123"), &json!("build-7"))
    );
    assert_eq!(line["trace_id"].as_str().map(str::len), Some(32), "{line}");
    for secret in ["private-question", "a slow answer", "secret-token"] {
        assert!(!logs.contains(secret), "{logs}");
    }

    let has = |body: &[u8], text: &str| body.windows(text.len()).any(|w| w == text.as_bytes());
    let posts: Vec<_> = posts.try_iter().collect();
    let sent = |path: &str, text: &str| posts.iter().any(|(p, b)| p == path && has(b, text));
    assert!(sent("/v1/traces", "invoke_agent bot"));
    for metric in [
        "agent.runs",
        "agent.run.duration",
        "gen_ai.client.token.usage",
    ] {
        assert!(sent("/v1/metrics", metric), "{metric}");
    }
}

#[tokio::test]
async fn a_failed_tool_call_is_logged_without_its_arguments() {
    let dir = team("");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    // The first model fails and quotes the request, so its fallback answers.
    write(
        "models.yaml",
        "models:\n  main: {provider: fake, model: f, fallback: other, replies: [{error: {code: 429, message: private-argument}}]}\n  other: {provider: fake, model: g, replies: [{call: {name: lookup_order, args: {order_id: private-argument}}}, {text: sorry}]}\n",
    );
    write(
        "tools.yaml",
        &format!(
            "tools:\n  orders: {{type: openapi, spec: spec.yaml, endpoints: {{live: 'http://{}'}}}}\n",
            free_addr()
        ),
    );
    write(
        "spec.yaml",
        "openapi: 3.0.3\ninfo: {title: Orders, version: '1'}\npaths:\n  /orders/{order_id}:\n    get:\n      operationId: lookup_order\n      parameters: [{name: order_id, in: path, required: true, schema: {type: string}}]\n      responses: {'200': {description: The order.}}\n",
    );
    write(
        "bot/agent.yaml",
        "name: bot\nmodel: main\ninstruction: Hi.\ntools: [{name: RemoteTool, args: {endpoint: orders}}]\n",
    );
    let addr = free_addr();
    let child = runner(dir.path(), &["--local", "--listen", &addr])
        .spawn()
        .unwrap();
    let mut child = Running(child);
    open_session(&addr).await;
    let run = reqwest::Client::new()
        .post(format!("http://{addr}/run"))
        .json(&message("x"));
    let body = run.send().await.unwrap().text().await.unwrap();
    assert!(
        body.contains("private-argument") && body.contains("sorry"),
        "{body}"
    );
    terminate(&child);
    let logs = logs(&mut child);
    for level in ["WARN", "ERROR"] {
        assert!(logs.contains(&format!(r#""level":"{level}""#)), "{logs}");
    }
    assert!(!logs.contains("private-argument"), "{logs}");
}
````

In `Cargo.toml`, make two edits by hand (a patch would not match the pinned commit):

```toml
members = ["crates/runner", "crates/runtime"]
```

and, as the first entry under `[workspace.dependencies]`:

```toml
runtime = { path = "crates/runtime" }
```

Run: `cargo test -p runner`
Expected: FAIL to compile: `environment variable `CARGO_BIN_EXE_runner` not defined`, because `src/main.rs` does not exist.

- [ ] **Step 2: Write validation, chat and the shared commands**

Replace `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod agent;
pub mod chat;
pub mod commands;
pub mod config;
pub mod cost;
pub mod error;
pub mod experiment;
pub mod limits;
pub mod metrics;
pub mod models;
pub mod serve;
pub mod sessions;
pub mod telemetry;
pub mod tools;
pub mod validate;
mod yaml_error;

pub use error::{Error, Problem, Problems};
````

Create `crates/runtime/src/validate.rs` with:

````rust
//! Checks an agent folder without contacting a model or a tool.

use std::path::{Path, PathBuf};

use gadk_configurable::Registry;
use gadk_eval::EvalSet;

use crate::agent::{AgentBundle, LoadOptions, Team, config_problem};
use crate::config::{DeployFile, ExperimentFile, PromptDoc, read_yaml};
use crate::error::{Error, Problem, Problems};
use crate::experiment::ExperimentPlan;
use crate::tools::{ALLOWED_TOOLS, EndpointKind};

/// Prompts must fit in one Kubernetes ConfigMap.
const MAX_PROMPT_BYTES: u64 = 900 * 1024;

/// First checks every file on its own; then, if all are good, that they fit together. `team` is
/// the result of loading the team files, whose problems are reported with the others.
pub async fn validate(team: Result<Team, Error>, agents: &[PathBuf]) -> Result<(), Error> {
    let mut problems = Problems::default();
    let team = collect(&mut problems, team)?;
    for dir in agents {
        check_files(dir, &mut problems)?;
    }
    if let Some(team) = team
        && problems.0.is_empty()
    {
        for dir in agents {
            check_loading(dir, &team, &mut problems).await?;
        }
    }
    problems.into_result()
}

fn check_files(dir: &Path, problems: &mut Problems) -> Result<(), Error> {
    if !dir.join("agent.yaml").is_file() {
        problems.push(dir.join("agent.yaml"), "no such file");
    }
    let registry = Registry::builder()
        .allowed_tools(ALLOWED_TOOLS)
        .strict(true)
        .build();
    for path in agent_files(dir)? {
        problems.check(
            registry
                .check_file(&path)
                .map_err(|e| config_problem(&path, &e)),
        );
    }
    problems.check(DeployFile::load(dir));
    check_prompts(dir, problems)?;
    for path in yaml_files(&dir.join("evals"))? {
        problems.check(EvalSet::load(&path).map_err(|e| Problem::new(&path, e)));
    }
    for path in yaml_files(&dir.join("experiments"))? {
        problems.check(ExperimentFile::load(&path));
    }
    Ok(())
}

async fn check_loading(dir: &Path, team: &Team, problems: &mut Problems) -> Result<(), Error> {
    let options = LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(EndpointKind::Live)
    };
    collect(problems, AgentBundle::load(dir, team, &options).await)?;
    for path in yaml_files(&dir.join("experiments"))? {
        collect(problems, ExperimentPlan::load(dir, team, &path).await)?;
    }
    Ok(())
}

/// Records invalid input and passes on any other failure.
fn collect<T>(problems: &mut Problems, result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(Error::Invalid(p)) => {
            for problem in p.0 {
                if !problems.0.contains(&problem) {
                    problems.0.push(problem);
                }
            }
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn check_prompts(dir: &Path, problems: &mut Problems) -> Result<(), Error> {
    let mut total = 0;
    for path in yaml_files(&dir.join("prompts"))? {
        total += std::fs::metadata(&path).map_err(Error::runtime)?.len();
        let doc = problems.check(read_yaml::<PromptDoc>(&path));
        if let Some(doc) = doc
            && path.file_stem().is_none_or(|s| *s != *doc.name)
        {
            problems.push(&path, "name: must match the file name");
        }
    }
    if total >= MAX_PROMPT_BYTES {
        problems.push(
            dir.join("prompts"),
            "the files must total less than 900 KiB",
        );
    }
    Ok(())
}

/// The YAML files directly in `dir`, sorted; none when there is no such directory.
fn yaml_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(Error::runtime)? {
        let path = entry.map_err(Error::runtime)?.path();
        if path.extension().is_some_and(|e| e == "yaml") && path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// The agent files: every YAML file but `deploy.yaml` and those in the other known folders.
fn agent_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut out = yaml_files(dir)?;
    out.retain(|p| p.file_name().is_none_or(|n| n != "deploy.yaml"));
    for entry in std::fs::read_dir(dir).map_err(Error::runtime)? {
        let path = entry.map_err(Error::runtime)?.path();
        let known = ["prompts", "evals", "experiments"];
        if path.is_dir() && !known.iter().any(|k| path.ends_with(k)) {
            out.extend(agent_files(&path)?);
        }
    }
    Ok(out)
}
````

Create `crates/runtime/src/chat.rs` with:

````rust
//! Talks to an agent without a server.

use futures::StreamExt as _;
use gadk_agent::RunConfig;
use gadk_engine::runner::{PluginConfig, RunOptions, Runner, RunnerConfig};
use gadk_genai::Content;

use crate::agent::AgentBundle;
use crate::error::Error;
use crate::limits::{self, limit_message};
use crate::metrics::Metrics;

const USER: &str = "local";

/// One conversation, kept in memory.
pub struct Chat {
    runner: Runner,
    limits: crate::config::Limits,
    session: String,
}

impl Chat {
    pub fn new(bundle: &AgentBundle) -> Result<Self, Error> {
        let name = bundle.agent.name().to_owned();
        let runner = Runner::new(RunnerConfig {
            app_name: name.clone(),
            agent: bundle.agent.clone(),
            session_service: crate::sessions::in_memory(),
            artifact_service: None,
            memory_service: None,
            plugin_config: PluginConfig {
                plugins: vec![limits::plugin(&bundle.limits, true, Metrics::new(&name))],
                ..Default::default()
            },
            auto_create_session: true,
            platform: Default::default(),
            compaction: None,
        })
        .map_err(Error::runtime)?;
        Ok(Self {
            runner,
            limits: bundle.limits.clone(),
            session: "chat".to_owned(),
        })
    }

    /// Sends one message and returns the agent's text.
    pub async fn send(&self, text: &str) -> Result<String, Error> {
        let mut events = self.runner.run(
            USER,
            &self.session,
            Some(Content::from_text(text, gadk_genai::ROLE_USER)),
            RunConfig::default(),
            RunOptions::default(),
        );
        let run = async {
            let mut out = String::new();
            while let Some(event) = events.next().await {
                let response = event.map_err(Error::runtime)?.response;
                if response.partial {
                    continue;
                }
                for part in response.content.iter().flat_map(|c| &c.parts) {
                    if !part.thought {
                        out.push_str(&part.text);
                    }
                }
            }
            Ok(out)
        };
        let deadline = self.limits.run_timeout();
        tokio::time::timeout(deadline, run)
            .await
            .unwrap_or_else(|_| {
                Err(Error::Runtime(limit_message(
                    "run_timeout_seconds",
                    deadline.as_secs(),
                )))
            })
    }
}
````

Create `crates/runtime/src/commands.rs` with:

````rust
//! What `runner` and `lab` both do.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gadk_platform::env::{EnvProvider, ProcessEnv};
use gadk_prompts::DEFAULT_REFRESH_INTERVAL;
use gadk_server::authn::{GoogleOidcConfig, google_oidc};
use gadk_server::lifecycle::shutdown_signal;
use tokio::net::TcpListener;

use crate::agent::{AgentBundle, LoadOptions, Team};
use crate::config::{AuthType, PlatformFile, Provider, read_yaml};
use crate::error::Error;
use crate::experiment::ExperimentPlan;
use crate::serve::{ServeConfig, serve};
use crate::tools::EndpointKind;
use crate::{sessions, telemetry};

/// The exit code of an experiment stopped by its cost cap.
pub const EXIT_COST_CAP: u8 = 3;

pub fn load_team(models: &Path, tools: &Path) -> Result<Team, Error> {
    Team::load(models, tools, Arc::new(ProcessEnv))
}

/// Serves on a loopback address without authentication or stored sessions.
pub async fn serve_local(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    addr: SocketAddr,
) -> Result<(), Error> {
    if !addr.ip().is_loopback() {
        return Err(Error::Setup(format!(
            "local mode has no authentication, so it listens only on a loopback address, not {addr}"
        )));
    }
    start(team, agent_dir, endpoints, addr, ServeConfig::local()).await
}

/// Serves as `platform.yaml` says.
pub async fn serve_platform(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    platform: &Path,
) -> Result<(), Error> {
    let file: PlatformFile = read_yaml(platform)?;
    let missing = |what: &str| Error::Setup(format!("{}: {what}", platform.display()));
    let auth = file
        .auth
        .ok_or_else(|| missing("auth: is required outside local mode"))?;
    let url_env = file
        .sessions
        .ok_or_else(|| missing("sessions: is required outside local mode"))?
        .url_env;
    let url = ProcessEnv
        .var(&url_env)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| missing(&format!("environment variable {url_env} is not set")))?;
    refuse_fake_models(team, agent_dir, endpoints).await?;
    let authenticator = match auth.kind {
        AuthType::GoogleOidc => google_oidc(GoogleOidcConfig {
            audience: auth.audience,
            allowed_service_accounts: auth.allowed_service_accounts,
        })
        .map_err(|e| missing(&format!("auth: {e}")))?,
    };
    let cfg = ServeConfig {
        sessions: sessions::postgres(&url).await?,
        authenticator: Some(authenticator),
        act_as_users: auth.act_as_users,
        drain_delay: Duration::from_secs(file.drain_delay_seconds),
        drain_timeout: Duration::from_secs(file.drain_timeout_seconds),
    };
    start(team, agent_dir, endpoints, file.listen, cfg).await
}

async fn refuse_fake_models(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
) -> Result<(), Error> {
    let options = LoadOptions {
        stand_ins: true,
        ..LoadOptions::new(endpoints)
    };
    let bundle = AgentBundle::load(agent_dir, team, &options).await?;
    for name in bundle
        .models
        .iter()
        .flat_map(|m| team.models.with_fallback(m))
    {
        if team
            .models
            .entry(name)
            .is_some_and(|e| e.provider == Provider::Fake)
        {
            return Err(Error::Setup(format!(
                "model {name:?} is fake; fake models are served only in local mode"
            )));
        }
    }
    Ok(())
}

async fn start(
    team: &Team,
    agent_dir: &Path,
    endpoints: EndpointKind,
    addr: SocketAddr,
    cfg: ServeConfig,
) -> Result<(), Error> {
    let header = crate::agent::RootHeader::load(&agent_dir.join("agent.yaml"))?;
    let providers = telemetry::init(&header.name).await?;
    let shutdown = shutdown_signal();
    let options = LoadOptions {
        prompt_refresh: DEFAULT_REFRESH_INTERVAL,
        ..LoadOptions::new(endpoints)
    };
    let bundle = AgentBundle::load(agent_dir, team, &options).await?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| Error::Setup(format!("listening on {addr}: {e}")))?;
    let served = serve(listener, &bundle, cfg, shutdown).await;
    telemetry::shutdown(&providers).await;
    served
}

/// Runs an experiment, printing what it will do and what came out. Returns the exit code.
pub async fn experiment(
    team: &Team,
    agent_dir: &Path,
    name: &str,
    out: &Path,
) -> Result<u8, Error> {
    let path = agent_dir.join("experiments").join(format!("{name}.yaml"));
    let plan = ExperimentPlan::load(agent_dir, team, &path).await?;
    println!(
        "{} runs, at most ${} in model calls",
        plan.runs(),
        plan.max_cost_usd()
    );
    let outcome = plan.run(team, out).await?;
    println!("{}", outcome.report.summary().trim_end());
    println!("cost: ${:.4}", outcome.record.total_cost_usd);
    println!(
        "report: {}",
        out.join("experiments")
            .join(&outcome.record.report)
            .display()
    );
    if outcome.record.cost_cap_reached {
        eprintln!("stopped: the cost reached max_cost_usd, so the report is partial");
        return Ok(EXIT_COST_CAP);
    }
    Ok(0)
}
````



- [ ] **Step 3: Write the binary**

Create `crates/runner/src/main.rs` with:

````rust
//! Runs one agent in a container: `serve`, `validate` and `experiment`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use runtime::Error;
use runtime::commands;
use runtime::tools::EndpointKind;
use runtime::validate::validate;

#[derive(Parser)]
#[command(name = "runner", version, about = "Runs one agent")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Files {
    /// The agent folder.
    #[arg(long)]
    agent: PathBuf,
    /// The models file.
    #[arg(long)]
    models: PathBuf,
    /// The tools file.
    #[arg(long)]
    tools: PathBuf,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the agent over HTTP.
    Serve {
        #[command(flatten)]
        files: Files,
        /// The platform file; required without --local.
        #[arg(long, required_unless_present = "local")]
        platform: Option<PathBuf>,
        /// No authentication, sessions in memory, loopback only; ignores --platform.
        #[arg(long)]
        local: bool,
        /// The address in local mode.
        #[arg(long, requires = "local", default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Use the tools' test endpoints.
        #[arg(long)]
        test_tools: bool,
    },
    /// Check the agent without contacting a model or a tool.
    Validate {
        #[command(flatten)]
        files: Files,
    },
    /// Compare variants of the agent.
    Experiment {
        #[command(flatten)]
        files: Files,
        /// The experiment: a file name in `experiments/`, without `.yaml`.
        #[arg(long)]
        name: String,
        /// Where to store the report.
        #[arg(long)]
        out: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    // clap exits with 2 on bad arguments; here that is invalid input, so 1.
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let _ = e.print();
        std::process::exit(i32::from(e.use_stderr()))
    });
    match run(cli.command).await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(e.exit_code())
        }
    }
}

async fn run(command: Command) -> Result<u8, Error> {
    match command {
        Command::Serve {
            files,
            platform,
            local,
            listen,
            test_tools,
        } => {
            let team = commands::load_team(&files.models, &files.tools)?;
            let endpoints = if test_tools {
                EndpointKind::Test
            } else {
                EndpointKind::Live
            };
            match platform {
                Some(p) if !local => {
                    commands::serve_platform(&team, &files.agent, endpoints, &p).await?;
                }
                _ => commands::serve_local(&team, &files.agent, endpoints, listen).await?,
            }
            Ok(0)
        }
        Command::Validate { files } => {
            let team = commands::load_team(&files.models, &files.tools);
            validate(team, std::slice::from_ref(&files.agent)).await?;
            println!("{}: ok", files.agent.display());
            Ok(0)
        }
        Command::Experiment { files, name, out } => {
            let team = commands::load_team(&files.models, &files.tools)?;
            commands::experiment(&team, &files.agent, &name, &out).await
        }
    }
}
````



- [ ] **Step 4: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 55 passed.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(runner): serve, validate and run experiments"
```

### Task 6: The `lab` command

**Implements:** R10, R11, R25, R26, R29 to R31

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/lab/Cargo.toml`
- Create: `crates/lab/src/main.rs`
- Create: `crates/lab/src/new.rs`
- Create: `crates/lab/templates/agent.yaml`
- Create: `crates/lab/templates/first.yaml`
- Create: `crates/lab/templates/models.yaml`
- Create: `crates/lab/templates/smoke.yaml`
- Create: `crates/lab/templates/tools.yaml`
- Test: `crates/lab/tests/cli.rs`

**Interfaces:**
- Consumes: `commands`, `Chat`, `validate` (Task 5); `AgentBundle`, `LoadOptions`, `Team` (Task 2). From gadk: `FileStore`.
- Produces: the `lab` binary: `new`, `validate`, `run`, `serve`, `experiment`, `prompt save`.

- [ ] **Step 1: Write the failing test**

Create `crates/lab/Cargo.toml` with:

````toml
[package]
name = "lab"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
runtime.workspace = true
clap.workspace = true
tokio.workspace = true
gadk-prompts.workspace = true

[dev-dependencies]
serde_json.workspace = true
tempfile.workspace = true
````

Create `crates/lab/tests/cli.rs` with:

````rust
//! `lab` as a researcher runs it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};

struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn lab(dir: &Path, args: &[&str], input: &str) -> Ran {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lab"))
        .args(args)
        .current_dir(dir)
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
    assert_eq!(ok(p, &["validate"]), "my-bot: ok\n");
    let out = ok(p, &["experiment", "my-bot", "first"]);
    assert!(
        out.starts_with("2 runs, at most $1 in model calls\n"),
        "{out}"
    );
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
    let mut child = Command::new(env!("CARGO_BIN_EXE_lab"))
        .args(["experiment", "my-bot", "first"])
        .current_dir(dir.path())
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
    assert_eq!(line, "2 runs, at most $1 in model calls\n");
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
````

In `Cargo.toml`, make one edit by hand (a patch would not match the pinned commit):

```toml
members = ["crates/lab", "crates/runner", "crates/runtime"]
```

Run: `cargo test -p lab`
Expected: FAIL to compile: `environment variable `CARGO_BIN_EXE_lab` not defined`, because `src/main.rs` does not exist.

- [ ] **Step 2: Write the templates**

Create `crates/lab/templates/agent.yaml` with:

````yaml
name: {{name}}
description: Describe what this agent does.
model: {{model}}
# The `production` version of prompts/main.yaml. Add versions with `lab prompt save`.
instruction_prompt: main
````

Create `crates/lab/templates/first.yaml` with:

````yaml
# Compares the prompt in production with version 2.
set: ../evals/smoke.yaml
runs: 1
max_cost_usd: 1
variants:
  - { name: current }
  - { name: new-prompt, prompt: { version: 2 } }
````

Create `crates/lab/templates/models.yaml` with:

````yaml
# The models agents may use, by name. Prices are USD per million tokens.
models:
  # Answers from a script, so you can try everything without a cloud account.
  demo:
    provider: fake
    model: demo
    price: { input: 1, output: 1 }
    replies:
      - text: Hello! How can I help?
  # A real model. Uses Application Default Credentials and GOOGLE_CLOUD_PROJECT.
  # Check the current price before you rely on it.
  # default-fast:
  #   provider: gemini_vertex
  #   model: gemini-3.8-flash
  #   location: us
  #   price: { input: 0.10, output: 0.40 }
````

Create `crates/lab/templates/smoke.yaml` with:

````yaml
name: smoke
cases:
  - id: greeting
    turns: ["Hello"]
    expect:
      - regex: "\\S"
````

Create `crates/lab/templates/tools.yaml` with:

````yaml
# The remote tools agents may use, by name. Experiments use the `test` endpoint.
# tools:
#   orders:
#     type: mcp
#     endpoints: { live: https://orders.example/mcp, test: https://orders-test.example/mcp }
#     auth: { bearer_env: ORDERS_TOKEN }
tools: {}
````



- [ ] **Step 3: Write the command**

Create `crates/lab/src/new.rs` with:

````rust
//! `lab new`.

use std::path::Path;

use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use runtime::Error;
use runtime::config::{ModelsFile, Provider};

const PROMPTS: [&str; 2] = [
    "You are a helpful assistant.\n",
    "You are a helpful assistant. Answer in one sentence.\n",
];

/// Lowercase letters, digits and `-`, starting with a letter: also valid in Kubernetes names.
pub fn is_agent_name(name: &str) -> bool {
    name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Creates `agents/<agent>` in `root`, and the team files when there are none.
pub async fn create(root: &Path, agent: &str) -> Result<(), Error> {
    if !is_agent_name(agent) {
        return Err(Error::Setup(format!(
            "agent name {agent:?} must be lowercase letters, digits and '-', start with a letter and have at most 40 characters"
        )));
    }
    let dir = root.join("agents").join(agent);
    if dir.exists() {
        return Err(Error::Setup(format!("{} already exists", dir.display())));
    }
    let models = root.join("models.yaml");
    write_if_absent(&models, include_str!("../templates/models.yaml"))?;
    write_if_absent(
        &root.join("tools.yaml"),
        include_str!("../templates/tools.yaml"),
    )?;
    let models = ModelsFile::load(&models).map_err(Error::Invalid)?.models;
    // The example experiment must cost nothing, and it needs a price.
    let model = models
        .iter()
        .find(|(_, m)| m.provider == Provider::Fake && m.price.is_some())
        .map(|(name, _)| name.as_str())
        .ok_or_else(|| {
            Error::Setup(
                "models.yaml has no model with `provider: fake` and a `price`; add one, for example:\n  \
                 demo: { provider: fake, model: demo, price: { input: 1, output: 1 } }"
                    .to_owned(),
            )
        })?;

    let text = include_str!("../templates/agent.yaml")
        .replace("{{name}}", &agent.replace('-', "_"))
        .replace("{{model}}", model);
    write_if_absent(&dir.join("agent.yaml"), &text)?;
    write_if_absent(
        &dir.join("evals/smoke.yaml"),
        include_str!("../templates/smoke.yaml"),
    )?;
    write_if_absent(
        &dir.join("experiments/first.yaml"),
        include_str!("../templates/first.yaml"),
    )?;

    let prompts = dir.join("prompts");
    std::fs::create_dir_all(&prompts).map_err(Error::runtime)?;
    let store = FileStore::new(prompts);
    for text in PROMPTS {
        let new = NewVersion {
            name: "main".to_owned(),
            template: text.to_owned(),
            config: None,
            author: String::new(),
            message: String::new(),
        };
        store.create_version(new).await.map_err(Error::runtime)?;
    }
    store
        .set_label("main", &Label::production(), 1, None)
        .await
        .map_err(Error::runtime)?;
    println!("created {}", dir.display());
    println!("try: lab run {agent} hello");
    Ok(())
}

pub fn write_if_absent(path: &Path, text: &str) -> Result<(), Error> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(Error::runtime)?;
    }
    std::fs::write(path, text).map_err(Error::runtime)
}
````

Create `crates/lab/src/main.rs` with:

````rust
//! `lab`: create, check, try, compare and serve agents from a team folder.

mod new;

use std::io::{IsTerminal as _, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use gadk_prompts::{FileStore, Label, NewVersion, PromptStore as _};
use runtime::agent::{AgentBundle, LoadOptions};
use runtime::chat::Chat;
use runtime::tools::EndpointKind;
use runtime::validate::validate;
use runtime::{Error, commands};
use tokio::io::{AsyncBufReadExt as _, BufReader};

#[derive(Parser)]
#[command(name = "lab", version, about = "Build and compare agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create an agent folder.
    New { agent: String },
    /// Check one agent, or all of them.
    Validate { agent: Option<String> },
    /// Send one message, or chat until end of input.
    Run {
        agent: String,
        message: Option<String>,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
    },
    /// Serve an agent on this machine.
    Serve {
        agent: String,
        /// Use the tools' live endpoints instead of their test endpoints.
        #[arg(long)]
        live_tools: bool,
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
    },
    /// Compare variants of an agent.
    Experiment {
        agent: String,
        name: String,
        /// Where to store the report [default: .lab/reports in the team folder].
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Manage prompts.
    Prompt {
        #[command(subcommand)]
        command: PromptCommand,
    },
}

#[derive(Subcommand)]
enum PromptCommand {
    /// Add a version of a prompt.
    Save {
        agent: String,
        prompt: String,
        /// The file with the prompt's text.
        #[arg(long)]
        file: PathBuf,
        /// Move this label to the new version, for example `production`.
        #[arg(long)]
        label: Option<String>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let _ = e.print();
        std::process::exit(i32::from(e.use_stderr()))
    });
    match run(cli.command).await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(e.exit_code())
        }
    }
}

async fn run(command: Command) -> Result<u8, Error> {
    let cwd = std::env::current_dir().map_err(Error::runtime)?;
    let root = team_root(&cwd);
    if let Command::New { agent } = &command {
        return new::create(root.as_deref().unwrap_or(&cwd), agent)
            .await
            .map(|()| 0);
    }
    let root = root.ok_or_else(|| {
        Error::Setup(
            "no models.yaml here or in a parent folder; start with `lab new <agent>`".into(),
        )
    })?;
    let team = || commands::load_team(&root.join("models.yaml"), &root.join("tools.yaml"));
    match command {
        Command::New { .. } => Ok(0),
        Command::Validate { agent } => {
            let agents = match agent {
                Some(a) => vec![a],
                None => agent_names(&root)?,
            };
            let dirs = agents
                .iter()
                .map(|a| agent_dir(&root, a))
                .collect::<Result<Vec<_>, _>>()?;
            validate(team(), &dirs).await?;
            for agent in agents {
                println!("{agent}: ok");
            }
            Ok(0)
        }
        Command::Run {
            agent,
            message,
            live_tools,
        } => {
            let options = LoadOptions::new(endpoints(live_tools));
            let bundle = AgentBundle::load(&agent_dir(&root, &agent)?, &team()?, &options).await?;
            chat(&Chat::new(&bundle)?, message).await
        }
        Command::Serve {
            agent,
            live_tools,
            listen,
        } => {
            let dir = agent_dir(&root, &agent)?;
            commands::serve_local(&team()?, &dir, endpoints(live_tools), listen).await?;
            Ok(0)
        }
        Command::Experiment { agent, name, out } => {
            let out = match out {
                Some(out) => out,
                None => {
                    // Git ignores the reports, so they do not mark the next run as changed.
                    new::write_if_absent(&root.join(".lab/.gitignore"), "*\n")?;
                    root.join(".lab/reports")
                }
            };
            commands::experiment(&team()?, &agent_dir(&root, &agent)?, &name, &out).await
        }
        Command::Prompt {
            command:
                PromptCommand::Save {
                    agent,
                    prompt,
                    file,
                    label,
                },
        } => {
            let dir = agent_dir(&root, &agent)?.join("prompts");
            save_prompt(&dir, &prompt, &file, label.as_deref()).await
        }
    }
}

fn endpoints(live: bool) -> EndpointKind {
    if live {
        EndpointKind::Live
    } else {
        EndpointKind::Test
    }
}

/// The nearest folder, upward, with a `models.yaml`.
fn team_root(from: &Path) -> Option<PathBuf> {
    from.ancestors()
        .find(|d| d.join("models.yaml").is_file())
        .map(Path::to_path_buf)
}

fn agent_dir(root: &Path, agent: &str) -> Result<PathBuf, Error> {
    let dir = root.join("agents").join(agent);
    if new::is_agent_name(agent) && dir.is_dir() {
        Ok(dir)
    } else {
        Err(Error::Setup(format!(
            "no agent {agent:?} in {}",
            root.join("agents").display()
        )))
    }
}

fn agent_names(root: &Path) -> Result<Vec<String>, Error> {
    let dir = root.join("agents");
    let mut names = Vec::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(&dir).map_err(Error::runtime)? {
            let entry = entry.map_err(Error::runtime)?;
            if entry.path().is_dir() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    if names.is_empty() {
        return Err(Error::Setup(format!("no agents in {}", dir.display())));
    }
    names.sort();
    Ok(names)
}

async fn chat(chat: &Chat, message: Option<String>) -> Result<u8, Error> {
    if let Some(m) = message {
        println!("{}", chat.send(&m).await?);
        return Ok(0);
    }
    let interactive = std::io::stdin().is_terminal();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        if interactive {
            print!("> ");
            std::io::stdout().flush().map_err(Error::runtime)?;
        }
        let Some(line) = lines.next_line().await.map_err(Error::runtime)? else {
            return Ok(0);
        };
        if !line.trim().is_empty() {
            println!("{}", chat.send(&line).await?);
        }
    }
}

async fn save_prompt(
    dir: &Path,
    prompt: &str,
    file: &Path,
    label: Option<&str>,
) -> Result<u8, Error> {
    let setup = |e: &dyn std::fmt::Display| Error::Setup(e.to_string());
    if prompt.contains('/') {
        return Err(Error::Setup(format!(
            "prompt name {prompt:?} must not contain '/'"
        )));
    }
    let label = label.map(Label::new).transpose().map_err(|e| setup(&e))?;
    let template = std::fs::read_to_string(file)
        .map_err(|e| Error::Setup(format!("{}: {e}", file.display())))?;
    std::fs::create_dir_all(dir).map_err(Error::runtime)?;
    let store = FileStore::new(dir);
    let (saved, created) = store
        .create_version_reporting(NewVersion {
            name: prompt.to_owned(),
            template,
            config: None,
            author: String::new(),
            message: String::new(),
        })
        .await
        .map_err(|e| setup(&e))?;
    let state = if created { "saved" } else { "unchanged" };
    println!("{prompt} version {} {state}", saved.version);
    if let Some(label) = label {
        store
            .set_label(prompt, &label, saved.version, None)
            .await
            .map_err(Error::runtime)?;
        println!("{} is now version {}", label.as_str(), saved.version);
    }
    Ok(0)
}
````



- [ ] **Step 4: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 64 passed.

- [ ] **Step 5: Smoke-test a served agent**

```bash
cargo build -p lab
bash -euc '
  repo=$PWD; cd "$(mktemp -d)"
  "$repo/target/debug/lab" new my-bot
  "$repo/target/debug/lab" serve my-bot --listen 127.0.0.1:8097 &
  trap "kill $!" EXIT
  sleep 2
  SERVICE_URL=http://127.0.0.1:8097 "$repo/scripts/smoke-test.sh"
'
```

Expected: five `[PASS]` lines.

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "feat(lab): the command for researchers"
```

### Task 7: Example team, image and CI; phase gate

**Implements:** R32, and R9 for the whole repository

**Files:**
- Create: `.dockerignore`
- Modify: `.github/dependabot.yml`
- Modify: `.github/workflows/ci.yml`
- Modify: `.github/workflows/release.yml`
- Create: `Dockerfile`
- Modify: `Taskfile.yml`
- Create: `examples/team/agents/support-bot/agent.yaml`
- Create: `examples/team/agents/support-bot/deploy.yaml`
- Create: `examples/team/agents/support-bot/evals/smoke.yaml`
- Create: `examples/team/agents/support-bot/experiments/offline.yaml`
- Create: `examples/team/agents/support-bot/prompts/main.yaml`
- Create: `examples/team/models.yaml`
- Create: `examples/team/platform.yaml`
- Create: `examples/team/specs/orders.yaml`
- Create: `examples/team/tools.yaml`
- Create: `scripts/image-test.sh`
- Modify: `scripts/verify-handoff.sh`
- Test: `crates/runner/tests/fixtures/image/agent/agent.yaml`
- Test: `crates/runner/tests/fixtures/image/models.yaml`
- Test: `crates/runner/tests/fixtures/image/platform.yaml`
- Test: `crates/runner/tests/fixtures/image/tools.yaml`

**Interfaces:**
- Consumes: the `runner` binary (Task 5).
- Produces: `Dockerfile` with build arguments `GIT_SHA` and `BUILD_ID`; `scripts/image-test.sh`, which reads `IMAGE`.

- [ ] **Step 1: Write the failing image test and its fixture**

Create `crates/runner/tests/fixtures/image/agent/agent.yaml` with:

````yaml
name: bot
model: main
instruction: Hi.
````

Create `crates/runner/tests/fixtures/image/models.yaml` with:

````yaml
models:
  main: { provider: openai, model: m, base_url: "http://127.0.0.1:9/v1", api_key_env: MODEL_KEY }
````

Create `crates/runner/tests/fixtures/image/platform.yaml` with:

````yaml
auth: { type: google_oidc, audience: https://image-test.example, allowed_service_accounts: [test@example.com] }
sessions: { url_env: SESSION_DATABASE_URL }
````

Create `crates/runner/tests/fixtures/image/tools.yaml` with:

````yaml
tools: {}
````

Create `scripts/image-test.sh` with:

````bash
#!/usr/bin/env bash
# Builds the image and checks it from the outside. Set IMAGE to test one already built.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker info >/dev/null 2>&1; then
  if [ -n "${CI:-}" ]; then
    echo "image test: Docker is required in CI" >&2
    exit 1
  fi
  echo "image test: skipped, Docker is not available"
  exit 0
fi

if [ -z "${IMAGE:-}" ]; then
  IMAGE=runner:test
  docker build --tag "$IMAGE" .
fi
name="runner-image-test-$$"
cleanup() {
  docker rm --force "$name-runner" "$name-db" >/dev/null 2>&1 || true
  docker network rm "$name" >/dev/null 2>&1 || true
}
trap cleanup EXIT
fail() {
  echo "image test: $1" >&2
  docker logs "$name-runner" >&2 2>/dev/null || true
  exit 1
}

user=$(docker image inspect --format '{{.Config.User}}' "$IMAGE")
case "$user" in "" | 0 | 0:* | root | root:*) fail "runs as root ('$user')" ;; esac
size=$(docker image inspect --format '{{.Size}}' "$IMAGE")
[ "$size" -lt 150000000 ] || fail "is $size bytes, over 150 MB"
if docker run --rm --entrypoint /bin/sh "$IMAGE" -c true >/dev/null 2>&1; then
  fail "has a shell"
fi

docker run --rm --volume "$PWD/examples/team:/team:ro" "$IMAGE" validate \
  --agent /team/agents/support-bot --models /team/models.yaml --tools /team/tools.yaml \
  || fail "examples/team is not valid"

docker network create "$name" >/dev/null
docker run --detach --name "$name-db" --network "$name" \
  --env POSTGRES_HOST_AUTH_METHOD=trust postgres:17-alpine >/dev/null
for _ in $(seq 60); do
  # Over TCP: during its setup the container answers only on a socket.
  docker exec "$name-db" pg_isready --host 127.0.0.1 --quiet && break
  sleep 0.5
done
docker run --detach --name "$name-runner" --network "$name" --publish 127.0.0.1::8080 \
  --env SESSION_DATABASE_URL="postgres://postgres@$name-db/postgres" --env MODEL_KEY=unused \
  --volume "$PWD/crates/runner/tests/fixtures/image:/team:ro" "$IMAGE" serve \
  --agent /team/agent --models /team/models.yaml --tools /team/tools.yaml \
  --platform /team/platform.yaml >/dev/null
url="http://$(docker port "$name-runner" 8080/tcp | head -n 1)"

status() { curl --silent --output /dev/null --write-out '%{http_code}' "$@" || true; }
for _ in $(seq 60); do
  [ "$(status "$url/readyz")" = 200 ] && break
  sleep 0.5
done
[ "$(status "$url/readyz")" = 200 ] || fail "is not ready"
[ "$(status "$url/healthz")" = 200 ] || fail "is not healthy"
[ "$(status --request POST --data '{}' "$url/run")" = 401 ] || fail "ran without credentials"
echo "image test: ok ($size bytes, user $user)"
````

Save as `step.patch` outside the repository, then run `git apply step.patch`:

````diff
diff --git a/scripts/verify-handoff.sh b/scripts/verify-handoff.sh
index 682e0bb..c0f8e0e 100755
--- a/scripts/verify-handoff.sh
+++ b/scripts/verify-handoff.sh
@@ -51,6 +51,8 @@ REQUIRED_FILES=(
   "SECURITY.md"
   "LICENSE"
   "Cargo.toml"
+  "Dockerfile"
+  "examples/team/models.yaml"
   "Cargo.lock"
   "Taskfile.yml"
   "mise.toml"
@@ -75,6 +77,7 @@ REQUIRED_FILES=(
   ".github/dependabot.yml"
   ".github/ruleset.json"
   "scripts/apply-gh-rulesets.sh"
+  "scripts/image-test.sh"
   "scripts/smoke-test.sh"
   "scripts/verify-handoff.sh"
 )
````

Run: `chmod +x scripts/*.sh && ./scripts/image-test.sh`
Expected: FAIL: Docker finds no `Dockerfile`. Without Docker the test is skipped; then rely on CI.

- [ ] **Step 2: Write the example team**

Create `examples/team/agents/support-bot/agent.yaml` with:

````yaml
name: support_bot
description: Answers questions about orders.
model: default-fast
instruction_prompt: main
tools:
  - name: RemoteTool
    args: { endpoint: orders, tools: [lookup_order] }
````

Create `examples/team/agents/support-bot/deploy.yaml` with:

````yaml
limits:
  max_concurrent_runs: 32
  run_timeout_seconds: 60
````

Create `examples/team/agents/support-bot/evals/smoke.yaml` with:

````yaml
name: support-bot-smoke
cases:
  - id: order-status
    turns: ["Where is order 1042?"]
    expect:
      - contains: { text: shipped, ignore_case: true }
````

Create `examples/team/agents/support-bot/experiments/offline.yaml` with:

````yaml
# Compares two scripted models: try it with `lab experiment support-bot offline`.
set: ../evals/smoke.yaml
max_cost_usd: 1
judge: demo-short
variants:
  - { name: looks-up, model: demo }
  - { name: guesses, model: demo-short }
````

Create `examples/team/agents/support-bot/prompts/main.yaml` with:

````yaml
name: main
labels:
  production: 1
versions:
- name: main
  version: 1
  template: |
    You answer questions about orders. Look up an order before you say anything about it.
  config: null
  meta:
    created_at: "2026-12-21T23:58:19.838386Z"
    author: ""
    message: ""
    hash: 1332ff32f1b9e547847c8b9f331faebeb37d1efef876c858cf029be02e8afc2e
````

Create `examples/team/models.yaml` with:

````yaml
# The models agents may use, by name. Prices are illustrative USD per million tokens:
# check the current ones before you rely on an experiment's cost.
models:
  default-fast:
    provider: gemini_vertex
    model: gemini-3.8-flash
    location: us
    price: { input: 0.10, output: 0.40 }
  # Scripted models, so the `offline` experiment runs without a cloud account.
  demo:
    provider: fake
    model: demo
    price: { input: 1, output: 1 }
    replies:
      - call: { name: lookup_order, args: { order_id: "1042" } }
      - text: Order 1042 has shipped.
  demo-short:
    provider: fake
    model: demo-short
    price: { input: 1, output: 1 }
    replies:
      - text: Shipped.
````

Create `examples/team/platform.yaml` with:

````yaml
# Used by `runner serve` outside local mode.
listen: 0.0.0.0:8080
auth:
  type: google_oidc
  audience: https://agents.example
  allowed_service_accounts: [gateway@my-project.iam.gserviceaccount.com]
  act_as_users: true
sessions: { url_env: SESSION_DATABASE_URL }
````

Create `examples/team/specs/orders.yaml` with:

````yaml
openapi: 3.0.3
info: { title: Orders, version: "1" }
paths:
  /orders/{order_id}:
    get:
      operationId: lookup_order
      summary: Finds an order by its number.
      parameters:
        - name: order_id
          in: path
          required: true
          schema: { type: string }
      responses:
        "200":
          description: The order.
          content:
            application/json:
              schema:
                type: object
                properties:
                  status: { type: string }
````

Create `examples/team/tools.yaml` with:

````yaml
tools:
  orders:
    type: openapi
    spec: specs/orders.yaml
    endpoints:
      live: https://orders.example
      # Start a stub here to let experiments call the tool.
      test: http://127.0.0.1:9000
````

Run: `cargo run -p lab -- --version && (cd examples/team && cargo run --quiet -p lab -- validate && cargo run --quiet -p lab -- experiment support-bot offline --out "$(mktemp -d)")`
Expected: `support-bot: ok`, then a table in which both variants pass, and exit 0. The tool's test endpoint need not run: the scripted reply does not depend on it.

- [ ] **Step 3: Write the image**

Create `Dockerfile` with:

````text
# syntax=docker/dockerfile:1
FROM rust:1.99.1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release --package runner && cp target/release/runner /runner

FROM gcr.io/distroless/cc-debian12:nonroot
ARG GIT_SHA=unknown
ARG BUILD_ID=unknown
ENV GIT_SHA=$GIT_SHA BUILD_ID=$BUILD_ID
COPY --from=build /runner /runner
EXPOSE 8080
ENTRYPOINT ["/runner"]
````

Create `.dockerignore` with:

````text
target
dist
.git
.lab
````

Run: `./scripts/image-test.sh`
Expected: `image test: ok (… bytes, user 65532)`. The first build takes several minutes.

- [ ] **Step 4: Add the image test and Postgres to the tasks and CI**

Save as `step.patch` outside the repository, then run `git apply step.patch`:

````diff
diff --git a/Taskfile.yml b/Taskfile.yml
index 556dae4..6b7a249 100644
--- a/Taskfile.yml
+++ b/Taskfile.yml
@@ -29,9 +29,10 @@ tasks:
       - cargo test --workspace --lib --bins --locked
 
   test:integration:
-    desc: Run the integration tests
+    desc: Run the integration tests, and test the image when Docker is available
     cmds:
       - cargo test --workspace --test '*' --locked
+      - ./scripts/image-test.sh
 
   test:race:
     desc: Run every test with eight threads, to expose shared state
````

Replace `.github/dependabot.yml` with:

````yaml
version: 2
updates:
  - package-ecosystem: github-actions
    directory: /
    schedule:
      interval: weekly
  - package-ecosystem: docker
    directory: /
    schedule:
      interval: weekly
  - package-ecosystem: cargo
    directory: /
    schedule:
      interval: weekly
    groups:
      gadk:
        patterns: ["gadk*"]
````

Save as `step.patch` outside the repository, then run `git apply step.patch`:

````diff
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
index 2646eff..679ee61 100644
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -34,6 +34,17 @@ jobs:
     name: Unit, Integration & Race Tests
     needs: QualityAndLint
     runs-on: ubuntu-latest
+    services:
+      postgres:
+        image: postgres:17-alpine
+        env:
+          POSTGRES_HOST_AUTH_METHOD: trust
+        ports:
+          - 5432:5432
+        options: >-
+          --health-cmd "pg_isready --host 127.0.0.1" --health-interval 2s --health-retries 15
+    env:
+      TEST_DATABASE_URL: postgres://postgres@127.0.0.1:5432/postgres
     steps:
       - uses: actions/checkout@v7
       - uses: jdx/mise-action@v5
@@ -86,9 +97,10 @@ jobs:
           key: build-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
           restore-keys: build-${{ runner.os }}-
       - run: task build
-      - name: Write the SBOM
+      - name: Collect the binaries and write the SBOM
         run: |
           mkdir -p dist
+          cp target/release/runner target/release/lab dist/
           syft dir:. --exclude ./target --exclude ./dist -o cyclonedx-json=dist/sbom.cdx.json
       - uses: actions/upload-artifact@v7
         with:
````

Replace `.github/workflows/release.yml` with:

````yaml
name: Release

on:
  push:
    tags:
      - "v*.*.*"

permissions:
  contents: write
  id-token: write
  attestations: write

jobs:
  ReleaseAndAttest:
    name: Verify, Build, SBOM & SLSA Attest Release
    runs-on: ubuntu-latest
    services:
      postgres:
        image: postgres:17-alpine
        env:
          POSTGRES_HOST_AUTH_METHOD: trust
        ports:
          - 5432:5432
        options: >-
          --health-cmd "pg_isready --host 127.0.0.1" --health-interval 2s --health-retries 15
    env:
      TEST_DATABASE_URL: postgres://postgres@127.0.0.1:5432/postgres
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: jdx/mise-action@v5
        with:
          # A poisoned cache must not reach a published release.
          cache: false
      - run: task verify-handoff
      - run: task ci
      - name: Collect the binaries, and write the SBOM and checksums
        run: |
          mkdir -p dist
          cp target/release/runner target/release/lab dist/
          syft dir:. --exclude ./target --exclude ./dist -o cyclonedx-json=dist/sbom.cdx.json
          (cd dist && sha256sum -- * > SHA256SUMS.txt)
      - uses: actions/attest-build-provenance@v4
        with:
          subject-path: "dist/*"
      - name: Create the GitHub release
        env:
          GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}
        run: gh release create "${GITHUB_REF_NAME}" dist/* --title "${GITHUB_REF_NAME}" --generate-notes
````

GitHub sets `CI=true`, which makes the Postgres and image tests fail instead of skip when their service is missing.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat: example team, container image and CI"
```

- [ ] **Step 6: Run the phase gate on a clean checkout**

```bash
gate=$(mktemp -d)
git clone --quiet . "$gate/repo"
(cd "$gate/repo" && mise trust --quiet && eval "$(mise env -s bash)" && task ci && task verify-handoff)
```

Expected: exit 0. `cargo audit` may list an allowed warning about an unmaintained crate that gadk uses.

Do not push or open a pull request unless the user asks. Report that before a merge to `main`, gadk 0.6.1 must be published and the `git`/`rev` pairs in `Cargo.toml` replaced with `version = "0.6.1"`.
