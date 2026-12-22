//! JSON logs, and OTLP traces and metrics.

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::Duration;

use futures::future::join_all;
use gadk_engine::telemetry::LOG_TARGET;
use gadk_engine::telemetry::d6::SpanIds;
use gadk_telemetry::Providers;
use opentelemetry_sdk::error::OTelSdkResult;
use serde_json::{Map, Value};
use tokio::sync::oneshot;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::config::is_http_url;
use crate::error::Error;

/// The modules, with those inside them, whose lines are logged whole. None writes message content,
/// credentials or text from a server.
const LOGGED_WHOLE: [&str; 4] = [
    "runtime",
    "gadk_prompts",
    "gadk_server::authn",
    "gadk_server::lifecycle",
];
/// The modules whose lines are logged with their message and `model`, but without other fields:
/// their errors can quote message content. Traces keep them.
const LOGGED_WITHOUT_ERROR: [&str; 2] = ["gadk_engine::telemetry::attrs", "gadk_model::fallback"];

/// How long [`shutdown`] may take. With the two seconds in which the server ends what is still active
/// after a drain, this stays below the 10 seconds that `docs/RUNBOOK.md` gives for both.
const SEND_LIMIT: Duration = Duration::from_secs(5);

/// Where log lines go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOutput {
    Stdout,
    /// For commands that print results on stdout.
    Stderr,
}

/// Installs the global providers and the log output. Pass the result to [`shutdown`] at exit.
pub async fn init(agent: &str, output: LogOutput) -> Result<Providers, Error> {
    let mut exports_traces = false;
    for (signal, name) in [
        ("all", "OTEL_EXPORTER_OTLP_ENDPOINT"),
        ("traces", "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"),
        ("metrics", "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"),
        ("logs", "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"),
    ] {
        let value = std::env::var(name).unwrap_or_default();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        // gadk accepts one without a scheme, and then sends nothing.
        if !is_http_url(value) {
            return Err(Error::Setup(format!(
                "telemetry: {name}: must be an http or https URL with a host"
            )));
        }
        exports_traces |= ["all", "traces"].contains(&signal);
    }
    let mut options = Vec::new();
    if !exports_traces {
        // Without an exporter, spans still need IDs so that log lines carry a trace_id.
        options.push(gadk_telemetry::with_tracer_provider(
            opentelemetry_sdk::trace::SdkTracerProvider::default(),
        ));
    }
    let providers = gadk_telemetry::new(&options)
        .await
        .map_err(|e| Error::Setup(format!("telemetry: {e}")))?;
    providers.set_global_otel_providers();
    tracing_subscriber::registry()
        .with(providers.layer())
        .with(JsonLogs::new(agent, output))
        .try_init()
        .map_err(Error::runtime)?;
    Ok(providers)
}

/// Sends everything recorded so far, in at most [`SEND_LIMIT`].
pub async fn shutdown(providers: &Providers) {
    // Each on a thread of its own, so that one signal does not hold up another, and because the
    // process would wait for tokio's blocking tasks before it exits.
    let send = |flush: Box<dyn FnOnce() -> OTelSdkResult + Send>| {
        let (done, sent) = oneshot::channel();
        std::thread::spawn(move || done.send(flush()));
        sent
    };
    let mut signals = Vec::new();
    if let Some(p) = providers.tracer_provider.clone() {
        signals.push(send(Box::new(move || p.force_flush())));
    }
    if let Some(p) = providers.meter_provider.clone() {
        signals.push(send(Box::new(move || p.force_flush())));
    }
    if let Some(p) = providers.logger_provider.clone() {
        signals.push(send(Box::new(move || p.force_flush())));
    }
    let all = tokio::time::timeout(SEND_LIMIT, join_all(signals)).await;
    if !all.is_ok_and(|sent| sent.iter().all(|s| matches!(s, Ok(Ok(()))))) {
        tracing::warn!("some telemetry was not sent; check that the collector answers");
    }
}

/// One JSON object per event, at level INFO and above.
struct JsonLogs {
    output: LogOutput,
    agent: String,
    git_sha: String,
    build_id: String,
}

impl JsonLogs {
    fn new(agent: &str, output: LogOutput) -> Self {
        let var = |k| std::env::var(k).unwrap_or_else(|_| "unknown".to_owned());
        Self {
            output,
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
        // What a line says is decided by the module that wrote it, which like `target` is fixed when
        // it is compiled. Any other crate can put a server's answer in a message or a field, and
        // some do. gadk's live sessions, for example, log the whole error.
        let module = meta.module_path().unwrap_or_default();
        let mut line = Map::new();
        let without_error = is_in(module, &LOGGED_WITHOUT_ERROR);
        if without_error || is_in(module, &LOGGED_WHOLE) {
            event.record(&mut JsonFields(&mut line));
            if without_error {
                line.retain(|key, _| key == "message" || key == "model");
            }
        } else {
            let place = match meta.line() {
                Some(n) if !module.is_empty() => format!("; written by {module}, line {n}"),
                _ => String::new(),
            };
            let message = format!("text left out{place}");
            line.insert("message".to_owned(), Value::String(message));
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
        // Nothing useful can be done when the output is gone.
        let _ = match self.output {
            LogOutput::Stdout => std::io::stdout().lock().write_all(text.as_bytes()),
            LogOutput::Stderr => std::io::stderr().lock().write_all(text.as_bytes()),
        };
    }
}

/// Whether `module` is one of `modules` or inside one.
fn is_in(module: &str, modules: &[&str]) -> bool {
    modules
        .iter()
        .filter_map(|m| module.strip_prefix(m))
        .any(|rest| rest.is_empty() || rest.starts_with("::"))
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
