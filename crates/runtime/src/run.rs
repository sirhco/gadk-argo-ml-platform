//! One accepted run. A task of its own drives it, so that the run ends at its deadline or when the
//! server shuts down, whether or not the client reads. The slot stays with the answer until it has
//! been sent, or until the time for that is over and the connection is closed.

use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::{FutureExt as _, Stream, StreamExt as _, stream};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::connection::HangUp;
use crate::limits::{NO_TOKEN_COUNTS, limit_in, limit_message};
use crate::metrics::Metrics;

/// Events waiting for the client, and one place kept for the last frame.
const BUFFER: usize = 3;

/// The least time a client has to read the rest of an answer once the run has ended. An answer
/// that is ready earlier has until the run's deadline.
const TIME_TO_READ: Duration = Duration::from_secs(5);

/// A run slot, free once the run and every part of its answer have been dropped.
struct Slot {
    _permit: OwnedSemaphorePermit,
    _freed: DropGuard,
}

/// Part of an answer, which keeps the slot for as long as it is in memory.
struct Held {
    bytes: Bytes,
    _slot: Arc<Slot>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

fn hold(bytes: Bytes, slot: &Arc<Slot>) -> Bytes {
    let _slot = slot.clone();
    Bytes::from_owner(Held { bytes, _slot })
}

/// Holds a run slot, and reports the run when dropped.
pub(crate) struct ActiveRun {
    outcome: &'static str,
    started: Instant,
    timeout: Duration,
    metrics: Metrics,
    slot: Arc<Slot>,
    freed: CancellationToken,
}

impl ActiveRun {
    pub fn new(permit: OwnedSemaphorePermit, timeout: Duration, metrics: Metrics) -> Self {
        let freed = CancellationToken::new();
        let slot = Slot {
            _permit: permit,
            _freed: freed.clone().drop_guard(),
        };
        Self {
            // What a panic leaves behind.
            outcome: "error",
            started: Instant::now(),
            timeout,
            metrics,
            slot: Arc::new(slot),
            freed,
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
/// says whether the run goes on after the response has started. `shutdown` ends the run, and
/// `hang_up` is used on a client that takes too long to read the answer, also after a panic.
pub(crate) async fn drive(
    run: ActiveRun,
    streams: bool,
    shutdown: CancellationToken,
    hang_up: HangUp,
    req: Request,
    next: Next,
    client: oneshot::Sender<Response>,
) {
    let deadline = run.started + run.timeout;
    let freed = run.freed.clone();
    let answer = answer(run, deadline, streams, shutdown, req, next, client);
    // A panic has been printed. What it leaves of the answer still holds the slot.
    let _ = AssertUnwindSafe(answer).catch_unwind().await;
    sent(&freed, deadline, &hang_up).await;
}

/// Runs `next` to its end and sends the answer on its way.
async fn answer(
    mut run: ActiveRun,
    deadline: Instant,
    streams: bool,
    shutdown: CancellationToken,
    req: Request,
    next: Next,
    mut client: oneshot::Sender<Response>,
) {
    let ended = async {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => Why::Deadline,
            () = shutdown.cancelled() => Why::Shutdown,
        }
    };
    tokio::pin!(ended);

    let answer = async {
        let response = next.run(req).await;
        if streams && response.status().is_success() {
            response
        } else {
            whole(response, &run.slot).await
        }
    };
    let response = tokio::select! {
        biased;
        response = answer => response,
        () = client.closed() => {
            run.outcome = "cancelled";
            return;
        }
        why = &mut ended => {
            // Too short to be worth a slot.
            let message = run.ended(why);
            drop(run);
            let _ = client.send(refusal(why, streams, message));
            return;
        }
    };
    let status = response.status();
    if !streams || !status.is_success() {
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
        end = forward(body.into_data_stream(), &run.slot, &events, &mut failed) => end,
        () = events.closed() => End::ClientLeft,
        why = &mut ended => End::Ended(why),
    };
    // gadk's stream has been dropped, which stops the agent.
    let frame = match end {
        End::Ended(why) => Some(hold(error_frame(&run.ended(why)).into(), &run.slot)),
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
    match frame {
        Some(frame) => drop(last.send(Event::Last(frame))),
        None => drop(last),
    }
}

/// Waits until the answer has been sent or dropped, and closes the connection when that takes too
/// long.
async fn sent(freed: &CancellationToken, deadline: Instant, hang_up: &HangUp) {
    let until = deadline.max(Instant::now() + TIME_TO_READ);
    if tokio::time::timeout_at(until, freed.cancelled())
        .await
        .is_err()
    {
        tracing::warn!("the client did not read its answer in time; closing the connection");
        hang_up.0.cancel();
    }
}

/// `response` with its complete body, which keeps the slot. The error of a failed run is replaced
/// by what a client may know.
async fn whole(response: Response, slot: &Arc<Slot>) -> Response {
    let (mut head, body) = response.into_parts();
    let Ok(mut bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return broke_off();
    };
    if head.status == StatusCode::INTERNAL_SERVER_ERROR
        && let Some(error) = bytes.strip_prefix(RUN_FAILED.as_bytes())
    {
        let error = for_client(String::from_utf8_lossy(error).trim_end());
        bytes = format!("{RUN_FAILED}{error}\n").into();
        head.headers.remove(header::CONTENT_LENGTH);
    }
    Response::from_parts(head, hold(bytes, slot).into())
}

/// How gadk starts the body of a 500 for a failed run.
const RUN_FAILED: &str = "failed to run agent: ";

/// How gadk starts an `event: error` frame. It sends one frame per chunk.
const ERROR_FRAME: &[u8] = b"event: error\ndata: ";

/// What a client may know of a run's error. The error can quote what a tool's server or a model
/// provider answered, so only the platform's own texts and those of the session database pass.
fn for_client(error: &str) -> String {
    if let Some(limit) = limit_in(error) {
        return limit;
    }
    let ours = [
        "failed to add event to session: ",
        "failed to append event to sessionService: ",
    ]
    .iter()
    .any(|start| error.starts_with(start))
        || error.starts_with("model \"") && error.ends_with(NO_TOKEN_COUNTS);
    if ours {
        error.to_owned()
    } else {
        "the run failed; its trace says why".to_owned()
    }
}

/// `frame` with an error a client may know.
fn frame_for_client(frame: &[u8]) -> String {
    let error = frame
        .strip_prefix(ERROR_FRAME)
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(data).ok())
        .and_then(|data| Some(for_client(data.get("error")?.as_str()?)));
    error_frame(&error.unwrap_or_else(|| for_client("")))
}

/// The answer when a run ends without one.
pub(crate) fn broke_off() -> Response {
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    (status, "the run broke off\n").into_response()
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
async fn forward(
    mut body: BodyDataStream,
    slot: &Arc<Slot>,
    client: &mpsc::Sender<Event>,
    failed: &mut bool,
) -> End {
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            return End::Broken;
        };
        let chunk = if chunk.starts_with(ERROR_FRAME) {
            *failed = true;
            frame_for_client(&chunk).into()
        } else {
            chunk
        };
        if client.send(Event::Frame(hold(chunk, slot))).await.is_err() {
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
        let metrics = Metrics::on(&provider.meter("test"), "bot", None);
        let slots = Arc::new(Semaphore::new(1));
        let drive_all = {
            let slots = slots.clone();
            from_fn(move |req: Request, next: Next| {
                let permit = slots.clone().try_acquire_owned().unwrap();
                let run = ActiveRun::new(permit, Duration::from_secs(5), metrics.clone());
                let (client, response) = oneshot::channel();
                let shutdown = CancellationToken::new();
                let hang_up = HangUp::default();
                tokio::spawn(drive(run, true, shutdown, hang_up, req, next, client));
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
        let text = body.ok().map(|b| String::from_utf8(b.to_vec()).unwrap());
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
        (text, counted.value.to_string())
    }

    #[test]
    fn a_client_gets_only_our_own_texts() {
        let hidden = "the run failed; its trace says why";
        let stale = "failed to add event to session: stale session error: secret";
        let uncounted = format!("model \"fast\" {NO_TOKEN_COUNTS}");
        for (error, want) in [
            ("limit reached: max_model_calls (20)", None),
            (stale, None),
            (&uncounted, None),
            // Wrapped, or quoted by a server: only the limit itself passes.
            (
                "node x: limit reached: max_total_tokens (30), secret",
                Some("limit reached: max_total_tokens (30)"),
            ),
            ("limit reached: secret (30)", Some(hidden)),
            ("limit reached: max_total_tokens (secret)", Some(hidden)),
            ("model API error 400: secret", Some(hidden)),
            ("tool: failed to add event to session: secret", Some(hidden)),
        ] {
            assert_eq!(for_client(error), want.unwrap_or(error));
        }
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
