use crate::idempotency::{EventRecord, MemoryStore, StoreError};
use crate::security::{Verifier, payload_hash, validate_idempotency_key};
use crate::telemetry::{Metrics, TraceContext, Tracer, format_traceparent, parse_traceparent};
use crate::worker::{PoolError, WorkerPool};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use tracing::{info, warn};

const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub service_name: String,
    pub git_sha: String,
    pub build_id: String,
    pub started_at: Instant,
    pub verifier: Verifier,
    pub store: MemoryStore,
    pub pool: Arc<WorkerPool>,
    pub metrics: Metrics,
    pub tracer: Tracer,
}

#[derive(Debug, Deserialize)]
struct WebhookEventRequest {
    event_id: String,
    event_type: String,
    source: String,
    payload: serde_json::Value,
}

#[derive(Debug, Serialize)]
struct IngestResponse {
    deduplicated: bool,
    record: EventRecord,
}

#[derive(Debug, Serialize)]
struct DlqListResponse {
    count: usize,
    items: Vec<EventRecord>,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    service: String,
    git_sha: String,
    build_id: String,
    uptime_seconds: u64,
}

#[derive(Debug, Serialize)]
struct ReadyResponse {
    status: &'static str,
    queue_depth: usize,
    queue_capacity: usize,
}

#[derive(Debug, Serialize)]
struct ErrorResponse {
    code: &'static str,
    message: String,
    trace_id: String,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/v1/webhooks/events", post(ingest_webhook))
        .route("/v1/events/{idempotency_key}", get(get_event))
        .route("/v1/dlq", get(list_dlq))
        .route("/v1/dlq/{idempotency_key}/replay", post(replay_dlq))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_handler))
        .with_state(state)
}

fn extract_trace(headers: &HeaderMap) -> TraceContext {
    headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_traceparent)
        .unwrap_or_else(TraceContext::generate)
}

fn with_trace_header(mut resp: Response, tc: &TraceContext) -> Response {
    if let Ok(val) = HeaderValue::from_str(&format_traceparent(tc)) {
        resp.headers_mut().insert("traceparent", val);
    }
    resp
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    tc: &TraceContext,
) -> Response {
    let body = Json(ErrorResponse {
        code,
        message: message.into(),
        trace_id: tc.trace_id.clone(),
    });
    with_trace_header((status, body).into_response(), tc)
}

async fn ingest_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let parent_tc = extract_trace(&headers);
    let mut span_attrs = BTreeMap::new();
    span_attrs.insert("http.method".to_string(), "POST".to_string());
    span_attrs.insert("http.target".to_string(), "/v1/webhooks/events".to_string());
    let (tc, _span_guard) =
        state
            .tracer
            .start_span(&parent_tc, "POST /v1/webhooks/events", span_attrs);
    if !state.pool.is_ready() {
        state.metrics.inc_received("rejected_overloaded");
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_DRAINING",
            "service is draining",
            &tc,
        );
    }
    if body.len() > MAX_BODY_BYTES {
        state.metrics.inc_received("invalid_payload");
        return error_response(
            StatusCode::BAD_REQUEST,
            "PAYLOAD_TOO_LARGE",
            "payload exceeds 1 MiB limit",
            &tc,
        );
    }

    let ts = headers
        .get("X-Webhook-Timestamp")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let sig = headers
        .get("X-Webhook-Signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if let Err(err) = state
        .verifier
        .verify(ts, sig, &body, Utc::now().timestamp())
    {
        state.metrics.inc_signature_failure(err.reason());
        let recv_status = if matches!(err.reason(), "expired_timestamp" | "future_timestamp") {
            "rejected_replay"
        } else {
            "rejected_signature"
        };
        state.metrics.inc_received(recv_status);
        warn!(trace_id = %tc.trace_id, reason = err.reason(), "webhook authentication failed");
        return error_response(
            StatusCode::UNAUTHORIZED,
            "INVALID_SIGNATURE",
            format!("authentication failed: {}", err.reason()),
            &tc,
        );
    }

    let idem_key = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    if let Err(msg) = validate_idempotency_key(idem_key) {
        state.metrics.inc_received("invalid_payload");
        return error_response(StatusCode::BAD_REQUEST, "INVALID_IDEMPOTENCY_KEY", msg, &tc);
    }

    let req: WebhookEventRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            state.metrics.inc_received("invalid_payload");
            return error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_JSON",
                format!("invalid JSON body: {err}"),
                &tc,
            );
        }
    };
    let event_id = req.event_id.trim();
    let event_type = req.event_type.trim();
    let source = req.source.trim();
    if event_id.is_empty()
        || event_id.len() > 128
        || event_type.is_empty()
        || event_type.len() > 128
        || source.is_empty()
        || source.len() > 128
        || !req.payload.is_object()
    {
        state.metrics.inc_received("invalid_payload");
        return error_response(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "event_id, event_type, source must be 1..=128 characters and payload must be a JSON object",
            &tc,
        );
    }

    let hash = payload_hash(&body);
    match state.store.register_or_get(
        idem_key.to_string(),
        event_id.to_string(),
        event_type.to_string(),
        source.to_string(),
        hash,
        tc.trace_id.clone(),
        req.payload,
    ) {
        Ok((rec, false)) => {
            state.metrics.inc_received("duplicate");
            info!(trace_id = %tc.trace_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, "duplicate webhook deduplicated");
            with_trace_header(
                (
                    StatusCode::OK,
                    Json(IngestResponse {
                        deduplicated: true,
                        record: rec,
                    }),
                )
                    .into_response(),
                &tc,
            )
        }
        Ok((rec, true)) => {
            if let Err(err) = state
                .pool
                .enqueue(rec.idempotency_key.clone(), tc.clone())
                .await
            {
                let _ = state.store.delete_received(&rec.idempotency_key);
                state.metrics.inc_received("rejected_overloaded");
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "QUEUE_SATURATED",
                    format!("enqueue failed: {err:?}"),
                    &tc,
                );
            }
            state.metrics.inc_received("accepted");
            info!(trace_id = %tc.trace_id, span_id = %tc.span_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, "webhook event accepted");
            with_trace_header(
                (
                    StatusCode::ACCEPTED,
                    Json(IngestResponse {
                        deduplicated: false,
                        record: rec,
                    }),
                )
                    .into_response(),
                &tc,
            )
        }
        Err(StoreError::PayloadConflict) => {
            state.metrics.inc_received("conflict");
            error_response(
                StatusCode::CONFLICT,
                "IDEMPOTENCY_CONFLICT",
                "Idempotency-Key reused with different payload",
                &tc,
            )
        }
        Err(err) => {
            state.metrics.inc_store_error("put");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "STORE_ERROR",
                format!("store failure: {err:?}"),
                &tc,
            )
        }
    }
}

async fn get_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
) -> Response {
    let tc = extract_trace(&headers);
    match state.store.get(&idempotency_key) {
        Ok(rec) => with_trace_header((StatusCode::OK, Json(rec)).into_response(), &tc),
        Err(StoreError::NotFound) => {
            error_response(StatusCode::NOT_FOUND, "NOT_FOUND", "event not found", &tc)
        }
        Err(err) => {
            state.metrics.inc_store_error("get");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "STORE_ERROR",
                format!("{err:?}"),
                &tc,
            )
        }
    }
}

async fn list_dlq(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tc = extract_trace(&headers);
    let items = state.store.list_dlq();
    let count = items.len();
    with_trace_header(
        (StatusCode::OK, Json(DlqListResponse { count, items })).into_response(),
        &tc,
    )
}

async fn replay_dlq(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
) -> Response {
    let tc = extract_trace(&headers);
    match state.pool.replay(&idempotency_key, tc.clone()).await {
        Ok(rec) => with_trace_header((StatusCode::ACCEPTED, Json(rec)).into_response(), &tc),
        Err(PoolError::Store(StoreError::NotFound)) => {
            error_response(StatusCode::NOT_FOUND, "NOT_FOUND", "event not found", &tc)
        }
        Err(PoolError::Store(StoreError::InvalidTransition)) => error_response(
            StatusCode::CONFLICT,
            "INVALID_STATE",
            "only DeadLettered events may be replayed",
            &tc,
        ),
        Err(PoolError::QueueFull | PoolError::Draining) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "QUEUE_SATURATED",
            "worker pool unavailable",
            &tc,
        ),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "REPLAY_ERROR",
            format!("{err:?}"),
            &tc,
        ),
    }
}

async fn healthz(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: state.service_name,
        git_sha: state.git_sha,
        build_id: state.build_id,
        uptime_seconds: state.started_at.elapsed().as_secs(),
    })
}

async fn readyz(State(state): State<AppState>) -> Response {
    let ready = state.pool.is_ready();
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = Json(ReadyResponse {
        status: if ready { "ready" } else { "draining" },
        queue_depth: state.pool.queue_depth(),
        queue_capacity: state.pool.queue_capacity(),
    });
    (status, body).into_response()
}

async fn metrics_handler(State(state): State<AppState>) -> Response {
    (
        StatusCode::OK,
        [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
        state.metrics.render_prometheus(),
    )
        .into_response()
}
