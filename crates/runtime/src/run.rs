//! One accepted run. A task of its own drives it, so that the run ends, and frees its slot, at its
//! deadline or when the server shuts down, whether or not the client reads.

use std::io;
use std::time::Duration;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::{Stream, StreamExt as _, stream};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::limits::limit_message;
use crate::metrics::Metrics;

/// Events waiting for the client, and one place kept for the last frame.
const BUFFER: usize = 3;

/// Holds a run slot, and reports the run when dropped.
pub(crate) struct ActiveRun {
    outcome: &'static str,
    started: Instant,
    timeout: Duration,
    metrics: Metrics,
    _permit: OwnedSemaphorePermit,
}

impl ActiveRun {
    pub fn new(permit: OwnedSemaphorePermit, timeout: Duration, metrics: Metrics) -> Self {
        Self {
            // What a panic leaves behind.
            outcome: "error",
            started: Instant::now(),
            timeout,
            metrics,
            _permit: permit,
        }
    }

    /// Records why the run was ended, and returns the message for the client.
    fn ended(&mut self, why: Why) -> String {
        self.outcome = "error";
        match why {
            Why::Deadline => {
                self.metrics.limit_hit("run_timeout_seconds");
                limit_message("run_timeout_seconds", self.timeout.as_secs())
            }
            Why::Shutdown => "the server is shutting down".to_owned(),
        }
    }
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        self.metrics.run(self.outcome, took);
        let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
        tracing::info!(outcome = self.outcome, duration_ms = ms, "run finished");
    }
}

/// Why the server ends a run.
#[derive(Clone, Copy)]
enum Why {
    Deadline,
    Shutdown,
}

/// How the body of a stream ended.
enum End {
    Complete,
    Broken,
    ClientLeft,
    Ended(Why),
}

/// Runs `next` and answers through `client`, which is closed when the client leaves. `streams`
/// says whether the run goes on after the response has started. `shutdown` ends the run.
pub(crate) async fn drive(
    mut run: ActiveRun,
    streams: bool,
    shutdown: CancellationToken,
    req: Request,
    next: Next,
    mut client: oneshot::Sender<Response>,
) {
    let deadline = run.started + run.timeout;
    let ended = async {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => Why::Deadline,
            () = shutdown.cancelled() => Why::Shutdown,
        }
    };
    tokio::pin!(ended);

    let response = tokio::select! {
        biased;
        response = next.run(req) => response,
        () = client.closed() => {
            run.outcome = "cancelled";
            return;
        }
        why = &mut ended => {
            let message = run.ended(why);
            drop(run);
            let _ = client.send(refusal(why, streams, message));
            return;
        }
    };
    let status = response.status();
    if !streams || !status.is_success() {
        // The run is over and its body complete, so the slot need not wait for the client.
        run.outcome = if status.is_success() {
            "ok"
        } else if status.is_client_error() {
            "rejected"
        } else {
            "error"
        };
        drop(run);
        let _ = client.send(response);
        return;
    }

    let (events, received) = mpsc::channel(BUFFER);
    let Ok(last) = events.clone().reserve_owned().await else {
        return;
    };
    let (head, body) = response.into_parts();
    let response = Response::from_parts(head, Body::from_stream(until_last(received)));
    if client.send(response).is_err() {
        run.outcome = "cancelled";
        return;
    }
    let mut failed = false;
    let end = tokio::select! {
        biased;
        end = forward(body.into_data_stream(), &events, &mut failed) => end,
        () = events.closed() => End::ClientLeft,
        why = &mut ended => End::Ended(why),
    };
    // gadk's stream has been dropped, which stops the agent.
    let frame = match end {
        End::Ended(why) => Some(error_frame(&run.ended(why)).into()),
        End::Complete => {
            run.outcome = if failed { "error" } else { "ok" };
            Some(Bytes::new())
        }
        End::Broken => None,
        End::ClientLeft => {
            run.outcome = if failed { "error" } else { "cancelled" };
            None
        }
    };
    drop(run);
    if let Some(frame) = frame {
        last.send(Event::Last(frame));
    }
}

/// The answer to a run that ended before its response started.
fn refusal(why: Why, streams: bool, message: String) -> Response {
    match why {
        Why::Deadline if streams => {
            let content_type = [(header::CONTENT_TYPE, "text/event-stream")];
            (content_type, error_frame(&message)).into_response()
        }
        Why::Deadline => (StatusCode::GATEWAY_TIMEOUT, message).into_response(),
        Why::Shutdown => (StatusCode::SERVICE_UNAVAILABLE, message).into_response(),
    }
}

enum Event {
    Frame(Bytes),
    Last(Bytes),
}

/// Passes on `body`, waiting for the client. Sets `failed` when an event is an error.
async fn forward(mut body: BodyDataStream, client: &mpsc::Sender<Event>, failed: &mut bool) -> End {
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            return End::Broken;
        };
        // gadk sends one event per chunk.
        *failed |= chunk.starts_with(b"event: error\n");
        if client.send(Event::Frame(chunk)).await.is_err() {
            return End::ClientLeft;
        }
    }
    End::Complete
}

/// The events up to the last one. Without a last one the run broke off, and so does the body.
fn until_last(events: mpsc::Receiver<Event>) -> impl Stream<Item = io::Result<Bytes>> {
    stream::unfold(Some(events), |events| async move {
        let mut events = events?;
        Some(match events.recv().await {
            Some(Event::Frame(frame)) => (Ok(frame), Some(events)),
            Some(Event::Last(frame)) => (Ok(frame), None),
            None => (Err(io::Error::other("the run broke off")), None),
        })
    })
}

fn error_frame(message: &str) -> String {
    format!(
        "event: error\ndata: {}\n\n",
        serde_json::json!({ "error": message })
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use axum::Router;
    use axum::middleware::from_fn;
    use axum::routing::get;
    use hyper::service::Service as _;
    use hyper_util::service::TowerToHyperService;
    use opentelemetry::metrics::MeterProvider as _;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, SdkMeterProvider};
    use tokio::sync::Semaphore;

    use super::*;

    /// The `n`th event of a stream, or its end.
    type Events = fn(usize) -> Option<io::Result<Bytes>>;

    /// Drives a run with these events. Returns what the client got, or `None` if the body broke
    /// off, and the outcome that was counted.
    async fn outcome(events: Events) -> (Option<String>, String) {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let metrics = Metrics::on(&provider.meter("test"), "bot");
        let slots = Arc::new(Semaphore::new(1));
        let drive_all = {
            let slots = slots.clone();
            from_fn(move |req: Request, next: Next| {
                let permit = slots.clone().try_acquire_owned().unwrap();
                let run = ActiveRun::new(permit, Duration::from_secs(5), metrics.clone());
                let (client, response) = oneshot::channel();
                let shutdown = CancellationToken::new();
                tokio::spawn(drive(run, true, shutdown, req, next, client));
                async { response.await.unwrap() }
            })
        };
        let app = Router::new()
            .route(
                "/",
                get(
                    move || async move { Body::from_stream(stream::iter((0..).map_while(events))) },
                ),
            )
            .layer(drive_all);
        let request = Request::new(Body::empty());
        let response = TowerToHyperService::new(app).call(request).await.unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
        let _free = slots.acquire().await.unwrap();
        provider.force_flush().unwrap();
        let exported = exporter.get_finished_metrics().unwrap();
        let runs = exported
            .iter()
            .flat_map(|r| r.scope_metrics())
            .flat_map(|s| s.metrics())
            .find(|m| m.name() == "agent.runs")
            .unwrap();
        let AggregatedMetrics::U64(MetricData::Sum(runs)) = runs.data() else {
            panic!("not a counter");
        };
        let counted = runs
            .data_points()
            .flat_map(|p| p.attributes())
            .find(|kv| kv.key.as_str() == "outcome")
            .unwrap();
        let text = body.ok().map(|b| String::from_utf8(b.to_vec()).unwrap());
        (text, counted.value.to_string())
    }

    #[tokio::test]
    async fn a_body_that_breaks_off_is_an_error() {
        let whole = outcome(|n| (n == 0).then(|| Ok("data: 1\n\n".into())));
        let text = Some("data: 1\n\n".to_owned());
        assert_eq!(whole.await, (text, "ok".to_owned()));
        let fails = outcome(|n| match n {
            0 => Some(Ok("data: 1\n\n".into())),
            _ => Some(Err(io::Error::other("lost"))),
        });
        assert_eq!(fails.await, (None, "error".to_owned()));
        let panics = outcome(|n| match n {
            0 => Some(Ok("data: 1\n\n".into())),
            _ => panic!("a bug"),
        });
        assert_eq!(panics.await, (None, "error".to_owned()));
    }
}
