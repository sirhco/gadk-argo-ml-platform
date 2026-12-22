//! The HTTP server around one agent.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Extension, Request, State};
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
use crate::connection::{Active, HangUp};
use crate::error::Error;
use crate::limits;
use crate::metrics::Metrics;
use crate::run::{self, ActiveRun};

pub struct ServeConfig {
    pub sessions: Arc<dyn SessionService>,
    /// `None` only in local mode.
    pub authenticator: Option<Arc<dyn Authenticator>>,
    /// Whether a caller may name any `user_id`, and write the `app:` state that all users share.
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
        plugins: vec![limits::plugin(limits, true, Some(metrics.clone()))],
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
async fn guard_run(
    State(guard): State<Guard>,
    Extension(hang_up): Extension<HangUp>,
    req: Request,
    next: Next,
) -> Response {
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
    let task = run::drive(run, streams, shutdown, hang_up, req, next, client);
    guard.active.tasks.spawn(task.instrument(span));
    response.await.unwrap_or_else(|_| run::broke_off())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::convert::Infallible;
    use std::task::Poll;

    use axum::body::{Body, Bytes};
    use axum::routing::post;
    use futures::stream;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, duplex};
    use tokio::time::{Instant, sleep, sleep_until};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::connection::connection;

    const ANSWER: usize = 1_000_000;

    /// An answer of 1 MB that tells when it leaves memory.
    struct Answer(Vec<u8>, #[allow(dead_code)] Arc<()>);

    impl AsRef<[u8]> for Answer {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }

    /// One slot, a run limit of 60 s, and runs that take `work`. The clock is paused, so times
    /// are exact.
    struct OneSlot {
        app: Router,
        answers: Arc<()>,
        started: Instant,
    }

    impl OneSlot {
        fn new(work: Duration) -> Self {
            Self::answering(work, Body::from)
        }

        fn answering(work: Duration, body: fn(Bytes) -> Body) -> Self {
            let answers = Arc::new(());
            let guard = Guard {
                slots: Arc::new(Semaphore::new(1)),
                timeout: Duration::from_secs(60),
                live: false,
                metrics: Metrics::new("test"),
                active: Active::default(),
            };
            let counted = answers.clone();
            let run = post(move || async move {
                sleep(work).await;
                body(Bytes::from_owner(Answer(vec![b'x'; ANSWER], counted)))
            });
            let app = Router::new()
                .route("/run", run.clone())
                .route("/run_sse", run)
                .layer(from_fn_with_state(guard, guard_run));
            Self {
                app,
                answers,
                started: Instant::now(),
            }
        }

        /// Asks for a run over a pipe that holds 1 KB.
        async fn ask(&self, path: &str) -> DuplexStream {
            let (mut client, io) = duplex(1024);
            let local = SocketAddr::from(([127, 0, 0, 1], 80));
            let limit = Duration::from_secs(900);
            let stop = CancellationToken::new();
            tokio::spawn(connection(io, self.app.clone(), local, limit, stop));
            let request = format!("POST {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
            client.write_all(request.as_bytes()).await.unwrap();
            client
        }

        /// The status of another run `at` this time after the start, and the answers in memory
        /// before it.
        async fn at(&self, at: u64) -> (String, usize) {
            sleep_until(self.started + Duration::from_secs(at)).await;
            let in_memory = Arc::strong_count(&self.answers) - 1 - HANDLERS;
            let mut head = [0; 12];
            self.ask("/run").await.read_exact(&mut head).await.unwrap();
            (String::from_utf8_lossy(&head[9..]).into(), in_memory)
        }
    }

    /// The routes hold the counter too.
    const HANDLERS: usize = 2;

    #[tokio::test(start_paused = true)]
    async fn an_unread_answer_keeps_its_slot_until_the_deadline() {
        for path in ["/run", "/run_sse"] {
            let s = OneSlot::new(Duration::ZERO);
            let _unread = s.ask(path).await;
            assert_eq!(s.at(1).await, ("503".into(), 1), "{path}");
            assert_eq!(s.at(59).await, ("503".into(), 1), "{path}");
            assert_eq!(s.at(61).await, ("200".into(), 0), "{path}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_just_before_the_deadline_gets_five_seconds() {
        for path in ["/run", "/run_sse"] {
            let s = OneSlot::new(Duration::from_secs(59));
            let _unread = s.ask(path).await;
            assert_eq!(s.at(63).await, ("503".into(), 1), "{path}");
            sleep_until(s.started + Duration::from_secs(65)).await;
            assert_eq!(Arc::strong_count(&s.answers) - 1 - HANDLERS, 0, "{path}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unread_answer_of_a_run_that_panics_keeps_its_slot_only_until_the_deadline() {
        let s = OneSlot::answering(Duration::ZERO, |answer| {
            let mut answer = Some(answer);
            Body::from_stream(stream::poll_fn(move |_| {
                let part = answer.take().expect("a bug after the first part");
                Poll::Ready(Some(Ok::<_, Infallible>(part)))
            }))
        });
        let _unread = s.ask("/run_sse").await;
        assert_eq!(s.at(59).await, ("503".into(), 1));
        // A run of `/run` fails in the same way, but it does get the slot.
        assert_eq!(s.at(61).await, ("500".into(), 0));
    }

    /// Reads until the connection closes, `pause` after each 100 KB, and returns the number of
    /// `x`.
    async fn read_slowly(mut client: DuplexStream, pause: Duration) -> usize {
        let mut got = vec![];
        while (&mut client)
            .take(100_000)
            .read_to_end(&mut got)
            .await
            .unwrap()
            > 0
        {
            sleep(pause).await;
        }
        got.iter().filter(|b| **b == b'x').count()
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_reads_gets_the_whole_answer() {
        // Read in 50 s of the run's 60, and in 4 s that go past its deadline.
        for (work, pause) in [(0, 5000), (59, 400)] {
            for path in ["/run", "/run_sse"] {
                let s = OneSlot::new(Duration::from_secs(work));
                let client = s.ask(path).await;
                let got = read_slowly(client, Duration::from_millis(pause)).await;
                assert_eq!(got, ANSWER, "{path}");
                // The slot is free as soon as the answer has been read.
                let read = s.started.elapsed().as_secs();
                assert_eq!(s.at(read).await.1, 0, "{path}");
            }
        }
    }

    #[test]
    fn paths_gadk_treats_alike_are_guarded_alike() {
        for path in ["/run", "/run/", "/%72un", "//run"] {
            assert_eq!(single_segment(path).as_deref(), Some("run"), "{path}");
        }
        assert_eq!(single_segment("/apps/run"), None);
        assert_eq!(single_segment("/"), None);
    }
}
