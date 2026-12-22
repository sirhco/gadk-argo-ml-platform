//! Whether a failed model call can have reached its provider. gadk's clients try a call several
//! times and return only the last error, so each attempt is watched where it is sent.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::body::Bytes;
use axum::http;
use futures::stream::{self, BoxStream, StreamExt as _};
use gadk_model::{BodyStream, HttpClient, ModelError, ReqwestClient};

tokio::task_local! {
    static CALL: Arc<Attempts>;
}

/// The attempts of one model call that a [`WatchedClient`] sent.
#[derive(Default)]
pub struct Attempts {
    /// Those that may have cost something, or whose end is not known.
    may_cost: AtomicUsize,
    /// Whether a connection could not be made, so that no request was sent on it.
    not_connected: AtomicBool,
}

impl Attempts {
    /// Whether an attempt may have cost something.
    pub fn may_cost(&self) -> bool {
        self.may_cost.load(Ordering::SeqCst) > 0
    }

    /// Whether it is certain that the provider did no work: no attempt may have cost something, and
    /// at least one was seen to fail before it was sent.
    pub fn never_sent(&self) -> bool {
        !self.may_cost() && self.not_connected.load(Ordering::SeqCst)
    }

    /// `items`, with every attempt sent while it is polled counted here.
    pub fn watch<T: 'static>(
        self: &Arc<Self>,
        mut items: BoxStream<'static, T>,
    ) -> BoxStream<'static, T> {
        let call = self.clone();
        stream::poll_fn(move |cx| CALL.sync_scope(call.clone(), || items.poll_next_unpin(cx)))
            .boxed()
    }
}

/// gadk's HTTP client, which tells the [`Attempts`] of the current call about each request.
#[derive(Default)]
pub struct WatchedClient(ReqwestClient);

#[async_trait::async_trait]
impl HttpClient for WatchedClient {
    async fn send(
        &self,
        req: http::Request<Bytes>,
    ) -> Result<http::Response<BodyStream>, ModelError> {
        let call = CALL.try_with(Arc::clone).unwrap_or_default();
        // Counted first, because a dropped attempt can have been sent.
        call.may_cost.fetch_add(1, Ordering::SeqCst);
        let got = self.0.send(req).await;
        let not_connected = matches!(&got, Err(ModelError::Transport(e))
            if e.downcast_ref::<reqwest::Error>().is_some_and(reqwest::Error::is_connect));
        // An error response is free.
        let refused = got.as_ref().is_ok_and(|r| r.status().as_u16() >= 400);
        if not_connected {
            call.not_connected.store(true, Ordering::SeqCst);
        }
        if not_connected || refused {
            call.may_cost.fetch_sub(1, Ordering::SeqCst);
        }
        got
    }
}
