use rand::RngExt;
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tracing::warn;

const DURATION_BUCKETS: [f64; 10] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];
const MAX_BUFFERED_SPANS: usize = 512;

#[derive(Debug, Clone)]
pub struct SpanRecord {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: String,
    pub name: String,
    pub start_time_unix_nano: u128,
    pub end_time_unix_nano: u128,
    pub attributes: BTreeMap<String, String>,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
struct TracerInner {
    recorded: Vec<SpanRecord>,
    pending: Vec<SpanRecord>,
}

#[derive(Debug, Clone)]
pub struct Tracer {
    service_name: String,
    otlp_endpoint: Option<String>,
    inner: Arc<Mutex<TracerInner>>,
}

impl Tracer {
    pub fn new(service_name: impl Into<String>, otlp_endpoint: Option<String>) -> Self {
        Self {
            service_name: service_name.into(),
            otlp_endpoint: otlp_endpoint
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty()),
            inner: Arc::new(Mutex::new(TracerInner::default())),
        }
    }

    pub fn start_span(
        &self,
        parent: &TraceContext,
        name: impl Into<String>,
        attributes: BTreeMap<String, String>,
    ) -> (TraceContext, SpanGuard) {
        let mut rng = rand::rng();
        let mut span_bytes = [0u8; 8];
        rng.fill(&mut span_bytes);
        let child = TraceContext {
            trace_id: parent.trace_id.clone(),
            span_id: hex::encode(span_bytes),
            sampled: parent.sampled,
        };
        let guard = SpanGuard {
            tracer: self.clone(),
            trace_id: child.trace_id.clone(),
            span_id: child.span_id.clone(),
            parent_span_id: parent.span_id.clone(),
            name: name.into(),
            start_time_unix_nano: now_unix_nanos(),
            attributes,
            finished: false,
        };
        (child, guard)
    }

    pub fn recorded_spans(&self) -> Vec<SpanRecord> {
        self.inner
            .lock()
            .expect("tracer lock poisoned")
            .recorded
            .clone()
    }

    pub async fn flush(&self) {
        let Some(endpoint) = self.otlp_endpoint.as_deref() else {
            return;
        };
        let batch = {
            let mut g = self.inner.lock().expect("tracer lock poisoned");
            std::mem::take(&mut g.pending)
        };
        if batch.is_empty() {
            return;
        }
        let otlp_spans: Vec<_> = batch
            .into_iter()
            .map(|s| {
                let attrs: Vec<_> = s
                    .attributes
                    .into_iter()
                    .map(|(k, v)| json!({"key": k, "value": {"stringValue": v}}))
                    .collect();
                let status_code = if s.error.is_some() { 2 } else { 1 };
                json!({
                    "traceId": s.trace_id,
                    "spanId": s.span_id,
                    "parentSpanId": s.parent_span_id,
                    "name": s.name,
                    "kind": 2,
                    "startTimeUnixNano": s.start_time_unix_nano.to_string(),
                    "endTimeUnixNano": s.end_time_unix_nano.to_string(),
                    "attributes": attrs,
                    "status": {"code": status_code, "message": s.error.unwrap_or_default()}
                })
            })
            .collect();
        let payload = json!({
            "resourceSpans": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": self.service_name}}]
                },
                "scopeSpans": [{
                    "scope": {"name": "webhook-ingestor"},
                    "spans": otlp_spans
                }]
            }]
        });
        post_otlp_json(endpoint, "/v1/traces", &payload.to_string()).await;
    }

    pub async fn shutdown(&self) {
        self.flush().await;
    }

    fn record(&self, rec: SpanRecord) {
        let mut g = self.inner.lock().expect("tracer lock poisoned");
        if g.recorded.len() >= MAX_BUFFERED_SPANS {
            g.recorded.remove(0);
        }
        g.recorded.push(rec.clone());
        if self.otlp_endpoint.is_some() {
            if g.pending.len() >= MAX_BUFFERED_SPANS {
                g.pending.remove(0);
            }
            g.pending.push(rec);
        }
    }
}

async fn post_otlp_json(endpoint: &str, path: &str, body: &str) {
    let host_port = match resolve_otlp_host_port(endpoint) {
        Ok(hp) => hp,
        Err(reason) => {
            warn!(endpoint = %endpoint, path, reason, "skipping OTLP export");
            return;
        }
    };
    if let Ok(mut stream) = TcpStream::connect(&host_port).await {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        if stream.write_all(req.as_bytes()).await.is_ok() {
            let _ = stream.flush().await;
            let _ = stream.shutdown().await;
        }
    }
}

fn resolve_otlp_host_port(endpoint: &str) -> Result<String, &'static str> {
    if endpoint.len() >= 8 && endpoint[..8].eq_ignore_ascii_case("https://") {
        return Err("https endpoints require TLS and are skipped by raw TCP exporter");
    }
    let stripped = if endpoint.len() >= 7 && endpoint[..7].eq_ignore_ascii_case("http://") {
        &endpoint[7..]
    } else {
        endpoint
    };
    let authority = stripped.split('/').next().unwrap_or(stripped).trim();
    if authority.is_empty() {
        return Err("empty OTLP endpoint authority");
    }
    let has_port = if authority.starts_with('[') {
        authority.contains("]:")
    } else {
        authority.contains(':')
    };
    if has_port {
        Ok(authority.to_string())
    } else {
        Ok(format!("{authority}:80"))
    }
}

pub struct SpanGuard {
    tracer: Tracer,
    trace_id: String,
    span_id: String,
    parent_span_id: String,
    name: String,
    start_time_unix_nano: u128,
    attributes: BTreeMap<String, String>,
    finished: bool,
}

impl SpanGuard {
    pub fn finish(mut self, err: Option<String>) {
        self.finished = true;
        self.tracer.record(SpanRecord {
            trace_id: self.trace_id.clone(),
            span_id: self.span_id.clone(),
            parent_span_id: self.parent_span_id.clone(),
            name: self.name.clone(),
            start_time_unix_nano: self.start_time_unix_nano,
            end_time_unix_nano: now_unix_nanos(),
            attributes: self.attributes.clone(),
            error: err,
        });
    }
}

impl Drop for SpanGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.tracer.record(SpanRecord {
                trace_id: self.trace_id.clone(),
                span_id: self.span_id.clone(),
                parent_span_id: self.parent_span_id.clone(),
                name: self.name.clone(),
                start_time_unix_nano: self.start_time_unix_nano,
                end_time_unix_nano: now_unix_nanos(),
                attributes: self.attributes.clone(),
                error: None,
            });
        }
    }
}

fn now_unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: bool,
}

impl TraceContext {
    pub fn generate() -> Self {
        let mut rng = rand::rng();
        let mut trace_bytes = [0u8; 16];
        let mut span_bytes = [0u8; 8];
        rng.fill(&mut trace_bytes);
        rng.fill(&mut span_bytes);
        Self {
            trace_id: hex::encode(trace_bytes),
            span_id: hex::encode(span_bytes),
            sampled: true,
        }
    }
}

pub fn parse_traceparent(header: &str) -> Option<TraceContext> {
    let parts: Vec<&str> = header.trim().split('-').collect();
    if parts.len() != 4 || parts[0] != "00" {
        return None;
    }
    if !is_lower_hex(parts[1], 32) || !is_lower_hex(parts[2], 16) || !is_lower_hex(parts[3], 2) {
        return None;
    }
    if parts[1].bytes().all(|b| b == b'0') || parts[2].bytes().all(|b| b == b'0') {
        return None;
    }
    let flags = u8::from_str_radix(parts[3], 16).ok()?;
    Some(TraceContext {
        trace_id: parts[1].to_string(),
        span_id: parts[2].to_string(),
        sampled: (flags & 0x01) == 1,
    })
}

pub fn format_traceparent(tc: &TraceContext) -> String {
    let flags = if tc.sampled { "01" } else { "00" };
    format!("00-{}-{}-{flags}", tc.trace_id, tc.span_id)
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Default)]
struct MetricsInner {
    started_at_unix_nano: u128,
    received: BTreeMap<String, u64>,
    processed: BTreeMap<String, u64>,
    signature_failures: BTreeMap<String, u64>,
    store_errors: BTreeMap<String, u64>,
    dlq_depth: usize,
    queue_depth: usize,
    queue_capacity: usize,
    bucket_counts: [u64; 10],
    duration_sum: f64,
    duration_count: u64,
}

#[derive(Debug, Clone)]
pub struct Metrics {
    inner: Arc<Mutex<MetricsInner>>,
}

impl Metrics {
    pub fn new(queue_capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(MetricsInner {
                started_at_unix_nano: now_unix_nanos(),
                queue_capacity,
                ..MetricsInner::default()
            })),
        }
    }

    pub fn inc_received(&self, status: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.received.entry(status.to_string()).or_insert(0) += 1;
    }

    pub fn inc_processed(&self, outcome: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.processed.entry(outcome.to_string()).or_insert(0) += 1;
    }

    pub fn inc_signature_failure(&self, reason: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.signature_failures.entry(reason.to_string()).or_insert(0) += 1;
    }

    pub fn inc_store_error(&self, operation: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.store_errors.entry(operation.to_string()).or_insert(0) += 1;
    }

    pub fn set_dlq_depth(&self, depth: usize) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        g.dlq_depth = depth;
    }

    pub fn set_queue_depth(&self, depth: usize) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        g.queue_depth = depth;
    }

    pub fn observe_duration(&self, seconds: f64) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        for (i, bound) in DURATION_BUCKETS.iter().enumerate() {
            if seconds <= *bound {
                g.bucket_counts[i] += 1;
            }
        }
        g.duration_sum += seconds;
        g.duration_count += 1;
    }

    pub fn render_prometheus(&self) -> String {
        let g = self.inner.lock().expect("metrics lock poisoned");
        let mut out = String::new();
        write_counter_map(
            &mut out,
            "webhook_events_received_total",
            "Inbound webhook requests by status",
            "status",
            &g.received,
        );
        write_counter_map(
            &mut out,
            "webhook_events_processed_total",
            "Webhook worker processing outcomes",
            "outcome",
            &g.processed,
        );
        write_counter_map(
            &mut out,
            "webhook_signature_failures_total",
            "Webhook authentication and replay failures",
            "reason",
            &g.signature_failures,
        );
        write_counter_map(
            &mut out,
            "webhook_store_errors_total",
            "Idempotency store errors by operation",
            "operation",
            &g.store_errors,
        );

        let _ = writeln!(
            out,
            "# HELP webhook_dlq_depth Current number of dead-lettered webhook events.\n# TYPE webhook_dlq_depth gauge\nwebhook_dlq_depth {}",
            g.dlq_depth
        );
        let _ = writeln!(
            out,
            "# HELP webhook_worker_queue_depth Current number of queued items in worker pool.\n# TYPE webhook_worker_queue_depth gauge\nwebhook_worker_queue_depth {}",
            g.queue_depth
        );
        let _ = writeln!(
            out,
            "# HELP webhook_worker_queue_capacity Configured bounded worker queue capacity.\n# TYPE webhook_worker_queue_capacity gauge\nwebhook_worker_queue_capacity {}",
            g.queue_capacity
        );

        out.push_str("# HELP webhook_processing_duration_seconds Webhook event handler duration in seconds.\n# TYPE webhook_processing_duration_seconds histogram\n");
        for (i, bound) in DURATION_BUCKETS.iter().enumerate() {
            let _ = writeln!(
                out,
                "webhook_processing_duration_seconds_bucket{{le=\"{bound}\"}} {}",
                g.bucket_counts[i]
            );
        }
        let _ = writeln!(
            out,
            "webhook_processing_duration_seconds_bucket{{le=\"+Inf\"}} {}",
            g.duration_count
        );
        let _ = writeln!(
            out,
            "webhook_processing_duration_seconds_sum {:.6}",
            g.duration_sum
        );
        let _ = writeln!(
            out,
            "webhook_processing_duration_seconds_count {}",
            g.duration_count
        );
        out
    }

    pub fn build_otlp_payload(&self, service_name: &str) -> serde_json::Value {
        let g = self.inner.lock().expect("metrics lock poisoned");
        let now_nano = now_unix_nanos().to_string();
        let start_nano = g.started_at_unix_nano.to_string();

        let mut per_bucket = Vec::with_capacity(DURATION_BUCKETS.len() + 1);
        let mut prev = 0u64;
        for &c in &g.bucket_counts {
            per_bucket.push(c.saturating_sub(prev).to_string());
            prev = c;
        }
        per_bucket.push(g.duration_count.saturating_sub(prev).to_string());

        let metrics = vec![
            otlp_counter_metric(
                "webhook_events_received_total",
                "Inbound webhook requests by status",
                "status",
                &g.received,
                &start_nano,
                &now_nano,
            ),
            otlp_counter_metric(
                "webhook_events_processed_total",
                "Webhook worker processing outcomes",
                "outcome",
                &g.processed,
                &start_nano,
                &now_nano,
            ),
            otlp_counter_metric(
                "webhook_signature_failures_total",
                "Webhook authentication and replay failures",
                "reason",
                &g.signature_failures,
                &start_nano,
                &now_nano,
            ),
            otlp_counter_metric(
                "webhook_store_errors_total",
                "Idempotency store errors by operation",
                "operation",
                &g.store_errors,
                &start_nano,
                &now_nano,
            ),
            otlp_gauge_metric(
                "webhook_dlq_depth",
                "Current number of dead-lettered webhook events",
                g.dlq_depth,
                &now_nano,
            ),
            otlp_gauge_metric(
                "webhook_worker_queue_depth",
                "Current number of queued items in worker pool",
                g.queue_depth,
                &now_nano,
            ),
            otlp_gauge_metric(
                "webhook_worker_queue_capacity",
                "Configured bounded worker queue capacity",
                g.queue_capacity,
                &now_nano,
            ),
            json!({
                "name": "webhook_processing_duration_seconds",
                "description": "Webhook event handler duration in seconds",
                "unit": "s",
                "histogram": {
                    "aggregationTemporality": 2,
                    "dataPoints": [{
                        "startTimeUnixNano": start_nano,
                        "timeUnixNano": now_nano,
                        "count": g.duration_count.to_string(),
                        "sum": g.duration_sum,
                        "explicitBounds": DURATION_BUCKETS,
                        "bucketCounts": per_bucket,
                    }]
                }
            }),
        ];

        json!({
            "resourceMetrics": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": service_name}}]
                },
                "scopeMetrics": [{
                    "scope": {"name": "webhook-ingestor"},
                    "metrics": metrics,
                }]
            }]
        })
    }

    pub async fn export_otlp(&self, service_name: &str, otlp_endpoint: Option<&str>) {
        let Some(endpoint) = otlp_endpoint.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        let payload = self.build_otlp_payload(service_name).to_string();
        post_otlp_json(endpoint, "/v1/metrics", &payload).await;
    }
}

fn otlp_counter_metric(
    name: &str,
    description: &str,
    label: &str,
    values: &BTreeMap<String, u64>,
    start_nano: &str,
    now_nano: &str,
) -> serde_json::Value {
    let data_points: Vec<_> = values
        .iter()
        .map(|(k, v)| {
            json!({
                "startTimeUnixNano": start_nano,
                "timeUnixNano": now_nano,
                "asInt": v.to_string(),
                "attributes": [{"key": label, "value": {"stringValue": k}}]
            })
        })
        .collect();
    json!({
        "name": name,
        "description": description,
        "sum": {
            "aggregationTemporality": 2,
            "isMonotonic": true,
            "dataPoints": data_points,
        }
    })
}

fn otlp_gauge_metric(
    name: &str,
    description: &str,
    value: usize,
    now_nano: &str,
) -> serde_json::Value {
    json!({
        "name": name,
        "description": description,
        "gauge": {
            "dataPoints": [{
                "timeUnixNano": now_nano,
                "asInt": value.to_string(),
            }]
        }
    })
}

fn write_counter_map(
    out: &mut String,
    name: &str,
    help: &str,
    label: &str,
    values: &BTreeMap<String, u64>,
) {
    let _ = writeln!(out, "# HELP {name} {help}.\n# TYPE {name} counter");
    for (k, v) in values {
        let _ = writeln!(out, "{name}{{{label}=\"{k}\"}} {v}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_pending_and_recorded_spans() {
        let tracer = Tracer::new("webhook-ingestor", Some("http://localhost:4318".into()));
        let parent = TraceContext::generate();
        for i in 0..(MAX_BUFFERED_SPANS + 32) {
            let (_, guard) = tracer.start_span(&parent, format!("span-{i}"), BTreeMap::new());
            guard.finish(None);
        }
        let inner = tracer.inner.lock().expect("tracer lock poisoned");
        assert_eq!(inner.recorded.len(), MAX_BUFFERED_SPANS);
        assert_eq!(inner.pending.len(), MAX_BUFFERED_SPANS);
    }

    #[test]
    fn resolves_otlp_endpoints_and_skips_https() {
        assert_eq!(
            resolve_otlp_host_port("http://otel-collector"),
            Ok("otel-collector:80".to_string())
        );
        assert_eq!(
            resolve_otlp_host_port("http://otel-collector:4318/v1/traces"),
            Ok("otel-collector:4318".to_string())
        );
        assert!(resolve_otlp_host_port("https://otel-collector:4318").is_err());
        assert!(resolve_otlp_host_port("HTTPS://otel-collector:4318").is_err());
    }

    #[test]
    fn builds_otlp_metrics_payload_with_non_cumulative_histogram_buckets() {
        let metrics = Metrics::new(64);
        metrics.inc_received("accepted");
        metrics.set_dlq_depth(3);
        metrics.observe_duration(0.004);
        metrics.observe_duration(0.020);
        metrics.observe_duration(9.0);

        let payload = metrics.build_otlp_payload("webhook-ingestor");
        let items = payload["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
            .as_array()
            .expect("metrics array");
        assert_eq!(items.len(), 8);

        let hist = items
            .iter()
            .find(|m| m["name"] == "webhook_processing_duration_seconds")
            .expect("histogram metric");
        let buckets = hist["histogram"]["dataPoints"][0]["bucketCounts"]
            .as_array()
            .expect("bucketCounts");
        assert_eq!(buckets.len(), DURATION_BUCKETS.len() + 1);
        assert_eq!(buckets[0], "1"); // <= 0.005
        assert_eq!(buckets[1], "0"); // (0.005, 0.01]
        assert_eq!(buckets[2], "1"); // (0.01, 0.025]
        assert_eq!(buckets[DURATION_BUCKETS.len()], "1"); // > 5.0
    }
}
