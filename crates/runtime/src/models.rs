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
