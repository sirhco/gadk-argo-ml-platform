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
use gadk_gemini::CLOUD_PLATFORM_SCOPE;
use gadk_genai::{
    Content, GenerateContentResponseUsageMetadata, LiveConnectConfig, Part, ROLE_MODEL,
};
use gadk_guard::TokenUsage;
use gadk_model::gcp_auth::adc_credentials;
use gadk_model::{
    Backend, FallbackLlm, HttpClient, LiveConnection, Llm, LlmRequest, LlmResponse, ModelError,
};
use gadk_platform::env::{EnvProvider, MapEnv};
use parking_lot::Mutex;

use crate::attempts::{Attempts, WatchedClient};
use crate::config::{FakeReply, ModelEntry, ModelsFile, Provider};
use crate::cost::CostMeter;

const CREDENTIALS: &str = "GOOGLE_APPLICATION_CREDENTIALS";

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
        // Only an experiment has to know what became of each attempt.
        let http = || {
            let watched = || Arc::new(WatchedClient::default()) as Arc<dyn HttpClient>;
            options.meter.is_some().then(watched)
        };
        let mut chain = FallbackLlm::new(metered(name, self.client(name, entry, http()).await?));
        for backup in self.with_fallback(name).skip(1) {
            if let Some(e) = self.entry(backup) {
                chain = chain.with_fallback(metered(backup, self.client(backup, e, http()).await?));
            }
        }
        let chain = chain
            .with_labels(self.with_fallback(name))
            .with_should_fail_over(should_fail_over);
        Ok(Arc::new(Capped {
            inner: Arc::new(chain),
            max: options.max_output_tokens,
        }))
    }

    /// The client of one entry, over `http` or else over gadk's own.
    async fn client(
        &self,
        name: &str,
        e: &ModelEntry,
        http_client: Option<Arc<dyn HttpClient>>,
    ) -> Result<Arc<dyn Llm>, String> {
        match e.provider {
            Provider::Fake => self
                .fake(name)
                .map(|m| m as Arc<dyn Llm>)
                .ok_or_else(|| format!("unknown model {name:?}")),
            Provider::GeminiVertex => {
                let mut config = self.gemini_config(e);
                if http_client.is_some() {
                    // gadk's Gemini client looks for them only when it uses its own HTTP client.
                    let found = adc_credentials(None, &[CLOUD_PLATFORM_SCOPE]);
                    config.credentials =
                        Some(found.map_err(|err| format!("model {name:?}: {err}"))?);
                    config.http_client = http_client;
                }
                gadk_gemini::GeminiModel::new(&e.model, config)
                    .await
                    .map_err(|err| format!("model {name:?}: {err}"))
            }
            Provider::AnthropicVertex => {
                let config = gadk_anthropic::ClientConfig {
                    http_client,
                    ..self.anthropic_config(e)
                };
                gadk_anthropic::AnthropicModel::new(&e.model, config)
                    .await
                    .map_err(|err| format!("model {name:?}: {err}"))
            }
            Provider::Openai => self
                .openai_config(e)
                .map(|c| gadk_openai::ClientConfig { http_client, ..c })
                .and_then(|c| gadk_openai::new_model(&e.model, c).map_err(|err| err.to_string()))
                .map_err(|err| format!("model {name:?}: {err}")),
        }
    }

    fn project(&self, e: &ModelEntry) -> Option<String> {
        let from_env = || self.env.var("GOOGLE_CLOUD_PROJECT");
        e.project.clone().or_else(from_env)
    }

    /// Only the variable that names a file with credentials. gadk's Gemini client reads it from the
    /// process itself.
    fn credentials_env(&self) -> Arc<dyn EnvProvider> {
        let file = self.env.var(CREDENTIALS);
        Arc::new(MapEnv(
            file.map(|f| (CREDENTIALS.to_owned(), f))
                .into_iter()
                .collect(),
        ))
    }

    fn gemini_config(&self, e: &ModelEntry) -> gadk_gemini::ClientConfig {
        gadk_gemini::ClientConfig {
            backend: Some(Backend::VertexAi),
            project: self.project(e),
            location: e.location.clone(),
            // gadk would read the place and the base URL of its calls from more variables.
            env: Arc::new(MapEnv::default()),
            ..Default::default()
        }
    }

    fn anthropic_config(&self, e: &ModelEntry) -> gadk_anthropic::ClientConfig {
        gadk_anthropic::ClientConfig {
            backend: gadk_anthropic::Backend::Vertex,
            project: self.project(e),
            location: e.location.clone(),
            env: self.credentials_env(),
            ..Default::default()
        }
    }

    /// A custom `base_url` speaks Chat Completions, which most compatible servers implement.
    fn openai_config(&self, e: &ModelEntry) -> Result<gadk_openai::ClientConfig, String> {
        let key = e.key_env().unwrap_or_default();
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
            // gadk would read the base URL and extra headers from `OPENAI_*` variables.
            env: Arc::new(MapEnv::default()),
            ..Default::default()
        })
    }
}

/// Whether the next model of a chain is tried after this error. gadk's default check does not know
/// the errors of these two clients; theirs include it.
fn should_fail_over(e: &ModelError) -> bool {
    gadk_openai::should_fail_over(e) || gadk_anthropic::should_fail_over(e)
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

/// An estimate of the most a call can use: a token is at least a byte of the request, and `Capped`
/// always sets the output limit. It leaves out what the request does not show: the contents of files
/// given by URI, text that a search or a URL tool adds, further attempts that gadk makes of the same
/// call, and all candidates after the first when `candidatecount` asks for more.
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

/// Whether the provider answered with an error response, or gadk refused the request.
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
            let attempts = Arc::new(Attempts::default());
            attempts
                .watch(inner.generate_content(req, stream))
                .map(move |item| {
                    let first = !std::mem::replace(&mut started, true);
                    let resp = item.inspect_err(|e| {
                        // Later, the provider has done work that it may bill.
                        if first && !attempts.may_cost() && (refused(e) || attempts.never_sent()) {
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
    use tokio_util::sync::CancellationToken;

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
            &[
                ("GOOGLE_CLOUD_PROJECT", "from-env"),
                ("GOOGLE_CLOUD_LOCATION", "elsewhere"),
                ("GOOGLE_VERTEX_BASE_URL", "http://elsewhere"),
                ("GOOGLE_APPLICATION_CREDENTIALS", "key.json"),
            ],
        );
        let g = c.gemini_config(c.entry("g").unwrap());
        assert_eq!(g.backend, Some(Backend::VertexAi));
        assert_eq!(
            (g.project.as_deref(), g.location.as_deref()),
            (Some("from-env"), Some("us"))
        );
        let a = c.anthropic_config(c.entry("a").unwrap());
        assert_eq!(a.backend, gadk_anthropic::Backend::Vertex);
        assert_eq!(
            (a.project.as_deref(), a.location.as_deref()),
            (Some("mine"), Some("global"))
        );
        // Nothing else in the environment says where a call goes, but credentials are found.
        for env in [&g.env, &a.env] {
            assert_eq!(env.var("GOOGLE_VERTEX_BASE_URL"), None);
            assert_eq!(env.var("GOOGLE_CLOUD_LOCATION"), None);
        }
        let key = a.env.var("GOOGLE_APPLICATION_CREDENTIALS");
        assert_eq!(key.as_deref(), Some("key.json"));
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
        let meter = Arc::new(CostMeter::new(1.0, prices.into(), CancellationToken::new()));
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

    #[tokio::test]
    async fn a_call_is_free_only_when_nothing_was_sent() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        // What the server answers to the first connection of the call, after which it refuses all
        // others. `None`: it refuses the first one too.
        for (first, estimated) in [
            (None, 0),
            (Some("HTTP/1.1 503 X\r\ncontent-length: 0\r\n\r\n"), 0),
            (Some(""), 1),
            (Some("HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n{"), 1),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            // Closes the listener after one connection. While that is open, the port refuses others
            // and no other process gets it.
            let accept = async move { listener.accept().await.unwrap().0 };
            let _open = if let Some(first) = first {
                tokio::spawn(async move {
                    let mut c = accept.await;
                    let _ = c.read(&mut [0; 4096]).await;
                    let _ = c.write_all(first.as_bytes()).await;
                    let _ = c.shutdown().await;
                    c
                })
            } else {
                // The call itself must never connect, so the test takes the one connection.
                let _own = tokio::net::TcpStream::connect(addr).await.unwrap();
                let c = accept.await;
                tokio::spawn(async move { c })
            };
            let yaml = format!("models:\n  m: {}\n", openai(&format!("http://{addr}")));
            assert_eq!(charged(&yaml, 1).await.1, estimated, "{first:?}");
        }
    }

    /// The headers and bodies of the requests a stub server got.
    type Requests = Arc<Mutex<Vec<(axum::http::HeaderMap, serde_json::Value)>>>;

    /// A server that answers every request with what `answer` returns for its body: a status, a
    /// content type and a body.
    async fn stub(
        answer: impl Fn(&serde_json::Value) -> (u16, &'static str, String)
        + Clone
        + Send
        + Sync
        + 'static,
    ) -> (String, Requests) {
        let requests = Requests::default();
        let seen = requests.clone();
        let app = axum::Router::new().fallback(
            move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<_>| async move {
                let (status, content_type, text) = answer(&body);
                seen.lock().push((headers, body));
                // Clients retry at once.
                let headers = [("content-type", content_type), ("retry-after-ms", "1")];
                let status = axum::http::StatusCode::from_u16(status).unwrap();
                (status, headers, text)
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, requests)
    }

    /// A Chat Completions answer with this usage, streamed if the request asks for that.
    fn completion(
        request: &serde_json::Value,
        usage: serde_json::Value,
    ) -> (u16, &'static str, String) {
        let stream = request["stream"] == true;
        let part = if stream { "delta" } else { "message" };
        let body = serde_json::json!({
            "id": "c", "created": 1, "model": "m",
            "object": if stream { "chat.completion.chunk" } else { "chat.completion" },
            "choices": [{
                "index": 0, "finish_reason": "stop",
                part: {"role": "assistant", "content": "hi"},
            }],
            "usage": usage,
        });
        if stream {
            let text = format!("data: {body}\n\ndata: [DONE]\n\n");
            (200, "text/event-stream", text)
        } else {
            (200, "application/json", body.to_string())
        }
    }

    fn tokens() -> serde_json::Value {
        serde_json::json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2})
    }

    fn openai(url: &str) -> String {
        format!("{{provider: openai, model: m, base_url: '{url}', api_key_env: KEY}}")
    }

    fn with_spare(url: &str, spare: &str) -> String {
        let m = openai(url).replace('}', ", fallback: spare}");
        format!("models:\n  m: {m}\n  spare: {}\n", openai(spare))
    }

    /// The last item of a call of the model `m`.
    async fn last(
        catalog: &ModelCatalog,
        meter: Option<Arc<CostMeter>>,
        stream: bool,
    ) -> Result<LlmResponse, ModelError> {
        let options = ModelOptions {
            max_output_tokens: 1000,
            meter,
            stand_ins: false,
        };
        let model = catalog.build("m", &options).await.unwrap();
        let replies = model
            .generate_content(request(), stream)
            .collect::<Vec<_>>();
        let replies = tokio::time::timeout(Duration::from_secs(20), replies).await;
        replies.unwrap().pop().unwrap()
    }

    #[tokio::test]
    async fn an_openai_model_falls_back_when_its_server_is_unavailable() {
        let (good, _) = stub(|r| completion(r, tokens())).await;
        let mut cases = Vec::new();
        for (status, want) in [(429, true), (503, true), (400, false), (401, false)] {
            let (bad, requests) = stub(move |_| (status, "application/json", "{}".into())).await;
            cases.push((status.to_string(), bad, Some(requests), want));
        }
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = closed.local_addr().unwrap();
        drop(closed);
        cases.push(("refused".into(), format!("http://{addr}"), None, true));

        let calls = cases.iter().flat_map(|case| [(case, false), (case, true)]);
        let calls = calls.map(|((name, bad, requests, want), stream)| {
            let catalog = catalog(&with_spare(bad, &good), &[("KEY", "k")]);
            async move {
                let got = last(&catalog, None, stream).await;
                assert_eq!(got.is_ok(), *want, "{name} stream={stream}: {got:?}");
                if let Ok(reply) = got {
                    let label = &reply.custom_metadata[gadk_model::MODEL_LABEL_KEY];
                    assert_eq!(label, "spare", "{name} stream={stream}");
                }
                if let Some(requests) = requests {
                    assert!(!requests.lock().is_empty(), "{name}");
                }
            }
        });
        futures::future::join_all(calls).await;
    }

    #[tokio::test]
    async fn a_reached_cost_cap_is_not_a_reason_to_fall_back() {
        let (url, requests) = stub(|r| completion(r, tokens())).await;
        let catalog = catalog(&with_spare(&url, &url), &[("KEY", "k")]);
        let prices = ["m", "spare"].map(|m| (m.to_owned(), ModelPrice::new(1.0, 1.0)));
        let meter = Arc::new(CostMeter::new(0.0, prices.into(), CancellationToken::new()));
        let e = last(&catalog, Some(meter), false).await.unwrap_err();
        assert!(!should_fail_over(&e));
        assert_eq!(e.to_string(), crate::cost::COST_CAP_REACHED);
        assert!(requests.lock().is_empty());
    }

    /// Claude on Vertex needs credentials; the same client on Anthropic's own API has the same
    /// errors.
    #[tokio::test]
    async fn anthropic_errors_fall_back_when_they_are_temporary() {
        for (status, want) in [
            (429, true),
            (503, true),
            (529, true),
            (400, false),
            (401, false),
        ] {
            let (url, _) = stub(move |_| (status, "application/json", "{}".into())).await;
            let config = gadk_anthropic::ClientConfig {
                api_key: Some("k".into()),
                base_url: Some(url),
                env: Arc::new(MapEnv::default()),
                ..Default::default()
            };
            let model = gadk_anthropic::AnthropicModel::new("claude", config);
            let mut replies = model.await.unwrap().generate_content(request(), false);
            let e = replies.next().await.unwrap().unwrap_err();
            assert_eq!(should_fail_over(&e), want, "{status}: {e}");
        }
    }

    #[tokio::test]
    async fn openai_reasoning_tokens_are_charged_once() {
        let (url, _) = stub(|r| {
            completion(
                r,
                serde_json::json!({
                    "prompt_tokens": 0, "completion_tokens": 1_000_000,
                    "total_tokens": 1_000_000,
                    "completion_tokens_details": {"reasoning_tokens": 900_000},
                }),
            )
        })
        .await;
        let catalog = catalog(
            &format!("models:\n  m: {}\n", openai(&url)),
            &[("KEY", "k")],
        );
        for stream in [false, true] {
            let prices = BTreeMap::from([("m".to_owned(), ModelPrice::new(1.0, 10.0))]);
            let meter = Arc::new(CostMeter::new(100.0, prices, CancellationToken::new()));
            last(&catalog, Some(meter.clone()), stream).await.unwrap();
            let cost = meter.total_usd();
            assert!((cost - 10.0).abs() < 1e-9, "stream={stream}: {cost}");
            assert_eq!(meter.estimated_calls(), 0);
        }
    }

    /// `models.yaml` uses the Responses API only at OpenAI's own address, so this test makes the
    /// client itself.
    #[tokio::test]
    async fn a_responses_reply_without_usage_has_an_unknown_cost() {
        let (url, _) = stub(|_| {
            let body = serde_json::json!({
                "id": "r", "object": "response", "status": "completed", "model": "m",
                "output": [{
                    "type": "message", "id": "o", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": "hi", "annotations": []}],
                }],
            });
            (200, "application/json", body.to_string())
        })
        .await;
        let config = gadk_openai::ClientConfig {
            api_key: "k".into(),
            base_url: url,
            env: Arc::new(MapEnv::default()),
            ..Default::default()
        };
        let inner = gadk_openai::new_model("m", config).unwrap();
        let reply = inner.generate_content(request(), false).next().await;
        assert!(reply.unwrap().unwrap().usage_metadata.is_none());

        let prices = BTreeMap::from([("m".to_owned(), ModelPrice::new(1.0, 1.0))]);
        let meter = Arc::new(CostMeter::new(1.0, prices, CancellationToken::new()));
        let metered = Metered {
            inner,
            label: "m".into(),
            meter: meter.clone(),
        };
        let reply = metered.generate_content(request(), false).next().await;
        let e = reply.unwrap().unwrap_err().to_string();
        assert!(e.contains("its cost is unknown"), "{e}");
        assert_eq!(meter.estimated_calls(), 1);
        assert!(meter.total_usd() > 0.0);
    }

    #[tokio::test]
    async fn openai_clients_have_no_input_but_the_key_and_the_url() {
        let (url, requests) = stub(|r| completion(r, tokens())).await;
        let c = catalog(
            &format!(
                "models:\n  m: {}\n  o: {{provider: openai, model: m}}\n",
                openai(&url)
            ),
            &[
                ("KEY", "k"),
                ("OPENAI_API_KEY", "openai-key"),
                ("OPENAI_BASE_URL", "http://127.0.0.1:9"),
                ("OPENAI_ORG_ID", "hidden-org"),
                ("OPENAI_PROJECT_ID", "hidden-project"),
                ("OPENAI_CUSTOM_HEADERS", "X-Team: hidden-header"),
            ],
        );
        last(&c, None, false).await.unwrap();
        let requests = requests.lock();
        let headers = &requests[0].0;
        assert_eq!(headers["authorization"], "Bearer k");
        let all = format!("{headers:?}");
        assert!(
            !all.contains("hidden") && !all.contains("openai-key"),
            "{all}"
        );

        let o = c.openai_config(c.entry("o").unwrap()).unwrap();
        assert_eq!(o.api_key, "openai-key");
        for name in ["BASE_URL", "ORG_ID", "PROJECT_ID", "CUSTOM_HEADERS"] {
            assert_eq!(o.env.var(&format!("OPENAI_{name}")), None, "{name}");
        }
    }
}
