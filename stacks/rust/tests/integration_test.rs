use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use std::time::{Duration, Instant};
use tower::ServiceExt;
use webhook_ingestor::httpapi::{AppState, build_router};
use webhook_ingestor::idempotency::{EventState, MemoryStore};
use webhook_ingestor::security::{Verifier, compute_signature};
use webhook_ingestor::telemetry::{Metrics, Tracer};
use webhook_ingestor::worker::{PoolConfig, WorkerPool};

fn test_state() -> AppState {
    let store = MemoryStore::new();
    let metrics = Metrics::new(16);
    let tracer = Tracer::new("webhook-ingestor", None);
    let pool = WorkerPool::start(
        PoolConfig {
            worker_count: 2,
            queue_capacity: 16,
            max_attempts: 2,
            base_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
        },
        store.clone(),
        metrics.clone(),
        tracer.clone(),
    );
    AppState {
        service_name: "webhook-ingestor".into(),
        git_sha: "abc1234".into(),
        build_id: "99".into(),
        started_at: Instant::now(),
        verifier: Verifier::new("test-secret", None, 300),
        store,
        pool,
        metrics,
        tracer,
    }
}

#[tokio::test]
async fn end_to_end_ingest_deduplicate_conflict_and_health() {
    let state = test_state();
    let app = build_router(state.clone());

    let health_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
    let health_bytes = health_resp.into_body().collect().await.unwrap().to_bytes();
    let health_json: serde_json::Value = serde_json::from_slice(&health_bytes).unwrap();
    assert_eq!(health_json["git_sha"], "abc1234");
    assert_eq!(health_json["build_id"], "99");

    let body = br#"{"event_id":"evt-1","event_type":"invoice.paid","source":"billing","payload":{"amount":100}}"#;
    let ts = Utc::now().timestamp().to_string();
    let sig = compute_signature("test-secret", &ts, body);

    let req = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/events")
        .header("content-type", "application/json")
        .header("X-Webhook-Timestamp", &ts)
        .header("X-Webhook-Signature", &sig)
        .header("Idempotency-Key", "idem-e2e-1")
        .body(Body::from(body.as_slice()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    // Same key + same body -> 200 deduplicated
    let dup_req = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/events")
        .header("content-type", "application/json")
        .header("X-Webhook-Timestamp", &ts)
        .header("X-Webhook-Signature", &sig)
        .header("Idempotency-Key", "idem-e2e-1")
        .body(Body::from(body.as_slice()))
        .unwrap();
    let dup_resp = app.clone().oneshot(dup_req).await.unwrap();
    assert_eq!(dup_resp.status(), StatusCode::OK);

    // Same key + different body -> 409 Conflict
    let other_body = br#"{"event_id":"evt-1","event_type":"invoice.paid","source":"billing","payload":{"amount":999}}"#;
    let other_sig = compute_signature("test-secret", &ts, other_body);
    let conflict_req = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/events")
        .header("content-type", "application/json")
        .header("X-Webhook-Timestamp", &ts)
        .header("X-Webhook-Signature", &other_sig)
        .header("Idempotency-Key", "idem-e2e-1")
        .body(Body::from(other_body.as_slice()))
        .unwrap();
    let conflict_resp = app.clone().oneshot(conflict_req).await.unwrap();
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        state.store.get("idem-e2e-1").unwrap().state,
        EventState::Succeeded
    );
    assert!(!state.tracer.recorded_spans().is_empty());
    state.pool.shutdown().await;
}

#[tokio::test]
async fn transient_retry_dlq_replay_metrics_and_draining_behavior() {
    let state = test_state();
    let app = build_router(state.clone());

    let ts = Utc::now().timestamp().to_string();
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    // Transient failure succeeds on retry
    let transient_body = br#"{"event_id":"evt-retry","event_type":"order.updated","source":"billing","payload":{"simulate_failure":"transient_once"}}"#;
    let transient_sig = compute_signature("test-secret", &ts, transient_body);
    let transient_req = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/events")
        .header("content-type", "application/json")
        .header("X-Webhook-Timestamp", &ts)
        .header("X-Webhook-Signature", &transient_sig)
        .header("Idempotency-Key", "idem-retry-1")
        .header("traceparent", traceparent)
        .body(Body::from(transient_body.as_slice()))
        .unwrap();
    let transient_resp = app.clone().oneshot(transient_req).await.unwrap();
    assert_eq!(transient_resp.status(), StatusCode::ACCEPTED);
    let resp_tp = transient_resp
        .headers()
        .get("traceparent")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(resp_tp.starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));

    // Permanent failure enters DLQ
    let perm_body = br#"{"event_id":"evt-dlq","event_type":"order.failed","source":"billing","payload":{"simulate_failure":"permanent"}}"#;
    let perm_sig = compute_signature("test-secret", &ts, perm_body);
    let perm_req = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/events")
        .header("content-type", "application/json")
        .header("X-Webhook-Timestamp", &ts)
        .header("X-Webhook-Signature", &perm_sig)
        .header("Idempotency-Key", "idem-dlq-1")
        .body(Body::from(perm_body.as_slice()))
        .unwrap();
    let perm_resp = app.clone().oneshot(perm_req).await.unwrap();
    assert_eq!(perm_resp.status(), StatusCode::ACCEPTED);

    tokio::time::sleep(Duration::from_millis(120)).await;
    let retry_rec = state.store.get("idem-retry-1").unwrap();
    assert_eq!(retry_rec.state, EventState::Succeeded);
    assert_eq!(retry_rec.attempts, 2);

    let dlq_rec = state.store.get("idem-dlq-1").unwrap();
    assert_eq!(dlq_rec.state, EventState::DeadLettered);

    // GET /v1/events/{idempotency_key}
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/events/idem-dlq-1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);

    // GET /v1/dlq
    let dlq_list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/dlq")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dlq_list_resp.status(), StatusCode::OK);
    let dlq_bytes = dlq_list_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let dlq_json: serde_json::Value = serde_json::from_slice(&dlq_bytes).unwrap();
    assert_eq!(dlq_json["count"], 1);

    // POST /v1/dlq/{idempotency_key}/replay
    let replay_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/dlq/idem-dlq-1/replay")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), StatusCode::ACCEPTED);

    // GET /metrics includes canonical Prometheus metric names
    let metrics_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    let metrics_text = String::from_utf8(
        metrics_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(metrics_text.contains("webhook_events_received_total"));
    assert!(metrics_text.contains("webhook_events_processed_total"));
    assert!(metrics_text.contains("webhook_dlq_depth"));
    assert!(metrics_text.contains("webhook_worker_queue_capacity 16"));
    assert!(metrics_text.contains("webhook_processing_duration_seconds_count"));

    // GET /readyz before and after shutdown
    let ready_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ready_resp.status(), StatusCode::OK);

    state.pool.shutdown().await;
    let draining_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(draining_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn fuzz_corpus_seeds_do_not_panic() {
    let verifier = Verifier::new("seed-secret", None, 300);
    let seed_dir = std::path::Path::new("testdata/fuzz");
    let entries: Vec<_> = std::fs::read_dir(seed_dir)
        .expect("testdata/fuzz directory must exist")
        .collect();
    assert!(
        !entries.is_empty(),
        "testdata/fuzz must contain regression seeds"
    );
    for entry in entries {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let _ = verifier.verify("1734000000", &text, &bytes, 1734000000);
    }
}

#[tokio::test]
async fn rejects_oversized_envelope_fields_with_400_validation_error() {
    let state = test_state();
    let app = build_router(state.clone());
    let ts = Utc::now().timestamp().to_string();
    let oversized = "a".repeat(129);

    let cases = [
        serde_json::json!({
            "event_id": oversized,
            "event_type": "order.created",
            "source": "billing",
            "payload": {}
        }),
        serde_json::json!({
            "event_id": "evt-1",
            "event_type": oversized,
            "source": "billing",
            "payload": {}
        }),
        serde_json::json!({
            "event_id": "evt-1",
            "event_type": "order.created",
            "source": oversized,
            "payload": {}
        }),
    ];

    for (idx, payload) in cases.iter().enumerate() {
        let body = serde_json::to_vec(payload).unwrap();
        let sig = compute_signature("test-secret", &ts, &body);
        let req = Request::builder()
            .method("POST")
            .uri("/v1/webhooks/events")
            .header("content-type", "application/json")
            .header("X-Webhook-Timestamp", &ts)
            .header("X-Webhook-Signature", &sig)
            .header("Idempotency-Key", format!("idem-oversized-{idx}"))
            .body(Body::from(body))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let err_json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(err_json["code"], "VALIDATION_ERROR");
    }

    state.pool.shutdown().await;
}
