//! The files a team writes. Every struct rejects unknown keys.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gadk_prompts::validate_name;
use serde::de::{DeserializeOwned, Error as _, Unexpected};
use serde::{Deserialize, Deserializer};

use crate::error::{Problem, Problems};
use crate::yaml_error;

/// Reads one YAML file. The error names the file, the place and, where it can, the field. It never
/// quotes a value, which may be a secret pasted in by mistake.
pub fn read_yaml<T: DeserializeOwned>(path: &Path) -> Result<T, Problem> {
    let text = std::fs::read_to_string(path).map_err(|e| Problem::new(path, e))?;
    parse_yaml(&text).map_err(|e| Problem::new(path, e))
}

/// The YAML files in `dir` and in the folders under it that `enter` accepts, sorted; none when there
/// is no such folder. Names starting with `.` are left out, as gadk does: hidden files, and
/// `..data` and `..<timestamp>`, where a Kubernetes ConfigMap volume holds its files again.
pub(crate) fn yaml_files(
    dir: &Path,
    enter: &impl Fn(&Path) -> bool,
    problems: &mut Problems,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return out;
    }
    let read = std::fs::read_dir(dir).and_then(|entries| {
        entries
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()
    });
    let mut found = problems
        .check(read.map_err(|e| Problem::new(dir, e)))
        .unwrap_or_default();
    found.sort();
    for path in found {
        let name = path.file_name().unwrap_or_default();
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        if path.is_dir() {
            if enter(&path) {
                out.extend(yaml_files(&path, enter, problems));
            }
        } else if path.extension().is_some_and(|e| e == "yaml") {
            out.push(path);
        }
    }
    out
}

/// Parses one YAML document.
pub fn parse_yaml<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    let options = serde_saphyr::options! { with_snippet: false };
    serde_saphyr::from_str_with_options(text, options).map_err(|e| yaml_error::describe(&e, text))
}

/// Reads a value that `ok` must accept, for files that are read without a `load` function.
/// `expected` names the key, because serde-saphyr gives such an error the place of the whole map.
fn checked<'de, D, T>(d: D, expected: &str, ok: impl FnOnce(&T) -> bool) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let value = T::deserialize(d)?;
    if ok(&value) {
        Ok(value)
    } else {
        Err(D::Error::invalid_value(
            Unexpected::Other("value"),
            &expected,
        ))
    }
}

fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn audience<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, "`audience` not to be empty", |s: &String| !is_blank(s))
}

fn url_env<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, "`url_env` not to be empty", |s: &String| !is_blank(s))
}

fn service_accounts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    checked(
        d,
        "`allowed_service_accounts` to hold no empty entries",
        |v: &Vec<String>| !v.iter().any(|s| is_blank(s)),
    )
}

fn drain_delay<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let expected = format!("`drain_delay_seconds` to be at most {MAX_SECONDS}");
    checked(d, &expected, |s| *s <= MAX_SECONDS)
}

fn drain_timeout<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let expected = format!("`drain_timeout_seconds` to be at most {MAX_SECONDS}");
    checked(d, &expected, |s| *s <= MAX_SECONDS)
}

/// Whether `url` is an http or https URL with a host. The parser alone would also take `http:x` and
/// `http:///x`, and read the `x` as the host.
pub(crate) fn is_http_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|r| !r.starts_with('/')) && url::Url::parse(url).is_ok()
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

impl ModelEntry {
    /// The environment variable with this model's API key.
    pub fn key_env(&self) -> Option<&str> {
        let default = (self.provider == Provider::Openai).then_some("OPENAI_API_KEY");
        self.api_key_env.as_deref().or(default)
    }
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
            for (key, value) in [
                ("model", Some(&m.model)),
                ("location", m.location.as_ref()),
                ("project", m.project.as_ref()),
                ("api_key_env", m.api_key_env.as_ref()),
            ] {
                if value.is_some_and(|v| is_blank(v)) {
                    bad(key, "must not be empty");
                }
            }
            if m.base_url.as_ref().is_some_and(|u| !is_http_url(u)) {
                bad("base_url", "must be an http or https URL with a host");
            }
            for (i, reply) in m.replies.iter().enumerate() {
                if reply.call.as_ref().is_some_and(|c| is_blank(&c.name)) {
                    bad(&format!("replies[{i}].call.name"), "must not be empty");
                }
            }
            if m.provider == Provider::AnthropicVertex && m.location.is_none() {
                bad("location", "is required for anthropic_vertex");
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
                    None => bad("fallback", "no model in this file has this name"),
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
                    problems.push(path, format!("tools.{name}.spec: no such file"));
                }
                _ => {}
            }
            for (key, url) in [
                ("live", Some(&t.endpoints.live)),
                ("test", t.endpoints.test.as_ref()),
            ] {
                if url.is_some_and(|u| !is_http_url(u)) {
                    problems.push(
                        path,
                        format!(
                            "tools.{name}.endpoints.{key}: must be an http or https URL with a host"
                        ),
                    );
                }
            }
            if t.auth.as_ref().is_some_and(|a| is_blank(&a.bearer_env)) {
                problems.push(
                    path,
                    format!("tools.{name}.auth.bearer_env: must not be empty"),
                );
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
    #[serde(default = "default_drain_delay", deserialize_with = "drain_delay")]
    pub drain_delay_seconds: u64,
    #[serde(default = "default_drain_timeout", deserialize_with = "drain_timeout")]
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
    #[serde(deserialize_with = "audience")]
    pub audience: String,
    #[serde(deserialize_with = "service_accounts")]
    pub allowed_service_accounts: Vec<String>,
    /// Whether a caller may name any `user_id`; otherwise only its own.
    #[serde(default)]
    pub act_as_users: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsEntry {
    #[serde(deserialize_with = "url_env")]
    pub url_env: String,
}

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
    #[serde(
        default = "default_service_account",
        deserialize_with = "service_account"
    )]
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
                    let ok =
                        |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b);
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

/// `deploy/<env>/environment.yaml`: where an environment's agents run, and which tool brings them
/// there. Read it with [`EnvironmentFile::load`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentFile {
    pub gitops: GitopsTool,
    /// The URL that the tool reads.
    #[serde(deserialize_with = "repository")]
    pub repository: String,
    #[serde(default = "default_branch", deserialize_with = "branch")]
    pub branch: String,
    /// The team folder in the repository, without `./` at the start and `/` at the end.
    #[serde(default = "default_path", deserialize_with = "team_path")]
    pub path: String,
    /// Flux only: the Secret with the credentials for the repository.
    #[serde(default, deserialize_with = "repository_secret")]
    pub repository_secret: Option<String>,
    #[serde(deserialize_with = "namespace")]
    pub namespace: String,
    /// `<name>@sha256:<digest>`.
    #[serde(deserialize_with = "image")]
    pub image: String,
    pub canary: bool,
    /// The URL that Argo Rollouts asks.
    #[serde(default, deserialize_with = "prometheus")]
    pub prometheus: Option<String>,
    /// Plain settings; keys belong in the Secret.
    #[serde(default, deserialize_with = "environment_env")]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitopsTool {
    ArgoCd,
    Flux,
}

/// The settings `env` may have in an environment.
const ENVIRONMENT_ENV: [&str; 3] = ["GOOGLE_CLOUD_PROJECT", OTLP_ENDPOINT, OTLP_PROTOCOL];
const OTLP_ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const OTLP_PROTOCOL: &str = "OTEL_EXPORTER_OTLP_PROTOCOL";

impl EnvironmentFile {
    /// Reads and checks the file.
    pub fn load(path: &Path) -> Result<Self, Problem> {
        let text = std::fs::read_to_string(path).map_err(|e| Problem::new(path, e))?;
        Self::parse(&text).map_err(|e| Problem::new(path, e))
    }

    /// Like [`load`](Self::load), for the text of a file.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = parse_yaml(text)?;
        if file.repository_secret.is_some() && file.gitops == GitopsTool::ArgoCd {
            let why = "is only for Flux; Argo CD keeps the credentials for repositories itself";
            return Err(format!("repository_secret: {why}"));
        }
        if file.canary && file.prometheus.is_none() {
            return Err("prometheus: is required with a canary, which asks it".to_owned());
        }
        if file.canary && !file.env.contains_key(OTLP_ENDPOINT) {
            let why = "is required with a canary, which compares the agents' metrics";
            return Err(format!("env.{OTLP_ENDPOINT}: {why}"));
        }
        Ok(file)
    }
}

fn default_branch() -> String {
    "main".to_owned()
}

fn default_path() -> String {
    ".".to_owned()
}

/// Whether a template or a pattern of the GitOps tool takes every character of `s` as it is.
fn is_plain(s: &str, more: &[u8]) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b) || more.contains(&b);
    !s.is_empty() && s.bytes().all(plain)
}

fn repository<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`repository` to be a URL with https://, ssh:// or http://, without a password";
    checked(d, expected, |s: &String| {
        // The parser alone would read `https:///x` as the host `x`, and take `HTTPS://`.
        let starts_well = s.split_once("://").is_some_and(|(scheme, rest)| {
            ["https", "ssh", "http"].contains(&scheme) && !rest.starts_with('/')
        });
        starts_well
            && is_plain(s, b"/:@%~+")
            && url::Url::parse(s).is_ok_and(|u| {
                u.host_str().is_some_and(|h| !h.is_empty())
                    && u.password().is_none()
                    && (u.scheme() == "ssh" || u.username().is_empty())
            })
    })
}

fn branch<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`branch` to be a branch of letters, digits, '-', '_', '.' and '/'";
    checked(d, expected, |s: &String| {
        is_plain(s, b"/") && !s.starts_with('-')
    })
}

fn team_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let expected = "`path` to be a folder in the repository: relative, without '..', and of \
                    letters, digits, '-', '_', '.' and '/'";
    let mut path = checked(d, expected, |s: &String| {
        is_plain(s, b"/") && !s.starts_with('/') && !s.split('/').any(|part| part == "..")
    })?;
    path = path
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect::<Vec<_>>()
        .join("/");
    Ok(if path.is_empty() {
        default_path()
    } else {
        path
    })
}

fn repository_secret<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let expected = "`repository_secret` to be a Kubernetes name";
    checked(d, expected, |s: &Option<String>| {
        s.as_deref().is_none_or(is_resource_name)
    })
}

/// An http or https URL with a host, and without a user name, a password or a query.
fn is_plain_http_url(url: &str) -> bool {
    is_http_url(url) && is_plain(url, b"/:%~+")
}

fn prometheus<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let expected = "`prometheus` to be an http or https URL with a host";
    checked(d, expected, |s: &Option<String>| {
        s.as_deref().is_none_or(is_plain_http_url)
    })
}

fn environment_env<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let expected = format!("`env` to have only {}", ENVIRONMENT_ENV.join(", "));
    let env = checked(d, &expected, |env: &BTreeMap<String, String>| {
        env.keys().all(|k| ENVIRONMENT_ENV.contains(&k.as_str()))
    })?;
    let wrong = |key: &str, ok: fn(&str) -> bool| env.get(key).is_some_and(|v| !ok(v));
    let expected = if wrong(OTLP_ENDPOINT, is_plain_http_url) {
        format!(
            "`env.{OTLP_ENDPOINT}` to be an http or https URL with a host, without a user name, \
             a password or a query"
        )
    } else if wrong(OTLP_PROTOCOL, |v| v == "http/protobuf") {
        // The runner sends nothing else, and would ignore another value.
        format!("`env.{OTLP_PROTOCOL}` to be http/protobuf")
    } else {
        return Ok(env);
    };
    Err(D::Error::invalid_value(
        Unexpected::Other("value"),
        &expected.as_str(),
    ))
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

/// Far more than one process can serve, and far below where tokio's semaphore panics.
const MAX_CONCURRENT_RUNS: usize = 10_000;

/// A day, in seconds. Far longer than a run or a drain should take, and far below where adding
/// the time to a clock panics.
const MAX_SECONDS: u64 = 86_400;

/// The names that an agent folder gives a meaning.
const FIXED_NAMES: [&str; 5] = [
    "agent.yaml",
    "deploy.yaml",
    "prompts",
    "evals",
    "experiments",
];

/// Whether `path` has the name `fixed`, in any case.
pub fn is_named(path: &Path, fixed: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(fixed))
}

/// Refuses a fixed name in another case. A disk that ignores case finds the file, and another one
/// silently does without it.
pub fn check_names(agent_dir: &Path) -> Result<(), Problem> {
    let entries = match std::fs::read_dir(agent_dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        entries => entries.map_err(|e| Problem::new(agent_dir, e))?,
    };
    for entry in entries {
        let path = entry.map_err(|e| Problem::new(agent_dir, e))?.path();
        let wrong = |fixed: &&str| is_named(&path, fixed) && !path.ends_with(fixed);
        if let Some(fixed) = FIXED_NAMES.into_iter().find(wrong) {
            return Err(Problem::new(&path, format!("must be named {fixed}")));
        }
    }
    Ok(())
}

impl DeployFile {
    /// The file in `agent_dir`, or the defaults when there is none. Also checks the names in the
    /// folder, because an absent file is no error.
    pub fn load(agent_dir: &Path) -> Result<Self, Problem> {
        check_names(agent_dir)?;
        let path = agent_dir.join("deploy.yaml");
        // A broken link or a folder that cannot be read is an error, not an absent file.
        if let Err(e) = std::fs::symlink_metadata(&path)
            && e.kind() == ErrorKind::NotFound
        {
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
        for (key, max, ok) in [
            (
                "max_concurrent_runs",
                MAX_CONCURRENT_RUNS as u64,
                l.max_concurrent_runs <= MAX_CONCURRENT_RUNS,
            ),
            (
                "max_model_calls",
                u64::from(MAX_MODEL_CALLS),
                l.max_model_calls <= MAX_MODEL_CALLS,
            ),
            (
                "run_timeout_seconds",
                MAX_SECONDS,
                l.run_timeout_seconds <= MAX_SECONDS,
            ),
        ] {
            if !ok {
                return Err(Problem::new(
                    &path,
                    format!("limits.{key}: must be at most {max}"),
                ));
            }
        }
        Ok(file)
    }
}

/// One `prompts/<name>.yaml`, as gadk's `FileStore` writes it. Used only to report unknown keys and
/// values gadk refuses; gadk reads the file.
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

impl PromptDoc {
    /// Reads and checks the file of the prompt `name`.
    pub fn load(path: &Path, name: &str) -> Result<Self, Problem> {
        validate_name(name).map_err(|e| Problem::new(path, e))?;
        let doc: Self = read_yaml(path)?;
        if doc.name != name {
            return Err(Problem::new(path, "name: must match the file name"));
        }
        // gadk numbers a new version after the last one in the file.
        if !doc.versions.is_sorted_by(|a, b| a.version < b.version) {
            return Err(Problem::new(
                path,
                "versions: must be in ascending order of `version`, each number once",
            ));
        }
        Ok(doc)
    }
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
    #[serde(deserialize_with = "timestamp")]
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
    #[serde(deserialize_with = "rollout_version")]
    pub version: u32,
    #[serde(deserialize_with = "rollout_percent")]
    pub percent: u8,
}

fn rollout_version<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    checked(d, "`version` to be 1 or more", |v| *v >= 1)
}

fn rollout_percent<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    checked(d, "`percent` to be 1 to 99", |p| (1..=99).contains(p))
}

fn timestamp<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(
        d,
        "`created_at` to be a time such as 2026-12-21T09:30:00Z",
        |s: &String| is_rfc3339(s).is_some(),
    )
}

/// `Some` when `text` is an RFC 3339 time, the form gadk writes.
fn is_rfc3339(text: &str) -> Option<()> {
    fn digits(s: &str) -> Option<u32> {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())?
    }
    // 2026-12-21T09:30:00, an optional fraction, then Z or an offset.
    let (time, rest) = text.split_at_checked(19)?;
    let field = |from: usize, to: usize| digits(time.get(from..to)?);
    let separators = [(4, "-"), (7, "-"), (10, "Tt "), (13, ":"), (16, ":")];
    if !separators
        .iter()
        .all(|(at, any)| any.as_bytes().contains(&time.as_bytes()[*at]))
    {
        return None;
    }
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let days = match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(1..=days).contains(&day)
        || field(11, 13)? > 23
        || field(14, 16)? > 59
        || field(17, 19)? > 60
    {
        return None;
    }
    let zone = match rest.strip_prefix('.') {
        Some(fraction) => {
            let zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
            if zone.len() == fraction.len() {
                return None;
            }
            zone
        }
        None => rest,
    };
    if zone == "Z" || zone == "z" {
        return Some(());
    }
    let (hours, minutes) = zone.strip_prefix(['+', '-'])?.split_once(':')?;
    let ok =
        hours.len() == 2 && minutes.len() == 2 && digits(hours)? <= 23 && digits(minutes)? <= 59;
    ok.then_some(())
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
        if file.set.as_os_str().is_empty() {
            return bad("set: must not be empty");
        }
        for (key, value) in [("judge", &file.judge), ("simulator", &file.simulator)] {
            if value.as_ref().is_some_and(|v| is_blank(v)) {
                return bad(&format!("{key}: must not be empty"));
            }
        }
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
            let prompt = v.prompt.as_ref().and_then(|p| p.name.as_ref());
            for (key, value) in [("model", v.model.as_ref()), ("prompt.name", prompt)] {
                if value.is_some_and(|v| is_blank(v)) {
                    return bad(&format!("variants[{i}].{key}: must not be empty"));
                }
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
                "models.a.fallback: no model",
            ),
            (
                "provider: fake, model: f, price: {input: -1, output: 1}",
                "models.a.price",
            ),
            ("provider: fake, model: f, pirce: 1", "pirce"),
            ("provider: other, model: f", "`provider`"),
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

    #[test]
    fn a_cluster_file_is_read_strictly() {
        let image = format!("r.example/runner@sha256:{}", "0a".repeat(32));
        let base = format!("namespace: team-a\nimage: '{image}'\nreports: gs://b/lab\n");
        let read = |more: &str| parse_yaml::<ClusterFile>(&format!("{base}{more}\n"));
        let f = read("").unwrap();
        assert_eq!(
            (f.namespace.as_str(), f.image, f.reports.as_str()),
            ("team-a", image.clone(), "gs://b/lab")
        );
        assert_eq!(
            (f.service_account.as_str(), f.keys_secret.as_str()),
            ("experiment", "experiment-keys")
        );
        assert_eq!(
            (f.cpu.as_str(), f.memory.as_str(), f.time_limit_seconds),
            ("1", "1Gi", 3600)
        );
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
            (
                "google_credentials_secret: a/b",
                "`google_credentials_secret`",
            ),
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

    #[test]
    fn an_environment_file_is_read_strictly() {
        let image = format!("r.example/runner@sha256:{}", "0a".repeat(32));
        let base = format!(
            "gitops: flux\nrepository: https://git.example/team.git\nnamespace: agents-staging\nimage: '{image}'\n"
        );
        let read = |more: &str| EnvironmentFile::parse(&format!("{base}{more}\n"));
        let f = read("canary: false").unwrap();
        assert_eq!((f.branch.as_str(), f.path.as_str()), ("main", "."));
        assert!(f.env.is_empty() && f.prometheus.is_none());
        let canary = "canary: true\nprometheus: http://p.monitoring:9090\n";
        let endpoint = "env: {OTEL_EXPORTER_OTLP_ENDPOINT: 'http://c:4318'}";
        read(&format!("{canary}{endpoint}")).unwrap();
        for (path, want) in [
            (".", "."),
            ("./", "."),
            ("./examples/team/", "examples/team"),
            ("a//b", "a/b"),
        ] {
            let f = read(&format!("canary: false\npath: {path}")).unwrap();
            assert_eq!(f.path, want, "{path}");
        }
        for (bad, want) in [
            ("canary: true", "prometheus: is required"),
            (canary, "env.OTEL_EXPORTER_OTLP_ENDPOINT: is required"),
            ("canary: false\nqueue: fast", "queue"),
            ("canary: false\npath: /a", "`path`"),
            ("canary: false\npath: a/../b", "`path`"),
            ("canary: false\npath: 'a*'", "`path`"),
            ("canary: false\nbranch: '{{ x }}'", "`branch`"),
            ("canary: false\nprometheus: p:9090", "`prometheus`"),
            (
                "canary: false\nrepository_secret: a/b",
                "`repository_secret`",
            ),
            ("canary: false\nenv: {OPENAI_API_KEY: k}", "`env`"),
            ("canary: false\nenv: {STORAGE_EMULATOR_HOST: k}", "`env`"),
        ] {
            let e = read(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
        for start in ["canary: false\n", canary] {
            for value in ["", "collector", "http://u:hunter2@c:4318"] {
                let env = format!("env: {{OTEL_EXPORTER_OTLP_ENDPOINT: '{value}'}}");
                let e = read(&format!("{start}{env}")).expect_err(value);
                let want = "`env.OTEL_EXPORTER_OTLP_ENDPOINT` to be an http or https URL";
                assert!(e.contains(want), "{value}: {e}");
                assert!(!e.contains("hunter2"), "{e}");
            }
        }
        let protocol = |value: &str| {
            let env = format!("env: {{OTEL_EXPORTER_OTLP_PROTOCOL: '{value}'}}");
            read(&format!("canary: false\n{env}"))
        };
        protocol("http/protobuf").unwrap();
        for value in ["grpc", "http/json", ""] {
            let e = protocol(value).expect_err(value);
            let want = "`env.OTEL_EXPORTER_OTLP_PROTOCOL` to be http/protobuf";
            assert!(e.contains(want), "{value}: {e}");
            assert!(value.is_empty() || !e.contains(value), "{value}: {e}");
        }
        for url in [
            "HTTPS://git.example/team",
            "git@github.com:a/b.git",
            "file:///a",
            "https:///a",
            "https://user:pass@git.example/a",
            "https://token@git.example/a",
            "https://git.example/{{a}}",
        ] {
            let text = base.replace("https://git.example/team.git", &format!("'{url}'"));
            let e = EnvironmentFile::parse(&format!("{text}canary: false\n")).unwrap_err();
            assert!(e.contains("`repository`"), "{url}: {e}");
        }
        let ssh = base.replace("https://", "ssh://git@");
        EnvironmentFile::parse(&format!("{ssh}canary: false\n")).unwrap();
        let argo = base.replace("flux", "argo-cd");
        let e = EnvironmentFile::parse(&format!("{argo}canary: false\nrepository_secret: s\n"));
        assert!(e.unwrap_err().contains("only for Flux"));
    }
}
