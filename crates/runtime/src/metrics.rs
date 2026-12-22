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
    agent: KeyValue,
    runs: Counter<u64>,
    duration: Histogram<f64>,
    shed: Counter<u64>,
    limit_hits: Counter<u64>,
    tokens: Histogram<u64>,
}

impl Metrics {
    /// Create after the telemetry providers are installed.
    pub fn new(agent: &str) -> Self {
        Self::on(&opentelemetry::global::meter("agent-runtime"), agent)
    }

    pub(crate) fn on(meter: &Meter, agent: &str) -> Self {
        Self {
            agent: KeyValue::new("agent", agent.to_owned()),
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
        let labels = [self.agent.clone(), KeyValue::new("outcome", outcome)];
        self.runs.add(1, &labels);
        self.duration.record(took.as_secs_f64(), &labels);
    }

    pub fn shed(&self) {
        self.shed.add(1, std::slice::from_ref(&self.agent));
    }

    pub fn limit_hit(&self, limit: &'static str) {
        self.limit_hits
            .add(1, &[self.agent.clone(), KeyValue::new("limit", limit)]);
    }

    /// `kind` is `input` or `output`.
    pub fn tokens(&self, kind: &'static str, count: i32) {
        if let Ok(n) = u64::try_from(count) {
            self.tokens.record(
                n,
                &[self.agent.clone(), KeyValue::new("gen_ai.token.type", kind)],
            );
        }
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
        Metrics::on(&provider.meter("test"), "bot").run("ok", Duration::from_secs(51));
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
}
