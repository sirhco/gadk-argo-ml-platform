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
