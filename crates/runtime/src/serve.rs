//! The HTTP server around one agent.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures::{StreamExt as _, stream};
use gadk_agent::SingleLoader;
use gadk_engine::runner::PluginConfig;
use gadk_server::authn::{self, Authenticator};
use gadk_server::authz;
use gadk_server::lifecycle::Readiness;
use gadk_server::rest::{LocalAddr, Server, ServerConfig, Timeout};
use gadk_session::SessionService;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tracing::Instrument as _;

use crate::agent::AgentBundle;
use crate::error::Error;
use crate::limits::{self, limit_message};
use crate::metrics::Metrics;

pub struct ServeConfig {
    pub sessions: Arc<dyn SessionService>,
    /// `None` only in local mode.
    pub authenticator: Option<Arc<dyn Authenticator>>,
    /// Whether a caller may name any `user_id`.
    pub act_as_users: bool,
    pub drain_delay: Duration,
    pub drain_timeout: Duration,
}

impl ServeConfig {
    /// No authentication, sessions in memory and a short drain.
    pub fn local() -> Self {
        Self {
            sessions: crate::sessions::in_memory(),
            authenticator: None,
            act_as_users: true,
            drain_delay: Duration::from_secs(1),
            drain_timeout: Duration::from_secs(5),
        }
    }
}

/// Serves until `shutdown` completes and active requests end or run out of time.
pub async fn serve(
    listener: TcpListener,
    bundle: &AgentBundle,
    cfg: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Error> {
    let addr = listener.local_addr().map_err(Error::runtime)?;
    let readiness = Readiness::new();
    let app = router(bundle, &cfg, addr, &readiness)?;

    let (stop, stopped) = oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<LocalAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let mut server = tokio::spawn(server.into_future());
    readiness.set_ready(true);
    tracing::info!(%addr, "serving");

    tokio::select! {
        ended = &mut server => {
            return Err(Error::Runtime(format!("the server stopped: {ended:?}")));
        }
        () = shutdown => {}
    }
    readiness.set_ready(false);
    tracing::info!("draining");
    // Load balancers need time to see the readiness change; keep accepting until they do.
    tokio::time::sleep(cfg.drain_delay).await;
    let _ = stop.send(());
    if tokio::time::timeout(cfg.drain_timeout, &mut server)
        .await
        .is_err()
    {
        tracing::warn!("drain timed out; closing active requests");
        server.abort();
    }
    Ok(())
}

/// The routes: health checks outside everything; then authentication, limits and gadk's API.
fn router(
    bundle: &AgentBundle,
    cfg: &ServeConfig,
    addr: SocketAddr,
    readiness: &Readiness,
) -> Result<Router, Error> {
    let limits = &bundle.limits;
    let metrics = Metrics::new(bundle.agent.name());
    let mut api = ServerConfig::new(cfg.sessions.clone());
    api.agent_loader = Some(Arc::new(SingleLoader::new(bundle.agent.clone())));
    // The guard below ends a run at its deadline and tells the client why.
    api.sse_write_timeout = Timeout::Disabled;
    api.plugin_config = PluginConfig {
        plugins: vec![limits::plugin(limits, true, metrics.clone())],
        ..Default::default()
    };
    api.bind_host = addr.ip().to_string();
    api.max_live_sessions = i32::from(limits.max_live_sessions);
    api.authenticator.clone_from(&cfg.authenticator);
    api.authorizer = Some(if cfg.act_as_users {
        authz::noop()
    } else {
        authz::strict()
    });
    let guard = Guard {
        slots: Arc::new(Semaphore::new(limits.max_concurrent_runs)),
        timeout: limits.run_timeout(),
        live: limits.max_live_sessions > 0,
        metrics,
    };
    let mut app = Server::new(api)
        .map_err(Error::runtime)?
        .router()
        .layer(from_fn_with_state(guard, guard_run));
    if let Some(a) = &cfg.authenticator {
        app = app.layer(authn::middleware(a.clone()));
    }
    Ok(Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(readiness.router("/readyz"))
        .fallback_service(app))
}

#[derive(Clone)]
struct Guard {
    slots: Arc<Semaphore>,
    timeout: Duration,
    live: bool,
    metrics: Metrics,
}

/// The first path segment when it is the only one. gadk also serves `/run/` as `/run`, so
/// comparing whole paths would let a request around the limits.
fn single_segment(path: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let mut parts = decoded.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?.to_owned();
    parts.next().is_none().then_some(first)
}

/// Bounds how many runs are active and how long each lasts.
async fn guard_run(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let streams = match single_segment(req.uri().path()).as_deref() {
        Some("run") => false,
        Some("run_sse") => true,
        Some("run_live") if !guard.live => return StatusCode::NOT_FOUND.into_response(),
        _ => return next.run(req).await,
    };
    let Ok(permit) = guard.slots.clone().try_acquire_owned() else {
        guard.metrics.shed();
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
            "too many active runs\n",
        )
            .into_response();
    };
    // `otel.name` makes this the root of the trace, so log lines and gadk's spans share its ID.
    let span = tracing::info_span!("run", otel.name = "run");
    let deadline = tokio::time::Instant::now() + guard.timeout;
    let mut run = ActiveRun {
        outcome: "cancelled",
        started: Instant::now(),
        metrics: guard.metrics.clone(),
        span: span.clone(),
        _permit: permit,
    };
    let message = limit_message("run_timeout_seconds", guard.timeout.as_secs());
    let answered = tokio::time::timeout_at(deadline, next.run(req).instrument(span)).await;
    let Ok(response) = answered else {
        run.time_limit();
        return if streams {
            let content_type = [(header::CONTENT_TYPE, "text/event-stream")];
            (content_type, error_frame(&message)).into_response()
        } else {
            (StatusCode::GATEWAY_TIMEOUT, message).into_response()
        };
    };
    run.outcome = if response.status().is_success() {
        "ok"
    } else if response.status().is_client_error() {
        "rejected"
    } else {
        "error"
    };
    if !streams || run.outcome != "ok" {
        // The run is over; the slot is kept until the body is sent.
        return response.map(|body| Body::from_stream(hold(body.into_data_stream(), run)));
    }
    run.outcome = "cancelled";
    response.map(|body| Body::from_stream(until(body.into_data_stream(), run, deadline, message)))
}

/// Holds a concurrency slot, and reports the run when dropped.
struct ActiveRun {
    outcome: &'static str,
    started: Instant,
    metrics: Metrics,
    span: tracing::Span,
    _permit: OwnedSemaphorePermit,
}

impl ActiveRun {
    fn time_limit(&mut self) {
        self.outcome = "error";
        self.metrics.limit_hit("run_timeout_seconds");
    }
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        self.metrics.run(self.outcome, took);
        let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
        self.span
            .in_scope(|| tracing::info!(outcome = self.outcome, duration_ms = ms, "run finished"));
    }
}

type Chunk = Result<Bytes, axum::Error>;

fn hold(body: BodyDataStream, run: ActiveRun) -> impl futures::Stream<Item = Chunk> {
    stream::unfold((body, run), |(mut body, run)| async move {
        let chunk = body.next().await?;
        Some((chunk, (body, run)))
    })
}

/// The body's events, ending with an error event if `deadline` passes first.
fn until(
    body: BodyDataStream,
    run: ActiveRun,
    deadline: tokio::time::Instant,
    message: String,
) -> impl futures::Stream<Item = Chunk> {
    stream::unfold(Some((body, run, message)), move |state| async move {
        let (mut body, mut run, message) = state?;
        let next = body.next().instrument(run.span.clone());
        match tokio::time::timeout_at(deadline, next).await {
            Ok(Some(chunk)) => {
                // gadk sends one event per chunk.
                if chunk
                    .as_ref()
                    .is_ok_and(|c| c.starts_with(b"event: error\n"))
                {
                    run.outcome = "error";
                }
                Some((chunk, Some((body, run, message))))
            }
            Ok(None) => {
                if run.outcome == "cancelled" {
                    run.outcome = "ok";
                }
                None
            }
            Err(_) => {
                run.time_limit();
                Some((Ok(error_frame(&message).into()), None))
            }
        }
    })
}

fn error_frame(message: &str) -> String {
    format!(
        "event: error\ndata: {}\n\n",
        serde_json::json!({ "error": message })
    )
}

#[cfg(test)]
mod tests {
    use super::single_segment;

    #[test]
    fn paths_gadk_treats_alike_are_guarded_alike() {
        for path in ["/run", "/run/", "/%72un", "//run"] {
            assert_eq!(single_segment(path).as_deref(), Some("run"), "{path}");
        }
        assert_eq!(single_segment("/apps/run"), None);
        assert_eq!(single_segment("/"), None);
    }
}
