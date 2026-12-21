use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tracing::info;

#[derive(Clone)]
pub struct AppState {
    pub service_name: String,
    pub git_sha: String,
    pub build_id: String,
    pub started_at: Instant,
    pub started_unix_nano: u128,
    pub ready: Arc<AtomicBool>,
    pub requests: Arc<AtomicU64>,
    pub errors: Arc<AtomicU64>,
}

impl AppState {
    pub fn new(service_name: String, git_sha: String, build_id: String) -> Self {
        Self {
            service_name,
            git_sha,
            build_id,
            started_at: Instant::now(),
            started_unix_nano: now_unix_nanos(),
            ready: Arc::new(AtomicBool::new(true)),
            requests: Arc::new(AtomicU64::new(0)),
            errors: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn set_draining(&self) {
        self.ready.store(false, Ordering::SeqCst);
    }

    pub async fn export_otlp_metrics(&self, otlp_endpoint: Option<&str>) {
        let Some(endpoint) = otlp_endpoint.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if endpoint.len() >= 8 && endpoint[..8].eq_ignore_ascii_case("https://") {
            return;
        }
        let stripped = if endpoint.len() >= 7 && endpoint[..7].eq_ignore_ascii_case("http://") {
            &endpoint[7..]
        } else {
            endpoint
        };
        let authority = stripped.split('/').next().unwrap_or(stripped).trim();
        if authority.is_empty() {
            return;
        }
        let host_port = if authority.contains(':') {
            authority.to_string()
        } else {
            format!("{authority}:80")
        };
        let now_nano = now_unix_nanos().to_string();
        let start_nano = self.started_unix_nano.to_string();
        let payload = json!({
            "resourceMetrics": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": self.service_name}}]
                },
                "scopeMetrics": [{
                    "scope": {"name": self.service_name},
                    "metrics": [
                        {
                            "name": "service_requests_total",
                            "sum": {
                                "aggregationTemporality": 2,
                                "isMonotonic": true,
                                "dataPoints": [{"startTimeUnixNano": start_nano, "timeUnixNano": now_nano, "asInt": self.requests.load(Ordering::SeqCst).to_string()}]
                            }
                        },
                        {
                            "name": "service_errors_total",
                            "sum": {
                                "aggregationTemporality": 2,
                                "isMonotonic": true,
                                "dataPoints": [{"startTimeUnixNano": start_nano, "timeUnixNano": now_nano, "asInt": self.errors.load(Ordering::SeqCst).to_string()}]
                            }
                        }
                    ]
                }]
            }]
        })
        .to_string();
        if let Ok(mut stream) = TcpStream::connect(&host_port).await {
            let req = format!(
                "POST /v1/metrics HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            if stream.write_all(req.as_bytes()).await.is_ok() {
                let _ = stream.flush().await;
                let _ = stream.shutdown().await;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct EchoRequest {
    pub message: String,
}

#[derive(Debug, Serialize)]
struct EchoResponse {
    message: String,
    trace_id: String,
}

pub fn validate_echo(raw: &[u8]) -> Result<EchoRequest, &'static str> {
    let mut req: EchoRequest = serde_json::from_slice(raw).map_err(|_| "invalid json")?;
    req.message = req.message.trim().to_string();
    if req.message.is_empty() || req.message.len() > 1024 {
        return Err("message must be 1..=1024 characters");
    }
    Ok(req)
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route("/v1/echo", post(echo))
        .with_state(state)
}

async fn healthz(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": state.service_name,
        "git_sha": state.git_sha,
        "build_id": state.build_id,
        "uptime_seconds": state.started_at.elapsed().as_secs()
    }))
}

async fn readyz(State(state): State<AppState>) -> Response {
    if state.ready.load(Ordering::SeqCst) {
        (StatusCode::OK, Json(json!({"status": "ready"}))).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "draining"})),
        )
            .into_response()
    }
}

async fn metrics(State(state): State<AppState>) -> Response {
    let body = format!(
        "# HELP service_requests_total Total handled domain requests.\n# TYPE service_requests_total counter\nservice_requests_total {}\n# HELP service_errors_total Total domain request errors.\n# TYPE service_errors_total counter\nservice_errors_total {}\n",
        state.requests.load(Ordering::SeqCst),
        state.errors.load(Ordering::SeqCst),
    );
    (
        StatusCode::OK,
        [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn echo(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let trace_id = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(|h| {
            let parts: Vec<&str> = h.trim().split('-').collect();
            (parts.len() == 4 && parts[0] == "00" && parts[1].len() == 32)
                .then(|| parts[1].to_string())
        })
        .unwrap_or_else(|| random_hex(16));
    let span_id = random_hex(8);
    let tp = format!("00-{trace_id}-{span_id}-01");

    state.requests.fetch_add(1, Ordering::SeqCst);
    let mut resp = match validate_echo(&body) {
        Ok(req) => {
            info!(trace_id = %trace_id, span_id = %span_id, "echo request handled");
            (
                StatusCode::OK,
                Json(EchoResponse {
                    message: req.message,
                    trace_id,
                }),
            )
                .into_response()
        }
        Err(msg) => {
            state.errors.fetch_add(1, Ordering::SeqCst);
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"code": "VALIDATION_ERROR", "message": msg, "trace_id": trace_id})),
            )
                .into_response()
        }
    };
    if let Ok(val) = HeaderValue::from_str(&tp) {
        resp.headers_mut().insert("traceparent", val);
    }
    resp
}

fn random_hex(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    rand::rng().fill(bytes.as_mut_slice());
    hex::encode(bytes)
}

fn now_unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_echo_metrics_and_drain() {
        let state = AppState::new("service-starter".into(), "sha1".into(), "9".into());
        let app = build_router(state.clone());

        let health = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(health.status(), StatusCode::OK);
        let bytes = health.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["git_sha"], "sha1");

        let seed = std::fs::read("testdata/fuzz/seed_valid.json").unwrap();
        let echo_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/echo")
                    .header("content-type", "application/json")
                    .body(Body::from(seed))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(echo_resp.status(), StatusCode::OK);

        state.set_draining();
        let ready = app
            .oneshot(
                Request::builder()
                    .uri("/readyz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ready.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn fuzz_seeds_do_not_panic() {
        for entry in std::fs::read_dir("testdata/fuzz").unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            let _ = validate_echo(&bytes);
        }
    }
}
