# Data Contracts & Canonical Wire Protocols

This document defines the immutable wire contracts shared across all polyglot stacks (`go`, `rust`, `dotnet`, `python`, `typescript`), backend-neutral alert rules (`ops/alerts.yaml`), and dashboards (`ops/dashboard.json`). Any change to these contracts must update `api/openapi.yaml` and pass contract tests in the same pull request.

## 1. Webhook Authentication & Replay Protection

Every request to `POST /v1/webhooks/events` must supply:

| Header | Format | Constraints |
|---|---|---|
| `X-Webhook-Signature` | `v1=<64-lowercase-hex>` | HMAC-SHA256 digest using active primary or secondary shared secret |
| `X-Webhook-Timestamp` | Base-10 Unix epoch seconds | Must satisfy `abs(server_now - timestamp) <= WEBHOOK_REPLAY_WINDOW_SECONDS` (default `300`) |
| `Idempotency-Key` | ASCII `[A-Za-z0-9._:-]` | Length `1..=128`; scopes deduplication and state transitions |
| `traceparent` | `00-<32hex>-<16hex>-<2hex>` | Optional W3C TraceContext; generated automatically when absent |

### Canonical Signing Payload

The exact byte sequence signed with HMAC-SHA256 is:

```text
<X-Webhook-Timestamp>.<raw-utf8-request-body-bytes>
```

Comparison **must** use constant-time equality against `WEBHOOK_HMAC_SECRET` first, and if configured, against `WEBHOOK_HMAC_SECRET_SECONDARY` to support zero-downtime key rotation (see `docs/RUNBOOK.md#zero-downtime-secret-rotation`).

## 2. Canonical Webhook JSON Envelope

```json
{
  "event_id": "evt_01J9X2K8A3M7V2Q9R4T6W8Y0Z1",
  "event_type": "invoice.paid",
  "source": "billing-engine",
  "payload": {
    "invoice_id": "inv_99482",
    "amount_cents": 12500,
    "currency": "USD"
  }
}
```

Validation rules:
- Request body size ceiling: `1 MiB` (`1048576` bytes).
- `event_id`, `event_type`, `source`: required non-empty strings, max 128 characters, trimmed of leading/trailing whitespace.
- `payload`: required JSON object (non-null).
- `payload_hash`: lowercase hex SHA-256 of the raw request body bytes, persisted on initial ingestion to detect key reuse conflicts (`409 Conflict`).

## 3. Deterministic Idempotency State Machine

| From State | To State | Trigger | Guarantees |
|---|---|---|---|
| *(none)* | `Received` | First valid `POST /v1/webhooks/events` | Atomic insert keyed by `Idempotency-Key` with `payload_hash` |
| `Received` | `Processing` | Worker claims queued item | Increments `attempts` by 1 |
| `Processing` | `Succeeded` | Domain handler returns nil/Ok | Terminal success state; future duplicates return `200 OK` |
| `Processing` | `Received` | Retryable handler failure with `attempts < max_attempts` | Scheduled after exponential backoff + jitter |
| `Processing` | `DeadLettered` | Handler failure with `attempts >= max_attempts` | Captures `last_error`; visible in `GET /v1/dlq` |
| `DeadLettered` | `Received` | `POST /v1/dlq/{idempotency_key}/replay` | Resets `attempts` to `0`, increments `replay_count`, clears `last_error` |

All other state transitions are rejected with `ErrInvalidTransition`.

## 4. Telemetry Contracts

### Structured JSON Log Fields

Every application log entry is emitted as single-line JSON to `stdout` with:
- `time` (RFC3339Nano UTC)
- `level` (`INFO`, `WARN`, `ERROR`)
- `msg` (human-readable event summary)
- `service` (`webhook-ingestor`)
- `git_sha` (immutable commit SHA from build metadata)
- `build_id` (Azure Pipelines `Build.BuildId`, GitHub Actions `github.run_id`, or `local`)
- `trace_id` (32-hex W3C trace identifier)
- `span_id` (16-hex W3C span identifier)
- `event_id` (empty string outside event scope)
- `idempotency_key` (empty string outside event scope)

### OTLP Metrics & Local `/metrics` Exposition

Primary reference services push standard OTLP/HTTP JSON payloads (`/v1/traces` and `/v1/metrics`) to `OTEL_EXPORTER_OTLP_ENDPOINT` every `OTEL_EXPORT_INTERVAL_SECONDS` (default `15`s) and during graceful `SIGTERM`/`SIGINT` drain. The same metric names and labels are also rendered on `GET /metrics` (OpenMetrics/Prometheus text format) for lightweight local `curl` triage:

| Metric | Type | Labels | Purpose |
|---|---|---|---|
| `webhook_events_received_total` | Counter | `status` | Ingress outcomes (`accepted`, `duplicate`, `conflict`, `rejected_signature`, `rejected_replay`, `rejected_overloaded`, `invalid_payload`) |
| `webhook_events_processed_total` | Counter | `outcome` | Worker outcomes (`succeeded`, `retried`, `dead_lettered`, `replayed`) |
| `webhook_signature_failures_total` | Counter | `reason` | Auth failures (`missing_header`, `invalid_format`, `mismatch`, `expired_timestamp`, `future_timestamp`) |
| `webhook_dlq_depth` | Gauge | *(none)* | Current count of records in `DeadLettered` state |
| `webhook_worker_queue_depth` | Gauge | *(none)* | Current number of items queued in bounded worker channel |
| `webhook_worker_queue_capacity` | Gauge | *(none)* | Configured maximum capacity of bounded worker channel |
| `webhook_store_errors_total` | Counter | `operation` | Persistence layer errors (`get`, `put`, `transition`) |
| `webhook_processing_duration_seconds` | Histogram | *(none)* | End-to-end handler execution latency in seconds |

## 5. Schema Evolution & Compatibility Policy

- Additive optional fields on `WebhookEventRequest.payload` are backwards-compatible under `/v1/`.
- Breaking changes (removing fields, changing signature format, changing state enum names) require a new path prefix (`/v2/`) running concurrently for at least one full release cycle.
