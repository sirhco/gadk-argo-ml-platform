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
    /// On every metric: the agent and, when it is known, its revision.
    common: Vec<KeyValue>,
    runs: Counter<u64>,
    duration: Histogram<f64>,
    shed: Counter<u64>,
    limit_hits: Counter<u64>,
    tokens: Histogram<u64>,
}

impl Metrics {
    /// Create after the telemetry providers are installed.
    pub fn new(agent: &str) -> Self {
        let revision = std::env::var("AGENT_REVISION").ok();
        let meter = opentelemetry::global::meter("agent-runtime");
        Self::on(&meter, agent, revision.as_deref())
    }

    /// `revision` tells the pods of one version from those of another. An empty one is none.
    pub(crate) fn on(meter: &Meter, agent: &str, revision: Option<&str>) -> Self {
        let mut common = vec![KeyValue::new("agent", agent.to_owned())];
        if let Some(revision) = revision.filter(|r| !r.is_empty()) {
            common.push(KeyValue::new("revision", revision.to_owned()));
        }
        Self {
            common,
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
        let labels = self.labels("outcome", outcome);
        self.runs.add(1, &labels);
        self.duration.record(took.as_secs_f64(), &labels);
    }

    pub fn shed(&self) {
        self.shed.add(1, &self.common);
    }

    pub fn limit_hit(&self, limit: &'static str) {
        self.limit_hits.add(1, &self.labels("limit", limit));
    }

    /// `kind` is `input` or `output`.
    pub fn tokens(&self, kind: &'static str, count: i32) {
        if let Ok(n) = u64::try_from(count) {
            self.tokens
                .record(n, &self.labels("gen_ai.token.type", kind));
        }
    }

    fn labels(&self, key: &'static str, value: &'static str) -> Vec<KeyValue> {
        let own = KeyValue::new(key, value);
        self.common.iter().cloned().chain([own]).collect()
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
        Metrics::on(&provider.meter("test"), "bot", None).run("ok", Duration::from_secs(51));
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

    #[test]
    fn every_metric_has_the_revision_when_there_is_one() {
        for (revision, want) in [
            (Some("ns.bot.5d9"), Some("ns.bot.5d9")),
            (Some(""), None),
            (None, None),
        ] {
            let exporter = InMemoryMetricExporter::default();
            let provider = SdkMeterProvider::builder()
                .with_periodic_exporter(exporter.clone())
                .build();
            let metrics = Metrics::on(&provider.meter("test"), "bot", revision);
            metrics.run("ok", Duration::from_secs(1));
            metrics.shed();
            metrics.limit_hit("max_model_calls");
            metrics.tokens("input", 3);
            provider.force_flush().unwrap();
            let exported = exporter.get_finished_metrics().unwrap();
            let all = exported.iter().flat_map(|r| r.scope_metrics());
            let mut seen = 0;
            for metric in all.flat_map(|s| s.metrics()) {
                let labels: Vec<KeyValue> = match metric.data() {
                    AggregatedMetrics::U64(MetricData::Sum(d)) => d
                        .data_points()
                        .flat_map(|p| p.attributes())
                        .cloned()
                        .collect(),
                    AggregatedMetrics::U64(MetricData::Histogram(d)) => d
                        .data_points()
                        .flat_map(|p| p.attributes())
                        .cloned()
                        .collect(),
                    AggregatedMetrics::F64(MetricData::Histogram(d)) => d
                        .data_points()
                        .flat_map(|p| p.attributes())
                        .cloned()
                        .collect(),
                    _ => panic!("{}: another kind of metric", metric.name()),
                };
                let value = |key: &str| {
                    let found = labels.iter().find(|l| l.key.as_str() == key);
                    found.map(|l| l.value.to_string())
                };
                assert_eq!(value("agent").as_deref(), Some("bot"), "{}", metric.name());
                assert_eq!(value("revision").as_deref(), want, "{}", metric.name());
                seen += 1;
            }
            assert_eq!(seen, 5);
        }
    }
}
