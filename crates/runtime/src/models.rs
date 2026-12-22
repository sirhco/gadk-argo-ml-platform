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
use gadk_guard::TokenUsage;
use gadk_model::{Backend, FallbackLlm, LiveConnection, Llm, LlmRequest, LlmResponse, ModelError};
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

    /// The model `name`: outermost the output cap, then the fallback, then for each client the
    /// cost meter, so that every call is checked and paid for on its own.
    pub async fn build(&self, name: &str, options: &ModelOptions) -> Result<Arc<dyn Llm>, String> {
        let entry = self
            .entry(name)
            .ok_or_else(|| format!("unknown model {name:?} (not in models.yaml)"))?;
        if options.stand_ins {
            return Ok(Arc::new(FakeModel::new(name, Vec::new())));
        }
        let metered = |name: &str, inner| match &options.meter {
            Some(meter) => Arc::new(Metered {
                inner,
                label: name.to_owned(),
                meter: meter.clone(),
            }),
            None => inner,
        };
        let mut chain = FallbackLlm::new(metered(name, self.client(name, entry).await?));
        for backup in self.with_fallback(name).skip(1) {
            if let Some(e) = self.entry(backup) {
                chain = chain.with_fallback(metered(backup, self.client(backup, e).await?));
            }
        }
        let chain = chain.with_labels(self.with_fallback(name));
        Ok(Arc::new(Capped {
            inner: Arc::new(chain),
            max: options.max_output_tokens,
        }))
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
            Provider::Openai => self
                .openai_config(e)
                .and_then(|c| gadk_openai::new_model(&e.model, c).map_err(|err| err.to_string()))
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

/// One client of an experiment: charges its calls, and starts none once the cap is reached.
struct Metered {
    inner: Arc<dyn Llm>,
    /// Its `models.yaml` name.
    label: String,
    meter: Arc<CostMeter>,
}

/// The most a call can use: a token is at least a byte of the request, and `Capped` always sets
/// the output limit.
fn worst_case(req: &LlmRequest) -> Result<TokenUsage, ModelError> {
    let json = serde_json::to_vec(&(&req.contents, &req.config))
        .map_err(|e| ModelError::Other(Box::new(e)))?;
    let output = req.config.as_ref().map_or(0, |c| c.max_output_tokens);
    Ok(TokenUsage::new(
        json.len() as u64,
        0,
        u64::try_from(output).unwrap_or(0),
        0,
    ))
}

/// Whether the provider answered with an error response, or the request was never sent.
fn refused(e: &ModelError) -> bool {
    let status = match e {
        ModelError::Config(_) => return true,
        ModelError::Api { code, .. } => Some(*code),
        ModelError::Other(e) => {
            let openai = e.downcast_ref::<gadk_openai::OpenAiError>();
            let anthropic = e.downcast_ref::<gadk_anthropic::AnthropicError>();
            openai
                .and_then(|e| e.status())
                .or_else(|| anthropic.and_then(|e| e.api_error().map(|a| a.status_code)))
        }
        _ => None,
    };
    status.is_some_and(|s| s >= 400)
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
        let (inner, meter, label) = (self.inner.clone(), self.meter.clone(), self.label.clone());
        stream::once(async move {
            // Neither error makes `FallbackLlm` try the next model.
            let call = match worst_case(&req).and_then(|w| {
                meter
                    .start(&label, &w)
                    .map_err(|e| ModelError::Other(e.into()))
            }) {
                Ok(call) => call,
                Err(e) => return stream::iter([Err(e)]).boxed(),
            };
            let mut started = false;
            inner
                .generate_content(req, stream)
                .map(move |item| {
                    let first = !std::mem::replace(&mut started, true);
                    let resp = item.inspect_err(|e| {
                        // Later, the provider has done work that it may bill.
                        if first && refused(e) {
                            call.free();
                        }
                    })?;
                    // Streamed chunks can repeat the counts of the final reply.
                    if resp.partial || call.charge(resp.usage_metadata.as_ref()) {
                        return Ok(resp);
                    }
                    Err(ModelError::Other(
                        format!(
                            "model {label:?} replied without token counts, so its cost is unknown"
                        )
                        .into(),
                    ))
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
    use gadk_guard::ModelPrice;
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

    /// Calls the model `m` of `yaml` once, reads `items` items of the stream and drops it.
    /// Returns what it cost in millionths of a dollar, and how many calls were estimated.
    async fn charged(yaml: &str, items: usize) -> (f64, u64) {
        let prices = ["m", "spare"].map(|m| (m.to_owned(), ModelPrice::new(1.0, 1.0)));
        let meter = Arc::new(CostMeter::new(1.0, prices.into()));
        let options = ModelOptions {
            max_output_tokens: 1000,
            meter: Some(meter.clone()),
            stand_ins: false,
        };
        let model = catalog(yaml, &[("KEY", "k")])
            .build("m", &options)
            .await
            .unwrap();
        let mut replies = model.generate_content(request(), true);
        for _ in 0..items {
            let next = tokio::time::timeout(Duration::from_secs(5), replies.next());
            let _ = next.await.unwrap();
        }
        drop(replies);
        ((meter.total_usd() * 1e6).round(), meter.estimated_calls())
    }

    fn request() -> LlmRequest {
        LlmRequest {
            contents: vec![Content::from_text("hello", gadk_genai::ROLE_USER)],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_dropped_or_failed_call_costs_its_worst_case_unless_refused() {
        let mut capped = request();
        capped.config.get_or_insert_default().max_output_tokens = 1000;
        let worst = worst_case(&capped).unwrap();
        assert_eq!(worst.output, 1000);
        assert!(worst.input > 40, "{worst:?}");
        let worst = (worst.input + worst.output) as f64;
        let fake = |reply: &str| {
            format!("models:\n  m: {{provider: fake, model: f, replies: [{reply}]}}\n")
        };
        for (reply, items, want) in [
            // Never polled, so never sent.
            ("{text: hi}", 0, (0.0, 0)),
            // The partial reply only, then the complete one.
            ("{text: hi}", 1, (worst, 1)),
            ("{text: hi}", 2, (15.0, 0)),
            ("{text: hi, no_tokens: true}", 2, (worst, 1)),
            ("{text: hi, tokens: {input: 0, output: 0}}", 2, (worst, 1)),
            ("{error: {code: 400}}", 1, (0.0, 0)),
            ("{error: {code: 503}}", 1, (0.0, 0)),
        ] {
            assert_eq!(charged(&fake(reply), items).await, want, "{reply} {items}");
        }
    }

    #[tokio::test]
    async fn an_openai_error_response_is_free_and_a_cut_connection_is_not() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        for (answer, estimated) in [
            ("HTTP/1.1 400 Bad Request\r\ncontent-length: 2\r\n\r\n{}", 0),
            ("", 1),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut c, _)) = listener.accept().await {
                    let _ = c.read(&mut [0; 4096]).await;
                    let _ = c.write_all(answer.as_bytes()).await;
                }
            });
            let yaml = format!(
                "models:\n  m: {{provider: openai, model: m, base_url: 'http://{addr}', api_key_env: KEY}}\n"
            );
            assert_eq!(charged(&yaml, 1).await.1, estimated, "{answer:?}");
        }
    }
}
