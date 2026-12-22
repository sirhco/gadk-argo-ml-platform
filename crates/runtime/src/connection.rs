//! The HTTP connections: how long each may last, and how they end when the server drains.

use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::{Pin, pin};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::serve::Listener;
use gadk_server::rest::LocalAddr;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::{Service as _, service_fn};
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};
use tokio_util::task::TaskTracker;
use tokio_util::task::task_tracker::TaskTrackerToken;

/// How long a new connection may take to send its first request head.
const FIRST_REQUEST: Duration = Duration::from_secs(30);

/// How long a client may take, after a run of the longest allowed time, to read the answer and
/// send its next request. Load balancers reuse idle connections for up to 600 s, and a server
/// that closes one earlier makes them answer 502.
const NEXT_REQUEST: Duration = Duration::from_secs(620);

/// Time to send the last frames once runs are ended, and to close once sockets are cut.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// Closes the connection a request came on.
#[derive(Clone, Default)]
pub(crate) struct HangUp(pub CancellationToken);

/// Everything the server started, and the signals that end it.
#[derive(Clone, Default)]
pub(crate) struct Active {
    /// Connections, runs, and open sockets, those of live sessions included.
    pub tasks: TaskTracker,
    /// Connections take no further request.
    stop: CancellationToken,
    /// Runs end.
    pub end_runs: CancellationToken,
    /// Sockets fail.
    cut: CancellationToken,
}

impl Active {
    /// Accepts connections until `until` completes. `run_timeout` is the longest a run may take.
    pub async fn accept(
        &self,
        mut listener: TcpListener,
        app: Router,
        run_timeout: Duration,
        until: impl Future<Output = ()>,
    ) {
        let mut until = pin!(until);
        loop {
            // axum's `accept` waits and tries again after an error.
            let tcp = tokio::select! {
                (tcp, _) = Listener::accept(&mut listener) => tcp,
                () = &mut until => return,
            };
            // The fallback is what gadk's own `LocalAddr` uses.
            let local = tcp
                .local_addr()
                .unwrap_or_else(|_| SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)));
            let socket = Socket {
                tcp,
                read_cut: Box::pin(self.cut.clone().cancelled_owned()),
                write_cut: Box::pin(self.cut.clone().cancelled_owned()),
                _open: self.tasks.token(),
            };
            let limit = run_timeout + NEXT_REQUEST;
            self.tasks.spawn(connection(
                socket,
                app.clone(),
                local,
                limit,
                self.stop.clone(),
            ));
        }
    }

    /// Waits up to `timeout` for active requests and live sessions, then ends them.
    pub async fn drain(&self, timeout: Duration) {
        self.stop.cancel();
        self.tasks.close();
        if self.all_end_within(timeout).await {
            return;
        }
        tracing::warn!("drain timed out; closing active requests");
        self.end_runs.cancel();
        if self.all_end_within(LAST_WORDS).await {
            return;
        }
        self.cut.cancel();
        if !self.all_end_within(LAST_WORDS).await {
            // gadk does not watch the socket while it connects a live session to its model.
            tracing::warn!("a live session did not close");
        }
    }

    async fn all_end_within(&self, timeout: Duration) -> bool {
        tokio::time::timeout(timeout, self.tasks.wait())
            .await
            .is_ok()
    }
}

/// Serves one connection until it closes, a request takes longer than `limit` with the wait for
/// the next one, a request's `HangUp` is cancelled, or `stop` is cancelled and the active request
/// has been answered.
pub(crate) async fn connection<I>(
    io: I,
    app: Router,
    local: SocketAddr,
    limit: Duration,
    stop: CancellationToken,
) where
    I: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (request, mut requests) = watch::channel(false);
    let app = TowerToHyperService::new(app);
    let hang_up = HangUp::default();
    let hung_up = hang_up.0.clone();
    let service = service_fn(move |mut req: hyper::Request<Incoming>| {
        request.send_replace(true);
        req.extensions_mut().insert(ConnectInfo(LocalAddr(local)));
        req.extensions_mut().insert(hang_up.clone());
        app.call(req)
    });
    let served = http1::Builder::new()
        // Send answers without copying them: `run::hold` must see when one has been written.
        .writev(true)
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades();
    let mut served = pin!(served);
    let mut close_at = Instant::now() + FIRST_REQUEST;
    let mut stopping = false;
    loop {
        tokio::select! {
            biased;
            // An error is the client's: it left, or did not speak HTTP.
            _ = &mut served => return,
            Ok(()) = requests.changed() => close_at = Instant::now() + limit,
            () = stop.cancelled(), if !stopping => {
                // hyper would wait for the rest of a first request.
                if !*requests.borrow() {
                    return;
                }
                stopping = true;
                served.as_mut().graceful_shutdown();
            }
            () = hung_up.cancelled() => return,
            () = tokio::time::sleep_until(close_at) => return,
        }
    }
}

/// A client's socket. It counts as active until it is dropped, also by a live session that took
/// it over, and it fails once cut.
struct Socket {
    tcp: TcpStream,
    /// Reads and writes can come from two tasks, and each future wakes only one.
    read_cut: Pin<Box<WaitForCancellationFutureOwned>>,
    write_cut: Pin<Box<WaitForCancellationFutureOwned>>,
    _open: TaskTrackerToken,
}

fn unless_cut(
    cut: &mut Pin<Box<WaitForCancellationFutureOwned>>,
    cx: &mut Context<'_>,
) -> io::Result<()> {
    match cut.as_mut().poll(cx) {
        Poll::Ready(()) => Err(io::ErrorKind::ConnectionAborted.into()),
        Poll::Pending => Ok(()),
    }
}

impl AsyncRead for Socket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        unless_cut(&mut self.read_cut, cx)?;
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Socket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        unless_cut(&mut self.write_cut, cx)?;
        Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        unless_cut(&mut self.write_cut, cx)?;
        Pin::new(&mut self.tcp).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use axum::routing::get;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, duplex};
    use tokio::task::JoinHandle;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(900);
    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";

    /// A connection whose only route answers with 1 MB, over a pipe that holds 1 KB.
    fn connect() -> (DuplexStream, JoinHandle<()>) {
        let (client, io) = duplex(1024);
        let app = Router::new().route("/", get(|| async { "x".repeat(1_000_000) }));
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 80));
        let task = tokio::spawn(connection(io, app, local, LIMIT, CancellationToken::new()));
        (client, task)
    }

    async fn seconds_until_closed(task: JoinHandle<()>) -> u64 {
        let started = Instant::now();
        task.await.unwrap();
        started.elapsed().as_secs()
    }

    #[tokio::test(start_paused = true)]
    async fn half_a_request_head_is_not_waited_for() {
        let (mut client, task) = connect();
        client.write_all(&REQUEST[..20]).await.unwrap();
        assert_eq!(seconds_until_closed(task).await, FIRST_REQUEST.as_secs());
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_does_not_read_is_closed() {
        let (mut client, task) = connect();
        client.write_all(REQUEST).await.unwrap();
        assert_eq!(seconds_until_closed(task).await, LIMIT.as_secs());
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_can_be_used_again() {
        let (mut client, task) = connect();
        let mut answer = vec![0; 1_000_000];
        for _ in 0..2 {
            client.write_all(REQUEST).await.unwrap();
            client.read_exact(&mut answer).await.unwrap();
            // The rest of the answer: its head was read as part of the first megabyte.
            let mut rest = [0; 1024];
            while tokio::time::timeout(Duration::from_secs(1), client.read(&mut rest))
                .await
                .is_ok()
            {}
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
        assert!(!task.is_finished());
    }
}
