//! The HTTP server around one agent.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use gadk_agent::SingleLoader;
use gadk_engine::runner::PluginConfig;
use gadk_server::authn::{self, Authenticator};
use gadk_server::authz;
use gadk_server::lifecycle::Readiness;
use gadk_server::rest::{Server, ServerConfig, Timeout};
use gadk_session::SessionService;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot};
use tracing::Instrument as _;

use crate::agent::AgentBundle;
use crate::connection::Active;
use crate::error::Error;
use crate::limits;
use crate::metrics::Metrics;
use crate::run::{self, ActiveRun};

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

/// Serves until `shutdown` completes and active requests end or run out of time. Every run has
/// been reported when it returns.
pub async fn serve(
    listener: TcpListener,
    bundle: &AgentBundle,
    cfg: ServeConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Error> {
    let addr = listener.local_addr().map_err(Error::runtime)?;
    let readiness = Readiness::new();
    let active = Active::default();
    let app = router(bundle, &cfg, addr, &readiness, &active)?;
    readiness.set_ready(true);
    tracing::info!(%addr, "serving");
    let stop = async {
        shutdown.await;
        readiness.set_ready(false);
        tracing::info!("draining");
        // Load balancers need time to see the readiness change; keep accepting until they do.
        tokio::time::sleep(cfg.drain_delay).await;
    };
    let run_timeout = bundle.limits.run_timeout();
    active.accept(listener, app, run_timeout, stop).await;
    active.drain(cfg.drain_timeout).await;
    Ok(())
}

/// The routes: health checks outside everything; then authentication, limits and gadk's API.
fn router(
    bundle: &AgentBundle,
    cfg: &ServeConfig,
    addr: SocketAddr,
    readiness: &Readiness,
    active: &Active,
) -> Result<Router, Error> {
    let limits = &bundle.limits;
    let metrics = Metrics::new(bundle.agent.name());
    let mut api = ServerConfig::new(cfg.sessions.clone());
    api.agent_loader = Some(Arc::new(SingleLoader::new(bundle.agent.clone())));
    // `run::drive` ends a run at its deadline and tells the client why.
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
        active: active.clone(),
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
    active: Active,
}

/// The first path segment when it is the only one. gadk also serves `/run/` as `/run`, so
/// comparing whole paths would let a request around the limits.
fn single_segment(path: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let mut parts = decoded.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?.to_owned();
    parts.next().is_none().then_some(first)
}

/// Bounds how many runs are active, and starts the task that bounds how long each lasts.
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
    let run = ActiveRun::new(permit, guard.timeout, guard.metrics);
    let shutdown = guard.active.end_runs;
    let (client, response) = oneshot::channel();
    // `otel.name` makes this the root of the trace, so log lines and gadk's spans share its ID.
    let span = tracing::info_span!("run", otel.name = "run");
    let task = run::drive(run, streams, shutdown, req, next, client);
    guard.active.tasks.spawn(task.instrument(span));
    response.await.unwrap_or_else(|_| {
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        (status, "the run broke off\n").into_response()
    })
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
