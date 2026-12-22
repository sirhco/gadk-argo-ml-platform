//! JSON logs, and OTLP traces and metrics.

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

/// Where gadk serves `/run_live`.
const LIVE: &str = "gadk_server::rest::controllers::live";

/// Where log lines go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOutput {
    Stdout,
    /// For commands that print results on stdout.
    Stderr,
}

/// Installs the global providers and the log output. Pass the result to [`shutdown`] at exit.
pub async fn init(agent: &str, output: LogOutput) -> Result<Providers, Error> {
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
        .map_err(|e| Error::Setup(format!("telemetry: {e}")))?;
    providers.set_global_otel_providers();
    tracing_subscriber::registry()
        .with(providers.layer())
        .with(JsonLogs::new(agent, output))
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
        let mut line = Map::new();
        event.record(&mut JsonFields(&mut line));
        if meta.target() == "adk" || meta.target().starts_with("gadk_engine") {
            // Errors of tools and models can quote tool arguments. Traces keep them.
            line.remove("otel.status_description");
            line.remove("error");
        }
        if meta.module_path().is_some_and(|m| m.starts_with(LIVE)) {
            // These put the error in the message, and it can quote what the client sent.
            let place = meta.line().unwrap_or_default();
            let message = format!("live session warning (gadk's live.rs, line {place})");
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
