# Agent Runtime, Phase 2: Repository Cleanup Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** done on `feat/agent-platform`. The reviews changed parts of the code and text below, so the files in the repository are correct where they differ from this plan.

**Goal:** Turn the webhook template into a small Cargo workspace whose checks, CI and docs describe the agent platform.

**Architecture:** First a workspace with the parsers for team files, which needs no gadk release and gives every check something to run on. Then the template goes, and the contracts and docs are written for the product. Phase 3 implements what they describe.

**Tech Stack:** Rust 2024, serde, serde-saphyr, Task, mise, GitHub Actions.

**Phases:** this is phase 2 of 3 for `docs/orchestration/specs/2026-12-21-agent-runtime-design.md`. It does not depend on phase 1. Phase 3 builds on both. The docs describe commands that phase 3 adds, so do not merge to `main` between phases 2 and 3.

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

`mise.toml` pins the tools. In every new shell, run `eval "$(mise env -s bash)"` from the repository root before any other command, so that `cargo`, `task`, `shellcheck` and `gitleaks` are the pinned ones. Work on branch `feat/agent-platform`. The code in this plan was compiled and tested commit by commit, so if a step fails, first check that the text was copied exactly.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R8: template parts removed, no webhook, Azure or azdo outside `docs/orchestration/` | Task 2, Task 3, Task 4 |
| R9: `task ci` and `task verify-handoff` pass, CI runs the same tasks | Task 2, Task 4 |
| R10, R11 (partly): files reject unknown keys and name the field | Task 1 |

Phase 1 covers R1 to R7 and R33. Phase 3 covers R10 to R32 and R34. R9's check in GitHub Actions needs a push, which only the user can ask for.

---
### Task 1: A workspace that parses team files

**Implements:** R10 and R11, in part

**Files:**
- Create: `Cargo.toml`
- Create: `crates/runtime/Cargo.toml`
- Create: `crates/runtime/src/config.rs`
- Create: `crates/runtime/src/error.rs`
- Create: `crates/runtime/src/lib.rs`
- Modify: `mise.toml`
- Test: `crates/runtime/testdata/fuzz/deploy/bad-negative.yaml`
- Test: `crates/runtime/testdata/fuzz/deploy/ok-partial.yaml`
- Test: `crates/runtime/testdata/fuzz/experiment/bad-no-cap.yaml`
- Test: `crates/runtime/testdata/fuzz/experiment/ok-variants.yaml`
- Test: `crates/runtime/testdata/fuzz/models/bad-duplicate-key.yaml`
- Test: `crates/runtime/testdata/fuzz/models/bad-empty.yaml`
- Test: `crates/runtime/testdata/fuzz/models/bad-recursive-alias.yaml`
- Test: `crates/runtime/testdata/fuzz/models/bad-truncated.yaml`
- Test: `crates/runtime/testdata/fuzz/models/bad-unknown-key.yaml`
- Test: `crates/runtime/testdata/fuzz/models/ok-all-providers.yaml`
- Test: `crates/runtime/testdata/fuzz/platform/bad-secret-in-file.yaml`
- Test: `crates/runtime/testdata/fuzz/platform/ok-full.yaml`
- Test: `crates/runtime/testdata/fuzz/prompt/bad-unknown-key.yaml`
- Test: `crates/runtime/testdata/fuzz/prompt/ok-two-versions.yaml`
- Test: `crates/runtime/testdata/fuzz/tools/bad-command.yaml`
- Test: `crates/runtime/testdata/fuzz/tools/ok-both-types.yaml`
- Test: `crates/runtime/tests/seeds.rs`

**Interfaces:**
- Consumes: nothing.
- Produces: `runtime::config::{read_yaml, parse_yaml, dir_of, ModelsFile, ModelEntry, Provider, Price, FakeReply, ToolsFile, ToolEntry, ToolType, PlatformFile, AuthType, DeployFile, Limits, ExperimentFile, VariantEntry, PromptDoc}`; `runtime::error::{Error::{Invalid, Setup, Runtime}, Problem::new(file, message), Problems::{push, check, into_result}}`; `Error::exit_code() -> u8` (1 for `Invalid` and `Setup`, 2 for `Runtime`).

- [ ] **Step 1: Pin the tools and install them**

Replace `mise.toml` with:

````toml
# The tools used on laptops, by agents and in CI. Install them with `mise install`
# (https://mise.jdx.dev).

[tools]
rust = { version = "1.99.1", components = "clippy,rustfmt" }
task = "3.41.0"
jq = "1.7.1"
shellcheck = "0.10.0"
gitleaks = "8.21.2"
cargo-audit = "0.22.2"
syft = "1.18.1"
````

```bash
mise trust && mise install
eval "$(mise env -s bash)"
```

Expected: `rustc --version` prints 1.99.1. If `mise` is missing, stop and ask the user to install it (https://mise.jdx.dev).

- [ ] **Step 2: Write the workspace files and the failing seed test**

Create `Cargo.toml` with:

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
serde = { version = "1.0.230", features = ["derive"] }
serde_json = "1.0.157"
serde-saphyr = { version = "2.1.1", default-features = false, features = ["deserialize"] }
tempfile = "3.27.0"
thiserror = "2.0.21"

[profile.release]
strip = true
````

Create `crates/runtime/Cargo.toml` with:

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
serde.workspace = true
serde_json.workspace = true
serde-saphyr.workspace = true
thiserror.workspace = true

[dev-dependencies]
tempfile.workspace = true
````

Create `crates/runtime/src/lib.rs` with:

````rust
//! Loads, runs, serves and compares gadk agents defined by a folder of files.

pub mod config;
pub mod error;

pub use error::{Error, Problem, Problems};
````

Create `crates/runtime/tests/seeds.rs` with:

````rust
//! Replays the parser seeds in `testdata/fuzz/<file kind>/`: `ok-*` must parse, `bad-*` must not,
//! and none may panic.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use runtime::config::{
    DeployFile, ExperimentFile, ModelsFile, PlatformFile, PromptDoc, ToolsFile, parse_yaml,
};
use serde::de::DeserializeOwned;

fn replay<T: DeserializeOwned>(kind: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/fuzz")
        .join(kind);
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let result = parse_yaml::<T>(&text).map(|_| ());
        assert_eq!(
            result.is_ok(),
            name.starts_with("ok-"),
            "{kind}/{name}: {result:?}"
        );
        // Every prefix is a file cut short; it may parse or not, but must not panic.
        for (end, _) in text.char_indices() {
            let _ = parse_yaml::<T>(&text[..end]);
        }
        seen += 1;
    }
    assert!(seen > 0, "no seeds for {kind}");
}

#[test]
fn models() {
    replay::<ModelsFile>("models");
}

#[test]
fn tools() {
    replay::<ToolsFile>("tools");
}

#[test]
fn platform() {
    replay::<PlatformFile>("platform");
}

#[test]
fn deploy() {
    replay::<DeployFile>("deploy");
}

#[test]
fn experiment() {
    replay::<ExperimentFile>("experiment");
}

#[test]
fn prompt() {
    replay::<PromptDoc>("prompt");
}
````

Create `crates/runtime/testdata/fuzz/deploy/bad-negative.yaml` with:

````yaml
limits: { max_total_tokens: -1 }
````

Create `crates/runtime/testdata/fuzz/deploy/ok-partial.yaml` with:

````yaml
limits: { max_concurrent_runs: 4 }
````

Create `crates/runtime/testdata/fuzz/experiment/bad-no-cap.yaml` with:

````yaml
set: ../evals/smoke.yaml
variants: [{ name: a }, { name: b }]
````

Create `crates/runtime/testdata/fuzz/experiment/ok-variants.yaml` with:

````yaml
set: ../evals/smoke.yaml
runs: 3
max_cost_usd: 5
variants:
  - { name: current }
  - { name: new-prompt, prompt: { version: 8 } }
  - { name: other, model: m, agent: agent.other.yaml }
````

Create `crates/runtime/testdata/fuzz/models/bad-duplicate-key.yaml` with:

````yaml
models:
  fast: { provider: fake, model: g }
  fast: { provider: fake, model: h }
````

Create `crates/runtime/testdata/fuzz/models/bad-empty.yaml` as an empty file.

Create `crates/runtime/testdata/fuzz/models/bad-recursive-alias.yaml` with:

````yaml
models:
  a: &a { provider: fake, model: *a }
````

Create `crates/runtime/testdata/fuzz/models/bad-truncated.yaml` with:

````yaml
models: [
````

Create `crates/runtime/testdata/fuzz/models/bad-unknown-key.yaml` with:

````yaml
models:
  fast: { provider: fake, model: g, pirce: { input: 1, output: 1 } }
````

Create `crates/runtime/testdata/fuzz/models/ok-all-providers.yaml` with:

````yaml
models:
  fast: { provider: gemini_vertex, model: g, location: us, project: p, price: { input: 0.1, output: 0.4 }, fallback: backup }
  backup: { provider: gemini_vertex, model: h, location: us }
  claude: { provider: anthropic_vertex, model: a, location: global }
  local: { provider: openai, model: m, base_url: "http://models.internal/v1", api_key_env: LOCAL_LLM_KEY }
  demo: { provider: fake, model: f, replies: [{ text: hi, delay_ms: 5 }, { error: { code: 429 } }, { call: { name: t, args: { a: 1 } } }] }
````

Create `crates/runtime/testdata/fuzz/platform/bad-secret-in-file.yaml` with:

````yaml
sessions: { url: "postgres://db/x" }
````

Create `crates/runtime/testdata/fuzz/platform/ok-full.yaml` with:

````yaml
listen: 0.0.0.0:8080
auth: { type: google_oidc, audience: a, allowed_service_accounts: [x@example.com], act_as_users: true }
sessions: { url_env: SESSION_DATABASE_URL }
drain_delay_seconds: 5
drain_timeout_seconds: 300
````

Create `crates/runtime/testdata/fuzz/prompt/bad-unknown-key.yaml` with:

````yaml
name: main
label: { production: 1 }
````

Create `crates/runtime/testdata/fuzz/prompt/ok-two-versions.yaml` with:

````yaml
name: main
labels: { production: 1 }
versions:
  - { name: main, version: 1, template: Hi., config: null, meta: { created_at: "2026-12-21T00:00:00Z", author: "", message: "", hash: a } }
  - { name: main, version: 2, template: Hello., meta: { created_at: "2026-12-21T00:00:00Z", hash: b } }
rollouts: { production: { version: 2, percent: 10 } }
````

Create `crates/runtime/testdata/fuzz/tools/bad-command.yaml` with:

````yaml
tools:
  shell: { type: mcp, command: [sh], endpoints: { live: "https://a.example" } }
````

Create `crates/runtime/testdata/fuzz/tools/ok-both-types.yaml` with:

````yaml
tools:
  orders: { type: mcp, endpoints: { live: "https://a.example/mcp", test: "https://b.example/mcp" }, auth: { bearer_env: ORDERS_TOKEN } }
  tickets: { type: openapi, spec: specs/tickets.yaml, endpoints: { live: "https://c.example" } }
````

The seeds are named for the expected result: `ok-*` must parse and `bad-*` must not.

- [ ] **Step 3: Run it to make sure it fails**

Run: `cargo test -p runtime`
Expected: FAIL to compile: `file not found for module` for `config` and `error`.

- [ ] **Step 4: Write the parsers**

Create `crates/runtime/src/error.rs` with:

````rust
//! Errors, split by who can fix them: the author of a file, or the operator.

use std::fmt;
use std::path::{Path, PathBuf};

/// One thing wrong with one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: PathBuf,
    pub message: String,
}

impl Problem {
    pub fn new(file: impl AsRef<Path>, message: impl fmt::Display) -> Self {
        Self {
            file: file.as_ref().to_path_buf(),
            message: message.to_string(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file.display(), self.message)
    }
}

/// Every problem found, one per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems(pub Vec<Problem>);

impl Problems {
    pub fn push(&mut self, file: impl AsRef<Path>, message: impl fmt::Display) {
        self.0.push(Problem::new(file, message));
    }

    /// The value, or `None` after recording the problem.
    pub fn check<T>(&mut self, result: Result<T, Problem>) -> Option<T> {
        result.map_err(|p| self.0.push(p)).ok()
    }

    pub fn into_result(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid(self))
        }
    }
}

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{p}")?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The files are wrong; exit code 1.
    #[error("{0}")]
    Invalid(Problems),
    /// The setup is wrong or cannot be reached; exit code 1.
    #[error("{0}")]
    Setup(String),
    /// Something else failed; exit code 2.
    #[error("{0}")]
    Runtime(String),
}

impl Error {
    pub fn runtime(e: impl fmt::Display) -> Self {
        Self::Runtime(e.to_string())
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Invalid(_) | Self::Setup(_) => 1,
            Self::Runtime(_) => 2,
        }
    }
}

impl From<Problem> for Error {
    fn from(p: Problem) -> Self {
        Self::Invalid(Problems(vec![p]))
    }
}
````

Create `crates/runtime/src/config.rs` with:

````rust
//! The files a team writes. Every struct rejects unknown keys.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::error::{Problem, Problems};

/// Reads one YAML file. The error names the file and the offending field.
pub fn read_yaml<T: DeserializeOwned>(path: &Path) -> Result<T, Problem> {
    let text = std::fs::read_to_string(path).map_err(|e| Problem::new(path, e))?;
    parse_yaml(&text).map_err(|e| Problem::new(path, e))
}

/// Parses one YAML document.
pub fn parse_yaml<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_saphyr::from_str(text).map_err(|e| e.to_string())
}

/// `models.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelsFile {
    pub models: BTreeMap<String, ModelEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    GeminiVertex,
    AnthropicVertex,
    Openai,
    Fake,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GeminiVertex => "gemini_vertex",
            Self::AnthropicVertex => "anthropic_vertex",
            Self::Openai => "openai",
            Self::Fake => "fake",
        }
    }

    fn is_vertex(self) -> bool {
        matches!(self, Self::GeminiVertex | Self::AnthropicVertex)
    }
}

/// USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input: f64,
    pub output: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    pub provider: Provider,
    pub model: String,
    pub location: Option<String>,
    pub project: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub price: Option<Price>,
    pub fallback: Option<String>,
    /// What a `fake` model answers, in order; the last reply repeats.
    #[serde(default)]
    pub replies: Vec<FakeReply>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FakeReply {
    pub text: String,
    /// Answer with the system instruction instead of `text`.
    pub echo_instruction: bool,
    pub delay_ms: u64,
    /// Never answer.
    pub hang: bool,
    pub tokens: FakeTokens,
    /// Leave the token counts out of the reply.
    pub no_tokens: bool,
    pub error: Option<FakeError>,
    /// Call this tool instead of answering with text.
    pub call: Option<FakeCall>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeTokens {
    pub input: i32,
    pub output: i32,
}

impl Default for FakeTokens {
    fn default() -> Self {
        Self {
            input: 10,
            output: 5,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeError {
    pub code: u16,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FakeCall {
    pub name: String,
    #[serde(default)]
    pub args: serde_json::Map<String, serde_json::Value>,
}

impl ModelsFile {
    /// Reads and checks the file.
    pub fn load(path: &Path) -> Result<Self, Problems> {
        let file: Self = read_yaml(path).map_err(|p| Problems(vec![p]))?;
        let mut problems = Problems::default();
        for message in file.check() {
            problems.push(path, message);
        }
        if problems.0.is_empty() {
            Ok(file)
        } else {
            Err(problems)
        }
    }

    fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, m) in &self.models {
            let mut bad = |key: &str, why: &str| out.push(format!("models.{name}.{key}: {why}"));
            if m.model.is_empty() {
                bad("model", "must not be empty");
            }
            if !m.provider.is_vertex() {
                if m.location.is_some() {
                    bad("location", "only Vertex providers have a location");
                }
                if m.project.is_some() {
                    bad("project", "only Vertex providers have a project");
                }
            }
            if m.provider != Provider::Openai {
                if m.base_url.is_some() {
                    bad("base_url", "only the openai provider has a base_url");
                }
                if m.api_key_env.is_some() {
                    bad("api_key_env", "only the openai provider has an api_key_env");
                }
            } else if m.base_url.is_some() && m.api_key_env.is_none() {
                bad("api_key_env", "is required when base_url is set");
            }
            if m.provider != Provider::Fake && !m.replies.is_empty() {
                bad("replies", "only the fake provider has replies");
            }
            if let Some(p) = m.price
                && [p.input, p.output]
                    .iter()
                    .any(|v| !v.is_finite() || *v < 0.0)
            {
                bad("price", "must be finite and not negative");
            }
            if let Some(f) = &m.fallback {
                match self.models.get(f) {
                    _ if f == name => bad("fallback", "a model cannot be its own fallback"),
                    None => bad("fallback", &format!("unknown model {f:?}")),
                    Some(b) if b.provider != m.provider => {
                        bad("fallback", "must use the same provider");
                    }
                    Some(b) if b.fallback.is_some() => {
                        bad("fallback", "must not have a fallback of its own");
                    }
                    Some(_) => {}
                }
            }
        }
        out
    }
}

/// `tools.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsFile {
    #[serde(default)]
    pub tools: BTreeMap<String, ToolEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolType {
    Mcp,
    Openapi,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolEntry {
    #[serde(rename = "type")]
    pub kind: ToolType,
    pub endpoints: Endpoints,
    /// An OpenAPI document, relative to `tools.yaml`.
    pub spec: Option<PathBuf>,
    pub auth: Option<ToolAuth>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoints {
    pub live: String,
    pub test: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolAuth {
    pub bearer_env: String,
}

impl ToolsFile {
    pub fn load(path: &Path) -> Result<Self, Problems> {
        let file: Self = read_yaml(path).map_err(|p| Problems(vec![p]))?;
        let mut problems = Problems::default();
        for (name, t) in &file.tools {
            match (t.kind, &t.spec) {
                (ToolType::Mcp, Some(_)) => {
                    problems.push(
                        path,
                        format!("tools.{name}.spec: only openapi tools have a spec"),
                    );
                }
                (ToolType::Openapi, None) => {
                    problems.push(path, format!("tools.{name}.spec: is required"));
                }
                (ToolType::Openapi, Some(spec)) if !dir_of(path).join(spec).is_file() => {
                    problems.push(
                        path,
                        format!("tools.{name}.spec: no such file {}", spec.display()),
                    );
                }
                _ => {}
            }
            for (key, url) in [
                ("live", Some(&t.endpoints.live)),
                ("test", t.endpoints.test.as_ref()),
            ] {
                if url.is_some_and(|u| !u.starts_with("http://") && !u.starts_with("https://")) {
                    problems.push(
                        path,
                        format!("tools.{name}.endpoints.{key}: must be an http or https URL"),
                    );
                }
            }
        }
        if problems.0.is_empty() {
            Ok(file)
        } else {
            Err(problems)
        }
    }
}

/// The directory a file is in.
pub fn dir_of(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// `platform.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformFile {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    pub auth: Option<AuthEntry>,
    pub sessions: Option<SessionsEntry>,
    #[serde(default = "default_drain_delay")]
    pub drain_delay_seconds: u64,
    #[serde(default = "default_drain_timeout")]
    pub drain_timeout_seconds: u64,
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 8080))
}

fn default_drain_delay() -> u64 {
    5
}

fn default_drain_timeout() -> u64 {
    300
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    GoogleOidc,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthEntry {
    #[serde(rename = "type")]
    pub kind: AuthType,
    pub audience: String,
    pub allowed_service_accounts: Vec<String>,
    /// Whether a caller may name any `user_id`; otherwise only its own.
    #[serde(default)]
    pub act_as_users: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsEntry {
    pub url_env: String,
}

/// An agent's `deploy.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeployFile {
    pub limits: Limits,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_concurrent_runs: usize,
    pub max_model_calls: u32,
    pub max_output_tokens_per_call: i32,
    pub max_total_tokens: u64,
    pub run_timeout_seconds: u64,
    pub max_live_sessions: u16,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_concurrent_runs: 16,
            max_model_calls: 20,
            max_output_tokens_per_call: 4096,
            max_total_tokens: 200_000,
            run_timeout_seconds: 300,
            max_live_sessions: 0,
        }
    }
}

impl Limits {
    pub fn run_timeout(&self) -> Duration {
        Duration::from_secs(self.run_timeout_seconds)
    }
}

/// gadk ends every run after this many model calls, without naming our limit.
const MAX_MODEL_CALLS: u32 = 500;

impl DeployFile {
    /// The file in `agent_dir`, or the defaults when there is none.
    pub fn load(agent_dir: &Path) -> Result<Self, Problem> {
        let path = agent_dir.join("deploy.yaml");
        if !path.exists() {
            return Ok(Self::default());
        }
        let file: Self = read_yaml(&path)?;
        let l = &file.limits;
        for (key, ok) in [
            ("max_concurrent_runs", l.max_concurrent_runs > 0),
            ("max_model_calls", l.max_model_calls > 0),
            (
                "max_output_tokens_per_call",
                l.max_output_tokens_per_call > 0,
            ),
            ("max_total_tokens", l.max_total_tokens > 0),
            ("run_timeout_seconds", l.run_timeout_seconds > 0),
        ] {
            if !ok {
                return Err(Problem::new(
                    &path,
                    format!("limits.{key}: must be above zero"),
                ));
            }
        }
        if l.max_model_calls > MAX_MODEL_CALLS {
            return Err(Problem::new(
                &path,
                format!("limits.max_model_calls: must be at most {MAX_MODEL_CALLS}"),
            ));
        }
        Ok(file)
    }
}

/// One `prompts/<name>.yaml`, as gadk's `FileStore` writes it. Used only to reject unknown keys;
/// gadk reads the file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDoc {
    pub name: String,
    #[serde(default)]
    pub labels: BTreeMap<String, u32>,
    #[serde(default)]
    pub versions: Vec<PromptDocVersion>,
    #[serde(default)]
    pub rollouts: BTreeMap<String, PromptDocRollout>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDocVersion {
    pub name: String,
    pub version: u32,
    pub template: String,
    pub config: Option<serde_json::Value>,
    pub meta: PromptDocMeta,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDocMeta {
    pub created_at: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub message: String,
    pub hash: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDocRollout {
    pub version: u32,
    pub percent: u8,
}

/// An agent's `experiments/<name>.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentFile {
    /// The eval set, relative to this file.
    pub set: PathBuf,
    #[serde(default = "one")]
    pub runs: u32,
    pub max_cost_usd: f64,
    pub judge: Option<String>,
    pub simulator: Option<String>,
    pub variants: Vec<VariantEntry>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariantEntry {
    pub name: String,
    pub prompt: Option<PromptChange>,
    /// The root agent's model.
    pub model: Option<String>,
    /// Another agent file in the agent folder.
    pub agent: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptChange {
    /// Default: the root agent's prompt.
    pub name: Option<String>,
    pub version: u32,
}

impl ExperimentFile {
    pub fn load(path: &Path) -> Result<Self, Problem> {
        let file: Self = read_yaml(path)?;
        let bad = |m: &str| Err(Problem::new(path, m));
        if !(1..=20).contains(&file.runs) {
            return bad("runs: must be 1 to 20");
        }
        if !file.max_cost_usd.is_finite() || file.max_cost_usd <= 0.0 {
            return bad("max_cost_usd: must be above zero");
        }
        if !(2..=10).contains(&file.variants.len()) {
            return bad("variants: must hold 2 to 10 variants");
        }
        for (i, v) in file.variants.iter().enumerate() {
            if v.name.is_empty() || file.variants[..i].iter().any(|o| o.name == v.name) {
                return bad(&format!("variants[{i}].name: must be unique and not empty"));
            }
        }
        Ok(file)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn models(text: &str) -> Vec<String> {
        match parse_yaml::<ModelsFile>(text) {
            Ok(f) => f.check(),
            Err(e) => vec![e],
        }
    }

    #[test]
    fn a_full_models_file_is_accepted() {
        let text = "models:\n  a: {provider: gemini_vertex, model: g, location: us, project: p, price: {input: 0.1, output: 0.4}, fallback: b}\n  b: {provider: gemini_vertex, model: h, location: us}\n  c: {provider: openai, model: m, base_url: 'http://x/v1', api_key_env: K}\n  d: {provider: fake, model: f, replies: [{text: hi, tokens: {input: 1, output: 2}}]}\n";
        assert_eq!(models(text), Vec::<String>::new());
    }

    #[test]
    fn model_problems_name_the_field() {
        for (entry, want) in [
            (
                "provider: fake, model: f, location: us",
                "models.a.location",
            ),
            (
                "provider: openai, model: f, base_url: 'http://x'",
                "models.a.api_key_env",
            ),
            ("provider: fake, model: f, fallback: a", "models.a.fallback"),
            (
                "provider: fake, model: f, fallback: nope",
                "unknown model \"nope\"",
            ),
            (
                "provider: fake, model: f, price: {input: -1, output: 1}",
                "models.a.price",
            ),
            ("provider: fake, model: f, pirce: 1", "pirce"),
            ("provider: other, model: f", "other"),
        ] {
            let got = models(&format!("models:\n  a: {{{entry}}}\n")).join("\n");
            assert!(got.contains(want), "{entry}: {got}");
        }
    }

    #[test]
    fn a_fallback_has_one_level_and_one_provider() {
        let text = "models:\n  a: {provider: fake, model: f, fallback: b}\n  b: {provider: fake, model: f, fallback: c}\n  c: {provider: openai, model: f}\n";
        let got = models(text).join("\n");
        assert!(
            got.contains("models.a.fallback: must not have a fallback"),
            "{got}"
        );
        assert!(
            got.contains("models.b.fallback: must use the same provider"),
            "{got}"
        );
    }

    #[test]
    fn limits_default_and_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            DeployFile::load(dir.path()).unwrap().limits,
            Limits::default()
        );
        let path = dir.path().join("deploy.yaml");
        std::fs::write(&path, "limits: {max_model_calls: 3}\n").unwrap();
        let l = DeployFile::load(dir.path()).unwrap().limits;
        assert_eq!((l.max_model_calls, l.max_concurrent_runs), (3, 16));
        std::fs::write(&path, "limits: {run_timeout_seconds: 0}\n").unwrap();
        let e = DeployFile::load(dir.path()).unwrap_err().to_string();
        assert!(e.contains("limits.run_timeout_seconds"), "{e}");
        std::fs::write(&path, "limits: {max_model_calls: 501}\n").unwrap();
        let problem = DeployFile::load(dir.path()).unwrap_err().to_string();
        assert!(problem.contains("max_model_calls"), "{problem}");
    }

    #[test]
    fn experiment_bounds_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.yaml");
        for (text, want) in [
            (
                "set: s\nmax_cost_usd: 1\nvariants: [{name: a}]\n",
                "variants:",
            ),
            (
                "set: s\nmax_cost_usd: 0\nvariants: [{name: a}, {name: b}]\n",
                "max_cost_usd:",
            ),
            (
                "set: s\nmax_cost_usd: 1\nruns: 21\nvariants: [{name: a}, {name: b}]\n",
                "runs:",
            ),
            (
                "set: s\nmax_cost_usd: 1\nvariants: [{name: a}, {name: a}]\n",
                "variants[1].name",
            ),
            ("set: s\nvariants: [{name: a}, {name: b}]\n", "max_cost_usd"),
        ] {
            std::fs::write(&path, text).unwrap();
            let e = ExperimentFile::load(&path).unwrap_err().to_string();
            assert!(e.contains(want), "{text}: {e}");
        }
    }
}
````



- [ ] **Step 5: Run the tests**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS, 11 passed. This also writes `Cargo.lock`, which is committed.

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "feat(runtime): parse team files strictly"
```

### Task 2: Remove the template and rebuild the checks

**Implements:** R8, R9

**Files:**
- Modify: `.devcontainer/devcontainer.json`
- Modify: `.editorconfig`
- Modify: `.github/CODEOWNERS`
- Modify: `.github/copilot-instructions.md`
- Modify: `.github/dependabot.yml`
- Modify: `.github/pull_request_template.md`
- Modify: `.github/workflows/ci.yml`
- Modify: `.github/workflows/release.yml`
- Modify: `.gitignore`
- Modify: `Taskfile.yml`
- Modify: `docs/adr/0002-ai-service-guardrails.md`
- Create: `docs/adr/0003-config-first-agents.md`
- Create: `docs/adr/0004-four-stages.md`
- Modify: `scripts/apply-gh-rulesets.sh`
- Modify: `scripts/verify-handoff.sh`
- Delete: the paths in the `git rm` command below

**Interfaces:**
- Consumes: the workspace from Task 1.
- Produces: tasks `setup fmt lint test:unit test:integration test:race fuzz sec build ci verify-handoff smoke`; `scripts/verify-handoff.sh [--strict]`; the four CI job names, unchanged.

- [ ] **Step 1: Remove the template**

These paths are named in the approved spec (R8), and stay in the Git history.

```bash
git rm -rq stacks templates azure-pipelines.yml .azuredevops scripts/apply-azdo-policies.sh scripts/init-stack.sh docs/adr/0001-idempotency-model.md docs/orchestration/plans/2026-12-11-production-blueprint.md
```

- [ ] **Step 2: Write the tasks and checks**

Replace `Taskfile.yml` with:

````yaml
version: '3'

tasks:
  default:
    desc: List the tasks
    cmds:
      - task --list

  setup:
    desc: Fetch the pinned dependencies
    cmds:
      - cargo fetch --locked

  fmt:
    desc: Format the source
    cmds:
      - cargo fmt --all

  lint:
    desc: Check formatting, lints and shell scripts
    cmds:
      - cargo fmt --all -- --check
      - cargo clippy --workspace --all-targets --locked -- -D warnings
      - shellcheck scripts/*.sh

  test:unit:
    desc: Run the unit tests
    cmds:
      - cargo test --workspace --lib --bins --locked

  test:integration:
    desc: Run the integration tests
    cmds:
      - cargo test --workspace --test '*' --locked

  test:race:
    desc: Run every test with eight threads, to expose shared state
    cmds:
      - cargo test --workspace --locked -- --test-threads=8

  fuzz:
    desc: Replay the parser seeds
    cmds:
      - cargo test --package runtime --test seeds --locked

  sec:
    desc: Check dependencies for known vulnerabilities and the Git history for secrets
    cmds:
      - cargo audit
      - gitleaks git --redact --no-banner .

  build:
    desc: Build the release binaries
    cmds:
      - cargo build --workspace --release --locked

  ci:
    desc: Run everything CI runs
    cmds:
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: sec
      - task: build

  verify-handoff:
    desc: Check docs, runbook anchors, seeds and tasks (add `-- --strict` before a transfer)
    cmds:
      - ./scripts/verify-handoff.sh {{.CLI_ARGS}}

  smoke:
    desc: Run one conversation against SERVICE_URL (default http://127.0.0.1:8080)
    cmds:
      - ./scripts/smoke-test.sh
````

Replace `scripts/verify-handoff.sh` with:

````bash
#!/usr/bin/env bash
set -euo pipefail

# Checks that the repository can be handed to another team: required files, GitHub governance,
# parser seeds, no unresolved placeholders, runbook anchors, tasks and agent skills. With
# --strict, every checkbox in docs/HANDOFF_ACCEPTANCE.md must also be checked.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
STRICT=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --strict) STRICT=true; shift ;;
    -h|--help)
      echo "Usage: $0 [--strict]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

FAILURES=0

pass() {
  echo "[PASS] $1"
}

fail() {
  echo "[FAIL] $1" >&2
  FAILURES=$((FAILURES + 1))
}

cd "${REPO_ROOT}"

# 1. Verify required files exist
REQUIRED_FILES=(
  "README.md"
  "AGENTS.md"
  "SECURITY.md"
  "LICENSE"
  "Cargo.toml"
  "Cargo.lock"
  "Taskfile.yml"
  "mise.toml"
  ".devcontainer/devcontainer.json"
  "api/openapi.yaml"
  "docs/ARCHITECTURE.md"
  "docs/DATA_CONTRACTS.md"
  "docs/RUNBOOK.md"
  "docs/HANDOFF_ACCEPTANCE.md"
  "docs/adr/0002-ai-service-guardrails.md"
  "docs/adr/0003-config-first-agents.md"
  "docs/adr/0004-four-stages.md"
  "ops/alerts.yaml"
  "ops/dashboard.json"
  "ops/docker-compose.yml"
  "ops/otel-collector-config.yaml"
  ".github/workflows/ci.yml"
  ".github/workflows/release.yml"
  ".github/copilot-instructions.md"
  ".github/pull_request_template.md"
  ".github/CODEOWNERS"
  ".github/dependabot.yml"
  ".github/ruleset.json"
  "scripts/apply-gh-rulesets.sh"
  "scripts/smoke-test.sh"
  "scripts/verify-handoff.sh"
)

MISSING_FILES=0
for f in "${REQUIRED_FILES[@]}"; do
  if [[ ! -f "${f}" ]]; then
    fail "Missing required handoff file: ${f}"
    MISSING_FILES=$((MISSING_FILES + 1))
  fi
done
if [[ "${MISSING_FILES}" -eq 0 ]]; then
  pass "All ${#REQUIRED_FILES[@]} required files exist"
fi

JSON_FILES=("ops/dashboard.json" ".devcontainer/devcontainer.json" ".github/ruleset.json")

# 2. Verify all scripts under scripts/*.sh are executable
NON_EXEC=0
for s in scripts/*.sh; do
  if [[ ! -x "${s}" ]]; then
    fail "Script is not executable: ${s}"
    NON_EXEC=$((NON_EXEC + 1))
  fi
done
if [[ "${NON_EXEC}" -eq 0 ]]; then
  pass "All scripts/*.sh files have executable permissions"
fi

# 3. Verify fuzz regression seeds exist under testdata/fuzz/
SEED_COUNT="$(find . -path '*/testdata/fuzz/*' -type f ! -path './.git/*' ! -path './.orchestration/*' ! -path './.worktrees/*' | wc -l | tr -d ' ')"
if [[ "${SEED_COUNT}" -lt 1 ]]; then
  fail "No regression fuzz seeds found under any testdata/fuzz/ directory"
else
  pass "Found ${SEED_COUNT} fuzz regression seed file(s) under testdata/fuzz/"
fi

# 4. Verify zero unresolved placeholders in docs, configs, and source files (portable macOS/Linux)
if python3 - <<'PY'
import pathlib, re, sys

pattern = re.compile(r"\b(" + "TO" + "DO|" + "TB" + "D|" + "FIX" + "ME" + r")\b|<YOUR_[A-Z0-9_]+>")
excluded_dirs = {".git", ".orchestration", ".worktrees", "orchestration", "target", "bin", "reports", "node_modules", "__pycache__"}
excluded_files = {"verify-handoff.sh"}

hits = []
root = pathlib.Path(".")
for path in sorted(root.rglob("*")):
    if not path.is_file():
        continue
    if any(part in excluded_dirs for part in path.parts):
        continue
    if path.name in excluded_files:
        continue
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    for lineno, line in enumerate(text.splitlines(), 1):
        if pattern.search(line):
            hits.append(f"{path}:{lineno}:{line}")

if hits:
    print("Unresolved placeholders detected:", file=sys.stderr)
    for h in hits:
        print(h, file=sys.stderr)
    sys.exit(1)
PY
then
  pass "Zero unresolved placeholders across docs, configs, and source files"
else
  fail "Unresolved placeholders detected in docs, configs, or source files"
fi

# 5. Verify every docs/RUNBOOK.md#<anchor> referenced in ops/alerts.yaml resolves to a real heading in docs/RUNBOOK.md
if python3 - <<'PY'
import pathlib, re, sys

alerts_text = pathlib.Path("ops/alerts.yaml").read_text(encoding="utf-8")
runbook_text = pathlib.Path("docs/RUNBOOK.md").read_text(encoding="utf-8")

def slugify(heading: str) -> str:
    s = heading.strip().lower()
    s = re.sub(r"[^a-z0-9\s-]", "", s)
    s = re.sub(r"\s+", "-", s)
    return s

headings = set()
for line in runbook_text.splitlines():
    m = re.match(r"^#{1,6}\s+(.+)$", line)
    if m:
        headings.add(slugify(m.group(1)))

refs = re.findall(r"docs/RUNBOOK\.md#([a-z0-9-]+)", alerts_text)
if not refs:
    print("No docs/RUNBOOK.md#<anchor> references found in ops/alerts.yaml", file=sys.stderr)
    sys.exit(1)

missing = [r for r in refs if r not in headings]
if missing:
    print(f"Broken runbook anchors in ops/alerts.yaml: {missing} (available: {sorted(headings)})", file=sys.stderr)
    sys.exit(1)

print(f"Verified {len(refs)} runbook anchor reference(s) in ops/alerts.yaml")
PY
then
  pass "All ops/alerts.yaml runbook_url anchors resolve to headings in docs/RUNBOOK.md"
else
  fail "One or more ops/alerts.yaml runbook_url anchors failed validation"
fi

# 6. Verify Taskfile.yml has every task that CI, the docs and the skills use
if python3 - <<'PY'
import pathlib, re, sys

required = [
    "setup", "fmt", "lint", "test:unit", "test:integration",
    "test:race", "fuzz", "sec", "build", "ci", "verify-handoff", "smoke",
]
text = pathlib.Path("Taskfile.yml").read_text(encoding="utf-8")
tasks = text.split("\ntasks:\n", 1)[-1]
found = set(re.findall(r"^  ([a-zA-Z0-9:_-]+):\s*$", tasks, flags=re.MULTILINE))
missing = [t for t in required if t not in found]
if missing:
    print(f"Taskfile.yml is missing: {missing}", file=sys.stderr)
    sys.exit(1)
PY
then
  pass "Taskfile.yml has every required task"
else
  fail "Taskfile.yml check failed"
fi

# 6b. Verify shared agent skills under .agents/skills/*/SKILL.md have valid frontmatter
if python3 - <<'PY'
import pathlib, re, sys

skills = sorted(pathlib.Path(".agents/skills").glob("*/SKILL.md"))
if not skills:
    print("No shared agent skills found under .agents/skills/*/SKILL.md", file=sys.stderr)
    sys.exit(1)

for skill in skills:
    text = skill.read_text(encoding="utf-8")
    m = re.match(r"^---\n(.*?)\n---\n", text, flags=re.DOTALL)
    if not m:
        print(f"{skill} missing YAML frontmatter", file=sys.stderr)
        sys.exit(1)
    fm = m.group(1)
    if not re.search(r"^name:\s*\S+", fm, flags=re.MULTILINE) or not re.search(r"^description:\s*\S+", fm, flags=re.MULTILINE):
        print(f"{skill} frontmatter must define non-empty name and description", file=sys.stderr)
        sys.exit(1)

print(f"Verified {len(skills)} shared agent skill(s) under .agents/skills/")
PY
then
  pass "Shared agent skills (.agents/skills/*/SKILL.md) verified"
else
  fail "Shared agent skills validation failed"
fi

# 7. Verify active JSON configs parse cleanly
if jq empty "${JSON_FILES[@]}" >/dev/null 2>&1; then
  pass "All active JSON configs (${JSON_FILES[*]}) are valid JSON"
else
  fail "JSON syntax validation failed for one of: ${JSON_FILES[*]}"
fi

# 8. In --strict mode, verify all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked
if [[ "${STRICT}" == "true" ]]; then
  if [[ ! -f docs/HANDOFF_ACCEPTANCE.md ]]; then
    fail "--strict mode: docs/HANDOFF_ACCEPTANCE.md is missing"
  else
    UNCHECKED="$(grep -nE '(\[[[:space:]]\])' docs/HANDOFF_ACCEPTANCE.md || true)"
    if [[ -n "${UNCHECKED}" ]]; then
      fail "--strict mode: unchecked items remain in docs/HANDOFF_ACCEPTANCE.md:"
      echo "${UNCHECKED}" >&2
    else
      pass "--strict mode: all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked"
    fi
  fi
fi

if [[ "${FAILURES}" -gt 0 ]]; then
  echo "Handoff verification FAILED with ${FAILURES} error(s)." >&2
  exit 1
fi

echo "Handoff verification PASSED."
````

Save as `step.patch` outside the repository, then run `git apply step.patch`:

````diff
diff --git a/scripts/apply-gh-rulesets.sh b/scripts/apply-gh-rulesets.sh
index 003b908..6a24044 100755
--- a/scripts/apply-gh-rulesets.sh
+++ b/scripts/apply-gh-rulesets.sh
@@ -5,7 +5,7 @@ set -euo pipefail
 # to refs/heads/main using the GitHub CLI (`gh api`).
 #
 # Usage:
-#   ./scripts/apply-gh-rulesets.sh --repo owner/production-blueprint [--dry-run]
+#   ./scripts/apply-gh-rulesets.sh --repo owner/repo [--dry-run]
 
 SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
 REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
````

Replace `.gitignore` with:

````text
# Build output
target/
dist/

# Experiment reports
.lab/

# OS, editor and local agent state
.DS_Store
.idea/
.vscode/
*.swp
.env
.env.local
.agent-memory/
.orchestration/
.worktrees/
````

Replace `.editorconfig` with:

````text
root = true

[*]
charset = utf-8
end_of_line = lf
insert_final_newline = true
trim_trailing_whitespace = true
indent_style = space
indent_size = 2

[*.rs]
indent_size = 4

[*.md]
trim_trailing_whitespace = false
````

Replace `.devcontainer/devcontainer.json` with:

````json
{
  "name": "agent-platform",
  "image": "mcr.microsoft.com/devcontainers/base:ubuntu-24.04",
  "remoteUser": "vscode",
  "features": {
    "ghcr.io/devcontainers/features/docker-outside-of-docker:1": {}
  },
  "postCreateCommand": "curl -fsSL https://mise.run | sh && export PATH=\"$HOME/.local/bin:$PATH\" && mise trust && mise install && echo 'eval \"$(~/.local/bin/mise activate bash)\"' >> ~/.bashrc",
  "customizations": {
    "vscode": {
      "extensions": [
        "rust-lang.rust-analyzer",
        "redhat.vscode-yaml",
        "timonwong.shellcheck"
      ]
    }
  }
}
````



- [ ] **Step 3: Write the GitHub files**

Replace `.github/CODEOWNERS` with:

````text
* @platform-engineering

/docs/RUNBOOK.md @platform-sre
/docs/HANDOFF_ACCEPTANCE.md @platform-sre @platform-security
/ops/ @platform-sre

/.github/ @platform-security
/scripts/ @platform-sre @platform-security
````

Replace `.github/copilot-instructions.md` with:

````markdown
# GitHub Copilot instructions

Read and follow [AGENTS.md](../AGENTS.md). It is the single source for this repository's rules, commands and skills.
````

Replace `.github/dependabot.yml` with:

````yaml
version: 2
updates:
  - package-ecosystem: github-actions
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

Replace `.github/pull_request_template.md` with:

````markdown
## Summary
What changes for users or operators? Link the issue (`Closes #<id>`).

## Checklist
- [ ] `task ci` and `task verify-handoff` pass locally.
- [ ] New behavior has tests; a change to a file format has a seed in `crates/runtime/testdata/fuzz/`.
- [ ] Routes, file formats and metrics match `api/openapi.yaml` and `docs/DATA_CONTRACTS.md`.
- [ ] New or changed alerts have a section in `docs/RUNBOOK.md`.
- [ ] No secrets, and no message content or tool arguments in logs.
- [ ] A person has read any AI-written change.
- [ ] The change can be rolled back; if not, the summary says so.
````

Replace `.github/workflows/ci.yml` with:

````yaml
name: CI

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]

permissions:
  contents: read

# Every job runs Taskfile targets with the tools pinned in mise.toml, as on a laptop. The job
# names are required checks in .github/ruleset.json.
jobs:
  QualityAndLint:
    name: Quality, Handoff Gate & Lint
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: jdx/mise-action@v5
      - uses: actions/cache@v6
        with:
          path: |
            ~/.cargo/registry
            ~/.cargo/git
            target
          key: lint-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
          restore-keys: lint-${{ runner.os }}-
      - run: task verify-handoff
      - run: task setup
      - run: task lint

  UnitAndIntegrationTests:
    name: Unit, Integration & Race Tests
    needs: QualityAndLint
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: jdx/mise-action@v5
      - uses: actions/cache@v6
        with:
          path: |
            ~/.cargo/registry
            ~/.cargo/git
            target
          key: test-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
          restore-keys: test-${{ runner.os }}-
      - run: task test:unit
      - run: task test:integration
      - run: task test:race

  FuzzAndSecurity:
    name: Fuzz Smoke, Vulnerability & Secret Scanning
    needs: UnitAndIntegrationTests
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          # The secret scan reads the whole history.
          fetch-depth: 0
      - uses: jdx/mise-action@v5
      - uses: actions/cache@v6
        with:
          path: |
            ~/.cargo/registry
            ~/.cargo/git
            target
          key: test-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
          restore-keys: test-${{ runner.os }}-
      - run: task fuzz
      - run: task sec

  PackageAndAttest:
    name: Build Artifact & CycloneDX SBOM Attestation
    needs: FuzzAndSecurity
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: jdx/mise-action@v5
      - uses: actions/cache@v6
        with:
          path: |
            ~/.cargo/registry
            ~/.cargo/git
            target
          key: build-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
          restore-keys: build-${{ runner.os }}-
      - run: task build
      - name: Write the SBOM
        run: |
          mkdir -p dist
          syft dir:. --exclude ./target --exclude ./dist -o cyclonedx-json=dist/sbom.cdx.json
      - uses: actions/upload-artifact@v7
        with:
          name: build-${{ github.run_id }}
          path: dist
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
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: jdx/mise-action@v5
      - run: task verify-handoff
      - run: task ci
      - name: Write the SBOM and checksums
        run: |
          mkdir -p dist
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

`.github/ruleset.json` does not change: its four required checks match the job names in `ci.yml`.

- [ ] **Step 4: Write the decisions**

Replace `docs/adr/0002-ai-service-guardrails.md` with:

````markdown
# ADR-0002: Guardrails for agents that call models

- **Status:** Accepted; amended 2026-12-21 for the agent platform
- **Date:** 2026-12-13

## Context

A service built on language models fails in ways other services do not: a prompt change makes answers worse without an error, a loop spends money, an instruction hidden in a document misleads the agent, or a provider slows down. The platform should prevent these by default, so that each team does not have to.

## Decision

| Guardrail | How the platform meets it | Status |
|---|---|---|
| Versioned prompts and evals | Prompt versions and eval sets are files in the agent folder. `lab experiment` compares versions on them. | Met |
| Evals block a merge | An experiment below its pass rate fails the pull request. | Stage 4 |
| Token, time and cost limits | Every run has limits on model calls, tokens and time. Every experiment has a cost cap. | Met |
| Provider failures | The model client retries, then a `fallback` model answers. This replaces the circuit breaker first planned: it needs no shared state, and gadk already provides both. | Changed |
| Telemetry | Traces and metrics follow the OpenTelemetry `gen_ai.*` names, over OTLP. Alerts cover errors, latency, refused requests and token use. | Met |
| Validated output | Each team validates structured output before another system acts on it. | Team |
| Personal data | Each team removes it before it reaches a model. The platform does not log message content. | Team |

Tools are limited too: an agent reaches only the tools in `tools.yaml`, experiments use test endpoints, and no configuration can start a program.

The handoff checklist asks each team to confirm the last two rows.

## Consequences

- Teams get limits and telemetry without writing code, and can tighten the limits in `deploy.yaml`.
- A run that reaches a limit fails visibly. Teams with long tasks must raise their limits.
- The last two guardrails depend on each team until the platform can enforce them.
````

Create `docs/adr/0003-config-first-agents.md` with:

````markdown
# ADR-0003: Agents are configuration

- **Status:** Accepted
- **Date:** 2026-12-21

## Context

Researchers should be able to change an agent and compare versions quickly. If each agent were a Rust program, every change would need a compiler, a build and a new image.

## Decision

An agent is a folder of YAML files that one generic runner loads. The agent format is the one gadk's `gadk-configurable` crate reads, which follows Google's ADK. The platform adds `models.yaml` and `tools.yaml`, so that agents use names and the team decides what they mean, and `instruction_prompt`, which names a versioned prompt.

All files reject unknown keys. Tools that start programs, escape the run limits or need compiled functions are not allowed.

Considered and not chosen:

- **A crate per agent.** Most flexible, but slow to change and needs Rust. Special behavior belongs in a tool service instead, which can be written in any language.
- **An own agent format.** It would need its own documentation and would not match other ADK tools.

## Consequences

- A prompt or model change needs no build, and one image serves every agent.
- Custom logic runs outside the runner, behind MCP or OpenAPI.
- The gadk loader is now a public dependency; its format changes affect every team.
````

Create `docs/adr/0004-four-stages.md` with:

````markdown
# ADR-0004: Four stages and two ways to roll out

- **Status:** Accepted
- **Date:** 2026-12-21

## Context

The goal is a platform like Kubeflow but much lighter: experiments, delivery and serving on GKE, managed through Git. Building it all before anyone can use it would be slow and hard to correct.

## Decision

Build it in four stages. Each is useful alone.

1. **Local lab (this stage).** The agent format, the runner, `lab` and the image.
2. **Cluster experiments.** The same experiments as Kubernetes jobs, with reports in Cloud Storage.
3. **Delivery.** Helm, Argo CD and canary releases with Argo Rollouts, tested on a local cluster.
4. **Google Cloud.** Terraform for GKE, Workload Identity, promotion between environments, and evals that block a merge.

Two rollout mechanisms, because two kinds of change carry different risks:

- **Code, model, tool and limit changes** roll out as a new pod revision through a canary that is stopped when errors or latency rise.
- **Prompt changes** roll out inside running pods, through gadk's prompt labels. A share of sessions gets the new version, and a session never switches midway. When a check fails, a pull request that returns to the old version merges by itself.

Delivery uses GitHub Actions and Argo CD only. Sessions are in Postgres, so any pod can continue any conversation.

Serving our own models is not in these stages. Such a server joins through `models.yaml` as an OpenAI-compatible endpoint.

## Consequences

- Researchers can work from stage 1, before a cluster exists.
- The agent folder is the contract between stages, so changes to it need care.
- Operators must know both rollout mechanisms; the runbook will cover each when it is built.
````



- [ ] **Step 5: Run the checks**

Run: `chmod +x scripts/*.sh && task lint && task verify-handoff`
Expected: both exit 0; the last line is `Handoff verification PASSED.`

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "chore: replace the template with a Cargo workspace"
```

### Task 3: Contracts, alerts and runbook

**Implements:** R8

**Files:**
- Modify: `api/openapi.yaml`
- Modify: `docs/DATA_CONTRACTS.md`
- Modify: `docs/RUNBOOK.md`
- Modify: `ops/alerts.yaml`
- Modify: `ops/dashboard.json`
- Modify: `ops/docker-compose.yml`
- Modify: `ops/otel-collector-config.yaml`
- Modify: `scripts/smoke-test.sh`

**Interfaces:**
- Consumes: `scripts/verify-handoff.sh` from Task 2.
- Produces: the HTTP, file and telemetry contracts that phase 3 implements; `scripts/smoke-test.sh`, which reads `SERVICE_URL`, `TOKEN`, `MESSAGE` and `USER_ID`.

- [ ] **Step 1: Write the contracts**

Replace `api/openapi.yaml` with:

````yaml
openapi: 3.1.0
info:
  title: Agent runner API
  version: 0.1.0
  description: >-
    Serves one agent. Create a session, then send messages to it. The routes and field names
    follow the ADK API. Only the routes clients need are listed.
  license: { name: MIT, identifier: MIT }
servers:
  - url: http://127.0.0.1:8080
    description: "`lab serve`"
security:
  - googleIdToken: []
paths:
  /healthz:
    get:
      operationId: healthz
      summary: Whether the process runs
      security: []
      responses:
        "200": { description: It runs. }
  /readyz:
    get:
      operationId: readyz
      summary: Whether the process accepts traffic
      security: []
      responses:
        "200": { description: Ready. }
        "503": { description: Starting or draining. }
  /list-apps:
    get:
      operationId: listApps
      summary: The name of the agent served
      responses:
        "200":
          description: A list with one name, for use as `appName`.
          content:
            application/json:
              schema: { type: array, items: { type: string } }
        "401": { $ref: "#/components/responses/Unauthorized" }
  /apps/{app_name}/users/{user_id}/sessions:
    parameters:
      - { $ref: "#/components/parameters/AppName" }
      - { $ref: "#/components/parameters/UserId" }
    get:
      operationId: listSessions
      summary: A user's sessions
      responses:
        "200":
          description: The sessions, without their events.
          content:
            application/json:
              schema: { type: array, items: { $ref: "#/components/schemas/Session" } }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
    post:
      operationId: createSession
      summary: Create a session with a generated ID
      requestBody: { $ref: "#/components/requestBodies/CreateSession" }
      responses:
        "200": { $ref: "#/components/responses/Session" }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
  /apps/{app_name}/users/{user_id}/sessions/{session_id}:
    parameters:
      - { $ref: "#/components/parameters/AppName" }
      - { $ref: "#/components/parameters/UserId" }
      - { name: session_id, in: path, required: true, schema: { type: string } }
    get:
      operationId: getSession
      summary: A session with its events
      responses:
        "200": { $ref: "#/components/responses/Session" }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
        "404": { $ref: "#/components/responses/NotFound" }
    post:
      operationId: createSessionWithId
      summary: Create a session with this ID
      requestBody: { $ref: "#/components/requestBodies/CreateSession" }
      responses:
        "200": { $ref: "#/components/responses/Session" }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
        "500": { description: The session exists already, or could not be stored. }
    delete:
      operationId: deleteSession
      summary: Delete a session
      responses:
        "200": { description: Deleted. }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
  /run:
    post:
      operationId: run
      summary: Send a message and get every event at once
      requestBody: { $ref: "#/components/requestBodies/Run" }
      responses:
        "200":
          description: The run's events. The agent's answer is in the last ones.
          content:
            application/json:
              schema: { type: array, items: { $ref: "#/components/schemas/Event" } }
        "400": { $ref: "#/components/responses/BadRequest" }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
        "404": { $ref: "#/components/responses/NotFound" }
        "500":
          description: The run failed. A limit is named as `limit reached` with its name and value.
          content: { text/plain: { schema: { type: string } } }
        "503": { $ref: "#/components/responses/Busy" }
        "504":
          description: The run reached `run_timeout_seconds`.
          content: { text/plain: { schema: { type: string } } }
  /run_sse:
    post:
      operationId: runSse
      summary: Send a message and get events as they happen
      description: >-
        Each event is a `data:` frame. A run that fails after it starts ends with an
        `event: error` frame whose data is `{"error": "<text>"}`.
      requestBody: { $ref: "#/components/requestBodies/Run" }
      responses:
        "200":
          description: The events.
          content: { text/event-stream: { schema: { type: string } } }
        "400": { $ref: "#/components/responses/BadRequest" }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "403": { $ref: "#/components/responses/Forbidden" }
        "404": { $ref: "#/components/responses/NotFound" }
        "503": { $ref: "#/components/responses/Busy" }
  /run_live:
    get:
      operationId: runLive
      summary: A two-way session over a WebSocket
      parameters:
        - { name: app_name, in: query, required: true, schema: { type: string } }
        - { name: user_id, in: query, required: true, schema: { type: string } }
        - { name: session_id, in: query, required: true, schema: { type: string } }
      responses:
        "101": { description: Connected. }
        "401": { $ref: "#/components/responses/Unauthorized" }
        "404": { description: Live sessions are off (`max_live_sessions` is 0). }
        "503": { description: Every live session is in use. There is no `Retry-After`. }
components:
  securitySchemes:
    googleIdToken:
      type: http
      scheme: bearer
      bearerFormat: JWT
      description: A Google ID token of an allowed service account. Not used in local mode.
  parameters:
    AppName: { name: app_name, in: path, required: true, schema: { type: string } }
    UserId: { name: user_id, in: path, required: true, schema: { type: string } }
  requestBodies:
    CreateSession:
      content:
        application/json:
          schema:
            type: object
            properties:
              state: { type: object, description: The first session state. }
    Run:
      required: true
      content:
        application/json:
          schema: { $ref: "#/components/schemas/RunRequest" }
  responses:
    Session:
      description: The session.
      content:
        application/json:
          schema: { $ref: "#/components/schemas/Session" }
    BadRequest: { description: The body is not valid. }
    Unauthorized: { description: No valid credentials. The body was not read. }
    Forbidden: { description: The caller may not act as this user. }
    NotFound: { description: No such session. }
    Busy:
      description: Every run slot is in use.
      headers:
        Retry-After: { description: Seconds to wait., schema: { type: integer } }
  schemas:
    RunRequest:
      type: object
      additionalProperties: false
      required: [appName, userId, sessionId, newMessage]
      properties:
        appName: { type: string, description: The agent's `name`. }
        userId: { type: string }
        sessionId: { type: string, description: An existing session. }
        newMessage: { $ref: "#/components/schemas/Content" }
        streaming: { type: boolean, default: false, description: Also send partial text. }
        stateDelta: { type: object, description: Changes to the session state. }
    Content:
      type: object
      properties:
        role: { type: string, enum: [user, model] }
        parts:
          type: array
          items:
            type: object
            properties:
              text: { type: string }
    Event:
      type: object
      description: One step of a run. Other fields may appear.
      properties:
        id: { type: string }
        invocationId: { type: string }
        author: { type: string }
        timestamp: { type: number }
        partial: { type: boolean }
        content: { $ref: "#/components/schemas/Content" }
        usageMetadata: { type: [object, "null"] }
    Session:
      type: object
      properties:
        id: { type: string }
        appName: { type: string }
        userId: { type: string }
        lastUpdateTime: { type: integer }
        events: { type: array, items: { $ref: "#/components/schemas/Event" } }
        state: { type: object }
````

Replace `docs/DATA_CONTRACTS.md` with:

````markdown
# Contracts

What other systems and people rely on: the HTTP API, the files a team writes, and the telemetry. Change this document in the same pull request as the behavior.

## 1. HTTP API

[api/openapi.yaml](../api/openapi.yaml) lists the routes. The names of request fields follow the ADK API, so ADK clients work.

- `appName` is the `name` in the root agent's `agent.yaml`, not the folder's name.
- **Create a session before a run.** A run in a session that does not exist gets 404.
- **Credentials:** `Authorization: Bearer <Google ID token>` for the `audience` in `platform.yaml`, from a service account it allows. In local mode there are none.
- **Who may act for whom:** a caller may use only its own identity as `userId`, unless `act_as_users` is true.

| Status | Meaning |
|---|---|
| 400 | The body is not valid |
| 401 | No valid credentials; the body was not read |
| 403 | The caller may not act as this user, or the browser origin is not allowed |
| 404 | No such session, or live sessions are off |
| 500 | The run failed; the body says why |
| 503 | Every run slot is in use; retry after the seconds in `Retry-After`. On `/run_live`, every live session is in use, without that header. |
| 504 | The run reached `run_timeout_seconds` |

`/run_sse` answers 200 once the run starts, and sends each event as `data: <JSON>`. A run that fails later ends with this frame:

```text
event: error
data: {"error":"limit reached: max_model_calls (20)"}
```

`/healthz` answers 200 while the process runs. `/readyz` answers 200 when it accepts traffic, else 503.

## 2. Team files

Every file rejects unknown keys. No file holds a secret: keys ending in `_env` name environment variables.

### `models.yaml`

| Key under `models.<name>` | Meaning |
|---|---|
| `provider` | `gemini_vertex`, `anthropic_vertex`, `openai` or `fake` |
| `model` | The provider's model ID |
| `location`, `project` | Vertex providers only. `project` defaults to `GOOGLE_CLOUD_PROJECT`. They use Application Default Credentials. |
| `base_url` | `openai` only: a compatible server, called through its Chat Completions API. Without it, OpenAI's Responses API is used. |
| `api_key_env` | `openai` only. Default `OPENAI_API_KEY`; required with `base_url`. |
| `price` | `{ input, output }` in USD per million tokens. Required for a model an experiment uses. |
| `fallback` | Another model of the same provider, used when this one fails before it answers. One level only. |
| `replies` | `fake` only: what it answers, in order. The last reply repeats. |

A `fake` model answers from its script and is refused outside local mode. A reply can set `text`, `echo_instruction`, `delay_ms`, `hang`, `tokens: { input, output }`, `no_tokens`, `error: { code, message }` or `call: { name, args }`.

### `tools.yaml`

| Key under `tools.<name>` | Meaning |
|---|---|
| `type` | `mcp` or `openapi` |
| `endpoints` | `{ live, test }`, as http or https URLs. Experiments need `test`. |
| `spec` | `openapi` only: the OpenAPI document, relative to `tools.yaml` |
| `auth` | Optional: `{ bearer_env }` |

### `platform.yaml`

| Key | Meaning |
|---|---|
| `listen` | Default `0.0.0.0:8080` |
| `auth` | Required: `type: google_oidc`, `audience`, `allowed_service_accounts`, and `act_as_users` (default false) |
| `sessions` | Required: `{ url_env }`, naming the variable with the `postgres://` URL |
| `drain_delay_seconds` | Default 5 |
| `drain_timeout_seconds` | Default 300 |

### Agent folder

| File | Contents |
|---|---|
| `agent.yaml`, and other agent files | [ADK agent configuration](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-configurable) |
| `prompts/<name>.yaml` | One prompt's versions and labels. Written by `lab prompt save`. All prompts together stay under 900 KiB. |
| `evals/<name>.yaml` | [Test conversations](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-eval#eval-set-format) |
| `experiments/<name>.yaml` | Variants to compare |
| `deploy.yaml` | Optional limits |

In agent files:

- `model` is a name in `models.yaml`.
- `instruction_prompt` names a prompt and uses its `production` version. It replaces `instruction`.
- A remote tool is `- { name: RemoteTool, args: { endpoint: <name in tools.yaml>, tools: [<optional filter>] } }`.
- The built-in tools are `exit_loop`, `google_search`, `url_context`, `google_maps_grounding` and `ExampleTool`. `McpToolset`, `AgentTool` and `LongRunningFunctionTool` are refused; use `RemoteTool` and `sub_agents`.
- Keys inside `generate_content_config` are lowercase without separators, such as `maxoutputtokens`.

### `deploy.yaml`

| Key under `limits` | Default | Bounds |
|---|---|---|
| `max_concurrent_runs` | 16 | Active runs in one process |
| `max_model_calls` | 20 | Model calls in one run, sub-agents included. At most 500, where gadk stops every run. Leave `ADK_MAX_LLM_CALLS`, which changes that, unset. |
| `max_output_tokens_per_call` | 4096 | Output tokens requested from the model. A reply cut short is not an error. |
| `max_total_tokens` | 200000 | Tokens in one run. Checked before each model call. |
| `run_timeout_seconds` | 300 | Time of one run. In an experiment, times the number of turns in the longest conversation. |
| `max_live_sessions` | 0 | WebSocket sessions on `/run_live`. 0 turns them off. Other limits do not bound them. |

### Experiment

| Key | Meaning |
|---|---|
| `set` | The eval set, relative to this file |
| `runs` | Runs of each conversation, 1 to 20, default 1 |
| `max_cost_usd` | Required. No model call starts once this is spent. |
| `judge` | The model that grades. Default: the first variant's root model. |
| `simulator` | The model that plays the user. Default: the judge. |
| `variants` | 2 to 10; the first is the baseline |

A variant has a `name` and any of `model` (the root agent's), `prompt: { version, name }` (default: the root agent's prompt) and `agent` (another agent file).

## 3. Experiment output

Reports go to `.lab/reports`, which Git ignores, or to `--out`:

- `experiments/<report>.json` is gadk's report. Browse it with `gadk-console --reports <folder>`.
- `runs/<report>.json` records the inputs: `inputs_sha256`, `git_commit`, `git_dirty`, `runner_version`, `total_cost_usd`, `cost_cap_reached`, and for each variant its `agent_file`, `prompts` and `models`.

`inputs_sha256` covers the agent folder, `models.yaml`, `tools.yaml` and the OpenAPI documents it names.

## 4. Telemetry

Set `OTEL_EXPORTER_OTLP_ENDPOINT` to export traces, metrics and gadk's event records over OTLP/HTTP.

| Metric | Type | Labels |
|---|---|---|
| `agent.runs` | Counter | `agent`, `outcome` |
| `agent.run.duration` | Histogram, seconds | `agent`, `outcome` |
| `agent.requests.shed` | Counter | `agent` |
| `agent.limit.hits` | Counter | `agent`, `limit` |
| `gen_ai.client.token.usage` | Histogram, tokens | `agent`, `gen_ai.token.type` (`input`, `output`) |

`outcome` is `ok`, `error`, `rejected` (the request was not valid) or `cancelled` (the client left).

Logs are JSON lines on stdout, at level INFO and above. Each has `timestamp`, `level`, `target`, `message`, `agent`, `git_sha` and `build_id`; lines about a run also have `trace_id`. The last two come from the environment variables `GIT_SHA` and `BUILD_ID`, which the image sets.

Message content, tool arguments and credentials are not logged. The error text of a failed model or tool call can quote them, so it is only in the trace. gadk adds message content to exported records only when `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` is set.
````



- [ ] **Step 2: Write the alerts first, and see their check fail**

Replace `ops/alerts.yaml` with:

````yaml
# Alert definitions, to be created in the monitoring system you use. The queries are PromQL over
# the OTLP metrics in docs/DATA_CONTRACTS.md. Every alert links to a runbook section, which
# `task verify-handoff` checks. Adjust the thresholds to each agent's normal traffic.
service: agent-runtime
telemetry_contract: docs/DATA_CONTRACTS.md

alerts:
  - name: AgentHighErrorRate
    severity: critical
    metric: agent.runs
    for: 5m
    query_example: 'sum by (agent) (rate(agent_runs_total{outcome="error"}[5m])) / sum by (agent) (rate(agent_runs_total[5m])) > 0.05'
    summary: "More than 5% of runs fail"
    runbook_url: "docs/RUNBOOK.md#high-error-rate"

  - name: AgentHighLatency
    severity: warning
    metric: agent.run.duration
    for: 10m
    query_example: 'histogram_quantile(0.95, sum by (agent, le) (rate(agent_run_duration_seconds_bucket[5m]))) > 60'
    summary: "The slowest 5% of runs take over 60 seconds"
    runbook_url: "docs/RUNBOOK.md#high-latency"

  - name: AgentSheddingRequests
    severity: critical
    metric: agent.requests.shed
    for: 5m
    query_example: 'sum by (agent) (rate(agent_requests_shed_total[5m])) > 0'
    summary: "Runs are refused because every slot is in use"
    runbook_url: "docs/RUNBOOK.md#shedding-requests"

  - name: AgentHighTokenUse
    severity: warning
    metric: gen_ai.client.token.usage
    for: 15m
    query_example: 'sum by (agent) (rate(gen_ai_client_token_usage_sum[15m])) > 3 * sum by (agent) (rate(gen_ai_client_token_usage_sum[1d]))'
    summary: "Token use is over three times the daily average"
    runbook_url: "docs/RUNBOOK.md#high-token-use"
````

Run: `task verify-handoff`
Expected: FAIL with `Broken runbook anchors in ops/alerts.yaml`, because the old runbook lacks these sections.

- [ ] **Step 3: Write the runbook and the other operations files**

Replace `docs/RUNBOOK.md` with:

````markdown
# Runbook

For whoever is on call for an agent. Each alert in `ops/alerts.yaml` links to a section here.

Set `SERVICE_URL` first. Queries are PromQL; logs are JSON lines with `trace_id`, `agent`, `git_sha` and `build_id`. Message content is not logged, and should not be copied into tickets.

```bash
curl -fsS "$SERVICE_URL/healthz"                       # the process answers
curl -sS -w ' %{http_code}\n' "$SERVICE_URL/readyz"    # 200 ready, 503 starting or draining
```

`/readyz` does not check Postgres or the model provider.

## High Error Rate

**Alert:** `AgentHighErrorRate`

**Check**

1. Which limit, if any: `sum by (limit) (rate(agent_limit_hits_total[5m]))`.
2. When it started, and whether `git_sha` or the prompt changed then. Compare `git_sha` in the logs with the last deployment.
3. A failing trace. The failing step is a model call, a tool call or the session database.

**Causes and fixes**

- *Model provider errors (429 or 5xx).* Check the provider's status and quota. If the model has no `fallback` in `models.yaml`, add one.
- *A tool fails.* Contact its owner. The agent cannot work around a tool that is down.
- *Postgres is unreachable.* Runs fail but the pods stay ready. Restore the database; no restart is needed.
- *A limit is reached.* See [Runs Reach a Limit](#runs-reach-a-limit).
- *A new version.* [Roll back](#roll-back).

**Done when** the error share stays below 5% for 10 minutes.

## High Latency

**Alert:** `AgentHighLatency`

**Check** a slow trace: is the time in model calls, in tool calls, or in many small steps?

**Causes and fixes**

- *Slow model.* Check the provider's status. Consider a faster model, compared first with `lab experiment`.
- *Slow tool.* Contact its owner.
- *Many steps.* A prompt or model change can make an agent loop. Compare the number of `generate_content` spans with an older trace, and [roll back](#roll-back) if it grew.

**Done when** the 95th percentile is back to normal.

## Shedding Requests

**Alert:** `AgentSheddingRequests`

Every run slot is in use, so new runs get 503 with `Retry-After`. This protects the pods; clients should retry.

**Check** whether traffic rose (`rate(agent_runs_total[5m])`) or runs became slower (see [High Latency](#high-latency)).

**Causes and fixes**

- *More traffic.* Add replicas. Raise `max_concurrent_runs` in `deploy.yaml` only if memory allows.
- *Slower runs.* Fix the latency; more slots only hide it.
- *One client.* Ask it to slow down or limit it at the gateway.

**Done when** no requests have been refused for 10 minutes.

## High Token Use

**Alert:** `AgentHighTokenUse`

**Check** tokens per run: `rate(gen_ai_client_token_usage_sum[15m]) / rate(agent_runs_total[15m])`, over both token types.

**Causes and fixes**

- *More runs, same tokens per run.* It is traffic. Confirm it is expected.
- *More input tokens per run.* Long conversations, a longer prompt or larger tool results.
- *More output tokens per run.* A prompt or model change. [Roll back](#roll-back) if it was not intended.
- *Spending must stop now.* Lower `max_total_tokens` and `max_model_calls` in `deploy.yaml` and deploy.

**Done when** use is back to normal or the new level is accepted.

## Runs Reach a Limit

A run that reaches a limit ends with `limit reached: <name> (<value>)`.

| Limit | Usual cause |
|---|---|
| `max_model_calls` | The agent repeats a step, often after a tool error |
| `max_total_tokens` | Long conversations or large tool results |
| `run_timeout_seconds` | A slow or stuck model or tool |

Find the cause in a trace before raising a limit in `deploy.yaml`.

## Prompt Does Not Change

A new prompt should be in use within 60 seconds of the file changing on disk.

1. Look for `prompt registry refresh failed` in the logs. It names the problem. The last good prompts stay in use.
2. Run `lab validate <agent>` on the version that was deployed.
3. Check that the file in the pod changed. Kubernetes can take over a minute to update a mounted ConfigMap, and never updates one mounted with `subPath`.

## Does Not Start

The runner prints the reason to stderr and exits 1.

| Message | Fix |
|---|---|
| A file name and a key | Fix the file. `lab validate` finds the same problem. |
| `environment variable … is not set` | Set it in the deployment. |
| `session database: …` | Check the database URL and network access. |
| `… is fake` | The agent uses a test model. Name a real one. |
| `auth: is required` or `sessions: is required` | Complete `platform.yaml`. |

## Roll Back

Needs a person's approval.

- *Prompt.* In a clean checkout, point the label at the old version in the prompt's file, and merge that change. Running pods pick it up.
- *Anything else.* Revert the commit that changed the agent folder or the image, merge and deploy.

Confirm with `git_sha` in the logs and one conversation through `task smoke`.

## Rotate a Secret

Needs a person's approval.

1. Add the new value beside the old one at the provider.
2. Update the environment variable that `models.yaml`, `tools.yaml` or `platform.yaml` names, and restart the pods. Secrets are read only at startup.
3. Check that runs succeed, then revoke the old value.
````

Replace `ops/alerts.yaml` with:

````yaml
# Alert definitions, to be created in the monitoring system you use. The queries are PromQL over
# the OTLP metrics in docs/DATA_CONTRACTS.md. Every alert links to a runbook section, which
# `task verify-handoff` checks. Adjust the thresholds to each agent's normal traffic.
service: agent-runtime
telemetry_contract: docs/DATA_CONTRACTS.md

alerts:
  - name: AgentHighErrorRate
    severity: critical
    metric: agent.runs
    for: 5m
    query_example: 'sum by (agent) (rate(agent_runs_total{outcome="error"}[5m])) / sum by (agent) (rate(agent_runs_total[5m])) > 0.05'
    summary: "More than 5% of runs fail"
    runbook_url: "docs/RUNBOOK.md#high-error-rate"

  - name: AgentHighLatency
    severity: warning
    metric: agent.run.duration
    for: 10m
    query_example: 'histogram_quantile(0.95, sum by (agent, le) (rate(agent_run_duration_seconds_bucket[5m]))) > 60'
    summary: "The slowest 5% of runs take over 60 seconds"
    runbook_url: "docs/RUNBOOK.md#high-latency"

  - name: AgentSheddingRequests
    severity: critical
    metric: agent.requests.shed
    for: 5m
    query_example: 'sum by (agent) (rate(agent_requests_shed_total[5m])) > 0'
    summary: "Runs are refused because every slot is in use"
    runbook_url: "docs/RUNBOOK.md#shedding-requests"

  - name: AgentHighTokenUse
    severity: warning
    metric: gen_ai.client.token.usage
    for: 15m
    query_example: 'sum by (agent) (rate(gen_ai_client_token_usage_sum[15m])) > 3 * sum by (agent) (rate(gen_ai_client_token_usage_sum[1d]))'
    summary: "Token use is over three times the daily average"
    runbook_url: "docs/RUNBOOK.md#high-token-use"
````

Replace `ops/dashboard.json` with:

````json
{
  "uid": "agent-runtime",
  "title": "Agent runtime",
  "schemaVersion": 39,
  "version": 1,
  "refresh": "30s",
  "tags": [
    "agents"
  ],
  "templating": {
    "list": [
      {
        "name": "agent",
        "type": "query",
        "query": "label_values(agent_runs_total, agent)",
        "includeAll": true,
        "multi": true,
        "refresh": 2
      }
    ]
  },
  "panels": [
    {
      "id": 1,
      "type": "timeseries",
      "title": "Runs by outcome",
      "gridPos": {
        "h": 8,
        "w": 12,
        "x": 0,
        "y": 0
      },
      "targets": [
        {
          "refId": "A",
          "expr": "sum by (outcome) (rate(agent_runs_total{agent=~\"$agent\"}[5m]))",
          "legendFormat": "{{outcome}}"
        }
      ],
      "fieldConfig": {
        "defaults": {
          "unit": "reqps"
        },
        "overrides": []
      }
    },
    {
      "id": 2,
      "type": "timeseries",
      "title": "Run duration",
      "gridPos": {
        "h": 8,
        "w": 12,
        "x": 12,
        "y": 0
      },
      "targets": [
        {
          "refId": "A",
          "expr": "histogram_quantile(0.5, sum by (le) (rate(agent_run_duration_seconds_bucket{agent=~\"$agent\"}[5m])))",
          "legendFormat": "p50"
        },
        {
          "refId": "B",
          "expr": "histogram_quantile(0.95, sum by (le) (rate(agent_run_duration_seconds_bucket{agent=~\"$agent\"}[5m])))",
          "legendFormat": "p95"
        },
        {
          "refId": "C",
          "expr": "histogram_quantile(0.99, sum by (le) (rate(agent_run_duration_seconds_bucket{agent=~\"$agent\"}[5m])))",
          "legendFormat": "p99"
        }
      ],
      "fieldConfig": {
        "defaults": {
          "unit": "s"
        },
        "overrides": []
      }
    },
    {
      "id": 3,
      "type": "timeseries",
      "title": "Refused requests and limits reached",
      "gridPos": {
        "h": 8,
        "w": 12,
        "x": 0,
        "y": 8
      },
      "targets": [
        {
          "refId": "A",
          "expr": "sum(rate(agent_requests_shed_total{agent=~\"$agent\"}[5m]))",
          "legendFormat": "refused"
        },
        {
          "refId": "B",
          "expr": "sum by (limit) (rate(agent_limit_hits_total{agent=~\"$agent\"}[5m]))",
          "legendFormat": "{{limit}}"
        }
      ]
    },
    {
      "id": 4,
      "type": "timeseries",
      "title": "Tokens per second",
      "gridPos": {
        "h": 8,
        "w": 12,
        "x": 12,
        "y": 8
      },
      "targets": [
        {
          "refId": "A",
          "expr": "sum by (gen_ai_token_type) (rate(gen_ai_client_token_usage_sum{agent=~\"$agent\"}[5m]))",
          "legendFormat": "{{gen_ai_token_type}}"
        }
      ]
    }
  ]
}
````

Replace `ops/docker-compose.yml` with:

````yaml
# A local viewer for traces and metrics, and a Postgres for tests. The agent runs outside it:
#   docker compose -f ops/docker-compose.yml up -d
#   OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318 lab serve <agent>
# Then open http://localhost:18888.
services:
  otel-collector:
    image: otel/opentelemetry-collector-contrib:0.114.0
    command: ["--config=/etc/otelcol-contrib/config.yaml"]
    volumes:
      - ./otel-collector-config.yaml:/etc/otelcol-contrib/config.yaml:ro
    ports:
      - "127.0.0.1:4318:4318"
    depends_on:
      - viewer

  viewer:
    image: mcr.microsoft.com/dotnet/aspire-dashboard:9.1
    environment:
      DOTNET_DASHBOARD_UNSECURED_ALLOW_ANONYMOUS: "true"
    ports:
      - "127.0.0.1:18888:18888"

  # TEST_DATABASE_URL=postgres://postgres@127.0.0.1:5432/postgres task test:integration
  postgres:
    image: postgres:17-alpine
    environment:
      POSTGRES_HOST_AUTH_METHOD: trust
    ports:
      - "127.0.0.1:5432:5432"
````

Replace `ops/otel-collector-config.yaml` with:

````yaml
# Receives OTLP from agents and forwards it. To use another backend, change only `exporters`
# and the pipelines below; the agents stay the same. On GKE, use the `googlecloud` exporter.
receivers:
  otlp:
    protocols:
      http:
        endpoint: 0.0.0.0:4318

processors:
  batch:
    timeout: 2s

exporters:
  otlp/viewer:
    endpoint: viewer:18889
    tls:
      insecure: true

service:
  pipelines:
    traces:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp/viewer]
    metrics:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp/viewer]
    logs:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp/viewer]
````

Replace `scripts/smoke-test.sh` with:

````bash
#!/usr/bin/env bash
# Runs one conversation against a running agent.
#
# SERVICE_URL  default http://127.0.0.1:8080, where `lab serve` listens
# TOKEN        a bearer token, when the server needs one
# MESSAGE      default "Hello"
# USER_ID      default "smoke"
set -euo pipefail

SERVICE_URL="${SERVICE_URL:-http://127.0.0.1:8080}"
MESSAGE="${MESSAGE:-Hello}"
USER_ID="${USER_ID:-smoke}"
auth=()
if [ -n "${TOKEN:-}" ]; then
  auth=(--header "Authorization: Bearer ${TOKEN}")
fi

call() { curl --silent --show-error --fail-with-body --max-time 60 "${auth[@]+"${auth[@]}"}" "$@"; }

call "${SERVICE_URL}/healthz" >/dev/null
echo "[PASS] /healthz"
call "${SERVICE_URL}/readyz" >/dev/null
echo "[PASS] /readyz"

app="$(call "${SERVICE_URL}/list-apps" | jq --raw-output '.[0]')"
session="smoke-$(date +%s)-$$"
call --request POST --header 'Content-Type: application/json' --data '{}' \
  "${SERVICE_URL}/apps/${app}/users/${USER_ID}/sessions/${session}" >/dev/null
echo "[PASS] created session ${session} for ${app}"

body="$(jq --null-input --arg app "$app" --arg user "$USER_ID" --arg session "$session" \
  --arg text "$MESSAGE" \
  '{appName: $app, userId: $user, sessionId: $session, newMessage: {role: "user", parts: [{text: $text}]}}')"
events="$(call --request POST --header 'Content-Type: application/json' --data "$body" "${SERVICE_URL}/run")"
jq --exit-status 'any(.[]; any(.content.parts[]?; (.text // "") != ""))' <<<"$events" >/dev/null \
  || { echo "[FAIL] /run returned no text" >&2; exit 1; }
echo "[PASS] /run"

stream="$(call --no-buffer --request POST --header 'Content-Type: application/json' --data "$body" "${SERVICE_URL}/run_sse")"
if grep --quiet '^event: error' <<<"$stream" || ! grep --quiet '^data: ' <<<"$stream"; then
  echo "[FAIL] /run_sse did not stream a clean run" >&2
  exit 1
fi
echo "[PASS] /run_sse"
````



- [ ] **Step 4: Run the checks**

Run: `chmod +x scripts/*.sh && task lint && task verify-handoff && docker compose -f ops/docker-compose.yml config --quiet`
Expected: all exit 0. Skip the last command if Docker is not installed. `scripts/smoke-test.sh` is run in phase 3, when there is a server.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "docs: contracts, alerts and runbook for the agent runtime"
```

### Task 4: Product docs, rules and skills; phase gate

**Implements:** R8, R9

**Files:**
- Modify: `.agents/skills/add-endpoint/SKILL.md`
- Modify: `.agents/skills/handoff-audit/SKILL.md`
- Modify: `.agents/skills/incident-triage/SKILL.md`
- Modify: `AGENTS.md`
- Modify: `README.md`
- Modify: `SECURITY.md`
- Modify: `docs/ARCHITECTURE.md`
- Modify: `docs/HANDOFF_ACCEPTANCE.md`

**Interfaces:**
- Consumes: everything above.
- Produces: the rules in `AGENTS.md` that later work follows.

- [ ] **Step 1: Write the docs**

Replace `README.md` with:

````markdown
# Agent platform

Define an AI agent as a folder of files, try it, compare versions of it and serve it. No Rust needed to write an agent, and no cluster needed to start.

The platform is built on [gadk](https://github.com/sirhco/gadk-rust), a community Rust agent development kit. One small compiled runner loads any agent folder, so a prompt or model change never needs a rebuild.

> Stage 1 of 4: everything here runs on your machine. Later stages add experiments on a cluster, GitOps delivery with Argo CD and canary releases, and Google Cloud infrastructure. See [ADR-0004](docs/adr/0004-four-stages.md).

## Try it

```bash
mise install                      # the pinned tools
cargo install --path crates/lab   # the `lab` command

mkdir my-team && cd my-team
lab new my-bot                    # an agent that needs no cloud account
lab run my-bot "Hello"
lab experiment my-bot first       # compare two prompts
lab serve my-bot                  # http://127.0.0.1:8080
```

To use a real model, add it to `models.yaml` and name it in the agent's `agent.yaml`. The generated files show how.

## What a team writes

```text
models.yaml                 the models agents may use, with prices
tools.yaml                  the remote tools agents may use
agents/my-bot/
  agent.yaml                the agent: model, prompt, tools, sub-agents
  prompts/main.yaml         prompt versions and which one is in production
  evals/smoke.yaml          test conversations
  experiments/first.yaml    variants to compare
  deploy.yaml               optional limits
```

[docs/DATA_CONTRACTS.md](docs/DATA_CONTRACTS.md) describes every file.

| Command | Result |
|---|---|
| `lab new <agent>` | Create an agent folder |
| `lab validate [agent]` | Check one agent or all, without calling anything |
| `lab run <agent> [message]` | Send one message, or chat |
| `lab experiment <agent> <name>` | Compare variants and store a report |
| `lab prompt save <agent> <prompt> --file <path> [--label production]` | Add a prompt version |
| `lab serve <agent>` | Serve on this machine |

Exit codes: 0 success, 1 invalid input, 2 failure while running, 3 stopped by the cost cap.

## Call a served agent

Create a session, then send messages to it:

```bash
curl -X POST localhost:8080/apps/my_bot/users/me/sessions/s1 -H 'Content-Type: application/json' -d '{}'
curl -X POST localhost:8080/run_sse -H 'Content-Type: application/json' -d '{
  "appName": "my_bot", "userId": "me", "sessionId": "s1",
  "newMessage": {"role": "user", "parts": [{"text": "Hello"}]}
}'
```

`/run` returns all events at once. The full API is in [api/openapi.yaml](api/openapi.yaml).

## Work on the platform

| Path | Contents |
|---|---|
| `crates/runtime` | The library: loading, serving, limits and experiments |
| `crates/runner` | The container's binary: `serve`, `validate`, `experiment` |
| `crates/lab` | The researcher's command |
| `examples/team` | An example team folder |
| `docs/` | [Architecture](docs/ARCHITECTURE.md), [contracts](docs/DATA_CONTRACTS.md), [runbook](docs/RUNBOOK.md), decisions and the [handoff checklist](docs/HANDOFF_ACCEPTANCE.md) |
| `ops/` | Alerts, a dashboard and a local telemetry viewer |

```bash
task ci               # what CI runs
task verify-handoff   # docs, runbook anchors, seeds and tasks
```

[AGENTS.md](AGENTS.md) holds the rules for people and coding agents. MIT licensed; gadk is Apache-2.0.
````

Replace `AGENTS.md` with:

````markdown
# AGENTS.md: rules for people and coding agents

Follow these rules when you change this repository or help with an incident.

## 1. Commands

Run checks through `Taskfile.yml`, which CI uses too. `mise.toml` pins the tools.

```bash
task ci               # lint, tests, seeds, security, build
task verify-handoff   # docs, runbook anchors, seeds, tasks, skills, no placeholders
```

Never weaken a lint, skip a test, ignore a failed security check or bypass `scripts/verify-handoff.sh`.

## 2. Rules the code must keep

1. **Authenticate first.** A request without valid credentials gets 401 before its body is read and never takes a run slot. Only `runner serve --local` has no authentication, and it listens only on a loopback address.
2. **Bound everything.** Concurrent runs, model calls, tokens and time per run, and the cost of an experiment all have limits. A run that reaches one ends with an error naming it. Never add an unbounded queue or a task nothing waits for.
3. **Configuration, not code, defines an agent.** Files reject unknown keys. Agents name models and tools; only `models.yaml` and `tools.yaml` say what those are. Agents cannot start programs.
4. **Experiments never touch live systems.** They use the `test` endpoint of every tool.
5. **Telemetry over OTLP.** Logs are JSON with `trace_id`, `agent`, `git_sha` and `build_id`. Never log message content, tool arguments or credentials.
6. **No secrets in files.** Files name environment variables. Leave no unresolved placeholder markers, and keep the checkboxes in `docs/HANDOFF_ACCEPTANCE.md` unchecked until a real transfer.
7. **gadk problems are fixed in gadk**, not worked around here. Only its owner publishes it.

## 3. Change these together

| If you change | Also change, in the same pull request |
|---|---|
| A route, status code or request format | `api/openapi.yaml`, `docs/DATA_CONTRACTS.md` |
| A file format | `docs/DATA_CONTRACTS.md`, a seed in `crates/runtime/testdata/fuzz/`, `examples/team`, the templates in `crates/lab` |
| A metric or its labels | `docs/DATA_CONTRACTS.md`, `ops/alerts.yaml`, `ops/dashboard.json` |
| An alert | Its section in `docs/RUNBOOK.md` |
| A limit | `docs/DATA_CONTRACTS.md`, and tests for `/run`, `/run_sse` and experiments |
| A CI job's name | `.github/ruleset.json` |
| How the platform is split or delivered | An ADR in `docs/adr/` |

## 4. Skills

Load the matching skill from `.agents/skills/` before you start:

- `add-endpoint`: change a route, file format, metric or limit.
- `incident-triage`: read-only investigation of a running agent.
- `handoff-audit`: check readiness before a transfer.

## 5. What an agent may do alone

- **Alone:** read code, run the tasks above, use `lab` with `fake` models or test endpoints, read `/healthz` and `/readyz`, draft pull requests.
- **With a person's approval:** anything that changes production, including deployments, rollbacks, moving a deployed `production` prompt label, rotating secrets, applying `scripts/apply-gh-rulesets.sh` without `--dry-run`, and deleting resources. Also experiments that call paid models.
- **Never:** paste conversations, personal data, tokens or secrets into prompts, issues or logs. Share only `trace_id`, session ID, agent name, outcome and limit name.
````

Replace `SECURITY.md` with:

````markdown
# Security policy

## Supported versions

Fixes go to `main` and the latest release.

## Report a vulnerability

Do not open a public issue. Use **Security > Report a vulnerability** on this repository, and include:

- the affected file, command or route
- the smallest steps that reproduce it, without real secrets or personal data
- the impact, for example bypassed authentication, a bypassed limit or a leaked secret

| Severity | Acknowledged within | Fixed within |
|---|---|---|
| Critical | 24 hours | 48 hours |
| High | 48 hours | 7 days |
| Medium | 5 business days | 30 days |
| Low | 10 business days | Next release |

## Built-in protection

- **Authentication before parsing.** Outside local mode the runner needs an authenticator, and rejects a request before it reads the body.
- **Limits.** Concurrent runs, and the model calls, tokens and time of each run, are bounded.
- **No programs from configuration.** An agent folder cannot start a process. It reaches only the tools in `tools.yaml`.
- **Secrets stay in the environment.** Files name environment variables. `task sec` scans the Git history.
- **Small image.** The container runs as a non-root user and has no shell.
- **Supply chain.** CI fails on known vulnerabilities in dependencies. Releases have checksums, an SBOM and build provenance.

## What stays with each team

- Model output is untrusted. Validate it before another system acts on it.
- Remove personal data before it reaches a model, and check each provider's retention terms.
- A tool with a `live` endpoint acts with the runner's credentials. Give those the least access that works.
````

Replace `docs/ARCHITECTURE.md` with:

````markdown
# Architecture

## Overview

An agent is a folder of files. One compiled program, the runner, loads a folder and serves it, checks it or runs experiments on it. `lab` is the same library behind a command for researchers.

```mermaid
flowchart LR
  Files["Agent folder, models.yaml, tools.yaml"] --> Runtime["crates/runtime"]
  Lab["lab (laptop)"] --> Runtime
  Runner["runner (container)"] --> Runtime
  Runtime --> gadk["gadk crates"]
  gadk --> Models["Vertex AI, OpenAI-compatible servers"]
  gadk --> Tools["MCP and OpenAPI tools"]
  Runtime --> Sessions["Postgres sessions"]
  Runtime --> OTLP["OTLP collector"]
  Runtime --> Reports["Experiment reports"]
```

| Module of `crates/runtime` | Purpose |
|---|---|
| `config` | Reads each file strictly |
| `models` | Builds the models in `models.yaml`, with fallback and an output cap |
| `tools` | Builds the tools in `tools.yaml`, live or test |
| `agent` | Builds one agent from its folder |
| `validate` | Checks a folder without contacting anything |
| `limits` | Bounds the calls, tokens and time of each run |
| `cost` | Adds up what an experiment spends |
| `serve` | The HTTP server, its run slots and its drain |
| `chat` | A conversation without a server |
| `experiment` | Compares variants and records what was compared |
| `sessions`, `telemetry`, `metrics` | Stored conversations; logs, traces and metrics |
| `commands` | What `runner` and `lab` share |

## A request

1. `/healthz` and `/readyz` answer without authentication.
2. Every other request is authenticated before its body is read.
3. `/run` and `/run_sse` take a run slot, or get 503 with `Retry-After`. The slot is held until the response ends or the client leaves.
4. gadk runs the agent. A plugin counts model calls and tokens; the server ends the run at its deadline.
5. A model that fails before it answers is replaced once by its fallback.

## Prompts

The server rereads prompt files every 30 seconds, so a changed Kubernetes ConfigMap takes effect without a restart. If a file is broken, or a prompt in use has lost its `production` label, the last good prompts stay in use and a warning is logged.

## Shutdown

On SIGTERM, `/readyz` answers 503 at once. The server keeps accepting requests for `drain_delay_seconds`, so load balancers can notice, then lets active runs finish for up to `drain_timeout_seconds`. It sends its remaining telemetry and exits 0.

Set the pod's `terminationGracePeriodSeconds` above the sum of both.

## Experiments

An experiment runs the same conversations against 2 to 10 variants, which differ in the root agent's model, a prompt version or the agent file. The cost of every model call is added up, the judge's included. When it reaches `max_cost_usd`, no new call starts. Calls already in flight finish, so the total can exceed the cap by up to four conversations' calls.

Each report has a run record beside it with a hash of the inputs, the Git commit, and the prompt versions and models of each variant.

## Decisions

- [ADR-0002](adr/0002-ai-service-guardrails.md): guardrails for model calls
- [ADR-0003](adr/0003-config-first-agents.md): agents are configuration
- [ADR-0004](adr/0004-four-stages.md): four stages and two ways to roll out
````

Replace `docs/HANDOFF_ACCEPTANCE.md` with:

````markdown
# Handoff checklist

Complete this when the platform, or an agent on it, moves to another team. `task verify-handoff` checks the repository; `./scripts/verify-handoff.sh --strict` also requires every box here to be checked. In this repository the boxes stay unchecked.

## 1. Ownership

- [ ] The receiving team and its on-call rotation are named in `.github/CODEOWNERS` and the service catalog.
- [ ] Every alert in `ops/alerts.yaml` exists in the monitoring system, and a test alert reached the on-call person.
- [ ] The receiving team can open the dashboard, the logs and the traces.

## 2. Repository

- [ ] `scripts/apply-gh-rulesets.sh` has been applied: two reviewers and all four CI checks are required on `main`.
- [ ] CI passes on `main`.
- [ ] Accounts of people who are leaving have been removed.

## 3. Secrets

Record names only, never values.

| Purpose | Environment variable | Where it is stored | Rotation |
|---|---|---|---|
| Session database | the `url_env` in `platform.yaml` | | |
| Model API keys | each `api_key_env` in `models.yaml` | | |
| Tool tokens | each `bearer_env` in `tools.yaml` | | |

- [ ] The table lists every secret, and the receiving team can rotate each one.
- [ ] `task sec` passes on the full history.

## 4. Each agent

- [ ] Its limits in `deploy.yaml` fit its traffic, and its budget is agreed.
- [ ] Its evals cover the conversations that matter, and the last experiment report has been read.
- [ ] Structured output is validated before another system acts on it.
- [ ] Personal data is removed before it reaches a model, or its use is approved, and the provider's retention terms are known.
- [ ] Every tool's credentials have the least access that works.
- [ ] The rules for coding agents in `AGENTS.md` have been read.

## 5. Practice

| Exercise | Runbook section | Done |
|---|---|---|
| Fill every run slot; see 503 and recovery | `docs/RUNBOOK.md#shedding-requests` | [ ] |
| Break a prompt file; see the old prompt stay in use | `docs/RUNBOOK.md#prompt-does-not-change` | [ ] |
| Stop a pod during a run; see the run finish | `docs/ARCHITECTURE.md#shutdown` | [ ] |
| Rotate a secret | `docs/RUNBOOK.md#rotate-a-secret` | [ ] |
| Roll back | `docs/RUNBOOK.md#roll-back` | [ ] |

## 6. Sign-off

| Role | Name | Date | Signed |
|---|---|---|---|
| Delivering team | | | [ ] |
| Receiving team | | | [ ] |
| Operations | | | [ ] |
| Security | | | [ ] |
````

Leave every checkbox in `docs/HANDOFF_ACCEPTANCE.md` unchecked.

- [ ] **Step 2: Write the skills**

Replace `.agents/skills/add-endpoint/SKILL.md` with:

````markdown
---
name: add-endpoint
description: Contract-first steps for changing a route, team file format, metric or limit, keeping the API contract, docs, seeds, alerts, runbook and examples in step.
---

# Change a contract

Use this for a new or changed route, file format, metric or limit.

1. **Write the contract.**
   - Route: `api/openapi.yaml`, with every status code. Prefer a change in gadk when the route is one of gadk's.
   - File format or metric: `docs/DATA_CONTRACTS.md`.
   - New way to fail: an alert in `ops/alerts.yaml` and a section in `docs/RUNBOOK.md`.
2. **Write failing tests.**
   - Integration tests in `crates/runtime/tests/`, using `fake` models. Cover the refusal as well as the success: 401 before the body is read, 503 when full, and an error that names the limit.
   - File format: an `ok-` and a `bad-` seed in `crates/runtime/testdata/fuzz/<kind>/`.
3. **Implement it.** Keep the rules in section 2 of `AGENTS.md`.
4. **Update what shows the format:** `examples/team` and the templates in `crates/lab`.
5. **Run** `task ci` and `task verify-handoff`, then complete the pull request template.
````

Replace `.agents/skills/handoff-audit/SKILL.md` with:

````markdown
---
name: handoff-audit
description: Audit whether this repository or an agent on it is ready to move to another team, using verify-handoff, the acceptance checklist, CI governance and the secret inventory.
---

# Audit a handoff

Read-only. Report what is missing; do not check boxes for people.

1. Run `task verify-handoff` and `task ci`. Both must pass.
2. Run `./scripts/verify-handoff.sh --strict`. It lists the unchecked items in `docs/HANDOFF_ACCEPTANCE.md`.
3. Compare the secret table there with every `url_env`, `api_key_env` and `bearer_env` in the team's files. Flag any that is missing or has no rotation. Never print a value.
4. Compare the job names in `.github/workflows/ci.yml` with the required checks in `.github/ruleset.json`, and run `./scripts/apply-gh-rulesets.sh --repo <owner/repo> --dry-run`.
5. For each agent, run `lab validate` and check that its limits and evals are its own, not only the defaults.

End with a short table: item, ready or not, who must act.
````

Replace `.agents/skills/incident-triage/SKILL.md` with:

````markdown
---
name: incident-triage
description: Read-only investigation of a running agent from health checks, metrics, logs and traces, leading to the matching docs/RUNBOOK.md section, with human approval before any change.
---

# Triage an incident

Read-only. Never deploy, roll back, move a prompt label or rotate a secret without a person's approval. Never copy conversations, tokens or personal data; share only `trace_id`, session ID, agent, outcome and limit name.

1. Ask for `SERVICE_URL`; do not guess it. Then:

   ```bash
   curl -fsS "$SERVICE_URL/healthz"
   curl -sS -w ' %{http_code}\n' "$SERVICE_URL/readyz"
   ```

2. Match the signal to a section of `docs/RUNBOOK.md`:

   | Signal | Section |
   |---|---|
   | `agent.runs` with outcome `error` | `#high-error-rate` |
   | `agent.run.duration` rising | `#high-latency` |
   | 503 with `Retry-After`, `agent.requests.shed` | `#shedding-requests` |
   | `gen_ai.client.token.usage` rising | `#high-token-use` |
   | `limit reached: …`, `agent.limit.hits` | `#runs-reach-a-limit` |
   | An old prompt still in use | `#prompt-does-not-change` |
   | The process exits at startup | `#does-not-start` |

3. Report the `git_sha` and `build_id` from the logs, one or two `trace_id` values, the likely cause with its evidence, the runbook's fix, and how to confirm it worked.
4. Wait for approval before anything that changes the system.
````



- [ ] **Step 3: Check that nothing of the template is left**

Run: `git add -A && git grep -liE 'webhook|azure|azdo' -- ':!docs/orchestration'`
Expected: no output (exit 1).

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "docs: describe the agent platform"
```

- [ ] **Step 5: Run the phase gate on a clean checkout**

```bash
gate=$(mktemp -d)
git clone --quiet . "$gate/repo"
(cd "$gate/repo" && mise trust --quiet && eval "$(mise env -s bash)" && task ci && task verify-handoff)
```

Expected: exit 0. `cargo audit` and `gitleaks` find nothing. Report the result; do not push.
