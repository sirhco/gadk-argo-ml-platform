//! The metrics a server records, with their names and labels. One test, because the meter provider
//! is global.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{TeamDir, main_model};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, SdkMeterProvider};

/// Each data point as `name{label=value,...} count`.
fn points(exporter: &InMemoryMetricExporter) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let exported = exporter.get_finished_metrics().unwrap();
    // The counts are cumulative, so the last export has them all.
    for m in exported
        .last()
        .unwrap()
        .scope_metrics()
        .filter(|s| s.scope().name() == "agent-runtime")
        .flat_map(|s| s.metrics())
    {
        let mut add = |labels: Vec<String>, n: u64| {
            out.insert(format!("{}{{{}}} {n}", m.name(), labels.join(",")));
        };
        let label = |kv: &opentelemetry::KeyValue| format!("{}={}", kv.key, kv.value);
        match m.data() {
            AggregatedMetrics::U64(MetricData::Sum(s)) => {
                for p in s.data_points() {
                    add(p.attributes().map(label).collect(), p.value());
                }
            }
            AggregatedMetrics::U64(MetricData::Histogram(h)) => {
                for p in h.data_points() {
                    add(p.attributes().map(label).collect(), p.sum());
                }
            }
            AggregatedMetrics::F64(MetricData::Histogram(h)) => {
                for p in h.data_points() {
                    add(p.attributes().map(label).collect(), p.count());
                }
            }
            _ => panic!("{}: unexpected kind", m.name()),
        }
    }
    out
}

#[tokio::test]
async fn runs_are_measured() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(exporter.clone())
        .build();
    opentelemetry::global::set_meter_provider(provider.clone());

    let t = TeamDir::new(&main_model(
        "{text: hi, tokens: {input: 10, output: 5}}, {error: {code: 400}}, {hang: true}, {hang: true}",
    ));
    t.write(
        "agents/bot/deploy.yaml",
        "limits: {max_concurrent_runs: 1, run_timeout_seconds: 1}\n",
    );
    let s = t.start().await;
    assert_eq!(s.run_text("/run", "a").await.0, 200);
    // The status is 200, and the last frame is an error.
    assert_eq!(s.run_text("/run_sse", "b").await.0, 200);
    assert_eq!(s.run("/run", "missing").await.status(), 404);
    assert_eq!(s.run_text("/run", "c").await.0, 504);
    s.session("d").await;
    let leaving = s.run("/run_sse", "d").await;
    assert_eq!(s.run("/run", "a").await.status(), 503);
    drop(leaving);
    tokio::time::sleep(Duration::from_millis(300)).await;

    provider.force_flush().unwrap();
    let got = points(&exporter);
    for want in [
        "agent.runs{agent=bot,outcome=ok} 1",
        "agent.runs{agent=bot,outcome=error} 2",
        "agent.runs{agent=bot,outcome=rejected} 1",
        "agent.runs{agent=bot,outcome=cancelled} 1",
        "agent.run.duration{agent=bot,outcome=ok} 1",
        "agent.requests.shed{agent=bot} 1",
        "agent.limit.hits{agent=bot,limit=run_timeout_seconds} 1",
        "gen_ai.client.token.usage{agent=bot,gen_ai.token.type=input} 10",
        "gen_ai.client.token.usage{agent=bot,gen_ai.token.type=output} 5",
    ] {
        assert!(got.contains(want), "{want} is not in {got:#?}");
    }
}
