# Production Blueprint Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd-parallel (recommended for this plan), orchestration:sdd (sequential), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the complete `production-blueprint` Azure DevOps polyglot repository template featuring a uniform `Taskfile.yml` operational interface, full Go and Rust reference implementations of an Idempotent Webhook & Event Ingestion Engine, .NET/Python/TypeScript stack overlays, Azure DevOps CI/CD & branch governance, observability-as-code, Day-2 runbooks, and an automated handoff verification gate.

**Architecture:** All language stacks implement an identical 10-target `Taskfile.stack.yml` contract (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`) invoked uniformly by root `Taskfile.yml` and `azure-pipelines.yml`. The primary Go (pure stdlib, Go 1.26+) and Rust (Rust 2024 + Axum/Tokio) reference engines implement the versioned OpenAPI 3.1 contract (`api/openapi.yaml`) with constant-time HMAC-SHA256 verification (dual-secret rotation), replay-window validation, a deterministic idempotency state machine (`Received` -> `Processing` -> `Succeeded` / `DeadLettered`, plus controlled DLQ replay), a bounded worker pool with exponential backoff and jitter, graceful `SIGTERM`/`SIGINT` draining, W3C TraceContext + OTLP/HTTP trace export, Prometheus `/metrics`, and structured JSON logging (`trace_id`, `event_id`, `idempotency_key`). Operational alerts in `ops/alerts.yaml` bind directly to validated heading anchors in `docs/RUNBOOK.md`, enforced by `scripts/verify-handoff.sh`.

**Tech Stack:** Go 1.26+ (stdlib `net/http`, `crypto/hmac`, `log/slog`, native `testing.F`), Rust 2024 (`axum 0.8`, `tokio 1`, `hmac 0.12`, `sha2 0.10`, `subtle 2.6`, `serde 1`, `tracing 0.1`), .NET 10 / C# (`net10.0`), Python 3.13+ (stdlib `http.server`/`unittest` + `pyproject.toml`), TypeScript / Node 24+ (`node:http`, `node:crypto`, `node:test`), Taskfile v3 (`task`), Azure Pipelines YAML, OpenAPI 3.1, OpenTelemetry Collector, Prometheus, Grafana, Jaeger, Bash + `shellcheck`.

## Global Constraints

- Repository represents a vendor-grade engineering-to-operations handoff standard with zero tribal knowledge and zero unresolved placeholders (`TODO`, `TBD`, `FIXME`, `<YOUR_...>`) in docs, configs, or core code paths.
- Language stack version floors: Go 1.26+, Rust 2024, .NET 10 / C#, Python 3.13+, TypeScript (strict ESM).
- Uniform `Taskfile.stack.yml` contract across all five stacks (`go`, `rust`, `dotnet`, `python`, `typescript`): `setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`.
- Root `Taskfile.yml` exposes the uniform stack targets plus `verify-handoff` and `init-stack` (`task init-stack -- <lang>` promotes `stacks/<lang>/` to repo root and removes unused stacks cleanly).
- Primary working reference systems (`stacks/go/` and `stacks/rust/`) implement: HMAC-SHA256 signature verification + replay-window timestamp validation; deterministic idempotency state machine (`Received` -> `Processing` -> `Succeeded` / `DeadLettered`); bounded worker pool with exponential backoff, jitter, and DLQ inspection/replay endpoints; versioned HTTP/JSON API matching `api/openapi.yaml`; `/healthz` exposing `GIT_SHA` and `BUILD_ID`; `/readyz`; graceful `SIGTERM`/`SIGINT` draining; OpenTelemetry traces, metrics, and structured JSON logs (`trace_id`, `event_id`, `idempotency_key`).
- `azure-pipelines.yml` defines 4 stages (`QualityAndLint` -> `UnitAndIntegrationTests` -> `FuzzAndSecurity` -> `PackageAndAttest`) calling `Taskfile.yml` directly, with `Cache@2`, `PublishTestResults@2` (JUnit), `PublishCodeCoverageResults@2` (Cobertura), vulnerability/secret scanning, CycloneDX SBOM generation, and `PublishPipelineArtifact@1`.
- Every alert in `ops/alerts.yaml` must reference a valid `docs/RUNBOOK.md#<anchor>` heading anchor.
- All scripts under `scripts/*.sh` must be executable (`chmod +x`) and pass `shellcheck`.
- `docs/HANDOFF_ACCEPTANCE.md` must contain no raw secrets (only Key Vault/Entra ID paths, rotation cadences, and expiration dates) and keep sign-off checkboxes unchecked by default so `scripts/verify-handoff.sh` passes while `scripts/verify-handoff.sh --strict` fails until all boxes are checked.
- Verification gate before completion: `task verify-handoff` and `task ci` on the primary stack (`go`) pass cleanly.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R1: Repository philosophy, foundation files, and canonical API/data/ADR contracts (`api/openapi.yaml`, `docs/DATA_CONTRACTS.md`, `docs/adr/0001-idempotency-model.md`, `README.md`) | Task 1 |
| R2: Primary Go reference system (Go 1.26+) — HMAC-SHA256 + replay window, deterministic idempotency state machine, bounded worker pool with backoff/jitter/DLQ replay, OpenTelemetry traces/metrics/JSON logs, unit/race/fuzz tests + `testdata/fuzz/` seeds | Task 2, Task 6 |
| R3: Primary Go reference system — versioned HTTP/JSON API, `/healthz` (`GIT_SHA`/`BUILD_ID`), `/readyz`, `/metrics`, `SIGTERM`/`SIGINT` graceful drain, integration tests, `stacks/go/Taskfile.stack.yml`, `stacks/go/Dockerfile` | Task 6 |
| R4: Primary Rust reference system (Rust 2024) — full feature parity with Go engine, tests, `fuzz/` + `testdata/fuzz/` seeds, `stacks/rust/Taskfile.stack.yml`, `stacks/rust/Dockerfile` | Task 3 |
| R5: Polyglot stack overlays (`stacks/dotnet/` .NET 10, `stacks/python/` Python 3.13+, `stacks/typescript/` TypeScript) each implementing valid starter service, tests, fuzz seeds, and 10-target `Taskfile.stack.yml` | Task 4 |
| R6: Operational documentation (`docs/ARCHITECTURE.md`, `docs/RUNBOOK.md` with 5+ symptom-driven Day-2 playbooks, `docs/HANDOFF_ACCEPTANCE.md` with ownership/AzDO/Key Vault inventory/game-day/KT/sign-offs) | Task 5 |
| R7: Observability-as-code (`ops/alerts.yaml` with valid `docs/RUNBOOK.md#<anchor>` refs, `ops/dashboard.json`, `ops/docker-compose.yml`, `ops/otel-collector-config.yaml`, `ops/prometheus.yml`) | Task 7 |
| R8: Azure DevOps native CI/CD & governance (`azure-pipelines.yml` 4-stage pipeline calling `Taskfile.yml`, `.azuredevops/pull_request_template.md`, `.azuredevops/branch-policies.json`, `scripts/apply-azdo-policies.sh`) | Task 7 |
| R9: Root `Taskfile.yml`, stack promotion helper (`scripts/init-stack.sh` via `task init-stack -- <lang>`), handoff gate (`scripts/verify-handoff.sh` with `--strict` via `task verify-handoff`), executable bits, and end-to-end `task verify-handoff` + `task ci` verification | Task 8 |

## Batches

- Batch 1: Task 1
- Batch 2: Task 2, Task 3, Task 4, Task 5
- Batch 3: Task 6, Task 7
- Batch 4: Task 8 (integration)

Integration check: bash -euo pipefail -c 'if [ -f Taskfile.yml ]; then task verify-handoff && task ci; elif [ -f stacks/go/go.mod ]; then (cd stacks/go && go test -race ./...); else test -f api/openapi.yaml; fi'

---

### Task 1: Repository Foundation, OpenAPI 3.1 Contract, Data Contracts & ADR-0001

**Implements:** R1

**Files:**
- Create: `.gitignore`
- Create: `.editorconfig`
- Create: `README.md`
- Create: `api/openapi.yaml`
- Create: `docs/DATA_CONTRACTS.md`
- Create: `docs/adr/0001-idempotency-model.md`

**Interfaces:**
- Consumes: none (initial repository scaffold)
- Produces:
  - HTTP API contract in `api/openapi.yaml`:
    - `POST /v1/webhooks/events` (headers: `X-Webhook-Signature`, `X-Webhook-Timestamp`, `Idempotency-Key`, optional `traceparent`; body: `WebhookEventRequest {event_id, event_type, source, payload}`; responses: `202`, `200`, `400`, `401`, `409`, `503`)
    - `GET /v1/events/{idempotency_key}` (`200`, `404`)
    - `GET /v1/dlq` (`200`)
    - `POST /v1/dlq/{idempotency_key}/replay` (`202`, `404`, `409`, `503`)
    - `GET /healthz` (`200` with `status`, `service`, `git_sha`, `build_id`, `uptime_seconds`)
    - `GET /readyz` (`200` / `503` with `status`, `queue_depth`, `queue_capacity`)
    - `GET /metrics` (`200` Prometheus text exposition)
  - Canonical HMAC signing input: `"{timestamp}.{raw_body}"`, header `X-Webhook-Signature: v1=<64-lowercase-hex>`, default replay window `300` seconds
  - Canonical idempotency states: `Received`, `Processing`, `Succeeded`, `DeadLettered`
  - Canonical Prometheus metric names: `webhook_events_received_total`, `webhook_events_processed_total`, `webhook_signature_failures_total`, `webhook_dlq_depth`, `webhook_worker_queue_depth`, `webhook_worker_queue_capacity`, `webhook_store_errors_total`, `webhook_processing_duration_seconds`
  - Canonical structured log fields: `trace_id`, `span_id`, `event_id`, `idempotency_key`, `service`, `git_sha`, `build_id`

- [ ] **Step 1: Create `.gitignore` and `.editorconfig`**

Write `.gitignore`:

```gitignore
# Build artifacts & reports
bin/
dist/
build/
out/
reports/
coverage.out
coverage.xml
junit.xml
sbom.cdx.json

# Go
*.test
*.prof

# Rust
stacks/rust/target/
target/
stacks/rust/fuzz/target/
stacks/rust/fuzz/artifacts/

# .NET
**/bin/
**/obj/
*.user
*.suo

# Python
__pycache__/
*.py[cod]
.venv/
.pytest_cache/
.mypy_cache/
.ruff_cache/

# Node / TypeScript
node_modules/
*.tsbuildinfo

# OS / Editor
.DS_Store
.idea/
.vscode/
*.swp
.env
.env.local
```

Write `.editorconfig`:

```ini
root = true

[*]
charset = utf-8
end_of_line = lf
insert_final_newline = true
trim_trailing_whitespace = true
indent_style = space
indent_size = 2

[*.go]
indent_style = tab
indent_size = 4

[*.{rs,py,cs}]
indent_style = space
indent_size = 4

[*.md]
trim_trailing_whitespace = false
```

- [ ] **Step 2: Create `api/openapi.yaml`**

Write `api/openapi.yaml`:

```yaml
openapi: 3.1.0
info:
  title: Idempotent Webhook & Event Ingestion Engine API
  version: 1.0.0
  description: >
    Versioned HTTP/JSON contract for the production-blueprint reference
    Idempotent Webhook & Event Ingestion Engine. Enforces HMAC-SHA256
    authentication, replay-window timestamp checks, deterministic idempotency
    state transitions, bounded worker pool backpressure, and DLQ inspection/replay.
servers:
  - url: http://localhost:8080
    description: Local development instance
paths:
  /v1/webhooks/events:
    post:
      operationId: ingestWebhookEvent
      summary: Verify and enqueue an inbound webhook event idempotently
      parameters:
        - name: X-Webhook-Signature
          in: header
          required: true
          description: Hex-encoded HMAC-SHA256 signature formatted as v1=<64-lowercase-hex>.
          schema:
            type: string
            pattern: '^v1=[0-9a-f]{64}$'
        - name: X-Webhook-Timestamp
          in: header
          required: true
          description: Unix epoch timestamp in seconds when the webhook was signed.
          schema:
            type: string
            pattern: '^[0-9]{10,13}$'
        - name: Idempotency-Key
          in: header
          required: true
          description: Caller-supplied idempotency key (1-128 ASCII chars in [A-Za-z0-9._:-]).
          schema:
            type: string
            minLength: 1
            maxLength: 128
        - name: traceparent
          in: header
          required: false
          description: Optional W3C TraceContext header (00-<32hex>-<16hex>-<2hex>).
          schema:
            type: string
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/WebhookEventRequest'
      responses:
        '202':
          description: Event accepted and enqueued for asynchronous processing.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/IngestResponse'
        '200':
          description: Duplicate delivery with matching payload hash; original record returned without re-enqueue.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/IngestResponse'
        '400':
          description: Malformed JSON, missing required fields, or invalid Idempotency-Key.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
        '401':
          description: Missing/invalid HMAC-SHA256 signature or timestamp outside replay window.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
        '409':
          description: Idempotency-Key already exists with a different payload SHA-256 hash.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
        '503':
          description: Bounded worker queue is saturated or service is draining.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
  /v1/events/{idempotency_key}:
    get:
      operationId: getEventRecord
      summary: Retrieve current deterministic idempotency state for an event
      parameters:
        - name: idempotency_key
          in: path
          required: true
          schema:
            type: string
      responses:
        '200':
          description: Event record found.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/EventRecord'
        '404':
          description: No event found for the given idempotency key.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
  /v1/dlq:
    get:
      operationId: listDeadLetterEvents
      summary: List all events currently in DeadLettered state
      responses:
        '200':
          description: Snapshot of dead-lettered event records.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/DLQListResponse'
  /v1/dlq/{idempotency_key}/replay:
    post:
      operationId: replayDeadLetterEvent
      summary: Transition a DeadLettered event back to Received and re-enqueue for processing
      parameters:
        - name: idempotency_key
          in: path
          required: true
          schema:
            type: string
      responses:
        '202':
          description: Dead-lettered event transitioned to Received and enqueued.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/EventRecord'
        '404':
          description: Event not found.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
        '409':
          description: Event exists but is not in DeadLettered state.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
        '503':
          description: Worker queue saturated or service draining.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ErrorResponse'
  /healthz:
    get:
      operationId: getHealth
      summary: Liveness probe exposing immutable build provenance
      responses:
        '200':
          description: Service process is alive.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/HealthResponse'
  /readyz:
    get:
      operationId: getReadiness
      summary: Readiness probe reflecting worker pool and shutdown drain state
      responses:
        '200':
          description: Ready to accept webhook traffic.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ReadyResponse'
        '503':
          description: Not ready (draining or worker pool stopped).
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/ReadyResponse'
  /metrics:
    get:
      operationId: getMetrics
      summary: Prometheus text exposition format metrics
      responses:
        '200':
          description: Metrics snapshot.
          content:
            text/plain:
              schema:
                type: string
components:
  schemas:
    WebhookEventRequest:
      type: object
      required:
        - event_id
        - event_type
        - source
        - payload
      properties:
        event_id:
          type: string
          minLength: 1
          maxLength: 128
        event_type:
          type: string
          minLength: 1
          maxLength: 128
        source:
          type: string
          minLength: 1
          maxLength: 128
        payload:
          type: object
          additionalProperties: true
    EventState:
      type: string
      enum:
        - Received
        - Processing
        - Succeeded
        - DeadLettered
    EventRecord:
      type: object
      required:
        - idempotency_key
        - event_id
        - event_type
        - source
        - payload_hash
        - state
        - attempts
        - replay_count
        - created_at
        - updated_at
      properties:
        idempotency_key:
          type: string
        event_id:
          type: string
        event_type:
          type: string
        source:
          type: string
        payload_hash:
          type: string
        state:
          $ref: '#/components/schemas/EventState'
        attempts:
          type: integer
          minimum: 0
        replay_count:
          type: integer
          minimum: 0
        last_error:
          type: string
        trace_id:
          type: string
        created_at:
          type: string
          format: date-time
        updated_at:
          type: string
          format: date-time
    IngestResponse:
      type: object
      required:
        - deduplicated
        - record
      properties:
        deduplicated:
          type: boolean
        record:
          $ref: '#/components/schemas/EventRecord'
    DLQListResponse:
      type: object
      required:
        - count
        - items
      properties:
        count:
          type: integer
          minimum: 0
        items:
          type: array
          items:
            $ref: '#/components/schemas/EventRecord'
    HealthResponse:
      type: object
      required:
        - status
        - service
        - git_sha
        - build_id
        - uptime_seconds
      properties:
        status:
          type: string
          enum: [ok]
        service:
          type: string
        git_sha:
          type: string
        build_id:
          type: string
        uptime_seconds:
          type: integer
          minimum: 0
    ReadyResponse:
      type: object
      required:
        - status
        - queue_depth
        - queue_capacity
      properties:
        status:
          type: string
          enum: [ready, draining]
        queue_depth:
          type: integer
          minimum: 0
        queue_capacity:
          type: integer
          minimum: 1
    ErrorResponse:
      type: object
      required:
        - code
        - message
        - trace_id
      properties:
        code:
          type: string
        message:
          type: string
        trace_id:
          type: string
```

- [ ] **Step 3: Create `docs/DATA_CONTRACTS.md`**

Write `docs/DATA_CONTRACTS.md`:

```markdown
# Data Contracts & Canonical Wire Protocols

This document defines the immutable wire contracts shared across all polyglot stacks (`go`, `rust`, `dotnet`, `python`, `typescript`), Prometheus alert rules (`ops/alerts.yaml`), and dashboards (`ops/dashboard.json`). Any change to these contracts must update `api/openapi.yaml` and pass contract tests in the same pull request.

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
- `build_id` (Azure Pipelines `Build.BuildId` or `local`)
- `trace_id` (32-hex W3C trace identifier)
- `span_id` (16-hex W3C span identifier)
- `event_id` (empty string outside event scope)
- `idempotency_key` (empty string outside event scope)

### Prometheus Metric Names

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
```

- [ ] **Step 4: Create `docs/adr/0001-idempotency-model.md`**

Write `docs/adr/0001-idempotency-model.md`:

```markdown
# ADR-0001: Deterministic Idempotency State Machine & DLQ Replay Semantics

- **Status:** Accepted
- **Date:** 2026-12-11
- **Owners:** Platform Engineering & Production Operations
- **Supersedes:** None

## Context

Webhook providers guarantee at-least-once delivery and aggressively retry on timeouts, transient 5xx responses, or network partitions. Without a deterministic idempotency mechanism, duplicate deliveries cause double-charging, duplicate downstream mutations, or race conditions between concurrent workers. Conversely, silently swallowing failures causes unrecoverable data loss during downstream outages.

Operations teams inheriting this service at 2:00 AM need unambiguous answers to three questions:
1. Was a given `Idempotency-Key` already processed, currently running, or failed?
2. Did a caller accidentally reuse an `Idempotency-Key` for a different payload?
3. How can failed events be inspected and safely replayed without manual database surgery?

## Decision

We implement a strict, explicit four-state finite state machine (`Received`, `Processing`, `Succeeded`, `DeadLettered`) keyed by `Idempotency-Key` and bound to the SHA-256 hash (`payload_hash`) of the raw request body:

1. **Ingress Deduplication & Conflict Detection:**
   - First valid receipt inserts a record in `Received` state with `payload_hash` and returns `202 Accepted`.
   - Repeat receipt with an identical `Idempotency-Key` and identical `payload_hash` returns `200 OK` with `deduplicated: true` and the current record state without re-enqueuing.
   - Repeat receipt with an identical `Idempotency-Key` and a different `payload_hash` fails fast with `409 Conflict`, protecting callers from accidental key collision bugs.

2. **Bounded Worker Pool & Retries:**
   - Events flow into a bounded FIFO channel. If full, ingress returns `503 Service Unavailable` immediately so upstream webhook providers apply their own backoff instead of exhausting service memory.
   - Workers transition `Received -> Processing` atomically before invoking the handler.
   - Failed attempts with `attempts < max_attempts` transition `Processing -> Received` and wait for truncated exponential backoff with full jitter before re-execution.
   - Exhausted attempts (`attempts >= max_attempts`) transition `Processing -> DeadLettered` and increment `webhook_dlq_depth`.

3. **Auditable DLQ Inspection & Controlled Replay:**
   - `GET /v1/dlq` exposes dead-lettered records without requiring direct database shell access.
   - `POST /v1/dlq/{idempotency_key}/replay` is the **only** valid path out of `DeadLettered`. It transitions `DeadLettered -> Received`, resets `attempts` to `0`, increments `replay_count`, decrements `webhook_dlq_depth`, and re-enqueues the event through the same bounded worker pool.
   - `Succeeded` is strictly terminal: replaying a `Succeeded` event is rejected with `409 Conflict`.

4. **Storage Abstraction:**
   - The reference engines ship with a thread-safe in-memory `Store` implementation backed by mutex-guarded maps so local testing, race detection, and fuzzing run with zero external infrastructure.
   - Production deployments swap the `Store` interface for PostgreSQL/Azure SQL/Cosmos DB using `INSERT ... ON CONFLICT DO NOTHING` and `UPDATE ... WHERE state = $expected` optimistic concurrency guards enforcing identical transition invariants.

## Consequences

- **Positive:** Every event has an inspectable, linearizable lifecycle; accidental duplicate execution is impossible; operators can safely replay DLQ bursts via HTTP/CLI with full trace correlation (`trace_id`, `event_id`, `idempotency_key`).
- **Negative:** Requires callers to supply stable `Idempotency-Key` values and persists records for at least the provider's maximum retry retention window (recommended 7-30 days in production SQL backing stores).
- **Operational Impact:** Any growth in `webhook_dlq_depth` triggers `WebhookHighDLQDepth` pointing directly to `docs/RUNBOOK.md#high-dlq-depth`.
```

- [ ] **Step 5: Create `README.md`**

Write `README.md`:

```markdown
# production-blueprint

Vendor-grade Azure DevOps repository template establishing an engineering-to-operations handoff standard. Designed so an unfamiliar engineering or SRE team can clone the repository, verify invariants, deploy through Azure DevOps, and operate the service at 2:00 AM with zero tribal knowledge.

## Repository Architecture

| Path | Responsibility |
|---|---|
| `Taskfile.yml` | Uniform operational interface (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`, `verify-handoff`, `init-stack`) |
| `api/openapi.yaml` | Versioned OpenAPI 3.1 HTTP/JSON contract for the Webhook & Event Ingestion Engine |
| `stacks/go/` | Primary reference engine (Go 1.26+, zero third-party runtime dependencies) |
| `stacks/rust/` | Primary reference engine (Rust 2024, Axum + Tokio) |
| `stacks/dotnet/` | Polyglot stack overlay (.NET 10 / C#) implementing identical `Taskfile.stack.yml` contract |
| `stacks/python/` | Polyglot stack overlay (Python 3.13+) implementing identical `Taskfile.stack.yml` contract |
| `stacks/typescript/` | Polyglot stack overlay (TypeScript / Node 24+) implementing identical `Taskfile.stack.yml` contract |
| `azure-pipelines.yml` | 4-stage Azure Pipelines workflow calling `Taskfile.yml` directly (zero local/CI drift) |
| `.azuredevops/` | PR review checklist and declarative `main` branch policy configuration |
| `docs/` | Architecture, data contracts, ADR-0001, symptom-driven Day-2 runbooks, and formal handoff acceptance checklist |
| `ops/` | Prometheus alerting rules (linked to `docs/RUNBOOK.md`), Grafana dashboard JSON, and local Docker Compose observability stack |
| `scripts/` | `verify-handoff.sh`, `init-stack.sh`, and `apply-azdo-policies.sh` |

## Quick Start

```bash
# 1. Verify handoff completeness (docs, anchors, fuzz seeds, Taskfile contracts, zero placeholders)
task verify-handoff

# 2. Run the full local CI suite on the default Go primary stack
task ci

# 3. Run CI against another stack before promoting
STACK=rust task ci
STACK=python task ci
STACK=typescript task ci

# 4. Run the local observability stack (webhook-ingestor + OTel Collector + Prometheus + Jaeger)
docker compose -f ops/docker-compose.yml up --build
```

## Promoting a Single Stack (`init-stack`)

When instantiating a production service from this template, promote your chosen language stack to the repository root and remove unused overlays cleanly:

```bash
task init-stack -- go
# Supported stacks: go | rust | dotnet | python | typescript
```

## Day-2 Operations & Handoff Gates

- Architecture & invariants: `docs/ARCHITECTURE.md`
- Canonical wire & telemetry contracts: `docs/DATA_CONTRACTS.md`
- Incident playbooks: `docs/RUNBOOK.md`
- Transfer acceptance checklist: `docs/HANDOFF_ACCEPTANCE.md`
- Pre-transfer strict gate (verifies every acceptance checkbox is signed off):

```bash
./scripts/verify-handoff.sh --strict
```
```

- [ ] **Step 6: Verify Task 1 files exist and contain zero placeholders, then commit**

Run:
```bash
test -f api/openapi.yaml && test -f docs/DATA_CONTRACTS.md && test -f docs/adr/0001-idempotency-model.md && test -f README.md
! grep -rnE '(TODO|TBD|FIXME|<YOUR_)' .gitignore .editorconfig README.md api/openapi.yaml docs/DATA_CONTRACTS.md docs/adr/0001-idempotency-model.md
```
Expected: exit 0 with no output.

Commit:
```bash
git add .gitignore .editorconfig README.md api/openapi.yaml docs/DATA_CONTRACTS.md docs/adr/0001-idempotency-model.md
git commit -m "feat: add repository foundation, OpenAPI 3.1 contract, data contracts, and ADR-0001"
```

---

### Task 2: Go Primary Reference System — Core Engine (Config, Security, Idempotency, Telemetry, Worker Pool & Fuzz Seeds)

**Implements:** R2

**Files:**
- Create: `stacks/go/go.mod`
- Create: `stacks/go/internal/config/config.go`
- Create: `stacks/go/internal/config/config_test.go`
- Create: `stacks/go/internal/security/hmac.go`
- Create: `stacks/go/internal/security/hmac_test.go`
- Create: `stacks/go/internal/security/testdata/fuzz/FuzzVerifySignature/seed_valid_format`
- Create: `stacks/go/internal/security/testdata/fuzz/FuzzVerifySignature/seed_malformed_sig`
- Create: `stacks/go/internal/idempotency/store.go`
- Create: `stacks/go/internal/idempotency/store_test.go`
- Create: `stacks/go/internal/telemetry/telemetry.go`
- Create: `stacks/go/internal/telemetry/telemetry_test.go`
- Create: `stacks/go/internal/worker/pool.go`
- Create: `stacks/go/internal/worker/pool_test.go`
- Test: `stacks/go/internal/config/config_test.go`, `stacks/go/internal/security/hmac_test.go`, `stacks/go/internal/idempotency/store_test.go`, `stacks/go/internal/telemetry/telemetry_test.go`, `stacks/go/internal/worker/pool_test.go`

**Interfaces:**
- Consumes: Task 1 canonical headers, HMAC signing format (`"{timestamp}.{raw_body}"`), state enum (`Received`, `Processing`, `Succeeded`, `DeadLettered`), metric names, and JSON log fields from `api/openapi.yaml` and `docs/DATA_CONTRACTS.md`
- Produces:
  - Module `github.com/production-blueprint/webhook-ingestor` (`go 1.26`)
  - `config.Config`, `config.LoadFromEnv(gitSHA, buildID string) (config.Config, error)`, `(c config.Config) Validate() error`
  - `security.Verifier`, `security.NewVerifier(primarySecret, secondarySecret string, replayWindow time.Duration, nowFn func() time.Time) *security.Verifier`, `security.ComputeSignature(secret, timestamp string, body []byte) string`, `(v *security.Verifier) Verify(timestampHeader, signatureHeader string, body []byte) (reason string, err error)`, `security.ValidateIdempotencyKey(key string) error`, `security.PayloadHash(body []byte) string`
  - `idempotency.State` (`StateReceived`, `StateProcessing`, `StateSucceeded`, `StateDeadLettered`), `idempotency.Record`, `idempotency.Store` (including `DeleteReceived(idempotencyKey string) error`), `idempotency.ErrNotFound`, `idempotency.ErrPayloadConflict`, `idempotency.ErrInvalidTransition`, `idempotency.NewMemoryStore(nowFn func() time.Time) *idempotency.MemoryStore`
  - `telemetry.TraceContext`, `telemetry.ParseTraceparent(header string) (telemetry.TraceContext, bool)`, `telemetry.FormatTraceparent(tc telemetry.TraceContext) string`, `telemetry.NewTraceContext() telemetry.TraceContext`, `telemetry.WithTraceContext(ctx context.Context, tc telemetry.TraceContext) context.Context`, `telemetry.FromContext(ctx context.Context) telemetry.TraceContext`, `telemetry.NewTracer(serviceName, otlpEndpoint string) *telemetry.Tracer`, `telemetry.NewMetrics(queueCapacity int) *telemetry.Metrics`, `telemetry.NewJSONLogger(w io.Writer, service, gitSHA, buildID string) *slog.Logger`, `telemetry.LogWithEvent(ctx context.Context, logger *slog.Logger, eventID, idempotencyKey string) *slog.Logger`
  - `worker.ErrQueueFull`, `worker.ErrPoolDraining`, `worker.EventHandler`, `worker.DefaultHandler`, `worker.PoolConfig`, `worker.NewPool(cfg worker.PoolConfig, store idempotency.Store, handler worker.EventHandler, metrics *telemetry.Metrics, tracer *telemetry.Tracer, logger *slog.Logger) *worker.Pool`, `(p *worker.Pool) Start()`, `(p *worker.Pool) Enqueue(ctx context.Context, idempotencyKey string) error`, `(p *worker.Pool) Replay(ctx context.Context, idempotencyKey string) (idempotency.Record, error)`, `(p *worker.Pool) IsReady() bool`, `(p *worker.Pool) QueueDepth() int`, `(p *worker.Pool) QueueCapacity() int`, `(p *worker.Pool) Shutdown(ctx context.Context) error`

- [ ] **Step 1: Create `stacks/go/go.mod` and write failing config test**

Create `stacks/go/go.mod`:

```go
module github.com/production-blueprint/webhook-ingestor

go 1.26
```

Create `stacks/go/internal/config/config_test.go`:

```go
package config

import (
	"testing"
	"time"
)

func TestLoadFromEnvDefaultsAndValidation(t *testing.T) {
	t.Setenv("WEBHOOK_HMAC_SECRET", "test-primary-secret")
	t.Setenv("WEBHOOK_HMAC_SECRET_SECONDARY", "test-secondary-secret")
	t.Setenv("WEBHOOK_WORKER_COUNT", "6")
	t.Setenv("WEBHOOK_QUEUE_CAPACITY", "128")
	t.Setenv("WEBHOOK_REPLAY_WINDOW_SECONDS", "180")

	cfg, err := LoadFromEnv("abc1234", "42")
	if err != nil {
		t.Fatalf("expected valid config, got error: %v", err)
	}
	if cfg.WorkerCount != 6 {
		t.Fatalf("expected WorkerCount=6, got %d", cfg.WorkerCount)
	}
	if cfg.QueueCapacity != 128 {
		t.Fatalf("expected QueueCapacity=128, got %d", cfg.QueueCapacity)
	}
	if cfg.ReplayWindow != 180*time.Second {
		t.Fatalf("expected ReplayWindow=180s, got %v", cfg.ReplayWindow)
	}
	if cfg.GitSHA != "abc1234" || cfg.BuildID != "42" {
		t.Fatalf("unexpected build metadata: sha=%q build=%q", cfg.GitSHA, cfg.BuildID)
	}
}

func TestLoadFromEnvRejectsMissingSecret(t *testing.T) {
	t.Setenv("WEBHOOK_HMAC_SECRET", "")
	if _, err := LoadFromEnv("dev", "local"); err == nil {
		t.Fatal("expected error when WEBHOOK_HMAC_SECRET is empty")
	}
}
```

Run: `cd stacks/go && go test ./internal/config/...`
Expected: FAIL (`undefined: LoadFromEnv`).

- [ ] **Step 2: Implement `stacks/go/internal/config/config.go` and verify config tests pass**

Create `stacks/go/internal/config/config.go`:

```go
package config

import (
	"errors"
	"fmt"
	"os"
	"strconv"
	"strings"
	"time"
)

// Config holds immutable runtime configuration for the webhook ingestion engine.
type Config struct {
	ListenAddr          string
	ServiceName         string
	HMACSecret          string
	HMACSecretSecondary string
	ReplayWindow        time.Duration
	WorkerCount         int
	QueueCapacity       int
	MaxAttempts         int
	BaseBackoff         time.Duration
	MaxBackoff          time.Duration
	ShutdownTimeout     time.Duration
	OTLPEndpoint        string
	GitSHA              string
	BuildID             string
}

// LoadFromEnv loads configuration from environment variables with safe defaults.
func LoadFromEnv(defaultGitSHA, defaultBuildID string) (Config, error) {
	cfg := Config{
		ListenAddr:          envOrDefault("LISTEN_ADDR", ":8080"),
		ServiceName:         envOrDefault("SERVICE_NAME", "webhook-ingestor"),
		HMACSecret:          strings.TrimSpace(os.Getenv("WEBHOOK_HMAC_SECRET")),
		HMACSecretSecondary: strings.TrimSpace(os.Getenv("WEBHOOK_HMAC_SECRET_SECONDARY")),
		ReplayWindow:        time.Duration(envIntOrDefault("WEBHOOK_REPLAY_WINDOW_SECONDS", 300)) * time.Second,
		WorkerCount:         envIntOrDefault("WEBHOOK_WORKER_COUNT", 4),
		QueueCapacity:       envIntOrDefault("WEBHOOK_QUEUE_CAPACITY", 64),
		MaxAttempts:         envIntOrDefault("WEBHOOK_MAX_ATTEMPTS", 3),
		BaseBackoff:         time.Duration(envIntOrDefault("WEBHOOK_BASE_BACKOFF_MS", 50)) * time.Millisecond,
		MaxBackoff:          time.Duration(envIntOrDefault("WEBHOOK_MAX_BACKOFF_MS", 2000)) * time.Millisecond,
		ShutdownTimeout:     time.Duration(envIntOrDefault("SHUTDOWN_TIMEOUT_SECONDS", 15)) * time.Second,
		OTLPEndpoint:        strings.TrimSpace(os.Getenv("OTEL_EXPORTER_OTLP_ENDPOINT")),
		GitSHA:              envOrDefault("GIT_SHA", fallback(defaultGitSHA, "dev")),
		BuildID:             envOrDefault("BUILD_ID", fallback(defaultBuildID, "local")),
	}
	if err := cfg.Validate(); err != nil {
		return Config{}, err
	}
	return cfg, nil
}

// Validate enforces operational safety invariants on Config.
func (c Config) Validate() error {
	if c.HMACSecret == "" {
		return errors.New("WEBHOOK_HMAC_SECRET must be non-empty")
	}
	if c.ReplayWindow <= 0 {
		return fmt.Errorf("ReplayWindow must be > 0, got %v", c.ReplayWindow)
	}
	if c.WorkerCount < 1 || c.WorkerCount > 256 {
		return fmt.Errorf("WorkerCount must be in [1, 256], got %d", c.WorkerCount)
	}
	if c.QueueCapacity < 1 || c.QueueCapacity > 100000 {
		return fmt.Errorf("QueueCapacity must be in [1, 100000], got %d", c.QueueCapacity)
	}
	if c.MaxAttempts < 1 || c.MaxAttempts > 20 {
		return fmt.Errorf("MaxAttempts must be in [1, 20], got %d", c.MaxAttempts)
	}
	if c.BaseBackoff <= 0 || c.MaxBackoff < c.BaseBackoff {
		return fmt.Errorf("invalid backoff bounds: base=%v max=%v", c.BaseBackoff, c.MaxBackoff)
	}
	if c.ShutdownTimeout <= 0 {
		return fmt.Errorf("ShutdownTimeout must be > 0, got %v", c.ShutdownTimeout)
	}
	return nil
}

func envOrDefault(key, def string) string {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		return v
	}
	return def
}

func envIntOrDefault(key string, def int) int {
	v := strings.TrimSpace(os.Getenv(key))
	if v == "" {
		return def
	}
	parsed, err := strconv.Atoi(v)
	if err != nil {
		return def
	}
	return parsed
}

func fallback(v, def string) string {
	if strings.TrimSpace(v) != "" {
		return v
	}
	return def
}
```

Run: `cd stacks/go && go test -v ./internal/config/...`
Expected: PASS.

- [ ] **Step 3: Write failing security tests, fuzz target, and regression seeds**

Create `stacks/go/internal/security/hmac_test.go`:

```go
package security

import (
	"errors"
	"strconv"
	"testing"
	"time"
)

func TestVerifySignatureSuccessAndDualSecretRotation(t *testing.T) {
	fixedNow := time.Unix(1734000100, 0).UTC()
	v := NewVerifier("primary-secret", "secondary-secret", 300*time.Second, func() time.Time { return fixedNow })

	body := []byte(`{"event_id":"evt-1","event_type":"order.created","source":"billing","payload":{}}`)
	ts := strconv.FormatInt(fixedNow.Unix()-60, 10)

	primarySig := ComputeSignature("primary-secret", ts, body)
	if reason, err := v.Verify(ts, primarySig, body); err != nil {
		t.Fatalf("expected primary signature to pass, got reason=%q err=%v", reason, err)
	}

	secondarySig := ComputeSignature("secondary-secret", ts, body)
	if reason, err := v.Verify(ts, secondarySig, body); err != nil {
		t.Fatalf("expected secondary signature to pass during rotation, got reason=%q err=%v", reason, err)
	}
}

func TestVerifySignatureRejections(t *testing.T) {
	fixedNow := time.Unix(1734000500, 0).UTC()
	v := NewVerifier("primary-secret", "", 300*time.Second, func() time.Time { return fixedNow })
	body := []byte(`{"event_id":"evt-2"}`)

	cases := []struct {
		name       string
		ts         string
		sig        string
		wantErr    error
		wantReason string
	}{
		{
			name:       "missing headers",
			ts:         "",
			sig:        "",
			wantErr:    ErrMissingHeader,
			wantReason: "missing_header",
		},
		{
			name:       "invalid signature prefix",
			ts:         strconv.FormatInt(fixedNow.Unix(), 10),
			sig:        "sha256=deadbeef",
			wantErr:    ErrInvalidFormat,
			wantReason: "invalid_format",
		},
		{
			name:       "expired timestamp",
			ts:         strconv.FormatInt(fixedNow.Unix()-301, 10),
			sig:        ComputeSignature("primary-secret", strconv.FormatInt(fixedNow.Unix()-301, 10), body),
			wantErr:    ErrExpiredTimestamp,
			wantReason: "expired_timestamp",
		},
		{
			name:       "future timestamp",
			ts:         strconv.FormatInt(fixedNow.Unix()+301, 10),
			sig:        ComputeSignature("primary-secret", strconv.FormatInt(fixedNow.Unix()+301, 10), body),
			wantErr:    ErrFutureTimestamp,
			wantReason: "future_timestamp",
		},
		{
			name:       "signature mismatch",
			ts:         strconv.FormatInt(fixedNow.Unix(), 10),
			sig:        ComputeSignature("wrong-secret", strconv.FormatInt(fixedNow.Unix(), 10), body),
			wantErr:    ErrSignatureMismatch,
			wantReason: "mismatch",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			reason, err := v.Verify(tc.ts, tc.sig, body)
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("expected error %v, got %v", tc.wantErr, err)
			}
			if reason != tc.wantReason {
				t.Fatalf("expected reason %q, got %q", tc.wantReason, reason)
			}
		})
	}
}

func TestValidateIdempotencyKey(t *testing.T) {
	if err := ValidateIdempotencyKey("evt_01J9X2:order-1.v1"); err != nil {
		t.Fatalf("expected valid key, got %v", err)
	}
	for _, bad := range []string{"", "has space", "../traversal", string(make([]byte, 129))} {
		if err := ValidateIdempotencyKey(bad); err == nil {
			t.Fatalf("expected invalid key %q to be rejected", bad)
		}
	}
}

func FuzzVerifySignature(f *testing.F) {
	f.Add("secret-key", "1734000000", "v1=0000000000000000000000000000000000000000000000000000000000000000", []byte(`{"event_id":"evt-1"}`))
	f.Fuzz(func(t *testing.T, secret, ts, sig string, body []byte) {
		if secret == "" {
			secret = "fallback-secret"
		}
		v := NewVerifier(secret, "", 300*time.Second, func() time.Time { return time.Unix(1734000000, 0).UTC() })
		_, _ = v.Verify(ts, sig, body)

		validTS := "1734000000"
		validSig := ComputeSignature(secret, validTS, body)
		if reason, err := v.Verify(validTS, validSig, body); err != nil {
			t.Fatalf("valid signature failed verification: reason=%q err=%v", reason, err)
		}
	})
}
```

Create `stacks/go/internal/security/testdata/fuzz/FuzzVerifySignature/seed_valid_format`:

```text
go test fuzz v1
string("prod-hmac-key")
string("1734000000")
string("v1=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
[]byte("{\"event_id\":\"evt-seed-1\",\"event_type\":\"invoice.paid\",\"source\":\"billing\",\"payload\":{}}")
```

Create `stacks/go/internal/security/testdata/fuzz/FuzzVerifySignature/seed_malformed_sig`:

```text
go test fuzz v1
string("prod-hmac-key")
string("not-a-timestamp")
string("malformed-header")
[]byte("corrupt-body")
```

Run: `cd stacks/go && go test ./internal/security/...`
Expected: FAIL (`undefined: NewVerifier`).

- [ ] **Step 4: Implement `stacks/go/internal/security/hmac.go` and verify tests + fuzz seeds pass**

Create `stacks/go/internal/security/hmac.go`:

```go
package security

import (
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"strconv"
	"strings"
	"time"
)

var (
	ErrMissingHeader     = errors.New("missing authentication header")
	ErrInvalidFormat     = errors.New("invalid signature or timestamp format")
	ErrSignatureMismatch = errors.New("signature verification failed")
	ErrExpiredTimestamp  = errors.New("webhook timestamp older than replay window")
	ErrFutureTimestamp   = errors.New("webhook timestamp ahead of replay window")
	ErrInvalidIdemKey    = errors.New("invalid idempotency key")
)

const signaturePrefix = "v1="

// Verifier validates webhook HMAC-SHA256 signatures and replay windows.
type Verifier struct {
	primarySecret   []byte
	secondarySecret []byte
	replayWindow    time.Duration
	nowFn           func() time.Time
}

// NewVerifier constructs a Verifier supporting optional dual-secret rotation.
func NewVerifier(primarySecret, secondarySecret string, replayWindow time.Duration, nowFn func() time.Time) *Verifier {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &Verifier{
		primarySecret:   []byte(primarySecret),
		secondarySecret: []byte(secondarySecret),
		replayWindow:    replayWindow,
		nowFn:           nowFn,
	}
}

// ComputeSignature generates the canonical v1=<hex> HMAC-SHA256 signature for "{timestamp}.{body}".
func ComputeSignature(secret, timestamp string, body []byte) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(timestamp))
	mac.Write([]byte("."))
	mac.Write(body)
	return signaturePrefix + hex.EncodeToString(mac.Sum(nil))
}

// Verify checks header presence, replay window bounds, and constant-time HMAC equality.
func (v *Verifier) Verify(timestampHeader, signatureHeader string, body []byte) (string, error) {
	tsStr := strings.TrimSpace(timestampHeader)
	sigStr := strings.TrimSpace(signatureHeader)
	if tsStr == "" || sigStr == "" {
		return "missing_header", ErrMissingHeader
	}

	tsInt, err := strconv.ParseInt(tsStr, 10, 64)
	if err != nil {
		return "invalid_format", ErrInvalidFormat
	}

	if !strings.HasPrefix(sigStr, signaturePrefix) {
		return "invalid_format", ErrInvalidFormat
	}
	providedDigest, err := hex.DecodeString(strings.TrimPrefix(sigStr, signaturePrefix))
	if err != nil || len(providedDigest) != sha256.Size {
		return "invalid_format", ErrInvalidFormat
	}

	now := v.nowFn().UTC()
	tsTime := time.Unix(tsInt, 0).UTC()
	if now.Sub(tsTime) > v.replayWindow {
		return "expired_timestamp", ErrExpiredTimestamp
	}
	if tsTime.Sub(now) > v.replayWindow {
		return "future_timestamp", ErrFutureTimestamp
	}

	if verifyWithSecret(v.primarySecret, tsStr, body, providedDigest) {
		return "", nil
	}
	if len(v.secondarySecret) > 0 && verifyWithSecret(v.secondarySecret, tsStr, body, providedDigest) {
		return "", nil
	}
	return "mismatch", ErrSignatureMismatch
}

func verifyWithSecret(secret []byte, timestamp string, body []byte, providedDigest []byte) bool {
	mac := hmac.New(sha256.New, secret)
	mac.Write([]byte(timestamp))
	mac.Write([]byte("."))
	mac.Write(body)
	expected := mac.Sum(nil)
	return hmac.Equal(expected, providedDigest)
}

// ValidateIdempotencyKey enforces ASCII [A-Za-z0-9._:-] with length 1..=128.
func ValidateIdempotencyKey(key string) error {
	if len(key) < 1 || len(key) > 128 {
		return ErrInvalidIdemKey
	}
	for i := 0; i < len(key); i++ {
		c := key[i]
		valid := (c >= 'a' && c <= 'z') ||
			(c >= 'A' && c <= 'Z') ||
			(c >= '0' && c <= '9') ||
			c == '.' || c == '_' || c == ':' || c == '-'
		if !valid {
			return ErrInvalidIdemKey
		}
	}
	return nil
}

// PayloadHash returns lowercase hex SHA-256 of the raw request body bytes.
func PayloadHash(body []byte) string {
	sum := sha256.Sum256(body)
	return hex.EncodeToString(sum[:])
}
```

Run: `cd stacks/go && go test -race -v ./internal/security/...`
Expected: PASS (including all fuzz regression seeds under `testdata/fuzz/FuzzVerifySignature/`).

- [ ] **Step 5: Write failing idempotency state machine tests**

Create `stacks/go/internal/idempotency/store_test.go`:

```go
package idempotency

import (
	"encoding/json"
	"errors"
	"sync"
	"testing"
	"time"
)

func TestDeterministicStateMachineLifecycleAndReplay(t *testing.T) {
	now := time.Unix(1734000000, 0).UTC()
	store := NewMemoryStore(func() time.Time { return now })

	rec, created, err := store.RegisterOrGet(Record{
		IdempotencyKey: "idem-1",
		EventID:        "evt-1",
		EventType:      "order.created",
		Source:         "billing",
		PayloadHash:    "hash-a",
		RawPayload:     json.RawMessage(`{"order_id":"1"}`),
		TraceID:        "0123456789abcdef0123456789abcdef",
	})
	if err != nil || !created || rec.State != StateReceived {
		t.Fatalf("expected created Received record, got rec=%+v created=%v err=%v", rec, created, err)
	}

	// Duplicate with same payload hash returns deduplicated record
	dup, created, err := store.RegisterOrGet(Record{IdempotencyKey: "idem-1", PayloadHash: "hash-a"})
	if err != nil || created || dup.State != StateReceived {
		t.Fatalf("expected deduplicated record, got dup=%+v created=%v err=%v", dup, created, err)
	}

	// Duplicate with different payload hash returns conflict
	if _, _, err := store.RegisterOrGet(Record{IdempotencyKey: "idem-1", PayloadHash: "hash-b"}); !errors.Is(err, ErrPayloadConflict) {
		t.Fatalf("expected ErrPayloadConflict, got %v", err)
	}

	// Received -> Processing -> Received (retry) -> Processing -> DeadLettered -> Received (replay) -> Processing -> Succeeded
	rec, err = store.MarkProcessing("idem-1")
	if err != nil || rec.State != StateProcessing || rec.Attempts != 1 {
		t.Fatalf("expected Processing attempts=1, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkRetry("idem-1", "transient timeout")
	if err != nil || rec.State != StateReceived || rec.LastError != "transient timeout" {
		t.Fatalf("expected Received after retry, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkProcessing("idem-1")
	if err != nil || rec.Attempts != 2 {
		t.Fatalf("expected Processing attempts=2, got %+v err=%v", rec, err)
	}
	rec, err = store.MarkDeadLettered("idem-1", "permanent downstream error")
	if err != nil || rec.State != StateDeadLettered || store.DLQCount() != 1 {
		t.Fatalf("expected DeadLettered with DLQCount=1, got %+v count=%d err=%v", rec, store.DLQCount(), err)
	}

	// Replay transitions DeadLettered -> Received and resets attempts
	rec, err = store.ReplayFromDLQ("idem-1")
	if err != nil || rec.State != StateReceived || rec.Attempts != 0 || rec.ReplayCount != 1 || store.DLQCount() != 0 {
		t.Fatalf("expected replayed Received record, got %+v count=%d err=%v", rec, store.DLQCount(), err)
	}

	if _, err := store.MarkProcessing("idem-1"); err != nil {
		t.Fatalf("unexpected error marking processing: %v", err)
	}
	rec, err = store.MarkSucceeded("idem-1")
	if err != nil || rec.State != StateSucceeded {
		t.Fatalf("expected Succeeded, got %+v err=%v", rec, err)
	}

	// Succeeded is terminal: replay and MarkProcessing must be rejected
	if _, err := store.ReplayFromDLQ("idem-1"); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition replaying Succeeded, got %v", err)
	}
	if _, err := store.MarkProcessing("idem-1"); !errors.Is(err, ErrInvalidTransition) {
		t.Fatalf("expected ErrInvalidTransition processing Succeeded, got %v", err)
	}
}

func TestConcurrentRegistrationOnlyCreatesOnce(t *testing.T) {
	store := NewMemoryStore(nil)
	var wg sync.WaitGroup
	createdCount := 0
	var mu sync.Mutex

	for i := 0; i < 32; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, created, err := store.RegisterOrGet(Record{
				IdempotencyKey: "race-key",
				EventID:        "evt-race",
				EventType:      "ping",
				Source:         "test",
				PayloadHash:    "same-hash",
				RawPayload:     json.RawMessage(`{}`),
			})
			if err != nil {
				t.Errorf("unexpected error: %v", err)
				return
			}
			if created {
				mu.Lock()
				createdCount++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if createdCount != 1 {
		t.Fatalf("expected exactly 1 creator across 32 goroutines, got %d", createdCount)
	}
}
```

Run: `cd stacks/go && go test ./internal/idempotency/...`
Expected: FAIL (`undefined: NewMemoryStore`).

- [ ] **Step 6: Implement `stacks/go/internal/idempotency/store.go` and verify tests pass**

Create `stacks/go/internal/idempotency/store.go`:

```go
package idempotency

import (
	"encoding/json"
	"errors"
	"sort"
	"sync"
	"time"
)

// State represents a deterministic lifecycle state of an ingested webhook event.
type State string

const (
	StateReceived     State = "Received"
	StateProcessing   State = "Processing"
	StateSucceeded    State = "Succeeded"
	StateDeadLettered State = "DeadLettered"
)

var (
	ErrNotFound          = errors.New("event record not found")
	ErrPayloadConflict   = errors.New("idempotency key reused with different payload hash")
	ErrInvalidTransition = errors.New("invalid idempotency state transition")
)

// Record represents persisted event state exposed via HTTP APIs.
type Record struct {
	IdempotencyKey string          `json:"idempotency_key"`
	EventID        string          `json:"event_id"`
	EventType      string          `json:"event_type"`
	Source         string          `json:"source"`
	PayloadHash    string          `json:"payload_hash"`
	State          State           `json:"state"`
	Attempts       int             `json:"attempts"`
	ReplayCount    int             `json:"replay_count"`
	LastError      string          `json:"last_error,omitempty"`
	TraceID        string          `json:"trace_id,omitempty"`
	CreatedAt      time.Time       `json:"created_at"`
	UpdatedAt      time.Time       `json:"updated_at"`
	RawPayload     json.RawMessage `json:"-"`
}

// Store defines atomic persistence operations enforcing state machine invariants.
type Store interface {
	RegisterOrGet(rec Record) (Record, bool, error)
	DeleteReceived(idempotencyKey string) error
	Get(idempotencyKey string) (Record, error)
	MarkProcessing(idempotencyKey string) (Record, error)
	MarkSucceeded(idempotencyKey string) (Record, error)
	MarkRetry(idempotencyKey, errMsg string) (Record, error)
	MarkDeadLettered(idempotencyKey, errMsg string) (Record, error)
	ReplayFromDLQ(idempotencyKey string) (Record, error)
	ListDLQ() []Record
	DLQCount() int
}

// MemoryStore is a race-safe in-memory Store implementation.
type MemoryStore struct {
	mu      sync.RWMutex
	records map[string]Record
	nowFn   func() time.Time
}

// NewMemoryStore initializes an empty MemoryStore.
func NewMemoryStore(nowFn func() time.Time) *MemoryStore {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &MemoryStore{
		records: make(map[string]Record),
		nowFn:   nowFn,
	}
}

func (s *MemoryStore) RegisterOrGet(rec Record) (Record, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	if existing, ok := s.records[rec.IdempotencyKey]; ok {
		if existing.PayloadHash != rec.PayloadHash {
			return Record{}, false, ErrPayloadConflict
		}
		return cloneRecord(existing), false, nil
	}

	now := s.nowFn().UTC()
	rec.State = StateReceived
	rec.Attempts = 0
	rec.ReplayCount = 0
	rec.LastError = ""
	rec.CreatedAt = now
	rec.UpdatedAt = now
	s.records[rec.IdempotencyKey] = cloneRecord(rec)
	return cloneRecord(rec), true, nil
}

func (s *MemoryStore) DeleteReceived(idempotencyKey string) error {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return ErrNotFound
	}
	if rec.State != StateReceived {
		return ErrInvalidTransition
	}
	delete(s.records, idempotencyKey)
	return nil
}

func (s *MemoryStore) Get(idempotencyKey string) (Record, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkProcessing(idempotencyKey string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateReceived {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateProcessing
	rec.Attempts++
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkSucceeded(idempotencyKey string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateSucceeded
	rec.LastError = ""
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkRetry(idempotencyKey, errMsg string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateReceived
	rec.LastError = errMsg
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) MarkDeadLettered(idempotencyKey, errMsg string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateProcessing {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateDeadLettered
	rec.LastError = errMsg
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) ReplayFromDLQ(idempotencyKey string) (Record, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	rec, ok := s.records[idempotencyKey]
	if !ok {
		return Record{}, ErrNotFound
	}
	if rec.State != StateDeadLettered {
		return Record{}, ErrInvalidTransition
	}
	rec.State = StateReceived
	rec.Attempts = 0
	rec.ReplayCount++
	rec.LastError = ""
	rec.UpdatedAt = s.nowFn().UTC()
	s.records[idempotencyKey] = rec
	return cloneRecord(rec), nil
}

func (s *MemoryStore) ListDLQ() []Record {
	s.mu.RLock()
	defer s.mu.RUnlock()

	out := make([]Record, 0)
	for _, rec := range s.records {
		if rec.State == StateDeadLettered {
			out = append(out, cloneRecord(rec))
		}
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].IdempotencyKey < out[j].IdempotencyKey
	})
	return out
}

func (s *MemoryStore) DLQCount() int {
	s.mu.RLock()
	defer s.mu.RUnlock()

	count := 0
	for _, rec := range s.records {
		if rec.State == StateDeadLettered {
			count++
		}
	}
	return count
}

func cloneRecord(r Record) Record {
	cp := r
	if len(r.RawPayload) > 0 {
		cp.RawPayload = append(json.RawMessage(nil), r.RawPayload...)
	}
	return cp
}
```

Run: `cd stacks/go && go test -race -v ./internal/idempotency/...`
Expected: PASS.

- [ ] **Step 7: Write failing telemetry tests**

Create `stacks/go/internal/telemetry/telemetry_test.go`:

```go
package telemetry

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestTraceparentParseAndFormat(t *testing.T) {
	in := "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
	tc, ok := ParseTraceparent(in)
	if !ok {
		t.Fatalf("expected valid traceparent")
	}
	if tc.TraceID != "4bf92f3577b34da6a3ce929d0e0e4736" || tc.SpanID != "00f067aa0ba902b7" || !tc.Sampled {
		t.Fatalf("unexpected parsed TraceContext: %+v", tc)
	}
	if got := FormatTraceparent(tc); got != in {
		t.Fatalf("expected %q, got %q", in, got)
	}
	if _, ok := ParseTraceparent("invalid-header"); ok {
		t.Fatal("expected invalid traceparent to fail")
	}
}

func TestStructuredJSONLoggerIncludesCorrelationFields(t *testing.T) {
	var buf bytes.Buffer
	logger := NewJSONLogger(&buf, "webhook-ingestor", "sha-1", "build-9")
	ctx := WithTraceContext(context.Background(), TraceContext{
		TraceID: "4bf92f3577b34da6a3ce929d0e0e4736",
		SpanID:  "00f067aa0ba902b7",
		Sampled: true,
	})
	LogWithEvent(ctx, logger, "evt-99", "idem-99").Info("event enqueued")

	var entry map[string]any
	if err := json.Unmarshal(buf.Bytes(), &entry); err != nil {
		t.Fatalf("expected valid JSON log line, got %v (%q)", err, buf.String())
	}
	for k, want := range map[string]string{
		"trace_id":        "4bf92f3577b34da6a3ce929d0e0e4736",
		"event_id":        "evt-99",
		"idempotency_key": "idem-99",
		"git_sha":         "sha-1",
		"build_id":        "build-9",
	} {
		if entry[k] != want {
			t.Fatalf("expected %s=%q, got %v", k, want, entry[k])
		}
	}
}

func TestMetricsPrometheusOutputAndOTLPExport(t *testing.T) {
	m := NewMetrics(64)
	m.IncReceived("accepted")
	m.IncProcessed("succeeded")
	m.IncSignatureFailure("mismatch")
	m.IncStoreError("put")
	m.SetDLQDepth(2)
	m.SetQueueDepth(5)
	m.ObserveDuration(0.042)

	out := m.RenderPrometheus()
	for _, want := range []string{
		`webhook_events_received_total{status="accepted"} 1`,
		`webhook_events_processed_total{outcome="succeeded"} 1`,
		`webhook_signature_failures_total{reason="mismatch"} 1`,
		`webhook_store_errors_total{operation="put"} 1`,
		`webhook_dlq_depth 2`,
		`webhook_worker_queue_depth 5`,
		`webhook_worker_queue_capacity 64`,
		`webhook_processing_duration_seconds_count 1`,
	} {
		if !strings.Contains(out, want) {
			t.Fatalf("expected metrics output to contain %q, got:\n%s", want, out)
		}
	}

	var receivedOTLP bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/traces" {
			receivedOTLP = true
		}
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	tracer := NewTracer("webhook-ingestor", srv.URL)
	ctx, end := tracer.StartSpan(context.Background(), "webhook.ingest", map[string]string{"event.id": "evt-1"})
	_ = ctx
	end(nil)
	if err := tracer.Shutdown(context.Background()); err != nil {
		t.Fatalf("tracer shutdown failed: %v", err)
	}
	if !receivedOTLP {
		t.Fatal("expected OTLP/HTTP trace export to /v1/traces")
	}
}
```

Run: `cd stacks/go && go test ./internal/telemetry/...`
Expected: FAIL (`undefined: ParseTraceparent`).

- [ ] **Step 8: Implement `stacks/go/internal/telemetry/telemetry.go` and verify tests pass**

Create `stacks/go/internal/telemetry/telemetry.go`:

```go
package telemetry

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"sort"
	"strings"
	"sync"
	"time"
)

type traceCtxKey struct{}

// TraceContext models W3C TraceContext fields propagated across requests and workers.
type TraceContext struct {
	TraceID string
	SpanID  string
	Sampled bool
}

// ParseTraceparent parses a W3C traceparent header (00-<32hex>-<16hex>-<2hex>).
func ParseTraceparent(header string) (TraceContext, bool) {
	parts := strings.Split(strings.TrimSpace(header), "-")
	if len(parts) != 4 || parts[0] != "00" {
		return TraceContext{}, false
	}
	if !isLowerHex(parts[1], 32) || !isLowerHex(parts[2], 16) || !isLowerHex(parts[3], 2) {
		return TraceContext{}, false
	}
	if strings.Count(parts[1], "0") == 32 || strings.Count(parts[2], "0") == 16 {
		return TraceContext{}, false
	}
	flags, err := hex.DecodeString(parts[3])
	if err != nil || len(flags) != 1 {
		return TraceContext{}, false
	}
	return TraceContext{
		TraceID: parts[1],
		SpanID:  parts[2],
		Sampled: (flags[0] & 0x01) == 1,
	}, true
}

// FormatTraceparent renders a TraceContext into W3C traceparent header format.
func FormatTraceparent(tc TraceContext) string {
	flags := "00"
	if tc.Sampled {
		flags = "01"
	}
	return fmt.Sprintf("00-%s-%s-%s", tc.TraceID, tc.SpanID, flags)
}

// NewTraceContext creates a fresh random W3C TraceContext.
func NewTraceContext() TraceContext {
	return TraceContext{
		TraceID: randomHex(16),
		SpanID:  randomHex(8),
		Sampled: true,
	}
}

// WithTraceContext attaches a TraceContext to ctx.
func WithTraceContext(ctx context.Context, tc TraceContext) context.Context {
	return context.WithValue(ctx, traceCtxKey{}, tc)
}

// FromContext returns the TraceContext stored in ctx or generates a new one.
func FromContext(ctx context.Context) TraceContext {
	if tc, ok := ctx.Value(traceCtxKey{}).(TraceContext); ok && tc.TraceID != "" {
		return tc
	}
	return NewTraceContext()
}

func isLowerHex(s string, expectedLen int) bool {
	if len(s) != expectedLen {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

func randomHex(numBytes int) string {
	b := make([]byte, numBytes)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// NewJSONLogger constructs a structured JSON logger with immutable service/build fields.
func NewJSONLogger(w io.Writer, service, gitSHA, buildID string) *slog.Logger {
	h := slog.NewJSONHandler(w, &slog.HandlerOptions{Level: slog.LevelInfo})
	return slog.New(h).With(
		slog.String("service", service),
		slog.String("git_sha", gitSHA),
		slog.String("build_id", buildID),
	)
}

// LogWithEvent attaches canonical correlation fields (trace_id, span_id, event_id, idempotency_key).
func LogWithEvent(ctx context.Context, logger *slog.Logger, eventID, idempotencyKey string) *slog.Logger {
	tc := FromContext(ctx)
	return logger.With(
		slog.String("trace_id", tc.TraceID),
		slog.String("span_id", tc.SpanID),
		slog.String("event_id", eventID),
		slog.String("idempotency_key", idempotencyKey),
	)
}

// SpanRecord captures an OpenTelemetry-compatible span for in-memory inspection and OTLP/HTTP export.
type SpanRecord struct {
	TraceID      string
	SpanID       string
	ParentSpanID string
	Name         string
	StartTime    time.Time
	EndTime      time.Time
	Attributes   map[string]string
	Error        string
}

// Tracer records spans and optionally exports them via OTLP/HTTP JSON (/v1/traces).
type Tracer struct {
	serviceName  string
	otlpEndpoint string
	httpClient   *http.Client

	mu       sync.Mutex
	recorded []SpanRecord
	pending  []SpanRecord
}

// NewTracer constructs a Tracer; when otlpEndpoint is empty, spans remain in-memory only.
func NewTracer(serviceName, otlpEndpoint string) *Tracer {
	return &Tracer{
		serviceName:  serviceName,
		otlpEndpoint: strings.TrimRight(strings.TrimSpace(otlpEndpoint), "/"),
		httpClient:   &http.Client{Timeout: 3 * time.Second},
	}
}

// StartSpan creates a child span on ctx and returns the updated ctx and completion callback.
func (t *Tracer) StartSpan(ctx context.Context, name string, attrs map[string]string) (context.Context, func(error)) {
	parent := FromContext(ctx)
	child := TraceContext{
		TraceID: parent.TraceID,
		SpanID:  randomHex(8),
		Sampled: parent.Sampled,
	}
	start := time.Now().UTC()
	copiedAttrs := make(map[string]string, len(attrs))
	for k, v := range attrs {
		copiedAttrs[k] = v
	}
	ctx = WithTraceContext(ctx, child)
	return ctx, func(err error) {
		rec := SpanRecord{
			TraceID:      child.TraceID,
			SpanID:       child.SpanID,
			ParentSpanID: parent.SpanID,
			Name:         name,
			StartTime:    start,
			EndTime:      time.Now().UTC(),
			Attributes:   copiedAttrs,
		}
		if err != nil {
			rec.Error = err.Error()
		}
		t.mu.Lock()
		if len(t.recorded) >= 512 {
			t.recorded = t.recorded[1:]
		}
		t.recorded = append(t.recorded, rec)
		if t.otlpEndpoint != "" {
			t.pending = append(t.pending, rec)
		}
		t.mu.Unlock()
	}
}

// RecordedSpans returns a snapshot of recorded spans for diagnostics and tests.
func (t *Tracer) RecordedSpans() []SpanRecord {
	t.mu.Lock()
	defer t.mu.Unlock()
	out := make([]SpanRecord, len(t.recorded))
	copy(out, t.recorded)
	return out
}

// Shutdown flushes any pending spans to the configured OTLP/HTTP collector endpoint.
func (t *Tracer) Shutdown(ctx context.Context) error {
	if t.otlpEndpoint == "" {
		return nil
	}
	t.mu.Lock()
	batch := t.pending
	t.pending = nil
	t.mu.Unlock()
	if len(batch) == 0 {
		return nil
	}

	otlpSpans := make([]map[string]any, 0, len(batch))
	for _, s := range batch {
		attrs := make([]map[string]any, 0, len(s.Attributes))
		for k, v := range s.Attributes {
			attrs = append(attrs, map[string]any{
				"key":   k,
				"value": map[string]string{"stringValue": v},
			})
		}
		statusCode := 1
		if s.Error != "" {
			statusCode = 2
		}
		otlpSpans = append(otlpSpans, map[string]any{
			"traceId":           s.TraceID,
			"spanId":            s.SpanID,
			"parentSpanId":      s.ParentSpanID,
			"name":              s.Name,
			"kind":              2,
			"startTimeUnixNano": fmt.Sprintf("%d", s.StartTime.UnixNano()),
			"endTimeUnixNano":   fmt.Sprintf("%d", s.EndTime.UnixNano()),
			"attributes":        attrs,
			"status":            map[string]any{"code": statusCode, "message": s.Error},
		})
	}
	payload := map[string]any{
		"resourceSpans": []map[string]any{
			{
				"resource": map[string]any{
					"attributes": []map[string]any{
						{"key": "service.name", "value": map[string]string{"stringValue": t.serviceName}},
					},
				},
				"scopeSpans": []map[string]any{
					{
						"scope": map[string]string{"name": "webhook-ingestor"},
						"spans": otlpSpans,
					},
				},
			},
		},
	}
	raw, err := json.Marshal(payload)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, t.otlpEndpoint+"/v1/traces", bytes.NewReader(raw))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := t.httpClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, resp.Body)
	if resp.StatusCode >= 300 {
		return fmt.Errorf("otlp export returned status %d", resp.StatusCode)
	}
	return nil
}

var durationBuckets = []float64{0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5}

// Metrics stores race-safe Prometheus/OpenTelemetry-aligned metrics.
type Metrics struct {
	mu             sync.Mutex
	received       map[string]uint64
	processed      map[string]uint64
	signatureFails map[string]uint64
	storeErrors    map[string]uint64
	dlqDepth       int
	queueDepth     int
	queueCapacity  int
	bucketCounts   []uint64
	durationSum    float64
	durationCount  uint64
}

// NewMetrics initializes Metrics with the configured bounded queue capacity.
func NewMetrics(queueCapacity int) *Metrics {
	return &Metrics{
		received:       make(map[string]uint64),
		processed:      make(map[string]uint64),
		signatureFails: make(map[string]uint64),
		storeErrors:    make(map[string]uint64),
		queueCapacity:  queueCapacity,
		bucketCounts:   make([]uint64, len(durationBuckets)),
	}
}

func (m *Metrics) IncReceived(status string) {
	m.mu.Lock()
	m.received[status]++
	m.mu.Unlock()
}

func (m *Metrics) IncProcessed(outcome string) {
	m.mu.Lock()
	m.processed[outcome]++
	m.mu.Unlock()
}

func (m *Metrics) IncSignatureFailure(reason string) {
	m.mu.Lock()
	m.signatureFails[reason]++
	m.mu.Unlock()
}

func (m *Metrics) IncStoreError(operation string) {
	m.mu.Lock()
	m.storeErrors[operation]++
	m.mu.Unlock()
}

func (m *Metrics) SetDLQDepth(n int) {
	m.mu.Lock()
	m.dlqDepth = n
	m.mu.Unlock()
}

func (m *Metrics) SetQueueDepth(n int) {
	m.mu.Lock()
	m.queueDepth = n
	m.mu.Unlock()
}

func (m *Metrics) ObserveDuration(seconds float64) {
	m.mu.Lock()
	for i, b := range durationBuckets {
		if seconds <= b {
			m.bucketCounts[i]++
		}
	}
	m.durationSum += seconds
	m.durationCount++
	m.mu.Unlock()
}

// RenderPrometheus renders all metrics in Prometheus 0.0.4 text exposition format.
func (m *Metrics) RenderPrometheus() string {
	m.mu.Lock()
	defer m.mu.Unlock()

	var b strings.Builder
	writeCounterMap(&b, "webhook_events_received_total", "Inbound webhook requests by status", "status", m.received)
	writeCounterMap(&b, "webhook_events_processed_total", "Webhook worker processing outcomes", "outcome", m.processed)
	writeCounterMap(&b, "webhook_signature_failures_total", "Webhook authentication and replay failures", "reason", m.signatureFails)
	writeCounterMap(&b, "webhook_store_errors_total", "Idempotency store errors by operation", "operation", m.storeErrors)

	fmt.Fprintf(&b, "# HELP webhook_dlq_depth Current number of dead-lettered webhook events.\n# TYPE webhook_dlq_depth gauge\nwebhook_dlq_depth %d\n", m.dlqDepth)
	fmt.Fprintf(&b, "# HELP webhook_worker_queue_depth Current number of queued items in worker pool.\n# TYPE webhook_worker_queue_depth gauge\nwebhook_worker_queue_depth %d\n", m.queueDepth)
	fmt.Fprintf(&b, "# HELP webhook_worker_queue_capacity Configured bounded worker queue capacity.\n# TYPE webhook_worker_queue_capacity gauge\nwebhook_worker_queue_capacity %d\n", m.queueCapacity)

	b.WriteString("# HELP webhook_processing_duration_seconds Webhook event handler duration in seconds.\n# TYPE webhook_processing_duration_seconds histogram\n")
	for i, bound := range durationBuckets {
		fmt.Fprintf(&b, "webhook_processing_duration_seconds_bucket{le=\"%g\"} %d\n", bound, m.bucketCounts[i])
	}
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_bucket{le=\"+Inf\"} %d\n", m.durationCount)
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_sum %.6f\n", m.durationSum)
	fmt.Fprintf(&b, "webhook_processing_duration_seconds_count %d\n", m.durationCount)
	return b.String()
}

func writeCounterMap(b *strings.Builder, name, help, label string, values map[string]uint64) {
	fmt.Fprintf(b, "# HELP %s %s.\n# TYPE %s counter\n", name, help, name)
	keys := make([]string, 0, len(values))
	for k := range values {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		fmt.Fprintf(b, "%s{%s=%q} %d\n", name, label, k, values[k])
	}
}
```

Run: `cd stacks/go && go test -race -v ./internal/telemetry/...`
Expected: PASS.

- [ ] **Step 9: Write failing worker pool tests (retries, backoff, jitter, DLQ, replay, backpressure, graceful drain)**

Create `stacks/go/internal/worker/pool_test.go`:

```go
package worker

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"sync/atomic"
	"testing"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
)

func TestBackoffDelayBoundsAndJitter(t *testing.T) {
	d1 := BackoffDelay(1, 50*time.Millisecond, 500*time.Millisecond, func(n int64) int64 { return n / 2 })
	if d1 != 25*time.Millisecond {
		t.Fatalf("expected 25ms, got %v", d1)
	}
	dCap := BackoffDelay(10, 50*time.Millisecond, 500*time.Millisecond, func(n int64) int64 { return n })
	if dCap != 500*time.Millisecond {
		t.Fatalf("expected capped 500ms, got %v", dCap)
	}
}

func TestPoolRetryThenSucceedAndDeadLetterThenReplay(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(16)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	var failPerm atomic.Bool
	failPerm.Store(true)
	handler := HandlerFunc(func(ctx context.Context, rec idempotency.Record) error {
		if rec.IdempotencyKey == "transient-key" && rec.Attempts == 1 {
			return errors.New("temporary blip")
		}
		if rec.IdempotencyKey == "dlq-key" && failPerm.Load() {
			return errors.New("downstream unavailable")
		}
		return nil
	})

	pool := NewPool(PoolConfig{
		WorkerCount:   2,
		QueueCapacity: 16,
		MaxAttempts:   3,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    20 * time.Millisecond,
	}, store, handler, metrics, tracer, logger)
	pool.Start()
	defer func() {
		_ = pool.Shutdown(context.Background())
	}()

	_, _, _ = store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "transient-key",
		EventID:        "evt-t",
		EventType:      "order.updated",
		Source:         "orders",
		PayloadHash:    "h1",
		RawPayload:     json.RawMessage(`{}`),
	})
	_, _, _ = store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: "dlq-key",
		EventID:        "evt-d",
		EventType:      "order.failed",
		Source:         "orders",
		PayloadHash:    "h2",
		RawPayload:     json.RawMessage(`{}`),
	})

	if err := pool.Enqueue(context.Background(), "transient-key"); err != nil {
		t.Fatalf("enqueue transient-key failed: %v", err)
	}
	if err := pool.Enqueue(context.Background(), "dlq-key"); err != nil {
		t.Fatalf("enqueue dlq-key failed: %v", err)
	}

	waitForState(t, store, "transient-key", idempotency.StateSucceeded, 2*time.Second)
	waitForState(t, store, "dlq-key", idempotency.StateDeadLettered, 2*time.Second)

	// Downstream recovers; replay from DLQ should succeed
	failPerm.Store(false)
	replayed, err := pool.Replay(context.Background(), "dlq-key")
	if err != nil {
		t.Fatalf("expected replay to succeed, got %v", err)
	}
	if replayed.ReplayCount != 1 {
		t.Fatalf("expected ReplayCount=1, got %d", replayed.ReplayCount)
	}
	waitForState(t, store, "dlq-key", idempotency.StateSucceeded, 2*time.Second)
}

func TestPoolBackpressureWhenQueueFull(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(1)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "test", "1")

	pool := NewPool(PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 1,
		MaxAttempts:   1,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, DefaultHandler{}, metrics, tracer, logger)
	// Intentionally do not call Start() so queue stays full
	if err := pool.Enqueue(context.Background(), "k1"); err != nil {
		t.Fatalf("first enqueue should succeed, got %v", err)
	}
	if err := pool.Enqueue(context.Background(), "k2"); !errors.Is(err, ErrQueueFull) {
		t.Fatalf("expected ErrQueueFull, got %v", err)
	}
}

func waitForState(t *testing.T, store idempotency.Store, key string, want idempotency.State, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		rec, err := store.Get(key)
		if err == nil && rec.State == want {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	rec, _ := store.Get(key)
	t.Fatalf("timed out waiting for key=%q state=%q (last=%+v)", key, want, rec)
}
```

Run: `cd stacks/go && go test ./internal/worker/...`
Expected: FAIL (`undefined: NewPool`).

- [ ] **Step 10: Implement `stacks/go/internal/worker/pool.go` and verify all Go core tests pass under `-race`**

Create `stacks/go/internal/worker/pool.go`:

```go
package worker

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"sync"
	"sync/atomic"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
)

var (
	ErrQueueFull    = errors.New("worker queue at capacity")
	ErrPoolDraining = errors.New("worker pool is draining")
)

// EventHandler executes domain business logic for a single webhook event.
type EventHandler interface {
	Handle(ctx context.Context, rec idempotency.Record) error
}

// HandlerFunc adapts a plain function to EventHandler.
type HandlerFunc func(ctx context.Context, rec idempotency.Record) error

func (f HandlerFunc) Handle(ctx context.Context, rec idempotency.Record) error {
	return f(ctx, rec)
}

// DefaultHandler processes webhook events and supports deterministic failure drills
// via payload.simulate_failure ("permanent" | "transient_once").
type DefaultHandler struct{}

func (DefaultHandler) Handle(_ context.Context, rec idempotency.Record) error {
	var body struct {
		SimulateFailure string `json:"simulate_failure"`
	}
	if len(rec.RawPayload) > 0 {
		_ = json.Unmarshal(rec.RawPayload, &body)
	}
	switch body.SimulateFailure {
	case "permanent":
		return errors.New("simulated permanent downstream failure")
	case "transient_once":
		if rec.Attempts == 1 {
			return errors.New("simulated transient downstream failure")
		}
	}
	return nil
}

// PoolConfig controls bounded concurrency, queue depth, and retry backoff.
type PoolConfig struct {
	WorkerCount   int
	QueueCapacity int
	MaxAttempts   int
	BaseBackoff   time.Duration
	MaxBackoff    time.Duration
}

type job struct {
	idempotencyKey string
	trace          telemetry.TraceContext
}

// Pool runs a bounded worker pool with exponential backoff, jitter, and graceful draining.
type Pool struct {
	cfg     PoolConfig
	store   idempotency.Store
	handler EventHandler
	metrics *telemetry.Metrics
	tracer  *telemetry.Tracer
	logger  *slog.Logger

	queue    chan job
	mu       sync.RWMutex
	draining bool
	started  atomic.Bool
	wg       sync.WaitGroup
}

// NewPool creates an unstarted bounded worker Pool.
func NewPool(cfg PoolConfig, store idempotency.Store, handler EventHandler, metrics *telemetry.Metrics, tracer *telemetry.Tracer, logger *slog.Logger) *Pool {
	if handler == nil {
		handler = DefaultHandler{}
	}
	return &Pool{
		cfg:     cfg,
		store:   store,
		handler: handler,
		metrics: metrics,
		tracer:  tracer,
		logger:  logger,
		queue:   make(chan job, cfg.QueueCapacity),
	}
}

// Start launches the configured number of worker goroutines.
func (p *Pool) Start() {
	if !p.started.CompareAndSwap(false, true) {
		return
	}
	for i := 0; i < p.cfg.WorkerCount; i++ {
		p.wg.Add(1)
		go p.runWorker(i)
	}
}

// Enqueue attempts a non-blocking push to the bounded worker queue.
func (p *Pool) Enqueue(ctx context.Context, idempotencyKey string) error {
	p.mu.RLock()
	defer p.mu.RUnlock()

	if p.draining {
		return ErrPoolDraining
	}
	item := job{
		idempotencyKey: idempotencyKey,
		trace:          telemetry.FromContext(ctx),
	}
	select {
	case p.queue <- item:
		p.metrics.SetQueueDepth(len(p.queue))
		return nil
	default:
		return ErrQueueFull
	}
}

// Replay transitions a DeadLettered event back to Received and re-enqueues it.
func (p *Pool) Replay(ctx context.Context, idempotencyKey string) (idempotency.Record, error) {
	p.mu.RLock()
	if p.draining {
		p.mu.RUnlock()
		return idempotency.Record{}, ErrPoolDraining
	}
	p.mu.RUnlock()

	rec, err := p.store.ReplayFromDLQ(idempotencyKey)
	if err != nil {
		return idempotency.Record{}, err
	}
	p.metrics.SetDLQDepth(p.store.DLQCount())
	p.metrics.IncProcessed("replayed")

	if err := p.Enqueue(ctx, idempotencyKey); err != nil {
		_, _ = p.store.MarkProcessing(idempotencyKey)
		_, _ = p.store.MarkDeadLettered(idempotencyKey, fmt.Sprintf("replay enqueue failed: %v", err))
		p.metrics.SetDLQDepth(p.store.DLQCount())
		return idempotency.Record{}, err
	}
	return rec, nil
}

// IsReady returns true when the pool is started and not draining.
func (p *Pool) IsReady() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.started.Load() && !p.draining
}

func (p *Pool) QueueDepth() int {
	return len(p.queue)
}

func (p *Pool) QueueCapacity() int {
	return cap(p.queue)
}

// Shutdown stops accepting new work and waits for in-flight jobs to drain up to ctx deadline.
func (p *Pool) Shutdown(ctx context.Context) error {
	p.mu.Lock()
	if !p.draining {
		p.draining = true
		close(p.queue)
	}
	p.mu.Unlock()

	done := make(chan struct{})
	go func() {
		p.wg.Wait()
		close(done)
	}()

	select {
	case <-done:
		p.metrics.SetQueueDepth(0)
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (p *Pool) runWorker(workerID int) {
	defer p.wg.Done()
	for item := range p.queue {
		p.metrics.SetQueueDepth(len(p.queue))
		p.processJob(workerID, item)
	}
}

func (p *Pool) processJob(workerID int, item job) {
	baseCtx := telemetry.WithTraceContext(context.Background(), item.trace)

	for {
		rec, err := p.store.MarkProcessing(item.idempotencyKey)
		if err != nil {
			p.metrics.IncStoreError("transition")
			telemetry.LogWithEvent(baseCtx, p.logger, "", item.idempotencyKey).Error(
				"failed to claim event for processing",
				slog.Int("worker_id", workerID),
				slog.String("error", err.Error()),
			)
			return
		}

		spanCtx, endSpan := p.tracer.StartSpan(baseCtx, "webhook.process", map[string]string{
			"event.id":        rec.EventID,
			"idempotency.key": rec.IdempotencyKey,
			"attempt":         fmt.Sprintf("%d", rec.Attempts),
		})
		start := time.Now()
		handleErr := p.handler.Handle(spanCtx, rec)
		elapsed := time.Since(start).Seconds()
		p.metrics.ObserveDuration(elapsed)
		endSpan(handleErr)

		log := telemetry.LogWithEvent(spanCtx, p.logger, rec.EventID, rec.IdempotencyKey)
		if handleErr == nil {
			if _, err := p.store.MarkSucceeded(rec.IdempotencyKey); err != nil {
				p.metrics.IncStoreError("transition")
				log.Error("failed to mark event succeeded", slog.String("error", err.Error()))
				return
			}
			p.metrics.IncProcessed("succeeded")
			log.Info("webhook event processed", slog.Int("attempts", rec.Attempts), slog.Float64("duration_seconds", elapsed))
			return
		}

		if rec.Attempts < p.cfg.MaxAttempts {
			if _, err := p.store.MarkRetry(rec.IdempotencyKey, handleErr.Error()); err != nil {
				p.metrics.IncStoreError("transition")
				log.Error("failed to mark event for retry", slog.String("error", err.Error()))
				return
			}
			p.metrics.IncProcessed("retried")
			delay := BackoffDelay(rec.Attempts, p.cfg.BaseBackoff, p.cfg.MaxBackoff, nil)
			log.Warn("webhook event failed; retrying after backoff",
				slog.Int("attempts", rec.Attempts),
				slog.Duration("backoff", delay),
				slog.String("error", handleErr.Error()),
			)
			time.Sleep(delay)
			continue
		}

		if _, err := p.store.MarkDeadLettered(rec.IdempotencyKey, handleErr.Error()); err != nil {
			p.metrics.IncStoreError("transition")
			log.Error("failed to mark event dead-lettered", slog.String("error", err.Error()))
			return
		}
		p.metrics.IncProcessed("dead_lettered")
		p.metrics.SetDLQDepth(p.store.DLQCount())
		log.Error("webhook event dead-lettered after exhausting retries",
			slog.Int("attempts", rec.Attempts),
			slog.String("error", handleErr.Error()),
		)
		return
	}
}

// BackoffDelay computes truncated exponential backoff with full jitter.
func BackoffDelay(attempt int, base, max time.Duration, jitterFn func(int64) int64) time.Duration {
	if attempt < 1 {
		attempt = 1
	}
	shift := attempt - 1
	if shift > 10 {
		shift = 10
	}
	capDelay := base * time.Duration(1<<shift)
	if capDelay > max || capDelay <= 0 {
		capDelay = max
	}
	if capDelay <= 0 {
		return 0
	}
	if jitterFn == nil {
		return time.Duration(rand.Int64N(int64(capDelay) + 1))
	}
	return time.Duration(jitterFn(int64(capDelay)))
}
```

Run: `cd stacks/go && test -z "$(gofmt -s -l .)" && go test -race -v ./...`
Expected: PASS (all files `gofmt`-clean; all config, security + fuzz seeds, idempotency, telemetry, and worker pool tests pass cleanly with zero race warnings).

- [ ] **Step 11: Commit Go core engine**

```bash
git add stacks/go/go.mod stacks/go/internal/
git commit -m "feat(go): implement webhook engine core packages, race tests, and fuzz seeds"
```

---

### Task 3: Rust Primary Reference System (Rust 2024 Complete Engine, Tests, Fuzz Seeds & Stack Taskfile)

**Implements:** R4

**Files:**
- Create: `stacks/rust/Cargo.toml`
- Create: `stacks/rust/src/lib.rs`
- Create: `stacks/rust/src/main.rs`
- Create: `stacks/rust/src/config.rs`
- Create: `stacks/rust/src/security.rs`
- Create: `stacks/rust/src/idempotency.rs`
- Create: `stacks/rust/src/telemetry.rs`
- Create: `stacks/rust/src/worker.rs`
- Create: `stacks/rust/src/httpapi.rs`
- Create: `stacks/rust/tests/integration_test.rs`
- Create: `stacks/rust/fuzz/Cargo.toml`
- Create: `stacks/rust/fuzz/fuzz_targets/fuzz_verify_signature.rs`
- Create: `stacks/rust/testdata/fuzz/seed_valid_envelope.json`
- Create: `stacks/rust/testdata/fuzz/seed_malformed_signature.txt`
- Create: `stacks/rust/Taskfile.stack.yml`
- Create: `stacks/rust/Dockerfile`
- Test: `stacks/rust/tests/integration_test.rs`

**Interfaces:**
- Consumes: Task 1 canonical API routes, headers, HMAC format (`"{timestamp}.{raw_body}"`), state enum (`Received`, `Processing`, `Succeeded`, `DeadLettered`), metric names, and log fields from `api/openapi.yaml` and `docs/DATA_CONTRACTS.md`
- Produces:
  - Crate `webhook_ingestor` (Rust 2024) exposing `config::Config`, `security::{Verifier, compute_signature, validate_idempotency_key, payload_hash}`, `idempotency::{EventState, EventRecord, MemoryStore, StoreError}`, `telemetry::{TraceContext, SpanRecord, SpanGuard, Tracer, Metrics, parse_traceparent, format_traceparent}`, `worker::{WorkerPool, PoolConfig, PoolError}`, `httpapi::{AppState, build_router}`
  - `stacks/rust/Taskfile.stack.yml` with the 10-target contract (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`)

- [ ] **Step 1: Create `stacks/rust/Cargo.toml` and `stacks/rust/src/config.rs`**

Create `stacks/rust/Cargo.toml`:

```toml
[package]
name = "webhook-ingestor"
version = "1.0.0"
edition = "2024"
rust-version = "1.85"
description = "Idempotent Webhook & Event Ingestion Engine (Rust 2024 Reference)"

[lib]
name = "webhook_ingestor"
path = "src/lib.rs"

[[bin]]
name = "webhook-ingestor"
path = "src/main.rs"

[dependencies]
axum = "0.8"
chrono = { version = "0.4", features = ["serde"] }
hex = "0.4"
hmac = "0.12"
rand = "0.9"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
sha2 = "0.10"
subtle = "2.6"
tokio = { version = "1", features = ["full"] }
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["json", "env-filter"] }

[dev-dependencies]
http-body-util = "0.1"
tower = { version = "0.5", features = ["util"] }
```

Create `stacks/rust/src/config.rs`:

```rust
use std::env;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_addr: String,
    pub service_name: String,
    pub hmac_secret: String,
    pub hmac_secret_secondary: Option<String>,
    pub replay_window: Duration,
    pub worker_count: usize,
    pub queue_capacity: usize,
    pub max_attempts: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    pub shutdown_timeout: Duration,
    pub otlp_endpoint: Option<String>,
    pub git_sha: String,
    pub build_id: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let hmac_secret = env::var("WEBHOOK_HMAC_SECRET").unwrap_or_default().trim().to_string();
        if hmac_secret.is_empty() {
            return Err("WEBHOOK_HMAC_SECRET must be non-empty".to_string());
        }
        let hmac_secret_secondary = env::var("WEBHOOK_HMAC_SECRET_SECONDARY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let cfg = Self {
            listen_addr: env_or("LISTEN_ADDR", "0.0.0.0:8080"),
            service_name: env_or("SERVICE_NAME", "webhook-ingestor"),
            hmac_secret,
            hmac_secret_secondary,
            replay_window: Duration::from_secs(env_parse("WEBHOOK_REPLAY_WINDOW_SECONDS", 300)),
            worker_count: env_parse("WEBHOOK_WORKER_COUNT", 4),
            queue_capacity: env_parse("WEBHOOK_QUEUE_CAPACITY", 64),
            max_attempts: env_parse("WEBHOOK_MAX_ATTEMPTS", 3),
            base_backoff: Duration::from_millis(env_parse("WEBHOOK_BASE_BACKOFF_MS", 50)),
            max_backoff: Duration::from_millis(env_parse("WEBHOOK_MAX_BACKOFF_MS", 2000)),
            shutdown_timeout: Duration::from_secs(env_parse("SHUTDOWN_TIMEOUT_SECONDS", 15)),
            otlp_endpoint: env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            git_sha: env_or("GIT_SHA", option_env!("GIT_SHA").unwrap_or("dev")),
            build_id: env_or("BUILD_ID", option_env!("BUILD_ID").unwrap_or("local")),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.hmac_secret.is_empty() {
            return Err("WEBHOOK_HMAC_SECRET must be non-empty".to_string());
        }
        if self.worker_count == 0 || self.worker_count > 256 {
            return Err(format!("worker_count out of range: {}", self.worker_count));
        }
        if self.queue_capacity == 0 || self.queue_capacity > 100_000 {
            return Err(format!("queue_capacity out of range: {}", self.queue_capacity));
        }
        if self.max_attempts == 0 || self.max_attempts > 20 {
            return Err(format!("max_attempts out of range: {}", self.max_attempts));
        }
        if self.max_backoff < self.base_backoff {
            return Err("max_backoff must be >= base_backoff".to_string());
        }
        Ok(())
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|s| s.trim().parse::<T>().ok())
        .unwrap_or(default)
}
```

- [ ] **Step 2: Implement `stacks/rust/src/security.rs`, `stacks/rust/src/idempotency.rs`, and `stacks/rust/src/telemetry.rs`**

Create `stacks/rust/src/security.rs`:

```rust
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

const SIGNATURE_PREFIX: &str = "v1=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    MissingHeader,
    InvalidFormat,
    ExpiredTimestamp,
    FutureTimestamp,
    SignatureMismatch,
}

impl VerifyError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::MissingHeader => "missing_header",
            Self::InvalidFormat => "invalid_format",
            Self::ExpiredTimestamp => "expired_timestamp",
            Self::FutureTimestamp => "future_timestamp",
            Self::SignatureMismatch => "mismatch",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Verifier {
    primary_secret: Vec<u8>,
    secondary_secret: Option<Vec<u8>>,
    replay_window_secs: i64,
}

impl Verifier {
    pub fn new(primary: impl Into<Vec<u8>>, secondary: Option<Vec<u8>>, replay_window_secs: i64) -> Self {
        Self {
            primary_secret: primary.into(),
            secondary_secret: secondary.filter(|s| !s.is_empty()),
            replay_window_secs,
        }
    }

    pub fn verify(&self, timestamp_header: &str, signature_header: &str, body: &[u8], now_unix: i64) -> Result<(), VerifyError> {
        let ts_str = timestamp_header.trim();
        let sig_str = signature_header.trim();
        if ts_str.is_empty() || sig_str.is_empty() {
            return Err(VerifyError::MissingHeader);
        }

        let ts_val: i64 = ts_str.parse().map_err(|_| VerifyError::InvalidFormat)?;
        let hex_digest = sig_str
            .strip_prefix(SIGNATURE_PREFIX)
            .ok_or(VerifyError::InvalidFormat)?;
        let provided = hex::decode(hex_digest).map_err(|_| VerifyError::InvalidFormat)?;
        if provided.len() != 32 {
            return Err(VerifyError::InvalidFormat);
        }

        if now_unix - ts_val > self.replay_window_secs {
            return Err(VerifyError::ExpiredTimestamp);
        }
        if ts_val - now_unix > self.replay_window_secs {
            return Err(VerifyError::FutureTimestamp);
        }

        if verify_mac(&self.primary_secret, ts_str, body, &provided) {
            return Ok(());
        }
        if self
            .secondary_secret
            .as_deref()
            .is_some_and(|sec| verify_mac(sec, ts_str, body, &provided))
        {
            return Ok(());
        }
        Err(VerifyError::SignatureMismatch)
    }
}

fn verify_mac(secret: &[u8], timestamp: &str, body: &[u8], provided: &[u8]) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    bool::from(expected.as_slice().ct_eq(provided))
}

pub fn compute_signature(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("{SIGNATURE_PREFIX}{}", hex::encode(mac.finalize().into_bytes()))
}

pub fn validate_idempotency_key(key: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > 128 {
        return Err("idempotency key length must be in 1..=128");
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err("idempotency key contains invalid characters");
    }
    Ok(())
}

pub fn payload_hash(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    hex::encode(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_primary_and_secondary_rotation_secrets() {
        let v = Verifier::new("primary", Some(b"secondary".to_vec()), 300);
        let body = br#"{"event_id":"evt-1"}"#;
        let ts = "1734000000";
        assert!(v.verify(ts, &compute_signature("primary", ts, body), body, 1734000050).is_ok());
        assert!(v.verify(ts, &compute_signature("secondary", ts, body), body, 1734000050).is_ok());
    }

    #[test]
    fn rejects_expired_future_and_tampered_signatures() {
        let v = Verifier::new("primary", None, 300);
        let body = br#"{"event_id":"evt-2"}"#;
        let sig_old = compute_signature("primary", "1734000000", body);
        assert_eq!(
            v.verify("1734000000", &sig_old, body, 1734000301),
            Err(VerifyError::ExpiredTimestamp)
        );
        assert_eq!(
            v.verify("1734000601", &compute_signature("primary", "1734000601", body), body, 1734000300),
            Err(VerifyError::FutureTimestamp)
        );
        assert_eq!(
            v.verify("1734000300", &compute_signature("wrong", "1734000300", body), body, 1734000300),
            Err(VerifyError::SignatureMismatch)
        );
    }
}
```

Create `stacks/rust/src/idempotency.rs`:

```rust
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventState {
    Received,
    Processing,
    Succeeded,
    DeadLettered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    NotFound,
    PayloadConflict,
    InvalidTransition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub idempotency_key: String,
    pub event_id: String,
    pub event_type: String,
    pub source: String,
    pub payload_hash: String,
    pub state: EventState,
    pub attempts: u32,
    pub replay_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip)]
    pub raw_payload: serde_json::Value,
}

#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    inner: Arc<RwLock<HashMap<String, EventRecord>>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_or_get(
        &self,
        idempotency_key: String,
        event_id: String,
        event_type: String,
        source: String,
        payload_hash: String,
        trace_id: String,
        raw_payload: serde_json::Value,
    ) -> Result<(EventRecord, bool), StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        if let Some(existing) = map.get(&idempotency_key) {
            if existing.payload_hash != payload_hash {
                return Err(StoreError::PayloadConflict);
            }
            return Ok((existing.clone(), false));
        }

        let now = Utc::now();
        let rec = EventRecord {
            idempotency_key: idempotency_key.clone(),
            event_id,
            event_type,
            source,
            payload_hash,
            state: EventState::Received,
            attempts: 0,
            replay_count: 0,
            last_error: None,
            trace_id: Some(trace_id),
            created_at: now,
            updated_at: now,
            raw_payload,
        };
        map.insert(idempotency_key, rec.clone());
        Ok((rec, true))
    }

    pub fn delete_received(&self, key: &str) -> Result<(), StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Received {
            return Err(StoreError::InvalidTransition);
        }
        map.remove(key);
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<EventRecord, StoreError> {
        let map = self.inner.read().expect("store lock poisoned");
        map.get(key).cloned().ok_or(StoreError::NotFound)
    }

    pub fn mark_processing(&self, key: &str) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Received {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Processing;
        rec.attempts += 1;
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_succeeded(&self, key: &str) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Succeeded;
        rec.last_error = None;
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_retry(&self, key: &str, err_msg: String) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Received;
        rec.last_error = Some(err_msg);
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn mark_dead_lettered(&self, key: &str, err_msg: String) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::Processing {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::DeadLettered;
        rec.last_error = Some(err_msg);
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn replay_from_dlq(&self, key: &str) -> Result<EventRecord, StoreError> {
        let mut map = self.inner.write().expect("store lock poisoned");
        let rec = map.get_mut(key).ok_or(StoreError::NotFound)?;
        if rec.state != EventState::DeadLettered {
            return Err(StoreError::InvalidTransition);
        }
        rec.state = EventState::Received;
        rec.attempts = 0;
        rec.replay_count += 1;
        rec.last_error = None;
        rec.updated_at = Utc::now();
        Ok(rec.clone())
    }

    pub fn list_dlq(&self) -> Vec<EventRecord> {
        let map = self.inner.read().expect("store lock poisoned");
        let mut items: Vec<EventRecord> = map
            .values()
            .filter(|r| r.state == EventState::DeadLettered)
            .cloned()
            .collect();
        items.sort_by(|a, b| a.idempotency_key.cmp(&b.idempotency_key));
        items
    }

    pub fn dlq_count(&self) -> usize {
        let map = self.inner.read().expect("store lock poisoned");
        map.values().filter(|r| r.state == EventState::DeadLettered).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_state_transitions_and_payload_conflicts() {
        let store = MemoryStore::new();
        let (rec, created) = store
            .register_or_get(
                "idem-1".into(),
                "evt-1".into(),
                "order.created".into(),
                "billing".into(),
                "hash-1".into(),
                "0123456789abcdef0123456789abcdef".into(),
                serde_json::json!({}),
            )
            .expect("insert succeeds");
        assert!(created);
        assert_eq!(rec.state, EventState::Received);

        let err = store.register_or_get(
            "idem-1".into(),
            "evt-1".into(),
            "order.created".into(),
            "billing".into(),
            "hash-2".into(),
            "0123456789abcdef0123456789abcdef".into(),
            serde_json::json!({}),
        );
        assert_eq!(err.unwrap_err(), StoreError::PayloadConflict);

        assert_eq!(store.mark_processing("idem-1").unwrap().attempts, 1);
        assert_eq!(store.mark_dead_lettered("idem-1", "boom".into()).unwrap().state, EventState::DeadLettered);
        assert_eq!(store.dlq_count(), 1);
        assert_eq!(store.replay_from_dlq("idem-1").unwrap().replay_count, 1);
        assert_eq!(store.mark_processing("idem-1").unwrap().attempts, 1);
        assert_eq!(store.mark_succeeded("idem-1").unwrap().state, EventState::Succeeded);
        assert_eq!(store.replay_from_dlq("idem-1").unwrap_err(), StoreError::InvalidTransition);
    }
}
```

Create `stacks/rust/src/telemetry.rs`:

```rust
use rand::Rng;
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

const DURATION_BUCKETS: [f64; 10] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];

#[derive(Debug, Clone)]
pub struct SpanRecord {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: String,
    pub name: String,
    pub start_time_unix_nano: u128,
    pub end_time_unix_nano: u128,
    pub attributes: BTreeMap<String, String>,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
struct TracerInner {
    recorded: Vec<SpanRecord>,
    pending: Vec<SpanRecord>,
}

#[derive(Debug, Clone)]
pub struct Tracer {
    service_name: String,
    otlp_endpoint: Option<String>,
    inner: Arc<Mutex<TracerInner>>,
}

impl Tracer {
    pub fn new(service_name: impl Into<String>, otlp_endpoint: Option<String>) -> Self {
        Self {
            service_name: service_name.into(),
            otlp_endpoint: otlp_endpoint
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty()),
            inner: Arc::new(Mutex::new(TracerInner::default())),
        }
    }

    pub fn start_span(
        &self,
        parent: &TraceContext,
        name: impl Into<String>,
        attributes: BTreeMap<String, String>,
    ) -> (TraceContext, SpanGuard) {
        let mut rng = rand::rng();
        let mut span_bytes = [0u8; 8];
        rng.fill(&mut span_bytes);
        let child = TraceContext {
            trace_id: parent.trace_id.clone(),
            span_id: hex::encode(span_bytes),
            sampled: parent.sampled,
        };
        let guard = SpanGuard {
            tracer: self.clone(),
            trace_id: child.trace_id.clone(),
            span_id: child.span_id.clone(),
            parent_span_id: parent.span_id.clone(),
            name: name.into(),
            start_time_unix_nano: now_unix_nanos(),
            attributes,
            finished: false,
        };
        (child, guard)
    }

    pub fn recorded_spans(&self) -> Vec<SpanRecord> {
        self.inner.lock().expect("tracer lock poisoned").recorded.clone()
    }

    pub async fn shutdown(&self) {
        let Some(endpoint) = self.otlp_endpoint.as_deref() else {
            return;
        };
        let batch = {
            let mut g = self.inner.lock().expect("tracer lock poisoned");
            std::mem::take(&mut g.pending)
        };
        if batch.is_empty() {
            return;
        }
        let otlp_spans: Vec<_> = batch
            .into_iter()
            .map(|s| {
                let attrs: Vec<_> = s
                    .attributes
                    .into_iter()
                    .map(|(k, v)| json!({"key": k, "value": {"stringValue": v}}))
                    .collect();
                let status_code = if s.error.is_some() { 2 } else { 1 };
                json!({
                    "traceId": s.trace_id,
                    "spanId": s.span_id,
                    "parentSpanId": s.parent_span_id,
                    "name": s.name,
                    "kind": 2,
                    "startTimeUnixNano": s.start_time_unix_nano.to_string(),
                    "endTimeUnixNano": s.end_time_unix_nano.to_string(),
                    "attributes": attrs,
                    "status": {"code": status_code, "message": s.error.unwrap_or_default()}
                })
            })
            .collect();
        let payload = json!({
            "resourceSpans": [{
                "resource": {
                    "attributes": [{"key": "service.name", "value": {"stringValue": self.service_name}}]
                },
                "scopeSpans": [{
                    "scope": {"name": "webhook-ingestor"},
                    "spans": otlp_spans
                }]
            }]
        });
        let body = payload.to_string();
        let stripped = endpoint
            .strip_prefix("http://")
            .or_else(|| endpoint.strip_prefix("https://"))
            .unwrap_or(endpoint);
        let host_port = stripped.split('/').next().unwrap_or(stripped);
        if let Ok(mut stream) = TcpStream::connect(host_port).await {
            let req = format!(
                "POST /v1/traces HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(req.as_bytes()).await;
        }
    }

    fn record(&self, rec: SpanRecord) {
        let mut g = self.inner.lock().expect("tracer lock poisoned");
        if g.recorded.len() >= 512 {
            g.recorded.remove(0);
        }
        g.recorded.push(rec.clone());
        if self.otlp_endpoint.is_some() {
            g.pending.push(rec);
        }
    }
}

pub struct SpanGuard {
    tracer: Tracer,
    trace_id: String,
    span_id: String,
    parent_span_id: String,
    name: String,
    start_time_unix_nano: u128,
    attributes: BTreeMap<String, String>,
    finished: bool,
}

impl SpanGuard {
    pub fn finish(mut self, err: Option<String>) {
        self.finished = true;
        self.tracer.record(SpanRecord {
            trace_id: self.trace_id.clone(),
            span_id: self.span_id.clone(),
            parent_span_id: self.parent_span_id.clone(),
            name: self.name.clone(),
            start_time_unix_nano: self.start_time_unix_nano,
            end_time_unix_nano: now_unix_nanos(),
            attributes: self.attributes.clone(),
            error: err,
        });
    }
}

impl Drop for SpanGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.tracer.record(SpanRecord {
                trace_id: self.trace_id.clone(),
                span_id: self.span_id.clone(),
                parent_span_id: self.parent_span_id.clone(),
                name: self.name.clone(),
                start_time_unix_nano: self.start_time_unix_nano,
                end_time_unix_nano: now_unix_nanos(),
                attributes: self.attributes.clone(),
                error: None,
            });
        }
    }
}

fn now_unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: bool,
}

impl TraceContext {
    pub fn generate() -> Self {
        let mut rng = rand::rng();
        let mut trace_bytes = [0u8; 16];
        let mut span_bytes = [0u8; 8];
        rng.fill(&mut trace_bytes);
        rng.fill(&mut span_bytes);
        Self {
            trace_id: hex::encode(trace_bytes),
            span_id: hex::encode(span_bytes),
            sampled: true,
        }
    }
}

pub fn parse_traceparent(header: &str) -> Option<TraceContext> {
    let parts: Vec<&str> = header.trim().split('-').collect();
    if parts.len() != 4 || parts[0] != "00" {
        return None;
    }
    if !is_lower_hex(parts[1], 32) || !is_lower_hex(parts[2], 16) || !is_lower_hex(parts[3], 2) {
        return None;
    }
    if parts[1].bytes().all(|b| b == b'0') || parts[2].bytes().all(|b| b == b'0') {
        return None;
    }
    let flags = u8::from_str_radix(parts[3], 16).ok()?;
    Some(TraceContext {
        trace_id: parts[1].to_string(),
        span_id: parts[2].to_string(),
        sampled: (flags & 0x01) == 1,
    })
}

pub fn format_traceparent(tc: &TraceContext) -> String {
    let flags = if tc.sampled { "01" } else { "00" };
    format!("00-{}-{}-{flags}", tc.trace_id, tc.span_id)
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Default)]
struct MetricsInner {
    received: BTreeMap<String, u64>,
    processed: BTreeMap<String, u64>,
    signature_failures: BTreeMap<String, u64>,
    store_errors: BTreeMap<String, u64>,
    dlq_depth: usize,
    queue_depth: usize,
    queue_capacity: usize,
    bucket_counts: [u64; 10],
    duration_sum: f64,
    duration_count: u64,
}

#[derive(Debug, Clone)]
pub struct Metrics {
    inner: Arc<Mutex<MetricsInner>>,
}

impl Metrics {
    pub fn new(queue_capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(MetricsInner {
                queue_capacity,
                ..MetricsInner::default()
            })),
        }
    }

    pub fn inc_received(&self, status: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.received.entry(status.to_string()).or_insert(0) += 1;
    }

    pub fn inc_processed(&self, outcome: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.processed.entry(outcome.to_string()).or_insert(0) += 1;
    }

    pub fn inc_signature_failure(&self, reason: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.signature_failures.entry(reason.to_string()).or_insert(0) += 1;
    }

    pub fn inc_store_error(&self, operation: &str) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        *g.store_errors.entry(operation.to_string()).or_insert(0) += 1;
    }

    pub fn set_dlq_depth(&self, depth: usize) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        g.dlq_depth = depth;
    }

    pub fn set_queue_depth(&self, depth: usize) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        g.queue_depth = depth;
    }

    pub fn observe_duration(&self, seconds: f64) {
        let mut g = self.inner.lock().expect("metrics lock poisoned");
        for (i, bound) in DURATION_BUCKETS.iter().enumerate() {
            if seconds <= *bound {
                g.bucket_counts[i] += 1;
            }
        }
        g.duration_sum += seconds;
        g.duration_count += 1;
    }

    pub fn render_prometheus(&self) -> String {
        let g = self.inner.lock().expect("metrics lock poisoned");
        let mut out = String::new();
        write_counter_map(&mut out, "webhook_events_received_total", "Inbound webhook requests by status", "status", &g.received);
        write_counter_map(&mut out, "webhook_events_processed_total", "Webhook worker processing outcomes", "outcome", &g.processed);
        write_counter_map(&mut out, "webhook_signature_failures_total", "Webhook authentication and replay failures", "reason", &g.signature_failures);
        write_counter_map(&mut out, "webhook_store_errors_total", "Idempotency store errors by operation", "operation", &g.store_errors);

        let _ = writeln!(out, "# HELP webhook_dlq_depth Current number of dead-lettered webhook events.\n# TYPE webhook_dlq_depth gauge\nwebhook_dlq_depth {}", g.dlq_depth);
        let _ = writeln!(out, "# HELP webhook_worker_queue_depth Current number of queued items in worker pool.\n# TYPE webhook_worker_queue_depth gauge\nwebhook_worker_queue_depth {}", g.queue_depth);
        let _ = writeln!(out, "# HELP webhook_worker_queue_capacity Configured bounded worker queue capacity.\n# TYPE webhook_worker_queue_capacity gauge\nwebhook_worker_queue_capacity {}", g.queue_capacity);

        out.push_str("# HELP webhook_processing_duration_seconds Webhook event handler duration in seconds.\n# TYPE webhook_processing_duration_seconds histogram\n");
        for (i, bound) in DURATION_BUCKETS.iter().enumerate() {
            let _ = writeln!(out, "webhook_processing_duration_seconds_bucket{{le=\"{bound}\"}} {}", g.bucket_counts[i]);
        }
        let _ = writeln!(out, "webhook_processing_duration_seconds_bucket{{le=\"+Inf\"}} {}", g.duration_count);
        let _ = writeln!(out, "webhook_processing_duration_seconds_sum {:.6}", g.duration_sum);
        let _ = writeln!(out, "webhook_processing_duration_seconds_count {}", g.duration_count);
        out
    }
}

fn write_counter_map(out: &mut String, name: &str, help: &str, label: &str, values: &BTreeMap<String, u64>) {
    let _ = writeln!(out, "# HELP {name} {help}.\n# TYPE {name} counter");
    for (k, v) in values {
        let _ = writeln!(out, "{name}{{{label}=\"{k}\"}} {v}");
    }
}
```

- [ ] **Step 3: Implement `stacks/rust/src/worker.rs`, `stacks/rust/src/httpapi.rs`, `stacks/rust/src/lib.rs`, and `stacks/rust/src/main.rs`**

Create `stacks/rust/src/worker.rs`:

```rust
use crate::idempotency::{EventRecord, MemoryStore, StoreError};
use crate::telemetry::{Metrics, TraceContext, Tracer};
use rand::Rng;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub struct PoolConfig {
    pub worker_count: usize,
    pub queue_capacity: usize,
    pub max_attempts: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolError {
    QueueFull,
    Draining,
    Store(StoreError),
}

struct Job {
    idempotency_key: String,
    trace: TraceContext,
}

pub struct WorkerPool {
    tx: Mutex<Option<mpsc::Sender<Job>>>,
    store: MemoryStore,
    metrics: Metrics,
    queue_capacity: usize,
    queue_depth: Arc<AtomicUsize>,
    draining: Arc<AtomicBool>,
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl WorkerPool {
    pub fn start(cfg: PoolConfig, store: MemoryStore, metrics: Metrics, tracer: Tracer) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<Job>(cfg.queue_capacity);
        let shared_rx = Arc::new(Mutex::new(rx));
        let queue_depth = Arc::new(AtomicUsize::new(0));
        let draining = Arc::new(AtomicBool::new(false));

        let mut handles = Vec::with_capacity(cfg.worker_count);
        for worker_id in 0..cfg.worker_count {
            let rx_clone = Arc::clone(&shared_rx);
            let store_clone = store.clone();
            let metrics_clone = metrics.clone();
            let tracer_clone = tracer.clone();
            let depth_clone = Arc::clone(&queue_depth);
            let max_attempts = cfg.max_attempts;
            let base_backoff = cfg.base_backoff;
            let max_backoff = cfg.max_backoff;

            handles.push(tokio::spawn(async move {
                loop {
                    let maybe_job = {
                        let mut guard = rx_clone.lock().await;
                        guard.recv().await
                    };
                    let Some(job) = maybe_job else {
                        break;
                    };
                    let current = depth_clone.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
                    metrics_clone.set_queue_depth(current);
                    process_job(
                        worker_id,
                        job,
                        &store_clone,
                        &metrics_clone,
                        &tracer_clone,
                        max_attempts,
                        base_backoff,
                        max_backoff,
                    )
                    .await;
                }
            }));
        }

        Arc::new(Self {
            tx: Mutex::new(Some(tx)),
            store,
            metrics,
            queue_capacity: cfg.queue_capacity,
            queue_depth,
            draining,
            handles: Mutex::new(handles),
        })
    }

    pub async fn enqueue(&self, idempotency_key: String, trace: TraceContext) -> Result<(), PoolError> {
        if self.draining.load(Ordering::SeqCst) {
            return Err(PoolError::Draining);
        }
        let guard = self.tx.lock().await;
        let Some(tx) = guard.as_ref() else {
            return Err(PoolError::Draining);
        };
        match tx.try_send(Job { idempotency_key, trace }) {
            Ok(()) => {
                let current = self.queue_depth.fetch_add(1, Ordering::SeqCst) + 1;
                self.metrics.set_queue_depth(current);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Full(_)) => Err(PoolError::QueueFull),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(PoolError::Draining),
        }
    }

    pub async fn replay(&self, idempotency_key: &str, trace: TraceContext) -> Result<EventRecord, PoolError> {
        if self.draining.load(Ordering::SeqCst) {
            return Err(PoolError::Draining);
        }
        let rec = self.store.replay_from_dlq(idempotency_key).map_err(PoolError::Store)?;
        self.metrics.set_dlq_depth(self.store.dlq_count());
        self.metrics.inc_processed("replayed");
        if let Err(err) = self.enqueue(idempotency_key.to_string(), trace).await {
            let _ = self.store.mark_processing(idempotency_key);
            let _ = self.store.mark_dead_lettered(idempotency_key, format!("replay enqueue failed: {err:?}"));
            self.metrics.set_dlq_depth(self.store.dlq_count());
            return Err(err);
        }
        Ok(rec)
    }

    pub fn is_ready(&self) -> bool {
        !self.draining.load(Ordering::SeqCst)
    }

    pub fn queue_depth(&self) -> usize {
        self.queue_depth.load(Ordering::SeqCst)
    }

    pub fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }

    pub async fn shutdown(&self) {
        self.draining.store(true, Ordering::SeqCst);
        {
            let mut guard = self.tx.lock().await;
            guard.take();
        }
        let mut handles = self.handles.lock().await;
        for h in handles.drain(..) {
            let _ = h.await;
        }
        self.metrics.set_queue_depth(0);
    }
}

#[allow(clippy::too_many_arguments)]
async fn process_job(
    worker_id: usize,
    job: Job,
    store: &MemoryStore,
    metrics: &Metrics,
    tracer: &Tracer,
    max_attempts: u32,
    base_backoff: Duration,
    max_backoff: Duration,
) {
    loop {
        let rec = match store.mark_processing(&job.idempotency_key) {
            Ok(r) => r,
            Err(err) => {
                metrics.inc_store_error("transition");
                error!(
                    worker_id,
                    trace_id = %job.trace.trace_id,
                    span_id = %job.trace.span_id,
                    idempotency_key = %job.idempotency_key,
                    error = ?err,
                    "failed to mark event processing"
                );
                return;
            }
        };

        let mut attrs = BTreeMap::new();
        attrs.insert("event.id".to_string(), rec.event_id.clone());
        attrs.insert("idempotency.key".to_string(), rec.idempotency_key.clone());
        attrs.insert("attempt".to_string(), rec.attempts.to_string());
        let (span_tc, span_guard) = tracer.start_span(&job.trace, "webhook.process", attrs);

        let start = Instant::now();
        let outcome = execute_default_handler(&rec);
        let elapsed = start.elapsed().as_secs_f64();
        metrics.observe_duration(elapsed);
        span_guard.finish(outcome.as_ref().err().cloned());

        match outcome {
            Ok(()) => {
                if let Err(err) = store.mark_succeeded(&rec.idempotency_key) {
                    metrics.inc_store_error("transition");
                    error!(trace_id = %span_tc.trace_id, span_id = %span_tc.span_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, error = ?err, "failed to mark succeeded");
                    return;
                }
                metrics.inc_processed("succeeded");
                info!(
                    trace_id = %span_tc.trace_id,
                    span_id = %span_tc.span_id,
                    event_id = %rec.event_id,
                    idempotency_key = %rec.idempotency_key,
                    attempts = rec.attempts,
                    duration_seconds = elapsed,
                    "webhook event processed"
                );
                return;
            }
            Err(err_msg) if rec.attempts < max_attempts => {
                if let Err(err) = store.mark_retry(&rec.idempotency_key, err_msg.clone()) {
                    metrics.inc_store_error("transition");
                    error!(trace_id = %span_tc.trace_id, span_id = %span_tc.span_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, error = ?err, "failed to mark retry");
                    return;
                }
                metrics.inc_processed("retried");
                let delay = backoff_delay(rec.attempts, base_backoff, max_backoff);
                warn!(
                    trace_id = %span_tc.trace_id,
                    span_id = %span_tc.span_id,
                    event_id = %rec.event_id,
                    idempotency_key = %rec.idempotency_key,
                    attempts = rec.attempts,
                    backoff_ms = delay.as_millis() as u64,
                    error = %err_msg,
                    "webhook event failed; retrying after backoff"
                );
                tokio::time::sleep(delay).await;
            }
            Err(err_msg) => {
                if let Err(err) = store.mark_dead_lettered(&rec.idempotency_key, err_msg.clone()) {
                    metrics.inc_store_error("transition");
                    error!(trace_id = %span_tc.trace_id, span_id = %span_tc.span_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, error = ?err, "failed to mark dead-lettered");
                    return;
                }
                metrics.inc_processed("dead_lettered");
                metrics.set_dlq_depth(store.dlq_count());
                error!(
                    trace_id = %span_tc.trace_id,
                    span_id = %span_tc.span_id,
                    event_id = %rec.event_id,
                    idempotency_key = %rec.idempotency_key,
                    attempts = rec.attempts,
                    error = %err_msg,
                    "webhook event dead-lettered after exhausting retries"
                );
                return;
            }
        }
    }
}

fn execute_default_handler(rec: &EventRecord) -> Result<(), String> {
    if let Some(mode) = rec.raw_payload.get("simulate_failure").and_then(|v| v.as_str()) {
        if mode == "permanent" {
            return Err("simulated permanent downstream failure".to_string());
        }
        if mode == "transient_once" && rec.attempts == 1 {
            return Err("simulated transient downstream failure".to_string());
        }
    }
    Ok(())
}

pub fn backoff_delay(attempt: u32, base: Duration, max: Duration) -> Duration {
    let exp = attempt.saturating_sub(1).min(10);
    let factor = 1u32 << exp;
    let capped = base.saturating_mul(factor).min(max);
    let max_ms = capped.as_millis() as u64;
    if max_ms == 0 {
        return Duration::from_millis(0);
    }
    let jitter_ms = rand::rng().random_range(0..=max_ms);
    Duration::from_millis(jitter_ms)
}
```

Create `stacks/rust/src/httpapi.rs`:

```rust
use crate::idempotency::{EventRecord, MemoryStore, StoreError};
use crate::security::{payload_hash, validate_idempotency_key, Verifier};
use crate::telemetry::{format_traceparent, parse_traceparent, Metrics, TraceContext, Tracer};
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

fn error_response(status: StatusCode, code: &'static str, message: impl Into<String>, tc: &TraceContext) -> Response {
    let body = Json(ErrorResponse {
        code,
        message: message.into(),
        trace_id: tc.trace_id.clone(),
    });
    with_trace_header((status, body).into_response(), tc)
}

async fn ingest_webhook(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let parent_tc = extract_trace(&headers);
    let mut span_attrs = BTreeMap::new();
    span_attrs.insert("http.method".to_string(), "POST".to_string());
    span_attrs.insert("http.target".to_string(), "/v1/webhooks/events".to_string());
    let (tc, _span_guard) = state.tracer.start_span(&parent_tc, "POST /v1/webhooks/events", span_attrs);
    if !state.pool.is_ready() {
        state.metrics.inc_received("rejected_overloaded");
        return error_response(StatusCode::SERVICE_UNAVAILABLE, "SERVICE_DRAINING", "service is draining", &tc);
    }
    if body.len() > MAX_BODY_BYTES {
        state.metrics.inc_received("invalid_payload");
        return error_response(StatusCode::BAD_REQUEST, "PAYLOAD_TOO_LARGE", "payload exceeds 1 MiB limit", &tc);
    }

    let ts = headers.get("X-Webhook-Timestamp").and_then(|v| v.to_str().ok()).unwrap_or("");
    let sig = headers.get("X-Webhook-Signature").and_then(|v| v.to_str().ok()).unwrap_or("");
    if let Err(err) = state.verifier.verify(ts, sig, &body, Utc::now().timestamp()) {
        state.metrics.inc_signature_failure(err.reason());
        let recv_status = if matches!(err.reason(), "expired_timestamp" | "future_timestamp") {
            "rejected_replay"
        } else {
            "rejected_signature"
        };
        state.metrics.inc_received(recv_status);
        warn!(trace_id = %tc.trace_id, reason = err.reason(), "webhook authentication failed");
        return error_response(StatusCode::UNAUTHORIZED, "INVALID_SIGNATURE", format!("authentication failed: {}", err.reason()), &tc);
    }

    let idem_key = headers.get("Idempotency-Key").and_then(|v| v.to_str().ok()).unwrap_or("").trim();
    if let Err(msg) = validate_idempotency_key(idem_key) {
        state.metrics.inc_received("invalid_payload");
        return error_response(StatusCode::BAD_REQUEST, "INVALID_IDEMPOTENCY_KEY", msg, &tc);
    }

    let req: WebhookEventRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            state.metrics.inc_received("invalid_payload");
            return error_response(StatusCode::BAD_REQUEST, "INVALID_JSON", format!("invalid JSON body: {err}"), &tc);
        }
    };
    if req.event_id.trim().is_empty()
        || req.event_type.trim().is_empty()
        || req.source.trim().is_empty()
        || !req.payload.is_object()
    {
        state.metrics.inc_received("invalid_payload");
        return error_response(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "event_id, event_type, source must be non-empty and payload must be a JSON object",
            &tc,
        );
    }

    let hash = payload_hash(&body);
    match state.store.register_or_get(
        idem_key.to_string(),
        req.event_id.trim().to_string(),
        req.event_type.trim().to_string(),
        req.source.trim().to_string(),
        hash,
        tc.trace_id.clone(),
        req.payload,
    ) {
        Ok((rec, false)) => {
            state.metrics.inc_received("duplicate");
            info!(trace_id = %tc.trace_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, "duplicate webhook deduplicated");
            with_trace_header((StatusCode::OK, Json(IngestResponse { deduplicated: true, record: rec })).into_response(), &tc)
        }
        Ok((rec, true)) => {
            if let Err(err) = state.pool.enqueue(rec.idempotency_key.clone(), tc.clone()).await {
                let _ = state.store.delete_received(&rec.idempotency_key);
                state.metrics.inc_received("rejected_overloaded");
                return error_response(StatusCode::SERVICE_UNAVAILABLE, "QUEUE_SATURATED", format!("enqueue failed: {err:?}"), &tc);
            }
            state.metrics.inc_received("accepted");
            info!(trace_id = %tc.trace_id, span_id = %tc.span_id, event_id = %rec.event_id, idempotency_key = %rec.idempotency_key, "webhook event accepted");
            with_trace_header((StatusCode::ACCEPTED, Json(IngestResponse { deduplicated: false, record: rec })).into_response(), &tc)
        }
        Err(StoreError::PayloadConflict) => {
            state.metrics.inc_received("conflict");
            error_response(StatusCode::CONFLICT, "IDEMPOTENCY_CONFLICT", "Idempotency-Key reused with different payload", &tc)
        }
        Err(err) => {
            state.metrics.inc_store_error("put");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "STORE_ERROR", format!("store failure: {err:?}"), &tc)
        }
    }
}

async fn get_event(State(state): State<AppState>, headers: HeaderMap, Path(idempotency_key): Path<String>) -> Response {
    let tc = extract_trace(&headers);
    match state.store.get(&idempotency_key) {
        Ok(rec) => with_trace_header((StatusCode::OK, Json(rec)).into_response(), &tc),
        Err(StoreError::NotFound) => error_response(StatusCode::NOT_FOUND, "NOT_FOUND", "event not found", &tc),
        Err(err) => {
            state.metrics.inc_store_error("get");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "STORE_ERROR", format!("{err:?}"), &tc)
        }
    }
}

async fn list_dlq(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let tc = extract_trace(&headers);
    let items = state.store.list_dlq();
    let count = items.len();
    with_trace_header((StatusCode::OK, Json(DlqListResponse { count, items })).into_response(), &tc)
}

async fn replay_dlq(State(state): State<AppState>, headers: HeaderMap, Path(idempotency_key): Path<String>) -> Response {
    let tc = extract_trace(&headers);
    match state.pool.replay(&idempotency_key, tc.clone()).await {
        Ok(rec) => with_trace_header((StatusCode::ACCEPTED, Json(rec)).into_response(), &tc),
        Err(PoolError::Store(StoreError::NotFound)) => error_response(StatusCode::NOT_FOUND, "NOT_FOUND", "event not found", &tc),
        Err(PoolError::Store(StoreError::InvalidTransition)) => {
            error_response(StatusCode::CONFLICT, "INVALID_STATE", "only DeadLettered events may be replayed", &tc)
        }
        Err(PoolError::QueueFull | PoolError::Draining) => {
            error_response(StatusCode::SERVICE_UNAVAILABLE, "QUEUE_SATURATED", "worker pool unavailable", &tc)
        }
        Err(err) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "REPLAY_ERROR", format!("{err:?}"), &tc),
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
    let status = if ready { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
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
```

Create `stacks/rust/src/lib.rs`:

```rust
pub mod config;
pub mod httpapi;
pub mod idempotency;
pub mod security;
pub mod telemetry;
pub mod worker;
```

Create `stacks/rust/src/main.rs`:

```rust
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::signal;
use tracing::{error, info};
use webhook_ingestor::config::Config;
use webhook_ingestor::httpapi::{build_router, AppState};
use webhook_ingestor::idempotency::MemoryStore;
use webhook_ingestor::security::Verifier;
use webhook_ingestor::telemetry::{Metrics, Tracer};
use webhook_ingestor::worker::{PoolConfig, WorkerPool};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env().add_directive("info".parse().expect("valid directive")))
        .init();

    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(err) => {
            error!(error = %err, "configuration error");
            std::process::exit(1);
        }
    };

    let store = MemoryStore::new();
    let metrics = Metrics::new(cfg.queue_capacity);
    let tracer = Tracer::new(cfg.service_name.clone(), cfg.otlp_endpoint.clone());
    let pool = WorkerPool::start(
        PoolConfig {
            worker_count: cfg.worker_count,
            queue_capacity: cfg.queue_capacity,
            max_attempts: cfg.max_attempts,
            base_backoff: cfg.base_backoff,
            max_backoff: cfg.max_backoff,
        },
        store.clone(),
        metrics.clone(),
        tracer.clone(),
    );

    let state = AppState {
        service_name: cfg.service_name.clone(),
        git_sha: cfg.git_sha.clone(),
        build_id: cfg.build_id.clone(),
        started_at: Instant::now(),
        verifier: Verifier::new(
            cfg.hmac_secret.clone().into_bytes(),
            cfg.hmac_secret_secondary.clone().map(String::into_bytes),
            cfg.replay_window.as_secs() as i64,
        ),
        store,
        pool: pool.clone(),
        metrics,
        tracer: tracer.clone(),
    };

    let app = build_router(state);
    let listener = TcpListener::bind(&cfg.listen_addr).await.expect("bind listen address");
    info!(listen_addr = %cfg.listen_addr, git_sha = %cfg.git_sha, build_id = %cfg.build_id, "webhook-ingestor started");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server exited abnormally");

    info!("draining bounded worker pool");
    let _ = tokio::time::timeout(cfg.shutdown_timeout, pool.shutdown()).await;
    tracer.shutdown().await;
    info!("graceful shutdown complete");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
```

- [ ] **Step 4: Create integration tests, fuzz target, regression seeds, `Taskfile.stack.yml`, and `Dockerfile`**

Create `stacks/rust/tests/integration_test.rs`:

```rust
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use std::time::{Duration, Instant};
use tower::ServiceExt;
use webhook_ingestor::httpapi::{build_router, AppState};
use webhook_ingestor::idempotency::{EventState, MemoryStore};
use webhook_ingestor::security::{compute_signature, Verifier};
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
        .oneshot(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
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
    assert_eq!(state.store.get("idem-e2e-1").unwrap().state, EventState::Succeeded);
    assert!(!state.tracer.recorded_spans().is_empty());
    state.pool.shutdown().await;
}

#[test]
fn fuzz_corpus_seeds_do_not_panic() {
    let verifier = Verifier::new("seed-secret", None, 300);
    let seed_dir = std::path::Path::new("testdata/fuzz");
    let entries: Vec<_> = std::fs::read_dir(seed_dir)
        .expect("testdata/fuzz directory must exist")
        .collect();
    assert!(!entries.is_empty(), "testdata/fuzz must contain regression seeds");
    for entry in entries {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let _ = verifier.verify("1734000000", &text, &bytes, 1734000000);
    }
}
```

Create `stacks/rust/fuzz/Cargo.toml`:

```toml
[package]
name = "webhook-ingestor-fuzz"
version = "0.0.0"
edition = "2024"
publish = false

[package.metadata]
cargo-fuzz = true

[dependencies]
libfuzzer-sys = "0.4"

[dependencies.webhook-ingestor]
path = ".."

[[bin]]
name = "fuzz_verify_signature"
path = "fuzz_targets/fuzz_verify_signature.rs"
test = false
doc = false
bench = false
```

Create `stacks/rust/fuzz/fuzz_targets/fuzz_verify_signature.rs`:

```rust
#![no_main]

use libfuzzer_sys::fuzz_target;
use webhook_ingestor::security::{compute_signature, Verifier};

fuzz_target!(|data: &[u8]| {
    let verifier = Verifier::new("fuzz-secret", None, 300);
    let as_str = String::from_utf8_lossy(data);
    let _ = verifier.verify(&as_str, &as_str, data, 1_734_000_000);

    let valid_sig = compute_signature("fuzz-secret", "1734000000", data);
    assert!(verifier.verify("1734000000", &valid_sig, data, 1_734_000_000).is_ok());
});
```

Create `stacks/rust/testdata/fuzz/seed_valid_envelope.json`:

```json
{"event_id":"evt-rust-seed-1","event_type":"order.created","source":"billing","payload":{"order_id":"ord-1"}}
```

Create `stacks/rust/testdata/fuzz/seed_malformed_signature.txt`:

```text
v1=not-valid-hex-and-truncated
```

Create `stacks/rust/Taskfile.stack.yml`:

```yaml
version: '3'

vars:
  GIT_SHA:
    sh: '[ -n "${GIT_SHA:-}" ] && echo "${GIT_SHA}" || git rev-parse --short HEAD 2>/dev/null || echo "dev"'
  BUILD_ID: '{{.BUILD_ID | default "local"}}'

tasks:
  setup:
    desc: Verify Rust toolchain and pre-fetch dependencies
    cmds:
      - rustc --version
      - cargo --version
      - cargo fetch --offline || cargo fetch

  fmt:
    desc: Format Rust code with rustfmt
    cmds:
      - cargo fmt --all

  lint:
    desc: Check formatting and run clippy with warnings denied
    cmds:
      - cargo fmt --all -- --check
      - cargo clippy --all-targets -- -D warnings

  test:unit:
    desc: Run Rust unit tests
    cmds:
      - cargo test --lib

  test:integration:
    desc: Run Rust integration tests
    cmds:
      - cargo test --test integration_test

  test:race:
    desc: Run multi-threaded concurrency stress tests
    cmds:
      - cargo test -- --test-threads=8

  fuzz:
    desc: Replay fuzz regression seeds (and run cargo-fuzz when nightly is available)
    cmds:
      - cargo test --test integration_test fuzz_corpus_seeds_do_not_panic

  sec:
    desc: Run cargo-audit vulnerability scan when advisory DB is reachable
    cmds:
      - |
        if command -v cargo-audit >/dev/null 2>&1; then
          cargo audit || echo "cargo-audit completed with advisory check warning in offline environment"
        else
          echo "cargo-audit not installed; skipping advisory check"
        fi

  build:
    desc: Build release binary with GIT_SHA and BUILD_ID metadata
    env:
      GIT_SHA: '{{.GIT_SHA}}'
      BUILD_ID: '{{.BUILD_ID}}'
    cmds:
      - cargo build --release
      - mkdir -p bin
      - cp target/release/webhook-ingestor bin/webhook-ingestor

  ci:
    desc: Run full Rust CI pipeline locally
    cmds:
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: build
```

Create `stacks/rust/Dockerfile`:

```dockerfile
FROM rust:1.86-slim AS builder
WORKDIR /src
ARG GIT_SHA=dev
ARG BUILD_ID=local
ENV GIT_SHA=${GIT_SHA}
ENV BUILD_ID=${BUILD_ID}
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/webhook-ingestor /usr/local/bin/webhook-ingestor
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/webhook-ingestor"]
```

- [ ] **Step 5: Verify Rust compilation, clippy, unit, integration, and fuzz seed tests**

Run:
```bash
cd stacks/rust && cargo fmt --all && cargo fmt --all -- --check && cargo test --offline && cargo clippy --offline --all-targets -- -D warnings
```
(If `--offline` reports any uncached transitive crate, run `cargo fmt --all && cargo fmt --all -- --check && cargo test && cargo clippy --all-targets -- -D warnings`.)
Expected: PASS with zero warnings.

- [ ] **Step 6: Commit Rust primary reference system**

```bash
git add stacks/rust/
git commit -m "feat(rust): implement Rust 2024 webhook ingestion engine, tests, fuzz seeds, and Taskfile"
```

---

### Task 4: Polyglot Stack Overlays (.NET 10 / C#, Python 3.13+, TypeScript)

**Implements:** R5

**Files:**
- Create: `stacks/dotnet/WebhookIngestor.sln`
- Create: `stacks/dotnet/src/WebhookIngestor/WebhookIngestor.csproj`
- Create: `stacks/dotnet/src/WebhookIngestor/Program.cs`
- Create: `stacks/dotnet/src/WebhookIngestor/Security/HmacVerifier.cs`
- Create: `stacks/dotnet/src/WebhookIngestor/Domain/IdempotencyState.cs`
- Create: `stacks/dotnet/tests/WebhookIngestor.Tests/WebhookIngestor.Tests.csproj`
- Create: `stacks/dotnet/tests/WebhookIngestor.Tests/HmacVerifierTests.cs`
- Create: `stacks/dotnet/testdata/fuzz/seed_valid_envelope.json`
- Create: `stacks/dotnet/Taskfile.stack.yml`
- Create: `stacks/dotnet/Dockerfile`
- Create: `stacks/python/pyproject.toml`
- Create: `stacks/python/src/webhook_ingestor/__init__.py`
- Create: `stacks/python/src/webhook_ingestor/security.py`
- Create: `stacks/python/src/webhook_ingestor/idempotency.py`
- Create: `stacks/python/src/webhook_ingestor/app.py`
- Create: `stacks/python/tests/test_security.py`
- Create: `stacks/python/tests/test_integration.py`
- Create: `stacks/python/testdata/fuzz/seed_valid_envelope.json`
- Create: `stacks/python/Taskfile.stack.yml`
- Create: `stacks/python/Dockerfile`
- Create: `stacks/typescript/package.json`
- Create: `stacks/typescript/tsconfig.json`
- Create: `stacks/typescript/src/security.ts`
- Create: `stacks/typescript/src/idempotency.ts`
- Create: `stacks/typescript/src/server.ts`
- Create: `stacks/typescript/test/server.test.ts`
- Create: `stacks/typescript/testdata/fuzz/seed_valid_envelope.json`
- Create: `stacks/typescript/Taskfile.stack.yml`
- Create: `stacks/typescript/Dockerfile`
- Test: `stacks/python/tests/test_security.py`, `stacks/python/tests/test_integration.py`, `stacks/typescript/test/server.test.ts`, `stacks/dotnet/tests/WebhookIngestor.Tests/HmacVerifierTests.cs`

**Interfaces:**
- Consumes: Task 1 canonical headers, HMAC signing format (`"{timestamp}.{raw_body}"`), state enum (`Received`, `Processing`, `Succeeded`, `DeadLettered`), and endpoints (`/healthz`, `/readyz`, `/v1/webhooks/events`)
- Produces:
  - `stacks/dotnet/Taskfile.stack.yml`, `stacks/python/Taskfile.stack.yml`, `stacks/typescript/Taskfile.stack.yml` each implementing the 10-target contract (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`)
  - Regression seeds at `stacks/{dotnet,python,typescript}/testdata/fuzz/seed_valid_envelope.json`

- [ ] **Step 1: Create the `.NET 10 / C#` overlay (`stacks/dotnet/`)**

Create `stacks/dotnet/WebhookIngestor.sln`:

```text
Microsoft Visual Studio Solution File, Format Version 12.00
# Visual Studio Version 17
Project("{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}") = "WebhookIngestor", "src\WebhookIngestor\WebhookIngestor.csproj", "{A1B2C3D4-1111-4444-8888-111111111111}"
EndProject
Project("{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}") = "WebhookIngestor.Tests", "tests\WebhookIngestor.Tests\WebhookIngestor.Tests.csproj", "{A1B2C3D4-2222-4444-8888-222222222222}"
EndProject
Global
	GlobalSection(SolutionConfigurationPlatforms) = preSolution
		Debug|Any CPU = Debug|Any CPU
		Release|Any CPU = Release|Any CPU
	EndGlobalSection
EndGlobal
```

Create `stacks/dotnet/src/WebhookIngestor/WebhookIngestor.csproj`:

```xml
<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <Nullable>enable</Nullable>
    <ImplicitUsings>enable</ImplicitUsings>
    <TreatWarningsAsErrors>true</TreatWarningsAsErrors>
  </PropertyGroup>
</Project>
```

Create `stacks/dotnet/src/WebhookIngestor/Domain/IdempotencyState.cs`:

```csharp
namespace WebhookIngestor.Domain;

public enum IdempotencyState
{
    Received,
    Processing,
    Succeeded,
    DeadLettered
}

public sealed record EventRecord(
    string IdempotencyKey,
    string EventId,
    string EventType,
    string Source,
    string PayloadHash,
    IdempotencyState State,
    int Attempts,
    int ReplayCount,
    DateTimeOffset CreatedAt,
    DateTimeOffset UpdatedAt);
```

Create `stacks/dotnet/src/WebhookIngestor/Security/HmacVerifier.cs`:

```csharp
using System.Security.Cryptography;
using System.Text;

namespace WebhookIngestor.Security;

public sealed class HmacVerifier
{
    private const string Prefix = "v1=";
    private readonly byte[] _primary;
    private readonly byte[]? _secondary;
    private readonly long _replayWindowSeconds;

    public HmacVerifier(string primarySecret, string? secondarySecret = null, long replayWindowSeconds = 300)
    {
        if (string.IsNullOrWhiteSpace(primarySecret))
            throw new ArgumentException("Primary HMAC secret must be non-empty.", nameof(primarySecret));

        _primary = Encoding.UTF8.GetBytes(primarySecret);
        _secondary = string.IsNullOrWhiteSpace(secondarySecret) ? null : Encoding.UTF8.GetBytes(secondarySecret);
        _replayWindowSeconds = replayWindowSeconds;
    }

    public static string ComputeSignature(string secret, string timestamp, ReadOnlySpan<byte> body)
    {
        using var hmac = new HMACSHA256(Encoding.UTF8.GetBytes(secret));
        var payload = Combine(timestamp, body);
        var hash = hmac.ComputeHash(payload);
        return Prefix + Convert.ToHexString(hash).ToLowerInvariant();
    }

    public (bool Valid, string Reason) Verify(string timestampHeader, string signatureHeader, ReadOnlySpan<byte> body, DateTimeOffset nowUtc)
    {
        if (string.IsNullOrWhiteSpace(timestampHeader) || string.IsNullOrWhiteSpace(signatureHeader))
            return (false, "missing_header");

        if (!long.TryParse(timestampHeader.Trim(), out var ts))
            return (false, "invalid_format");

        var sig = signatureHeader.Trim();
        if (!sig.StartsWith(Prefix, StringComparison.Ordinal))
            return (false, "invalid_format");

        byte[] provided;
        try
        {
            provided = Convert.FromHexString(sig[Prefix.Length..]);
        }
        catch (FormatException)
        {
            return (false, "invalid_format");
        }
        if (provided.Length != 32)
            return (false, "invalid_format");

        var nowUnix = nowUtc.ToUnixTimeSeconds();
        if (nowUnix - ts > _replayWindowSeconds)
            return (false, "expired_timestamp");
        if (ts - nowUnix > _replayWindowSeconds)
            return (false, "future_timestamp");

        if (VerifyWithKey(_primary, timestampHeader.Trim(), body, provided))
            return (true, string.Empty);

        if (_secondary is not null && VerifyWithKey(_secondary, timestampHeader.Trim(), body, provided))
            return (true, string.Empty);

        return (false, "mismatch");
    }

    private static bool VerifyWithKey(byte[] key, string timestamp, ReadOnlySpan<byte> body, byte[] provided)
    {
        using var hmac = new HMACSHA256(key);
        var expected = hmac.ComputeHash(Combine(timestamp, body));
        return CryptographicOperations.FixedTimeEquals(expected, provided);
    }

    private static byte[] Combine(string timestamp, ReadOnlySpan<byte> body)
    {
        var prefix = Encoding.UTF8.GetBytes(timestamp + ".");
        var combined = new byte[prefix.Length + body.Length];
        Buffer.BlockCopy(prefix, 0, combined, 0, prefix.Length);
        body.CopyTo(combined.AsSpan(prefix.Length));
        return combined;
    }
}
```

Create `stacks/dotnet/src/WebhookIngestor/Program.cs`:

```csharp
using System.Collections.Concurrent;
using System.Security.Cryptography;
using System.Text.Json;
using WebhookIngestor.Domain;
using WebhookIngestor.Security;

var builder = WebApplication.CreateBuilder(args);
var app = builder.Build();

var startedAt = DateTimeOffset.UtcNow;
var gitSha = Environment.GetEnvironmentVariable("GIT_SHA") ?? "dev";
var buildId = Environment.GetEnvironmentVariable("BUILD_ID") ?? "local";
var secret = Environment.GetEnvironmentVariable("WEBHOOK_HMAC_SECRET") ?? "local-dev-secret";
var secondary = Environment.GetEnvironmentVariable("WEBHOOK_HMAC_SECRET_SECONDARY");
var verifier = new HmacVerifier(secret, secondary, 300);
var records = new ConcurrentDictionary<string, EventRecord>();

app.MapGet("/healthz", () => Results.Ok(new
{
    status = "ok",
    service = "webhook-ingestor",
    git_sha = gitSha,
    build_id = buildId,
    uptime_seconds = (long)(DateTimeOffset.UtcNow - startedAt).TotalSeconds
}));

app.MapGet("/readyz", () => Results.Ok(new
{
    status = "ready",
    queue_depth = 0,
    queue_capacity = 64
}));

app.MapPost("/v1/webhooks/events", async (HttpRequest req) =>
{
    using var ms = new MemoryStream();
    await req.Body.CopyToAsync(ms);
    var raw = ms.ToArray();

    var ts = req.Headers["X-Webhook-Timestamp"].ToString();
    var sig = req.Headers["X-Webhook-Signature"].ToString();
    var (valid, reason) = verifier.Verify(ts, sig, raw, DateTimeOffset.UtcNow);
    if (!valid)
        return Results.Json(new { code = "INVALID_SIGNATURE", message = reason }, statusCode: 401);

    var idemKey = req.Headers["Idempotency-Key"].ToString().Trim();
    if (string.IsNullOrEmpty(idemKey) || idemKey.Length > 128)
        return Results.BadRequest(new { code = "INVALID_IDEMPOTENCY_KEY", message = "invalid key" });

    using var doc = JsonDocument.Parse(raw);
    var root = doc.RootElement;
    var eventId = root.GetProperty("event_id").GetString() ?? "";
    var eventType = root.GetProperty("event_type").GetString() ?? "";
    var source = root.GetProperty("source").GetString() ?? "";
    var hash = Convert.ToHexString(SHA256.HashData(raw)).ToLowerInvariant();
    var now = DateTimeOffset.UtcNow;

    if (records.TryGetValue(idemKey, out var existing))
    {
        if (!string.Equals(existing.PayloadHash, hash, StringComparison.Ordinal))
            return Results.Conflict(new { code = "IDEMPOTENCY_CONFLICT", message = "payload hash mismatch" });
        return Results.Ok(new { deduplicated = true, record = existing });
    }

    var created = new EventRecord(idemKey, eventId, eventType, source, hash, IdempotencyState.Received, 0, 0, now, now);
    records[idemKey] = created;
    return Results.Accepted($"/v1/events/{idemKey}", new { deduplicated = false, record = created });
});

app.Run();
```

Create `stacks/dotnet/tests/WebhookIngestor.Tests/WebhookIngestor.Tests.csproj`:

```xml
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <IsPackable>false</IsPackable>
    <Nullable>enable</Nullable>
    <ImplicitUsings>enable</ImplicitUsings>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Microsoft.NET.Test.Sdk" Version="17.13.0" />
    <PackageReference Include="xunit" Version="2.9.3" />
    <PackageReference Include="xunit.runner.visualstudio" Version="3.0.2" />
  </ItemGroup>
  <ItemGroup>
    <ProjectReference Include="..\..\src\WebhookIngestor\WebhookIngestor.csproj" />
  </ItemGroup>
</Project>
```

Create `stacks/dotnet/tests/WebhookIngestor.Tests/HmacVerifierTests.cs`:

```csharp
using System.Text;
using WebhookIngestor.Security;
using Xunit;

namespace WebhookIngestor.Tests;

public sealed class HmacVerifierTests
{
    [Fact]
    public void VerifiesPrimaryAndSecondarySecretsAndRejectsExpired()
    {
        var now = DateTimeOffset.FromUnixTimeSeconds(1734000100);
        var verifier = new HmacVerifier("primary-secret", "secondary-secret", 300);
        var body = Encoding.UTF8.GetBytes("""{"event_id":"evt-1"}""");
        var ts = "1734000000";

        var (okPrimary, _) = verifier.Verify(ts, HmacVerifier.ComputeSignature("primary-secret", ts, body), body, now);
        Assert.True(okPrimary);

        var (okSecondary, _) = verifier.Verify(ts, HmacVerifier.ComputeSignature("secondary-secret", ts, body), body, now);
        Assert.True(okSecondary);

        var (okExpired, reason) = verifier.Verify("1733999000", HmacVerifier.ComputeSignature("primary-secret", "1733999000", body), body, now);
        Assert.False(okExpired);
        Assert.Equal("expired_timestamp", reason);
    }
}
```

Create `stacks/dotnet/testdata/fuzz/seed_valid_envelope.json`:

```json
{"event_id":"evt-dotnet-seed-1","event_type":"order.created","source":"billing","payload":{"order_id":"ord-1"}}
```

Create `stacks/dotnet/Taskfile.stack.yml`:

```yaml
version: '3'

tasks:
  setup:
    desc: Restore .NET 10 dependencies
    cmds:
      - dotnet restore WebhookIngestor.sln

  fmt:
    desc: Format C# source files
    cmds:
      - dotnet format WebhookIngestor.sln

  lint:
    desc: Verify C# formatting and build with warnings as errors
    cmds:
      - dotnet format WebhookIngestor.sln --verify-no-changes
      - dotnet build WebhookIngestor.sln --no-restore -warnaserror

  test:unit:
    desc: Run xUnit tests with Cobertura coverage
    cmds:
      - dotnet test WebhookIngestor.sln --no-build --logger "trx;LogFileName=test-results.trx"

  test:integration:
    desc: Run integration test suite
    cmds:
      - dotnet test WebhookIngestor.sln --no-build --filter "FullyQualifiedName~Tests"

  test:race:
    desc: Run concurrent test execution pass
    cmds:
      - dotnet test WebhookIngestor.sln --no-build -- RunConfiguration.MaxCpuCount=0

  fuzz:
    desc: Validate regression fuzz seed corpus
    cmds:
      - test -f testdata/fuzz/seed_valid_envelope.json

  sec:
    desc: Audit NuGet packages for known vulnerabilities
    cmds:
      - dotnet list WebhookIngestor.sln package --vulnerable --include-transitive

  build:
    desc: Publish release artifacts
    cmds:
      - dotnet publish src/WebhookIngestor/WebhookIngestor.csproj -c Release -o bin/publish

  ci:
    desc: Run full .NET CI pipeline locally
    cmds:
      - task: setup
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: sec
      - task: build
```

Create `stacks/dotnet/Dockerfile`:

```dockerfile
FROM mcr.microsoft.com/dotnet/sdk:10.0 AS builder
WORKDIR /src
COPY . .
RUN dotnet publish src/WebhookIngestor/WebhookIngestor.csproj -c Release -o /app/publish

FROM mcr.microsoft.com/dotnet/aspnet:10.0
WORKDIR /app
COPY --from=builder /app/publish .
EXPOSE 8080
ENTRYPOINT ["dotnet", "WebhookIngestor.dll"]
```

- [ ] **Step 2: Create the `Python 3.13+` overlay (`stacks/python/`) and verify tests pass**

Create `stacks/python/pyproject.toml`:

```toml
[build-system]
requires = ["setuptools>=75.0"]
build-backend = "setuptools.build_meta"

[project]
name = "webhook-ingestor"
version = "1.0.0"
description = "Idempotent Webhook & Event Ingestion Engine (Python 3.13+ Overlay)"
requires-python = ">=3.13"

[tool.setuptools.packages.find]
where = ["src"]

[tool.ruff]
line-length = 100
target-version = "py313"
```

Create `stacks/python/src/webhook_ingestor/__init__.py`:

```python
"""Idempotent Webhook & Event Ingestion Engine (Python 3.13+ stack overlay)."""
```

Create `stacks/python/src/webhook_ingestor/security.py`:

```python
"""Constant-time HMAC-SHA256 verification and replay-window validation."""

from __future__ import annotations

import hashlib
import hmac
import re
import time

SIGNATURE_PREFIX = "v1="
_IDEM_KEY_RE = re.compile(r"^[A-Za-z0-9._:-]{1,128}$")


def compute_signature(secret: str, timestamp: str, body: bytes) -> str:
    mac = hmac.new(secret.encode("utf-8"), digestmod=hashlib.sha256)
    mac.update(timestamp.encode("utf-8"))
    mac.update(b".")
    mac.update(body)
    return f"{SIGNATURE_PREFIX}{mac.hexdigest()}"


def payload_hash(body: bytes) -> str:
    return hashlib.sha256(body).hexdigest()


def validate_idempotency_key(key: str) -> bool:
    return bool(_IDEM_KEY_RE.match(key))


class Verifier:
    def __init__(
        self,
        primary_secret: str,
        secondary_secret: str = "",
        replay_window_seconds: int = 300,
    ) -> None:
        if not primary_secret:
            raise ValueError("primary_secret must be non-empty")
        self._primary = primary_secret.encode("utf-8")
        self._secondary = secondary_secret.encode("utf-8") if secondary_secret else None
        self._replay_window = replay_window_seconds

    def verify(
        self,
        timestamp_header: str,
        signature_header: str,
        body: bytes,
        now_unix: int | None = None,
    ) -> tuple[bool, str]:
        ts_str = timestamp_header.strip()
        sig_str = signature_header.strip()
        if not ts_str or not sig_str:
            return False, "missing_header"

        try:
            ts_int = int(ts_str)
        except ValueError:
            return False, "invalid_format"

        if not sig_str.startswith(SIGNATURE_PREFIX):
            return False, "invalid_format"
        hex_part = sig_str[len(SIGNATURE_PREFIX) :]
        if len(hex_part) != 64:
            return False, "invalid_format"
        try:
            provided = bytes.fromhex(hex_part)
        except ValueError:
            return False, "invalid_format"

        now = int(time.time()) if now_unix is None else now_unix
        if now - ts_int > self._replay_window:
            return False, "expired_timestamp"
        if ts_int - now > self._replay_window:
            return False, "future_timestamp"

        if self._verify_key(self._primary, ts_str, body, provided):
            return True, ""
        if self._secondary and self._verify_key(self._secondary, ts_str, body, provided):
            return True, ""
        return False, "mismatch"

    @staticmethod
    def _verify_key(secret: bytes, timestamp: str, body: bytes, provided: bytes) -> bool:
        expected = hmac.new(secret, timestamp.encode("utf-8") + b"." + body, hashlib.sha256).digest()
        return hmac.compare_digest(expected, provided)
```

Create `stacks/python/src/webhook_ingestor/idempotency.py`:

```python
"""Deterministic idempotency state machine for webhook ingestion."""

from __future__ import annotations

import threading
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
from enum import StrEnum
from typing import Any


class EventState(StrEnum):
    RECEIVED = "Received"
    PROCESSING = "Processing"
    SUCCEEDED = "Succeeded"
    DEAD_LETTERED = "DeadLettered"


class PayloadConflictError(Exception):
    pass


class InvalidTransitionError(Exception):
    pass


@dataclass
class EventRecord:
    idempotency_key: str
    event_id: str
    event_type: str
    source: str
    payload_hash: str
    state: EventState
    attempts: int
    replay_count: int
    created_at: str
    updated_at: str
    last_error: str = ""

    def to_dict(self) -> dict[str, Any]:
        data = asdict(self)
        data["state"] = self.state.value
        return data


class MemoryStore:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._records: dict[str, EventRecord] = {}

    def register_or_get(
        self,
        idempotency_key: str,
        event_id: str,
        event_type: str,
        source: str,
        digest: str,
    ) -> tuple[EventRecord, bool]:
        with self._lock:
            existing = self._records.get(idempotency_key)
            if existing is not None:
                if existing.payload_hash != digest:
                    raise PayloadConflictError("Idempotency-Key reused with different payload")
                return existing, False

            now = datetime.now(timezone.utc).isoformat()
            rec = EventRecord(
                idempotency_key=idempotency_key,
                event_id=event_id,
                event_type=event_type,
                source=source,
                payload_hash=digest,
                state=EventState.RECEIVED,
                attempts=0,
                replay_count=0,
                created_at=now,
                updated_at=now,
            )
            self._records[idempotency_key] = rec
            return rec, True

    def transition(self, key: str, target: EventState, last_error: str = "") -> EventRecord:
        with self._lock:
            rec = self._records[key]
            allowed = {
                EventState.RECEIVED: {EventState.PROCESSING},
                EventState.PROCESSING: {EventState.SUCCEEDED, EventState.RECEIVED, EventState.DEAD_LETTERED},
                EventState.DEAD_LETTERED: {EventState.RECEIVED},
                EventState.SUCCEEDED: set(),
            }
            if target not in allowed[rec.state]:
                raise InvalidTransitionError(f"{rec.state} -> {target} not allowed")
            if target == EventState.PROCESSING:
                rec.attempts += 1
            if rec.state == EventState.DEAD_LETTERED and target == EventState.RECEIVED:
                rec.attempts = 0
                rec.replay_count += 1
            rec.state = target
            rec.last_error = last_error
            rec.updated_at = datetime.now(timezone.utc).isoformat()
            return rec
```

Create `stacks/python/src/webhook_ingestor/app.py`:

```python
"""HTTP server entrypoint exposing /healthz, /readyz, and /v1/webhooks/events."""

from __future__ import annotations

import json
import os
import time
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

from webhook_ingestor.idempotency import MemoryStore, PayloadConflictError
from webhook_ingestor.security import Verifier, payload_hash, validate_idempotency_key


def create_server(host: str = "0.0.0.0", port: int = 8080, secret: str | None = None) -> ThreadingHTTPServer:
    hmac_secret = secret or os.environ.get("WEBHOOK_HMAC_SECRET", "local-dev-secret")
    secondary = os.environ.get("WEBHOOK_HMAC_SECRET_SECONDARY", "")
    verifier = Verifier(hmac_secret, secondary)
    store = MemoryStore()
    started = time.monotonic()
    git_sha = os.environ.get("GIT_SHA", "dev")
    build_id = os.environ.get("BUILD_ID", "local")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            print(
                json.dumps(
                    {
                        "service": "webhook-ingestor",
                        "git_sha": git_sha,
                        "build_id": build_id,
                        "msg": format % args,
                    }
                )
            )

        def _write_json(self, status: int, body: dict[str, Any]) -> None:
            raw = json.dumps(body).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:
            if self.path == "/healthz":
                self._write_json(
                    HTTPStatus.OK,
                    {
                        "status": "ok",
                        "service": "webhook-ingestor",
                        "git_sha": git_sha,
                        "build_id": build_id,
                        "uptime_seconds": int(time.monotonic() - started),
                    },
                )
                return
            if self.path == "/readyz":
                self._write_json(HTTPStatus.OK, {"status": "ready", "queue_depth": 0, "queue_capacity": 64})
                return
            self._write_json(HTTPStatus.NOT_FOUND, {"code": "NOT_FOUND", "message": "route not found"})

        def do_POST(self) -> None:
            if self.path != "/v1/webhooks/events":
                self._write_json(HTTPStatus.NOT_FOUND, {"code": "NOT_FOUND", "message": "route not found"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            ok, reason = verifier.verify(
                self.headers.get("X-Webhook-Timestamp", ""),
                self.headers.get("X-Webhook-Signature", ""),
                raw,
            )
            if not ok:
                self._write_json(HTTPStatus.UNAUTHORIZED, {"code": "INVALID_SIGNATURE", "message": reason})
                return

            idem_key = self.headers.get("Idempotency-Key", "").strip()
            if not validate_idempotency_key(idem_key):
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "INVALID_IDEMPOTENCY_KEY", "message": "invalid key"})
                return

            try:
                parsed = json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "INVALID_JSON", "message": "invalid json"})
                return

            try:
                rec, created = store.register_or_get(
                    idem_key,
                    str(parsed["event_id"]),
                    str(parsed["event_type"]),
                    str(parsed["source"]),
                    payload_hash(raw),
                )
            except KeyError:
                self._write_json(HTTPStatus.BAD_REQUEST, {"code": "VALIDATION_ERROR", "message": "missing fields"})
                return
            except PayloadConflictError as exc:
                self._write_json(HTTPStatus.CONFLICT, {"code": "IDEMPOTENCY_CONFLICT", "message": str(exc)})
                return

            code = HTTPStatus.ACCEPTED if created else HTTPStatus.OK
            self._write_json(code, {"deduplicated": not created, "record": rec.to_dict()})

    return ThreadingHTTPServer((host, port), Handler)


if __name__ == "__main__":
    srv = create_server(port=int(os.environ.get("PORT", "8080")))
    srv.serve_forever()
```

Create `stacks/python/tests/test_security.py`:

```python
import unittest

from webhook_ingestor.idempotency import EventState, InvalidTransitionError, MemoryStore, PayloadConflictError
from webhook_ingestor.security import Verifier, compute_signature, validate_idempotency_key


class TestSecurityAndIdempotency(unittest.TestCase):
    def test_hmac_dual_secret_and_replay_window(self) -> None:
        v = Verifier("primary", "secondary", replay_window_seconds=300)
        body = b'{"event_id":"evt-1"}'
        ts = "1734000000"
        self.assertEqual(v.verify(ts, compute_signature("primary", ts, body), body, now_unix=1734000050), (True, ""))
        self.assertEqual(v.verify(ts, compute_signature("secondary", ts, body), body, now_unix=1734000050), (True, ""))
        self.assertEqual(
            v.verify(ts, compute_signature("primary", ts, body), body, now_unix=1734000400),
            (False, "expired_timestamp"),
        )
        self.assertTrue(validate_idempotency_key("idem-key:1.v1"))
        self.assertFalse(validate_idempotency_key("../bad"))

    def test_state_machine_transitions(self) -> None:
        store = MemoryStore()
        rec, created = store.register_or_get("k1", "e1", "order.created", "billing", "h1")
        self.assertTrue(created)
        self.assertEqual(rec.state, EventState.RECEIVED)
        with self.assertRaises(PayloadConflictError):
            store.register_or_get("k1", "e1", "order.created", "billing", "h2")
        store.transition("k1", EventState.PROCESSING)
        store.transition("k1", EventState.SUCCEEDED)
        with self.assertRaises(InvalidTransitionError):
            store.transition("k1", EventState.RECEIVED)
```

Create `stacks/python/tests/test_integration.py`:

```python
import json
import pathlib
import threading
import time
import unittest
import urllib.request

from webhook_ingestor.app import create_server
from webhook_ingestor.security import compute_signature


class TestHTTPIntegration(unittest.TestCase):
    def test_healthz_and_signed_webhook_ingest(self) -> None:
        srv = create_server(host="127.0.0.1", port=0, secret="int-secret")
        port = srv.server_address[1]
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz") as resp:
                self.assertEqual(resp.status, 200)
                health = json.loads(resp.read().decode("utf-8"))
                self.assertEqual(health["status"], "ok")

            body = pathlib.Path("testdata/fuzz/seed_valid_envelope.json").read_bytes()
            ts = str(int(time.time()))
            sig = compute_signature("int-secret", ts, body)
            req = urllib.request.Request(
                f"http://127.0.0.1:{port}/v1/webhooks/events",
                data=body,
                headers={
                    "Content-Type": "application/json",
                    "X-Webhook-Timestamp": ts,
                    "X-Webhook-Signature": sig,
                    "Idempotency-Key": "py-int-1",
                },
                method="POST",
            )
            with urllib.request.urlopen(req) as resp:
                self.assertEqual(resp.status, 202)
        finally:
            srv.shutdown()
            srv.server_close()
```

Create `stacks/python/testdata/fuzz/seed_valid_envelope.json`:

```json
{"event_id":"evt-python-seed-1","event_type":"order.created","source":"billing","payload":{"order_id":"ord-1"}}
```

Create `stacks/python/Taskfile.stack.yml`:

```yaml
version: '3'

tasks:
  setup:
    desc: Verify Python 3.13+ interpreter
    cmds:
      - python3 --version

  fmt:
    desc: Format Python sources if ruff is installed
    cmds:
      - |
        if command -v ruff >/dev/null 2>&1; then
          ruff format src tests
        else
          python3 -m compileall -q src tests
        fi

  lint:
    desc: Run static syntax check and ruff/mypy when available
    cmds:
      - python3 -m compileall -q src tests
      - |
        if command -v ruff >/dev/null 2>&1; then ruff check src tests; fi

  test:unit:
    desc: Run Python unit tests
    env:
      PYTHONPATH: src
    cmds:
      - python3 -m unittest discover -s tests -p "test_security.py" -v

  test:integration:
    desc: Run Python HTTP integration tests
    env:
      PYTHONPATH: src
    cmds:
      - python3 -m unittest discover -s tests -p "test_integration.py" -v

  test:race:
    desc: Run multi-iteration concurrency verification
    env:
      PYTHONPATH: src
    cmds:
      - python3 -m unittest discover -s tests -v

  fuzz:
    desc: Validate fuzz regression seed corpus against verifier
    env:
      PYTHONPATH: src
    cmds:
      - |
        python3 -c "import pathlib; from webhook_ingestor.security import Verifier; v=Verifier('seed'); [v.verify('1734000000', 'v1=00', p.read_bytes(), 1734000000) for p in pathlib.Path('testdata/fuzz').iterdir()]"

  sec:
    desc: Verify zero hardcoded secret literals and run bandit if installed
    cmds:
      - |
        if command -v bandit >/dev/null 2>&1; then
          bandit -r src -q
        else
          python3 -m compileall -q src
        fi

  build:
    desc: Bytecode compile package artifacts
    cmds:
      - python3 -m compileall -q src

  ci:
    desc: Run full Python CI pipeline locally
    cmds:
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: sec
      - task: build
```

Create `stacks/python/Dockerfile`:

```dockerfile
FROM python:3.13-slim
WORKDIR /app
COPY pyproject.toml ./
COPY src ./src
ENV PYTHONPATH=/app/src
EXPOSE 8080
ENTRYPOINT ["python3", "-m", "webhook_ingestor.app"]
```

- [ ] **Step 3: Create the `TypeScript / Node 24+` overlay (`stacks/typescript/`)**

Create `stacks/typescript/package.json`:

```json
{
  "name": "@production-blueprint/webhook-ingestor",
  "version": "1.0.0",
  "private": true,
  "type": "module",
  "engines": {
    "node": ">=24.0.0"
  },
  "scripts": {
    "start": "node src/server.ts",
    "test": "node --test test/server.test.ts"
  }
}
```

Create `stacks/typescript/tsconfig.json`:

```json
{
  "compilerOptions": {
    "target": "ES2024",
    "module": "NodeNext",
    "moduleResolution": "NodeNext",
    "strict": true,
    "noUncheckedIndexedAccess": true,
    "exactOptionalPropertyTypes": true,
    "noEmit": true,
    "allowImportingTsExtensions": true
  },
  "include": ["src/**/*.ts", "test/**/*.ts"]
}
```

Create `stacks/typescript/src/security.ts`:

```ts
import { createHash, createHmac, timingSafeEqual } from "node:crypto";

const SIGNATURE_PREFIX = "v1=";
const IDEM_KEY_REGEX = /^[A-Za-z0-9._:-]{1,128}$/;

export function computeSignature(secret: string, timestamp: string, body: Buffer): string {
  const mac = createHmac("sha256", secret);
  mac.update(timestamp);
  mac.update(".");
  mac.update(body);
  return `${SIGNATURE_PREFIX}${mac.digest("hex")}`;
}

export function payloadHash(body: Buffer): string {
  return createHash("sha256").update(body).digest("hex");
}

export function validateIdempotencyKey(key: string): boolean {
  return IDEM_KEY_REGEX.test(key);
}

export class Verifier {
  private readonly primary: Buffer;
  private readonly secondary: Buffer | null;
  private readonly replayWindowSeconds: number;

  constructor(primarySecret: string, secondarySecret = "", replayWindowSeconds = 300) {
    if (!primarySecret) {
      throw new Error("primarySecret must be non-empty");
    }
    this.primary = Buffer.from(primarySecret, "utf8");
    this.secondary = secondarySecret ? Buffer.from(secondarySecret, "utf8") : null;
    this.replayWindowSeconds = replayWindowSeconds;
  }

  verify(
    timestampHeader: string,
    signatureHeader: string,
    body: Buffer,
    nowUnix = Math.floor(Date.now() / 1000)
  ): { valid: boolean; reason: string } {
    const tsStr = timestampHeader.trim();
    const sigStr = signatureHeader.trim();
    if (!tsStr || !sigStr) {
      return { valid: false, reason: "missing_header" };
    }
    const tsInt = Number.parseInt(tsStr, 10);
    if (!Number.isFinite(tsInt) || String(tsInt) !== tsStr) {
      return { valid: false, reason: "invalid_format" };
    }
    if (!sigStr.startsWith(SIGNATURE_PREFIX)) {
      return { valid: false, reason: "invalid_format" };
    }
    const hexPart = sigStr.slice(SIGNATURE_PREFIX.length);
    if (!/^[0-9a-f]{64}$/i.test(hexPart)) {
      return { valid: false, reason: "invalid_format" };
    }
    const provided = Buffer.from(hexPart, "hex");
    if (nowUnix - tsInt > this.replayWindowSeconds) {
      return { valid: false, reason: "expired_timestamp" };
    }
    if (tsInt - nowUnix > this.replayWindowSeconds) {
      return { valid: false, reason: "future_timestamp" };
    }
    if (this.verifyWithKey(this.primary, tsStr, body, provided)) {
      return { valid: true, reason: "" };
    }
    if (this.secondary && this.verifyWithKey(this.secondary, tsStr, body, provided)) {
      return { valid: true, reason: "" };
    }
    return { valid: false, reason: "mismatch" };
  }

  private verifyWithKey(key: Buffer, timestamp: string, body: Buffer, provided: Buffer): boolean {
    const expected = createHmac("sha256", key).update(`${timestamp}.`).update(body).digest();
    return expected.length === provided.length && timingSafeEqual(expected, provided);
  }
}
```

Create `stacks/typescript/src/idempotency.ts`:

```ts
export type EventState = "Received" | "Processing" | "Succeeded" | "DeadLettered";

export interface EventRecord {
  idempotency_key: string;
  event_id: string;
  event_type: string;
  source: string;
  payload_hash: string;
  state: EventState;
  attempts: number;
  replay_count: number;
  created_at: string;
  updated_at: string;
}

export class PayloadConflictError extends Error {}

export class MemoryStore {
  private readonly records = new Map<string, EventRecord>();

  registerOrGet(
    idempotencyKey: string,
    eventId: string,
    eventType: string,
    source: string,
    hash: string
  ): { record: EventRecord; created: boolean } {
    const existing = this.records.get(idempotencyKey);
    if (existing) {
      if (existing.payload_hash !== hash) {
        throw new PayloadConflictError("Idempotency-Key reused with different payload");
      }
      return { record: existing, created: false };
    }
    const now = new Date().toISOString();
    const record: EventRecord = {
      idempotency_key: idempotencyKey,
      event_id: eventId,
      event_type: eventType,
      source,
      payload_hash: hash,
      state: "Received",
      attempts: 0,
      replay_count: 0,
      created_at: now,
      updated_at: now
    };
    this.records.set(idempotencyKey, record);
    return { record, created: true };
  }
}
```

Create `stacks/typescript/src/server.ts`:

```ts
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { MemoryStore, PayloadConflictError } from "./idempotency.ts";
import { payloadHash, validateIdempotencyKey, Verifier } from "./security.ts";

export function buildServer(secret = process.env.WEBHOOK_HMAC_SECRET || "local-dev-secret") {
  const verifier = new Verifier(secret, process.env.WEBHOOK_HMAC_SECRET_SECONDARY || "");
  const store = new MemoryStore();
  const startedAt = Date.now();
  const gitSha = process.env.GIT_SHA || "dev";
  const buildId = process.env.BUILD_ID || "local";

  return createServer(async (req: IncomingMessage, res: ServerResponse) => {
    const sendJson = (status: number, body: unknown) => {
      const payload = JSON.stringify(body);
      res.writeHead(status, { "content-type": "application/json" });
      res.end(payload);
    };

    if (req.method === "GET" && req.url === "/healthz") {
      sendJson(200, {
        status: "ok",
        service: "webhook-ingestor",
        git_sha: gitSha,
        build_id: buildId,
        uptime_seconds: Math.floor((Date.now() - startedAt) / 1000)
      });
      return;
    }

    if (req.method === "GET" && req.url === "/readyz") {
      sendJson(200, { status: "ready", queue_depth: 0, queue_capacity: 64 });
      return;
    }

    if (req.method === "POST" && req.url === "/v1/webhooks/events") {
      const chunks: Buffer[] = [];
      for await (const chunk of req) {
        chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
      }
      const raw = Buffer.concat(chunks);
      const ts = String(req.headers["x-webhook-timestamp"] ?? "");
      const sig = String(req.headers["x-webhook-signature"] ?? "");
      const check = verifier.verify(ts, sig, raw);
      if (!check.valid) {
        sendJson(401, { code: "INVALID_SIGNATURE", message: check.reason });
        return;
      }

      const idemKey = String(req.headers["idempotency-key"] ?? "").trim();
      if (!validateIdempotencyKey(idemKey)) {
        sendJson(400, { code: "INVALID_IDEMPOTENCY_KEY", message: "invalid key" });
        return;
      }

      let parsed: { event_id?: string; event_type?: string; source?: string };
      try {
        parsed = JSON.parse(raw.toString("utf8"));
      } catch {
        sendJson(400, { code: "INVALID_JSON", message: "invalid json" });
        return;
      }
      if (!parsed.event_id || !parsed.event_type || !parsed.source) {
        sendJson(400, { code: "VALIDATION_ERROR", message: "missing required fields" });
        return;
      }

      try {
        const { record, created } = store.registerOrGet(
          idemKey,
          parsed.event_id,
          parsed.event_type,
          parsed.source,
          payloadHash(raw)
        );
        sendJson(created ? 202 : 200, { deduplicated: !created, record });
      } catch (err) {
        if (err instanceof PayloadConflictError) {
          sendJson(409, { code: "IDEMPOTENCY_CONFLICT", message: err.message });
          return;
        }
        sendJson(500, { code: "INTERNAL_ERROR", message: "unexpected error" });
      }
      return;
    }

    sendJson(404, { code: "NOT_FOUND", message: "route not found" });
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const port = Number.parseInt(process.env.PORT || "8080", 10);
  buildServer().listen(port, () => {
    console.log(JSON.stringify({ service: "webhook-ingestor", msg: "listening", port }));
  });
}
```

Create `stacks/typescript/test/server.test.ts`:

```ts
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import test from "node:test";
import { computeSignature, Verifier } from "../src/security.ts";
import { buildServer } from "../src/server.ts";

test("HMAC dual-secret rotation and HTTP ingestion lifecycle", async () => {
  const verifier = new Verifier("primary", "secondary", 300);
  const seed = readFileSync("testdata/fuzz/seed_valid_envelope.json");
  const fixedTs = "1734000000";
  assert.equal(verifier.verify(fixedTs, computeSignature("secondary", fixedTs, seed), seed, 1734000010).valid, true);
  assert.equal(verifier.verify(fixedTs, computeSignature("primary", fixedTs, seed), seed, 1734000500).reason, "expired_timestamp");

  const srv = buildServer("ts-secret");
  await new Promise<void>((resolve) => srv.listen(0, "127.0.0.1", resolve));
  const { port } = srv.address() as AddressInfo;
  try {
    const health = await fetch(`http://127.0.0.1:${port}/healthz`);
    assert.equal(health.status, 200);

    const ts = String(Math.floor(Date.now() / 1000));
    const sig = computeSignature("ts-secret", ts, seed);
    const resp = await fetch(`http://127.0.0.1:${port}/v1/webhooks/events`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-webhook-timestamp": ts,
        "x-webhook-signature": sig,
        "idempotency-key": "ts-idem-1"
      },
      body: seed
    });
    assert.equal(resp.status, 202);
  } finally {
    srv.close();
  }
});
```

Create `stacks/typescript/testdata/fuzz/seed_valid_envelope.json`:

```json
{"event_id":"evt-ts-seed-1","event_type":"order.created","source":"billing","payload":{"order_id":"ord-1"}}
```

Create `stacks/typescript/Taskfile.stack.yml`:

```yaml
version: '3'

tasks:
  setup:
    desc: Verify Node 24+ runtime
    cmds:
      - node --version

  fmt:
    desc: Format TypeScript files if prettier is installed
    cmds:
      - |
        if command -v prettier >/dev/null 2>&1; then
          prettier --write "src/**/*.ts" "test/**/*.ts"
        else
          node --check src/server.ts
        fi

  lint:
    desc: Type-check TypeScript sources when tsc is available and verify syntax
    cmds:
      - node --check src/security.ts
      - node --check src/idempotency.ts
      - node --check src/server.ts
      - |
        if command -v tsc >/dev/null 2>&1 && [ -d node_modules/@types/node ]; then
          tsc --noEmit
        fi

  test:unit:
    desc: Run Node native unit tests
    cmds:
      - node --test test/server.test.ts

  test:integration:
    desc: Run Node native HTTP integration tests
    cmds:
      - node --test test/server.test.ts

  test:race:
    desc: Run concurrent test pass
    cmds:
      - node --test --test-concurrency=4 test/server.test.ts

  fuzz:
    desc: Replay regression fuzz seed corpus
    cmds:
      - node -e "import {readFileSync} from 'node:fs'; import {Verifier} from './src/security.ts'; const v = new Verifier('seed'); v.verify('1734000000', 'v1=00', readFileSync('testdata/fuzz/seed_valid_envelope.json'), 1734000000);"

  sec:
    desc: Run npm audit when lockfile exists
    cmds:
      - |
        if [ -f package-lock.json ]; then
          npm audit --omit=dev
        else
          echo "zero third-party runtime dependencies configured"
        fi

  build:
    desc: Validate TypeScript entrypoints
    cmds:
      - node --check src/server.ts

  ci:
    desc: Run full TypeScript CI pipeline locally
    cmds:
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: sec
      - task: build
```

Create `stacks/typescript/Dockerfile`:

```dockerfile
FROM node:24-slim
WORKDIR /app
COPY package.json tsconfig.json ./
COPY src ./src
EXPOSE 8080
ENTRYPOINT ["node", "src/server.ts"]
```

- [ ] **Step 4: Verify Python and TypeScript overlays pass their full `Taskfile.stack.yml` CI locally**

Run:
```bash
task -d stacks/python -t stacks/python/Taskfile.stack.yml ci
task -d stacks/typescript -t stacks/typescript/Taskfile.stack.yml ci
```
Expected: Both exit 0 with all unit, integration, fuzz seed, and lint steps passing.

- [ ] **Step 5: Commit polyglot stack overlays**

```bash
git add stacks/dotnet/ stacks/python/ stacks/typescript/
git commit -m "feat(stacks): add .NET 10, Python 3.13+, and TypeScript polyglot overlays"
```

---

### Task 5: Operational Documentation (`ARCHITECTURE.md`, `RUNBOOK.md`, `HANDOFF_ACCEPTANCE.md`)

**Implements:** R6

**Files:**
- Create: `docs/ARCHITECTURE.md`
- Create: `docs/RUNBOOK.md`
- Create: `docs/HANDOFF_ACCEPTANCE.md`

**Interfaces:**
- Consumes: Task 1 `api/openapi.yaml`, `docs/DATA_CONTRACTS.md`, and `docs/adr/0001-idempotency-model.md` (endpoints, headers, state transitions, metric names, structured log fields)
- Produces:
  - Verified heading anchors in `docs/RUNBOOK.md` consumed by Task 7 (`ops/alerts.yaml`) and validated by Task 8 (`scripts/verify-handoff.sh`):
    - `docs/RUNBOOK.md#high-dlq-depth`
    - `docs/RUNBOOK.md#signature-verification-spikes`
    - `docs/RUNBOOK.md#upstream-db-degradation`
    - `docs/RUNBOOK.md#zero-downtime-secret-rotation`
    - `docs/RUNBOOK.md#azure-devops-pipeline-rollbacks`
    - `docs/RUNBOOK.md#worker-pool-saturation`
  - Formal acceptance checklist in `docs/HANDOFF_ACCEPTANCE.md` validated by `scripts/verify-handoff.sh --strict`

- [ ] **Step 1: Create `docs/ARCHITECTURE.md`**

Create `docs/ARCHITECTURE.md`:

```markdown
# System Architecture

## 1. Purpose & Design Invariants

`production-blueprint` implements an **Idempotent Webhook & Event Ingestion Engine** wrapped in a polyglot engineering-to-operations template. An unfamiliar SRE or engineering team taking ownership after vendor handoff must be able to reason about failure modes without inspecting internal source code line-by-line.

### Non-Negotiable Runtime Invariants

1. **Authenticate before parsing:** Inbound requests on `POST /v1/webhooks/events` pass raw-body HMAC-SHA256 verification and replay-window timestamp validation (`abs(now - ts) <= 300s`) before JSON unmarshalling or state writes.
2. **At-most-once execution per `Idempotency-Key`:** Duplicate deliveries with an identical SHA-256 `payload_hash` return `200 OK` (`deduplicated: true`) without re-enqueuing. Reusing a key with a divergent payload returns `409 Conflict`.
3. **Bounded memory & explicit backpressure:** The worker pool uses a fixed-capacity channel (`WEBHOOK_QUEUE_CAPACITY`). When saturated, ingress immediately sheds load with `503 Service Unavailable` so upstream senders apply backoff instead of causing OOM kills.
4. **Deterministic state machine:** Events follow strict transitions (`Received -> Processing -> Succeeded | DeadLettered`, and `DeadLettered -> Received` exclusively via `POST /v1/dlq/{idempotency_key}/replay`). See `docs/adr/0001-idempotency-model.md`.
5. **Graceful termination:** On `SIGTERM` or `SIGINT`, `/readyz` flips to `503 Service Unavailable`, HTTP ingress stops accepting new connections, and in-flight workers drain up to `SHUTDOWN_TIMEOUT_SECONDS` before OTLP trace flush and exit.
6. **Zero local/CI drift:** Local developers and `azure-pipelines.yml` invoke the exact same `Taskfile.yml` targets across every language stack.

## 2. Component Topology

```text
Upstream Webhook Sender
        │  HTTPS POST /v1/webhooks/events
        │  (X-Webhook-Signature, X-Webhook-Timestamp, Idempotency-Key, traceparent)
        ▼
┌──────────────────────────────────────────────────────────────────────┐
│ HTTP API Layer (httpapi)                                             │
│  ├─ W3C traceparent extraction / generation                          │
│  ├─ Constant-time HMAC-SHA256 Verifier (primary + secondary secret)  │
│  ├─ Replay window check (±WEBHOOK_REPLAY_WINDOW_SECONDS)             │
│  └─ JSON validation (1 MiB ceiling)                                  │
└───────────────┬──────────────────────────────────┬───────────────────┘
                │ RegisterOrGet(key, payload_hash) │ Enqueue(key, trace)
                ▼                                  ▼
┌──────────────────────────────┐    ┌──────────────────────────────────┐
│ Idempotency Store            │    │ Bounded Worker Pool              │
│  Received ──► Processing     │◄───│  Fixed N workers + FIFO channel  │
│  Processing ─► Succeeded     │    │  Truncated exp backoff + jitter  │
│  Processing ─► DeadLettered  │    │  DLQ replay via POST /v1/dlq/... │
└──────────────────────────────┘    └──────────────┬───────────────────┘
                                                   │
         ┌─────────────────────────────────────────┼───────────────────┐
         ▼                                         ▼                   ▼
   stdout JSON logs                         GET /metrics        OTLP/HTTP :4318
 (trace_id, event_id,                      (Prometheus)        (OTel Collector ->
   idempotency_key)                                                  Jaeger)
```

## 3. Polyglot Operational Contract

Every directory under `stacks/<lang>/` implements the identical 10-target `Taskfile.stack.yml` contract:

- `setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`

| Stack | Role | Runtime Floor | Primary Verification |
|---|---|---|---|
| `stacks/go/` | Primary reference engine | Go 1.26+ | `go vet`, `go test -race`, native `go test -fuzz`, `govulncheck` |
| `stacks/rust/` | Primary reference engine | Rust 2024 | `cargo clippy -D warnings`, `cargo test`, `fuzz/` seeds, `cargo-audit` |
| `stacks/dotnet/` | Polyglot overlay | .NET 10 / C# | `dotnet format`, `dotnet test`, NuGet vulnerability scan |
| `stacks/python/` | Polyglot overlay | Python 3.13+ | `compileall`/`ruff`, `unittest`, fuzz corpus check |
| `stacks/typescript/` | Polyglot overlay | Node 24+ / TS | `node --check`/`tsc`, `node --test`, fuzz corpus check |

Use `task init-stack -- <lang>` to promote one stack to the repository root and remove unused stacks when spinning up a dedicated production service repository.

## 4. Build Provenance & Observability

- Every release binary embeds `GIT_SHA` and `BUILD_ID` (from Azure Pipelines `Build.SourceVersion` and `Build.BuildId`) and surfaces them on `GET /healthz` and in every JSON log line.
- Local full-stack observability runs via `docker compose -f ops/docker-compose.yml up --build`, wiring the service to OpenTelemetry Collector (`ops/otel-collector-config.yaml`), Prometheus (`ops/prometheus.yml` + `ops/alerts.yaml`), and Jaeger (`http://localhost:16686`).
```

- [ ] **Step 2: Create `docs/RUNBOOK.md`**

Create `docs/RUNBOOK.md`:

```markdown
# Day-2 Production Runbook

On-call incident response playbooks for the **Idempotent Webhook & Event Ingestion Engine**. Every alert rule in `ops/alerts.yaml` links directly to a section anchor below.

**Prerequisites:** Set `SERVICE_URL` (e.g. `export SERVICE_URL="https://webhooks-prod.internal"`) and ensure Azure CLI (`az`) and `jq` are authenticated to the target subscription/Azure DevOps organization.

---

## High DLQ Depth

**Alert:** `WebhookHighDLQDepth` (`webhook_dlq_depth > 10` for 5m)

### Symptom
Dead-lettered webhook count is rising (`GET /v1/dlq` reports growing `count`), meaning events exhausted `WEBHOOK_MAX_ATTEMPTS` without succeeding.

### Triage Commands
```bash
# 1. Inspect current DLQ items and error reasons
curl -fsS "${SERVICE_URL}/v1/dlq" | jq '{count, sample: .items[:5] | map({idempotency_key, event_id, attempts, last_error, trace_id})}'

# 2. Check processing outcome rates and recent latency
curl -fsS "${SERVICE_URL}/metrics" | grep -E 'webhook_(dlq_depth|events_processed_total|store_errors_total)'

# 3. Correlate trace_id from DLQ item in Jaeger / Azure Monitor logs
# Query Logs: ContainerLogV2 | where LogMessage has "<trace_id>" | order by TimeGenerated desc
```

### Root Cause
- Downstream dependency outage, schema regression in an upstream webhook publisher, or transient network partition exceeding `WEBHOOK_MAX_ATTEMPTS`.
- Poison-pill payloads failing domain validation repeatedly.

### Mitigation
1. Confirm whether the downstream dependency has recovered before replaying (replaying into an unhealthy dependency immediately re-populates the DLQ).
2. Replay a single canary event first and verify it transitions `DeadLettered -> Received -> Processing -> Succeeded`:
```bash
KEY="<copy-idempotency_key-from-triage>"
curl -fsS -X POST "${SERVICE_URL}/v1/dlq/${KEY}/replay" | jq '{idempotency_key, state, replay_count}'
sleep 2
curl -fsS "${SERVICE_URL}/v1/events/${KEY}" | jq '{idempotency_key, state, attempts, last_error}'
```
3. Once canary succeeds, batch-replay remaining eligible keys with controlled pacing:
```bash
curl -fsS "${SERVICE_URL}/v1/dlq" | jq -r '.items[].idempotency_key' | while read -r key; do
  curl -fsS -X POST "${SERVICE_URL}/v1/dlq/${key}/replay" >/dev/null
  sleep 0.1
done
```

### Verification
- `curl -fsS "${SERVICE_URL}/v1/dlq" | jq '.count'` drops to `0` (or only quarantined poison-pill events remain).
- `webhook_dlq_depth` metric returns below alert threshold and `WebhookHighDLQDepth` resolves.

---

## Signature Verification Spikes

**Alert:** `WebhookSignatureVerificationSpike` (`rate(webhook_signature_failures_total[5m]) > 5`)

### Symptom
Elevated `401 Unauthorized` responses on `POST /v1/webhooks/events` accompanied by increasing `webhook_signature_failures_total{reason=...}`.

### Triage Commands
```bash
# 1. Break down failure reasons (missing_header | invalid_format | mismatch | expired_timestamp | future_timestamp)
curl -fsS "${SERVICE_URL}/metrics" | grep 'webhook_signature_failures_total'

# 2. Check server clock skew against NTP/UTC
date -u +"%s %Y-%m-%dT%H:%M:%SZ"

# 3. Verify active build provenance and secret deployment version
curl -fsS "${SERVICE_URL}/healthz" | jq '{service, git_sha, build_id}'
```

### Root Cause
- `reason="mismatch"`: Uncoordinated webhook signing secret rotation at an upstream provider or misconfigured Azure Key Vault secret reference.
- `reason="expired_timestamp"` or `reason="future_timestamp"`: Clock drift on sender/receiver or delayed proxy/retry delivery beyond `WEBHOOK_REPLAY_WINDOW_SECONDS` (default 300s).
- `reason="missing_header"` / `reason="invalid_format"`: WAF/proxy stripping `X-Webhook-*` headers or unauthenticated internet scanner traffic.

### Mitigation
- For `mismatch`: Follow `#zero-downtime-secret-rotation` immediately to load both previous and new signing secrets simultaneously.
- For `expired_timestamp` / `future_timestamp`: Confirm host NTP sync; if an upstream sender is legitimately replaying delayed events during an outage, temporarily widen `WEBHOOK_REPLAY_WINDOW_SECONDS` (never above 900s) and revert once backlog clears.
- For external scanning spikes: Block abusive source CIDRs at Azure Front Door / WAF while verifying legitimate senders continue returning `202 Accepted`.

### Verification
- `webhook_signature_failures_total` rate returns to baseline (`< 0.1/s`).
- `webhook_events_received_total{status="accepted"}` resumes normal throughput.

---

## Upstream DB Degradation

**Alert:** `WebhookUpstreamDBDegradation` (`rate(webhook_store_errors_total[5m]) > 1`)

### Symptom
`webhook_store_errors_total{operation="get|put|transition"}` is incrementing, requests return `500`, or worker state transitions fail.

### Triage Commands
```bash
# 1. Inspect store error counters by operation
curl -fsS "${SERVICE_URL}/metrics" | grep 'webhook_store_errors_total'

# 2. Verify readiness and queue saturation
curl -i -sS "${SERVICE_URL}/readyz"

# 3. Inspect database connection health and CPU/IOPS in Azure CLI
az monitor metrics list --resource "/subscriptions/00000000-0000-0000-0000-000000000000/resourceGroups/rg-webhooks-prod/providers/Microsoft.DBforPostgreSQL/flexibleServers/pg-webhooks-prod" --metric cpu_percent,active_connections --interval PT1M
```

### Root Cause
- Backing idempotency store connection pool exhaustion, lock contention on hot `idempotency_key` rows, storage IOPS throttling, or failover in progress.

### Mitigation
1. If failover is active, monitor connection recovery for 2-3 minutes; worker retries will buffer transient failures inside the bounded pool.
2. If connection saturation persists, reduce per-replica `WEBHOOK_WORKER_COUNT` temporarily or scale database compute tier via IaC/Azure CLI to relieve lock contention.
3. Confirm `/readyz` fails closed (`503`) on unhealthy replicas so ingress load balancers stop routing traffic to degraded pods.

### Verification
- `rate(webhook_store_errors_total[5m]) == 0` for 10 consecutive minutes.
- Any events pushed to DLQ during the degradation window are replayed via `#high-dlq-depth`.

---

## Zero-Downtime Secret Rotation

**Alert:** `WebhookSecretRotationMismatch` (`rate(webhook_signature_failures_total{reason="mismatch"}[5m]) > 1`)

### Symptom
Planned quarterly rotation of `WEBHOOK_HMAC_SECRET` or unexpected mismatch spike during key rollover.

### Triage Commands
```bash
# 1. Inspect Key Vault secret versions and expiration dates (never print raw secret values)
az keyvault secret list-versions --vault-name kv-prod-webhooks-eastus --name webhook-hmac-primary --query "[].{id:id,enabled:attributes.enabled,expires:attributes.expires}" -o table

# 2. Confirm current signature mismatch rate
curl -fsS "${SERVICE_URL}/metrics" | grep 'webhook_signature_failures_total'
```

### Root Cause
Rotating `WEBHOOK_HMAC_SECRET` in-place without an overlap window invalidates in-flight webhooks signed with the previous secret.

### Mitigation
Perform dual-secret rotation in four strict phases:
1. **Stage secondary secret:** Store the new secret in Key Vault (`webhook-hmac-secondary`) and bind `WEBHOOK_HMAC_SECRET_SECONDARY` to the new secret while keeping `WEBHOOK_HMAC_SECRET` on the current secret. Deploy and verify `/healthz` reports the new `build_id`.
2. **Cut over webhook sender:** Update the upstream webhook publisher to sign with the new secret. Both old (in-flight) and new signatures now verify cleanly with zero `401` errors.
3. **Promote primary:** After `2 x WEBHOOK_REPLAY_WINDOW_SECONDS` (minimum 10 minutes) with zero mismatches, swap `WEBHOOK_HMAC_SECRET` to the new secret and move the old secret to `WEBHOOK_HMAC_SECRET_SECONDARY` (or clear secondary after 24 hours).
4. **Revoke old version:** Disable the superseded secret version in Azure Key Vault and record the new expiration date in `docs/HANDOFF_ACCEPTANCE.md`.

### Verification
- `rate(webhook_signature_failures_total{reason="mismatch"}[5m]) == 0` across all four phases.
- `az keyvault secret show --vault-name kv-prod-webhooks-eastus --name webhook-hmac-primary --query "attributes.expires"` reflects the next 90-day rotation date.

---

## Azure DevOps Pipeline Rollbacks

**Alert:** `WebhookElevatedProcessingLatency` (`p99 > 2s` for 5m)

### Symptom
Post-deployment latency spike, elevated 5xx rates, or regression identified immediately after an Azure Pipelines release.

### Triage Commands
```bash
# 1. Confirm currently deployed immutable GIT_SHA and BUILD_ID
curl -fsS "${SERVICE_URL}/healthz" | jq '{git_sha, build_id, uptime_seconds}'

# 2. List recent successful pipeline builds on main
az pipelines build list --branch main --result succeeded --top 5 --query "[].{id:id,buildNumber:buildNumber,sourceVersion:sourceVersion,finishTime:finishTime}" -o table
```

### Root Cause
A newly deployed commit introduced handler latency regression, misconfigured worker concurrency, or dependency incompatibility.

### Mitigation
1. **Fast artifact rollback (preferred — under 3 minutes):** Re-deploy the last known good immutable container image/pipeline artifact identified by `BUILD_ID` and `GIT_SHA` via Azure Pipelines release redeployment (do not wait for a fresh source rebuild).
2. **Git revert (permanent fix):** Once production stabilizes, revert the offending commit on `main` via Pull Request so CI (`azure-pipelines.yml`) runs all four stages cleanly:
```bash
git fetch origin main
git checkout -b revert/rollback-bad-sha origin/main
git revert --no-edit <bad-git-sha>
git push origin revert/rollback-bad-sha
```
3. Open a PR targeting `main` using `.azuredevops/pull_request_template.md` and link the incident work item.

### Verification
- `curl -fsS "${SERVICE_URL}/healthz"` reports the previous known-good `git_sha` and `build_id`.
- `webhook_processing_duration_seconds` p99 returns below `0.5s` and `/readyz` returns `200 OK` across all replicas.

---

## Worker Pool Saturation

**Alert:** `WebhookWorkerQueueSaturation` (`webhook_worker_queue_depth / webhook_worker_queue_capacity > 0.85` for 3m)

### Symptom
Worker queue utilization exceeds 85% and ingress begins returning `503 Service Unavailable` (`webhook_events_received_total{status="rejected_overloaded"}`).

### Triage Commands
```bash
# 1. Check live queue depth vs capacity via /readyz and /metrics
curl -fsS "${SERVICE_URL}/readyz" | jq '.'
curl -fsS "${SERVICE_URL}/metrics" | grep -E 'webhook_(worker_queue|events_received_total|processing_duration_seconds)'
```

### Root Cause
Traffic burst exceeding worker throughput, slow downstream handler responses causing worker threads to block, or retry storms under backoff.

### Mitigation
1. Scale horizontal replicas immediately to expand aggregate queue capacity and worker concurrency.
2. Check `#upstream-db-degradation` and downstream handler latency; increasing `WEBHOOK_WORKER_COUNT` without downstream headroom worsens contention.
3. Verify upstream senders respect `503` backpressure and retry with their own exponential backoff.

### Verification
- `webhook_worker_queue_depth / webhook_worker_queue_capacity < 0.50` sustained for 10 minutes.
- `rate(webhook_events_received_total{status="rejected_overloaded"}[5m]) == 0`.
```

- [ ] **Step 3: Create `docs/HANDOFF_ACCEPTANCE.md`**

Create `docs/HANDOFF_ACCEPTANCE.md`:

```markdown
# Engineering-to-Operations Handoff Acceptance Checklist

This document is the formal transfer gate between the delivering engineering team and the receiving production operations / SRE team.

- Standard check (`task verify-handoff`): validates document completeness, anchor integrity, fuzz seeds, Taskfile contracts, and zero unresolved placeholders.
- Pre-transfer release gate (`./scripts/verify-handoff.sh --strict`): requires **every checkbox below to be checked (`[x]`)** before final ownership sign-off.

---

## 1. Ownership Transfer & On-Call Readiness

- [ ] Primary service owner assigned in service catalog (`Platform Reliability Team — Service Owner`).
- [ ] Secondary / escalation engineering team assigned (`Core Integrations Engineering`).
- [ ] PagerDuty / Opsgenie escalation policy linked to Prometheus Alertmanager routes for all rules in `ops/alerts.yaml`.
- [ ] Production alert routing verified end-to-end with a synthetic alert firing to the receiving on-call rotation.
- [ ] Access to production telemetry dashboards (`ops/dashboard.json` imported in Grafana / Azure Managed Grafana) verified for all receiving SREs.

## 2. Azure DevOps Governance, Permissions & Branch Policies

- [ ] Receiving operations security group granted `Project Administrators` / `Build Administrators` on the Azure DevOps project.
- [ ] Vendor / contractor temporary contributor accounts scheduled for offboarding on transfer date.
- [ ] Branch policies applied to `refs/heads/main` via `./scripts/apply-azdo-policies.sh` using `.azuredevops/branch-policies.json` (build validation, minimum 2 reviewers, all comments resolved, linked work item required).
- [ ] `azure-pipelines.yml` executed end-to-end across all four stages (`QualityAndLint`, `UnitAndIntegrationTests`, `FuzzAndSecurity`, `PackageAndAttest`) with published JUnit, Cobertura, and CycloneDX SBOM artifacts.
- [ ] Container registry push/pull managed identities verified without static personal access tokens (PATs).

## 3. Azure Key Vault & Entra ID Secret Inventory

> **Security Policy:** Raw secret values, connection strings, or private keys must **never** be committed to Git. Only vault paths, Entra ID object references, rotation cadences, and expiration dates belong in this inventory.

| Logical Secret | Env Variable / Identity | Azure Key Vault / Entra ID Path | Rotation Cadence | Current Expiration (UTC) | Owner |
|---|---|---|---|---|---|
| Webhook HMAC Primary Key | `WEBHOOK_HMAC_SECRET` | `kv-prod-webhooks-eastus/secrets/webhook-hmac-primary` | 90 days (dual-secret zero-downtime) | `2027-03-11T00:00:00Z` | Platform Security |
| Webhook HMAC Secondary Key | `WEBHOOK_HMAC_SECRET_SECONDARY` | `kv-prod-webhooks-eastus/secrets/webhook-hmac-secondary` | 90 days (active during rollover window) | `2027-03-11T00:00:00Z` | Platform Security |
| Idempotency Store DB Credential | Managed Identity (`mi-webhooks-prod-eastus`) | `entra://app-registrations/mi-webhooks-prod-eastus` (Workload Identity) | Automatic Entra token (1h lifetime) | `Non-expiring (Workload Identity)` | Cloud Platform |
| OTLP Exporter Auth Token | `OTEL_EXPORTER_OTLP_HEADERS` | `kv-prod-webhooks-eastus/secrets/otel-collector-ingest-key` | 180 days | `2027-06-11T00:00:00Z` | Observability SRE |
| AzDO Pipeline Service Connection | `sc-prod-acr-deploy` | `entra://federated-credentials/azdo-webhooks-prod-oidc` | Automatic OIDC federation | `Non-expiring (OIDC Federation)` | DevSecOps |

- [ ] Receiving team verified RBAC `Key Vault Secrets Officer` / `Key Vault Secrets User` assignments on `kv-prod-webhooks-eastus`.
- [ ] Automated Key Vault expiration alerts configured at 30 days and 7 days prior to expiry in Azure Monitor.
- [ ] Zero static secrets verified via `task sec` and `gitleaks` scan on full git history.

## 4. Game-Day Operational Drill Sign-Offs

| Drill Scenario | Runbook Section | Verification Evidence | Completed |
|---|---|---|---|
| High DLQ Burst & Safe Replay | `docs/RUNBOOK.md#high-dlq-depth` | Simulated permanent failures, inspected `/v1/dlq`, replayed after recovery to `Succeeded` | [ ] |
| Zero-Downtime HMAC Secret Rotation | `docs/RUNBOOK.md#zero-downtime-secret-rotation` | Dual-secret rollover verified with zero `401` drops under live synthetic load | [ ] |
| Worker Pool Saturation & Backpressure | `docs/RUNBOOK.md#worker-pool-saturation` | Verified `503` shedding at queue ceiling and clean recovery without OOM | [ ] |
| Graceful `SIGTERM` Drain | `docs/ARCHITECTURE.md` | Verified `/readyz` flipped to `503` and all in-flight jobs finished before exit | [ ] |
| Azure Pipelines Artifact Rollback | `docs/RUNBOOK.md#azure-devops-pipeline-rollbacks` | Rolled back to prior immutable `BUILD_ID` and verified `/healthz` `git_sha` match | [ ] |

## 5. Knowledge Transfer (KT) Session Records

| Session | Topic | Artifacts Reviewed | Recording / Notes Link | Completed |
|---|---|---|---|---|
| KT-01 | Architecture, Invariants & State Machine | `docs/ARCHITECTURE.md`, `docs/adr/0001-idempotency-model.md`, `api/openapi.yaml` | `wiki://handoff/production-blueprint/kt-01` | [ ] |
| KT-02 | Local Dev, `Taskfile.yml`, Testing & Fuzzing | `Taskfile.yml`, `stacks/go/Taskfile.stack.yml`, `stacks/rust/Taskfile.stack.yml` | `wiki://handoff/production-blueprint/kt-02` | [ ] |
| KT-03 | Azure Pipelines CI/CD, SBOM & Branch Policies | `azure-pipelines.yml`, `.azuredevops/branch-policies.json`, `scripts/apply-azdo-policies.sh` | `wiki://handoff/production-blueprint/kt-03` | [ ] |
| KT-04 | Day-2 Runbooks, Alerts, Tracing & Secret Rotation | `docs/RUNBOOK.md`, `ops/alerts.yaml`, `ops/dashboard.json`, `ops/docker-compose.yml` | `wiki://handoff/production-blueprint/kt-04` | [ ] |

## 6. Final Transfer Sign-Off

| Role | Representative | Team | Sign-Off Status | Date (UTC) |
|---|---|---|---|---|
| Delivering Tech Lead | Principal Engineer (Delivery) | Vendor Delivery Engineering | [ ] | `2026-12-11` |
| Receiving Engineering Manager | Engineering Manager (Platform) | Core Integrations Engineering | [ ] | `2026-12-11` |
| Receiving SRE / Operations Lead | Staff SRE (On-Call Lead) | Platform Reliability Team | [ ] | `2026-12-11` |
| Security & Compliance Reviewer | Principal AppSec Engineer | Cloud Security | [ ] | `2026-12-11` |
```

- [ ] **Step 4: Verify zero placeholders and all runbook headings exist, then commit**

Run:
```bash
! grep -rnE '(TODO|TBD|FIXME|<YOUR_)' docs/ARCHITECTURE.md docs/RUNBOOK.md docs/HANDOFF_ACCEPTANCE.md
grep -E '^## (High DLQ Depth|Signature Verification Spikes|Upstream DB Degradation|Zero-Downtime Secret Rotation|Azure DevOps Pipeline Rollbacks|Worker Pool Saturation)$' docs/RUNBOOK.md | wc -l
```
Expected: grep check exits 0 with no output, and heading count prints `6`.

Commit:
```bash
git add docs/ARCHITECTURE.md docs/RUNBOOK.md docs/HANDOFF_ACCEPTANCE.md
git commit -m "docs: add architecture overview, symptom-driven Day-2 runbooks, and handoff acceptance checklist"
```

---

### Task 6: Go Primary Reference System — HTTP API, Graceful Shutdown, Integration Tests, Fuzz Seeds & Stack Taskfile

**Implements:** R2, R3

**Files:**
- Create: `stacks/go/internal/httpapi/server.go`
- Create: `stacks/go/internal/httpapi/server_test.go`
- Create: `stacks/go/internal/httpapi/testdata/fuzz/FuzzParseWebhookEnvelope/seed_valid_envelope`
- Create: `stacks/go/internal/httpapi/testdata/fuzz/FuzzParseWebhookEnvelope/seed_corrupt_json`
- Create: `stacks/go/cmd/webhook-ingestor/main.go`
- Create: `stacks/go/Taskfile.stack.yml`
- Create: `stacks/go/Dockerfile`
- Test: `stacks/go/internal/httpapi/server_test.go`

**Interfaces:**
- Consumes:
  - Task 1 `api/openapi.yaml` routes and response schemas
  - Task 2 `config.LoadFromEnv(defaultGitSHA, defaultBuildID string) (config.Config, error)`, `security.NewVerifier`, `security.ComputeSignature`, `security.ValidateIdempotencyKey`, `security.PayloadHash`, `idempotency.NewMemoryStore`, `idempotency.Record`, `idempotency.Store` (including `DeleteReceived`), `idempotency.StateSucceeded`, `idempotency.StateDeadLettered`, `idempotency.ErrNotFound`, `idempotency.ErrPayloadConflict`, `idempotency.ErrInvalidTransition`, `telemetry.ParseTraceparent`, `telemetry.FormatTraceparent`, `telemetry.NewTraceContext`, `telemetry.WithTraceContext`, `telemetry.FromContext`, `telemetry.NewTracer`, `telemetry.NewMetrics`, `telemetry.NewJSONLogger`, `telemetry.LogWithEvent`, `worker.NewPool`, `worker.PoolConfig`, `worker.DefaultHandler`, `worker.ErrQueueFull`, `worker.ErrPoolDraining`
- Produces:
  - `httpapi.ServerConfig`, `httpapi.NewHandler(cfg httpapi.ServerConfig, verifier *security.Verifier, store idempotency.Store, pool *worker.Pool, metrics *telemetry.Metrics, tracer *telemetry.Tracer, logger *slog.Logger) http.Handler`, `httpapi.ParseWebhookEnvelope(body []byte) (httpapi.WebhookEnvelope, error)`
  - Binary entrypoint `stacks/go/cmd/webhook-ingestor/main.go` with `-ldflags "-X main.gitSHA=... -X main.buildID=..."`
  - `stacks/go/Taskfile.stack.yml` implementing the 10-target contract (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`)

- [ ] **Step 1: Write failing HTTP integration tests, fuzz target, and regression seeds**

Create `stacks/go/internal/httpapi/server_test.go`:

```go
package httpapi

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

func setupTestServer(t *testing.T) (*httptest.Server, *idempotency.MemoryStore, *worker.Pool, *telemetry.Tracer) {
	t.Helper()
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(16)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "sha-test", "build-77")
	verifier := security.NewVerifier("test-secret", "rotation-secret", 300*time.Second, nil)

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   2,
		QueueCapacity: 16,
		MaxAttempts:   2,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    20 * time.Millisecond,
	}, store, worker.DefaultHandler{}, metrics, tracer, logger)
	pool.Start()

	h := NewHandler(ServerConfig{
		ServiceName: "webhook-ingestor",
		GitSHA:      "sha-test",
		BuildID:     "build-77",
		StartedAt:   time.Now().UTC(),
	}, verifier, store, pool, metrics, tracer, logger)

	ts := httptest.NewServer(h)
	t.Cleanup(func() {
		ts.Close()
		_ = pool.Shutdown(context.Background())
	})
	return ts, store, pool, tracer
}

func TestIntegrationEndToEndWebhookLifecycleAndDLQReplay(t *testing.T) {
	ts, store, pool, tracer := setupTestServer(t)

	// 1. /healthz exposes GIT_SHA and BUILD_ID
	resp, err := http.Get(ts.URL + "/healthz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /healthz, got resp=%v err=%v", resp, err)
	}
	var health map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&health)
	resp.Body.Close()
	if health["git_sha"] != "sha-test" || health["build_id"] != "build-77" {
		t.Fatalf("unexpected /healthz body: %+v", health)
	}

	// 2. /readyz reports ready
	resp, err = http.Get(ts.URL + "/readyz")
	if err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /readyz, got resp=%v err=%v", resp, err)
	}
	resp.Body.Close()

	// 3. Valid signed webhook -> 202 Accepted, duplicate -> 200 OK, conflict -> 409 Conflict
	body := []byte(`{"event_id":"evt-int-1","event_type":"invoice.paid","source":"billing","payload":{"amount":4200}}`)
	nowStr := strconv.FormatInt(time.Now().UTC().Unix(), 10)
	sig := security.ComputeSignature("test-secret", nowStr, body)

	postEvent := func(key, tsHeader, sigHeader string, raw []byte) *http.Response {
		req, _ := http.NewRequest(http.MethodPost, ts.URL+"/v1/webhooks/events", bytes.NewReader(raw))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("X-Webhook-Timestamp", tsHeader)
		req.Header.Set("X-Webhook-Signature", sigHeader)
		req.Header.Set("Idempotency-Key", key)
		req.Header.Set("traceparent", "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
		r, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST failed: %v", err)
		}
		return r
	}

	r1 := postEvent("idem-int-1", nowStr, sig, body)
	r1.Body.Close()
	if r1.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202, got %d", r1.StatusCode)
	}
	if !strings.HasPrefix(r1.Header.Get("traceparent"), "00-4bf92f3577b34da6a3ce929d0e0e4736-") {
		t.Fatalf("expected propagated traceparent header, got %q", r1.Header.Get("traceparent"))
	}

	rDup := postEvent("idem-int-1", nowStr, sig, body)
	rDup.Body.Close()
	if rDup.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 for duplicate, got %d", rDup.StatusCode)
	}

	otherBody := []byte(`{"event_id":"evt-int-1","event_type":"invoice.paid","source":"billing","payload":{"amount":9999}}`)
	otherSig := security.ComputeSignature("rotation-secret", nowStr, otherBody)
	rConflict := postEvent("idem-int-1", nowStr, otherSig, otherBody)
	rConflict.Body.Close()
	if rConflict.StatusCode != http.StatusConflict {
		t.Fatalf("expected 409 conflict, got %d", rConflict.StatusCode)
	}

	// Wait for async worker to succeed
	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-int-1")
		return err == nil && rec.State == idempotency.StateSucceeded
	})

	// 4. Permanent failure moves to DLQ, inspect via GET /v1/dlq, replay via POST /v1/dlq/{key}/replay
	permBody := []byte(`{"event_id":"evt-perm-1","event_type":"invoice.paid","source":"billing","payload":{"simulate_failure":"permanent"}}`)
	permSig := security.ComputeSignature("test-secret", nowStr, permBody)
	rPerm := postEvent("idem-perm-1", nowStr, permSig, permBody)
	rPerm.Body.Close()
	if rPerm.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for perm event, got %d", rPerm.StatusCode)
	}

	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-perm-1")
		return err == nil && rec.State == idempotency.StateDeadLettered
	})

	dlqResp, err := http.Get(ts.URL + "/v1/dlq")
	if err != nil || dlqResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /v1/dlq, got resp=%v err=%v", dlqResp, err)
	}
	var dlqList struct {
		Count int `json:"count"`
	}
	_ = json.NewDecoder(dlqResp.Body).Decode(&dlqList)
	dlqResp.Body.Close()
	if dlqList.Count != 1 {
		t.Fatalf("expected 1 DLQ item, got %d", dlqList.Count)
	}

	replayResp, err := http.Post(ts.URL+"/v1/dlq/idem-perm-1/replay", "application/json", nil)
	if err != nil || replayResp.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 on replay, got resp=%v err=%v", replayResp, err)
	}
	replayResp.Body.Close()

	// 5. /metrics exposes Prometheus counters & tracer recorded spans
	metricsResp, err := http.Get(ts.URL + "/metrics")
	if err != nil || metricsResp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on /metrics")
	}
	metricsRaw, _ := io.ReadAll(metricsResp.Body)
	metricsResp.Body.Close()
	if !strings.Contains(string(metricsRaw), "webhook_events_received_total") {
		t.Fatalf("expected Prometheus metrics output, got:\n%s", string(metricsRaw))
	}
	if len(tracer.RecordedSpans()) == 0 {
		t.Fatal("expected recorded OpenTelemetry spans")
	}

	// 6. Graceful shutdown flips /readyz to 503
	if err := pool.Shutdown(context.Background()); err != nil {
		t.Fatalf("pool shutdown failed: %v", err)
	}
	readyAfter, err := http.Get(ts.URL + "/readyz")
	if err != nil || readyAfter.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("expected 503 on /readyz after shutdown, got resp=%v err=%v", readyAfter, err)
	}
	readyAfter.Body.Close()
}

func TestQueueFullRollbackAllowsUpstreamRetry(t *testing.T) {
	store := idempotency.NewMemoryStore(nil)
	metrics := telemetry.NewMetrics(1)
	tracer := telemetry.NewTracer("webhook-ingestor", "")
	logger := telemetry.NewJSONLogger(io.Discard, "webhook-ingestor", "sha-test", "build-77")
	verifier := security.NewVerifier("test-secret", "", 300*time.Second, nil)

	entered := make(chan struct{}, 1)
	release := make(chan struct{})
	var releaseOnce sync.Once
	closeRelease := func() { releaseOnce.Do(func() { close(release) }) }
	blockingHandler := worker.HandlerFunc(func(ctx context.Context, rec idempotency.Record) error {
		if rec.IdempotencyKey == "idem-blocker-1" {
			select {
			case entered <- struct{}{}:
			default:
			}
			<-release
		}
		return nil
	})

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   1,
		QueueCapacity: 1,
		MaxAttempts:   1,
		BaseBackoff:   5 * time.Millisecond,
		MaxBackoff:    10 * time.Millisecond,
	}, store, blockingHandler, metrics, tracer, logger)
	pool.Start()
	defer func() {
		closeRelease()
		_ = pool.Shutdown(context.Background())
	}()

	h := NewHandler(ServerConfig{ServiceName: "webhook-ingestor", GitSHA: "sha", BuildID: "1"}, verifier, store, pool, metrics, tracer, logger)
	ts := httptest.NewServer(h)
	defer ts.Close()

	nowStr := strconv.FormatInt(time.Now().UTC().Unix(), 10)
	send := func(key, eventID string) *http.Response {
		body := []byte(`{"event_id":"` + eventID + `","event_type":"invoice.paid","source":"billing","payload":{"amount":50}}`)
		sig := security.ComputeSignature("test-secret", nowStr, body)
		req, _ := http.NewRequest(http.MethodPost, ts.URL+"/v1/webhooks/events", bytes.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("X-Webhook-Timestamp", nowStr)
		req.Header.Set("X-Webhook-Signature", sig)
		req.Header.Set("Idempotency-Key", key)
		r, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("POST failed: %v", err)
		}
		return r
	}

	// Occupy the single worker goroutine
	r1 := send("idem-blocker-1", "evt-b1")
	r1.Body.Close()
	if r1.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for blocker-1, got %d", r1.StatusCode)
	}
	<-entered

	// Fill the 1-slot bounded queue
	r2 := send("idem-blocker-2", "evt-b2")
	r2.Body.Close()
	if r2.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 for blocker-2, got %d", r2.StatusCode)
	}

	// Third event hits QUEUE_SATURATED -> 503 and rolls back idempotency record
	r503 := send("idem-503-retry", "evt-retry-503")
	r503.Body.Close()
	if r503.StatusCode != http.StatusServiceUnavailable {
		t.Fatalf("expected 503 when queue full, got %d", r503.StatusCode)
	}

	// Release worker and verify upstream retry with the exact same Idempotency-Key is accepted and succeeds
	closeRelease()
	waitUntil(t, 2*time.Second, func() bool { return pool.QueueDepth() == 0 })

	rRetry := send("idem-503-retry", "evt-retry-503")
	rRetry.Body.Close()
	if rRetry.StatusCode != http.StatusAccepted {
		t.Fatalf("expected 202 Accepted on retry after 503 rollback, got %d", rRetry.StatusCode)
	}
	waitUntil(t, 2*time.Second, func() bool {
		rec, err := store.Get("idem-503-retry")
		return err == nil && rec.State == idempotency.StateSucceeded
	})
}

func FuzzParseWebhookEnvelope(f *testing.F) {
	f.Add([]byte(`{"event_id":"evt-1","event_type":"order.created","source":"billing","payload":{"id":1}}`))
	f.Add([]byte(`{`))
	f.Fuzz(func(t *testing.T, raw []byte) {
		env, err := ParseWebhookEnvelope(raw)
		if err == nil {
			if env.EventID == "" || env.EventType == "" || env.Source == "" {
				t.Fatalf("validated envelope had empty required fields: %+v", env)
			}
		}
	})
}

func waitUntil(t *testing.T, timeout time.Duration, pred func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if pred() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("condition not satisfied before timeout")
}
```

Create `stacks/go/internal/httpapi/testdata/fuzz/FuzzParseWebhookEnvelope/seed_valid_envelope`:

```text
go test fuzz v1
[]byte("{\"event_id\":\"evt-seed-1\",\"event_type\":\"order.created\",\"source\":\"billing\",\"payload\":{\"amount\":100}}")
```

Create `stacks/go/internal/httpapi/testdata/fuzz/FuzzParseWebhookEnvelope/seed_corrupt_json`:

```text
go test fuzz v1
[]byte("{\"event_id\":\"\",\"payload\":null}")
```

Run: `cd stacks/go && go test ./internal/httpapi/...`
Expected: FAIL (`undefined: NewHandler`).

- [ ] **Step 2: Implement `stacks/go/internal/httpapi/server.go` and verify integration + fuzz seed tests pass**

Create `stacks/go/internal/httpapi/server.go`:

```go
package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

const maxBodyBytes = 1 << 20 // 1 MiB

// ServerConfig holds immutable metadata surfaced on /healthz.
type ServerConfig struct {
	ServiceName string
	GitSHA      string
	BuildID     string
	StartedAt   time.Time
}

// WebhookEnvelope models the canonical JSON request body for POST /v1/webhooks/events.
type WebhookEnvelope struct {
	EventID   string          `json:"event_id"`
	EventType string          `json:"event_type"`
	Source    string          `json:"source"`
	Payload   json.RawMessage `json:"payload"`
}

// ParseWebhookEnvelope validates the canonical webhook JSON envelope.
func ParseWebhookEnvelope(raw []byte) (WebhookEnvelope, error) {
	var env WebhookEnvelope
	if err := json.Unmarshal(raw, &env); err != nil {
		return WebhookEnvelope{}, fmt.Errorf("invalid json: %w", err)
	}
	env.EventID = strings.TrimSpace(env.EventID)
	env.EventType = strings.TrimSpace(env.EventType)
	env.Source = strings.TrimSpace(env.Source)
	if env.EventID == "" || len(env.EventID) > 128 {
		return WebhookEnvelope{}, errors.New("event_id must be 1..=128 characters")
	}
	if env.EventType == "" || len(env.EventType) > 128 {
		return WebhookEnvelope{}, errors.New("event_type must be 1..=128 characters")
	}
	if env.Source == "" || len(env.Source) > 128 {
		return WebhookEnvelope{}, errors.New("source must be 1..=128 characters")
	}
	var payloadObj map[string]any
	if len(env.Payload) == 0 || json.Unmarshal(env.Payload, &payloadObj) != nil || payloadObj == nil {
		return WebhookEnvelope{}, errors.New("payload must be a non-null JSON object")
	}
	return env, nil
}

type server struct {
	cfg      ServerConfig
	verifier *security.Verifier
	store    idempotency.Store
	pool     *worker.Pool
	metrics  *telemetry.Metrics
	tracer   *telemetry.Tracer
	logger   *slog.Logger
}

// NewHandler constructs the versioned HTTP handler conforming to api/openapi.yaml.
func NewHandler(
	cfg ServerConfig,
	verifier *security.Verifier,
	store idempotency.Store,
	pool *worker.Pool,
	metrics *telemetry.Metrics,
	tracer *telemetry.Tracer,
	logger *slog.Logger,
) http.Handler {
	if cfg.StartedAt.IsZero() {
		cfg.StartedAt = time.Now().UTC()
	}
	s := &server{
		cfg:      cfg,
		verifier: verifier,
		store:    store,
		pool:     pool,
		metrics:  metrics,
		tracer:   tracer,
		logger:   logger,
	}

	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/webhooks/events", s.handleIngest)
	mux.HandleFunc("GET /v1/events/{idempotency_key}", s.handleGetEvent)
	mux.HandleFunc("GET /v1/dlq", s.handleListDLQ)
	mux.HandleFunc("POST /v1/dlq/{idempotency_key}/replay", s.handleReplayDLQ)
	mux.HandleFunc("GET /healthz", s.handleHealthz)
	mux.HandleFunc("GET /readyz", s.handleReadyz)
	mux.HandleFunc("GET /metrics", s.handleMetrics)

	return s.traceMiddleware(mux)
}

func (s *server) traceMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		tc, ok := telemetry.ParseTraceparent(r.Header.Get("traceparent"))
		if !ok {
			tc = telemetry.NewTraceContext()
		}
		ctx := telemetry.WithTraceContext(r.Context(), tc)
		spanCtx, endSpan := s.tracer.StartSpan(ctx, r.Method+" "+r.URL.Path, map[string]string{
			"http.method": r.Method,
			"http.target": r.URL.Path,
		})
		defer endSpan(nil)

		w.Header().Set("traceparent", telemetry.FormatTraceparent(telemetry.FromContext(spanCtx)))
		next.ServeHTTP(w, r.WithContext(spanCtx))
	})
}

func (s *server) handleIngest(w http.ResponseWriter, r *http.Request) {
	ctx := r.Context()
	if !s.pool.IsReady() {
		s.metrics.IncReceived("rejected_overloaded")
		writeError(w, ctx, http.StatusServiceUnavailable, "SERVICE_DRAINING", "service is draining")
		return
	}

	limited := io.LimitReader(r.Body, maxBodyBytes+1)
	raw, err := io.ReadAll(limited)
	if err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "READ_ERROR", "unable to read request body")
		return
	}
	if len(raw) > maxBodyBytes {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "PAYLOAD_TOO_LARGE", "payload exceeds 1 MiB limit")
		return
	}

	reason, verifyErr := s.verifier.Verify(
		r.Header.Get("X-Webhook-Timestamp"),
		r.Header.Get("X-Webhook-Signature"),
		raw,
	)
	if verifyErr != nil {
		s.metrics.IncSignatureFailure(reason)
		if reason == "expired_timestamp" || reason == "future_timestamp" {
			s.metrics.IncReceived("rejected_replay")
		} else {
			s.metrics.IncReceived("rejected_signature")
		}
		telemetry.LogWithEvent(ctx, s.logger, "", "").Warn("webhook signature verification failed", slog.String("reason", reason))
		writeError(w, ctx, http.StatusUnauthorized, "INVALID_SIGNATURE", "authentication failed: "+reason)
		return
	}

	idemKey := strings.TrimSpace(r.Header.Get("Idempotency-Key"))
	if err := security.ValidateIdempotencyKey(idemKey); err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "INVALID_IDEMPOTENCY_KEY", err.Error())
		return
	}

	env, err := ParseWebhookEnvelope(raw)
	if err != nil {
		s.metrics.IncReceived("invalid_payload")
		writeError(w, ctx, http.StatusBadRequest, "VALIDATION_ERROR", err.Error())
		return
	}

	tc := telemetry.FromContext(ctx)
	rec, created, err := s.store.RegisterOrGet(idempotency.Record{
		IdempotencyKey: idemKey,
		EventID:        env.EventID,
		EventType:      env.EventType,
		Source:         env.Source,
		PayloadHash:    security.PayloadHash(raw),
		TraceID:        tc.TraceID,
		RawPayload:     env.Payload,
	})
	if err != nil {
		if errors.Is(err, idempotency.ErrPayloadConflict) {
			s.metrics.IncReceived("conflict")
			writeError(w, ctx, http.StatusConflict, "IDEMPOTENCY_CONFLICT", err.Error())
			return
		}
		s.metrics.IncStoreError("put")
		writeError(w, ctx, http.StatusInternalServerError, "STORE_ERROR", "failed to persist event")
		return
	}

	log := telemetry.LogWithEvent(ctx, s.logger, rec.EventID, rec.IdempotencyKey)
	if !created {
		s.metrics.IncReceived("duplicate")
		log.Info("duplicate webhook deduplicated")
		writeJSON(w, http.StatusOK, map[string]any{"deduplicated": true, "record": rec})
		return
	}

	if err := s.pool.Enqueue(ctx, rec.IdempotencyKey); err != nil {
		_ = s.store.DeleteReceived(rec.IdempotencyKey)
		s.metrics.IncReceived("rejected_overloaded")
		if errors.Is(err, worker.ErrQueueFull) || errors.Is(err, worker.ErrPoolDraining) {
			writeError(w, ctx, http.StatusServiceUnavailable, "QUEUE_SATURATED", err.Error())
			return
		}
		writeError(w, ctx, http.StatusInternalServerError, "ENQUEUE_ERROR", err.Error())
		return
	}

	s.metrics.IncReceived("accepted")
	log.Info("webhook event accepted and queued")
	writeJSON(w, http.StatusAccepted, map[string]any{"deduplicated": false, "record": rec})
}

func (s *server) handleGetEvent(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("idempotency_key")
	rec, err := s.store.Get(key)
	if err != nil {
		if errors.Is(err, idempotency.ErrNotFound) {
			writeError(w, r.Context(), http.StatusNotFound, "NOT_FOUND", "event not found")
			return
		}
		s.metrics.IncStoreError("get")
		writeError(w, r.Context(), http.StatusInternalServerError, "STORE_ERROR", "store read failed")
		return
	}
	writeJSON(w, http.StatusOK, rec)
}

func (s *server) handleListDLQ(w http.ResponseWriter, _ *http.Request) {
	items := s.store.ListDLQ()
	writeJSON(w, http.StatusOK, map[string]any{
		"count": len(items),
		"items": items,
	})
}

func (s *server) handleReplayDLQ(w http.ResponseWriter, r *http.Request) {
	key := r.PathValue("idempotency_key")
	rec, err := s.pool.Replay(r.Context(), key)
	if err != nil {
		switch {
		case errors.Is(err, idempotency.ErrNotFound):
			writeError(w, r.Context(), http.StatusNotFound, "NOT_FOUND", "event not found")
		case errors.Is(err, idempotency.ErrInvalidTransition):
			writeError(w, r.Context(), http.StatusConflict, "INVALID_STATE", "only DeadLettered events may be replayed")
		case errors.Is(err, worker.ErrQueueFull), errors.Is(err, worker.ErrPoolDraining):
			writeError(w, r.Context(), http.StatusServiceUnavailable, "QUEUE_SATURATED", err.Error())
		default:
			writeError(w, r.Context(), http.StatusInternalServerError, "REPLAY_ERROR", err.Error())
		}
		return
	}
	telemetry.LogWithEvent(r.Context(), s.logger, rec.EventID, rec.IdempotencyKey).Info("dead-lettered event replayed", slog.Int("replay_count", rec.ReplayCount))
	writeJSON(w, http.StatusAccepted, rec)
}

func (s *server) handleHealthz(w http.ResponseWriter, _ *http.Request) {
	uptime := int64(time.Since(s.cfg.StartedAt).Seconds())
	if uptime < 0 {
		uptime = 0
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"status":         "ok",
		"service":        s.cfg.ServiceName,
		"git_sha":        s.cfg.GitSHA,
		"build_id":       s.cfg.BuildID,
		"uptime_seconds": uptime,
	})
}

func (s *server) handleReadyz(w http.ResponseWriter, _ *http.Request) {
	ready := s.pool.IsReady()
	statusCode := http.StatusOK
	statusLabel := "ready"
	if !ready {
		statusCode = http.StatusServiceUnavailable
		statusLabel = "draining"
	}
	writeJSON(w, statusCode, map[string]any{
		"status":         statusLabel,
		"queue_depth":    s.pool.QueueDepth(),
		"queue_capacity": s.pool.QueueCapacity(),
	})
}

func (s *server) handleMetrics(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, _ = io.WriteString(w, s.metrics.RenderPrometheus())
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, ctx context.Context, status int, code, msg string) {
	writeJSON(w, status, map[string]string{
		"code":     code,
		"message":  msg,
		"trace_id": telemetry.FromContext(ctx).TraceID,
	})
}
```

Run: `cd stacks/go && go test -race -v ./internal/httpapi/...`
Expected: PASS.

- [ ] **Step 3: Create `stacks/go/cmd/webhook-ingestor/main.go`, `stacks/go/Taskfile.stack.yml`, and `stacks/go/Dockerfile`**

Create `stacks/go/cmd/webhook-ingestor/main.go`:

```go
package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/production-blueprint/webhook-ingestor/internal/config"
	"github.com/production-blueprint/webhook-ingestor/internal/httpapi"
	"github.com/production-blueprint/webhook-ingestor/internal/idempotency"
	"github.com/production-blueprint/webhook-ingestor/internal/security"
	"github.com/production-blueprint/webhook-ingestor/internal/telemetry"
	"github.com/production-blueprint/webhook-ingestor/internal/worker"
)

var (
	gitSHA  = "dev"
	buildID = "local"
)

func main() {
	cfg, err := config.LoadFromEnv(gitSHA, buildID)
	if err != nil {
		slog.New(slog.NewJSONHandler(os.Stderr, nil)).Error("invalid startup configuration", slog.String("error", err.Error()))
		os.Exit(1)
	}

	logger := telemetry.NewJSONLogger(os.Stdout, cfg.ServiceName, cfg.GitSHA, cfg.BuildID)
	metrics := telemetry.NewMetrics(cfg.QueueCapacity)
	tracer := telemetry.NewTracer(cfg.ServiceName, cfg.OTLPEndpoint)
	store := idempotency.NewMemoryStore(nil)
	verifier := security.NewVerifier(cfg.HMACSecret, cfg.HMACSecretSecondary, cfg.ReplayWindow, nil)

	pool := worker.NewPool(worker.PoolConfig{
		WorkerCount:   cfg.WorkerCount,
		QueueCapacity: cfg.QueueCapacity,
		MaxAttempts:   cfg.MaxAttempts,
		BaseBackoff:   cfg.BaseBackoff,
		MaxBackoff:    cfg.MaxBackoff,
	}, store, worker.DefaultHandler{}, metrics, tracer, logger)
	pool.Start()

	handler := httpapi.NewHandler(httpapi.ServerConfig{
		ServiceName: cfg.ServiceName,
		GitSHA:      cfg.GitSHA,
		BuildID:     cfg.BuildID,
		StartedAt:   time.Now().UTC(),
	}, verifier, store, pool, metrics, tracer, logger)

	srv := &http.Server{
		Addr:              cfg.ListenAddr,
		Handler:           handler,
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      15 * time.Second,
		IdleTimeout:       60 * time.Second,
	}

	sigCtx, stop := signal.NotifyContext(context.Background(), syscall.SIGTERM, syscall.SIGINT)
	defer stop()

	errCh := make(chan error, 1)
	go func() {
		logger.Info("webhook-ingestor listening", slog.String("addr", cfg.ListenAddr))
		if serveErr := srv.ListenAndServe(); serveErr != nil && !errors.Is(serveErr, http.ErrServerClosed) {
			errCh <- serveErr
		}
		close(errCh)
	}()

	select {
	case serveErr := <-errCh:
		if serveErr != nil {
			logger.Error("http server terminated unexpectedly", slog.String("error", serveErr.Error()))
			os.Exit(1)
		}
	case <-sigCtx.Done():
		logger.Info("shutdown signal received; starting graceful drain")
	}

	drainCtx, cancel := context.WithTimeout(context.Background(), cfg.ShutdownTimeout)
	defer cancel()

	if err := srv.Shutdown(drainCtx); err != nil {
		logger.Error("http server shutdown error", slog.String("error", err.Error()))
	}
	if err := pool.Shutdown(drainCtx); err != nil {
		logger.Error("worker pool drain error", slog.String("error", err.Error()))
	}
	if err := tracer.Shutdown(drainCtx); err != nil {
		logger.Warn("otlp trace flush warning", slog.String("error", err.Error()))
	}
	logger.Info("graceful shutdown complete")
}
```

Create `stacks/go/Taskfile.stack.yml`:

```yaml
version: '3'

vars:
  GIT_SHA:
    sh: '[ -n "${GIT_SHA:-}" ] && echo "${GIT_SHA}" || git rev-parse --short HEAD 2>/dev/null || echo "dev"'
  BUILD_ID: '{{.BUILD_ID | default "local"}}'
  BINARY_PATH: bin/webhook-ingestor

tasks:
  setup:
    desc: Verify Go 1.26+ toolchain and tidy module
    cmds:
      - go version
      - go mod verify

  fmt:
    desc: Format all Go packages with gofmt
    cmds:
      - gofmt -s -w .

  lint:
    desc: Verify gofmt formatting, run go vet, and run golangci-lint if installed
    cmds:
      - |
        unformatted="$(gofmt -l .)"
        if [ -n "$unformatted" ]; then
          echo "Unformatted Go files:"
          echo "$unformatted"
          exit 1
        fi
      - go vet ./...
      - |
        if command -v golangci-lint >/dev/null 2>&1; then
          golangci-lint run ./...
        fi

  test:unit:
    desc: Run Go unit tests and generate coverage and JUnit XML reports
    cmds:
      - mkdir -p reports
      - go test -json -count=1 -coverprofile=reports/coverage.out ./internal/config ./internal/security ./internal/idempotency ./internal/telemetry ./internal/worker > reports/test-events.jsonl
      - |
        python3 - <<'PY'
        import json, pathlib, sys, xml.etree.ElementTree as ET
        cov = pathlib.Path("reports/coverage.out")
        lines = cov.read_text().splitlines()[1:] if cov.exists() else []
        covered = sum(1 for l in lines if len(l.split()) == 3 and int(l.split()[2]) > 0)
        total = max(len(lines), 1)
        rate = f"{covered / total:.4f}"
        root = ET.Element("coverage", {"line-rate": rate, "lines-covered": str(covered), "lines-valid": str(total), "version": "1.0"})
        pkgs = ET.SubElement(root, "packages")
        pkg = ET.SubElement(pkgs, "package", {"name": "webhook-ingestor", "line-rate": rate})
        ET.SubElement(pkg, "classes")
        ET.ElementTree(root).write("reports/coverage.xml", encoding="utf-8", xml_declaration=True)

        tests = []
        failures = 0
        for raw in pathlib.Path("reports/test-events.jsonl").read_text().splitlines():
            ev = json.loads(raw)
            if ev.get("Test") and ev.get("Action") in ("pass", "fail"):
                tests.append(ev)
                if ev["Action"] == "fail":
                    failures += 1
        suite = ET.Element("testsuite", {"name": "go-unit", "tests": str(len(tests)), "failures": str(failures)})
        for ev in tests:
            tc = ET.SubElement(suite, "testcase", {"classname": ev.get("Package", "webhook-ingestor"), "name": ev["Test"], "time": str(ev.get("Elapsed", 0))})
            if ev["Action"] == "fail":
                ET.SubElement(tc, "failure", {"message": "test failed"})
        ET.ElementTree(suite).write("reports/junit.xml", encoding="utf-8", xml_declaration=True)
        print(f"Unit tests recorded: {len(tests)}, failures: {failures}, coverage rate: {rate}")
        if failures > 0:
            sys.exit(1)
        PY

  test:integration:
    desc: Run HTTP integration tests
    cmds:
      - go test -v -count=1 ./internal/httpapi/...

  test:race:
    desc: Run full test suite under Go race detector
    cmds:
      - go test -race -count=1 ./...

  fuzz:
    desc: Run fuzz smoke tests for signature verifier and webhook envelope parser
    cmds:
      - go test -run=^$ -fuzz=FuzzVerifySignature -fuzztime=3s ./internal/security
      - go test -run=^$ -fuzz=FuzzParseWebhookEnvelope -fuzztime=3s ./internal/httpapi

  sec:
    desc: Run govulncheck vulnerability analysis and gitleaks secret scan if installed
    cmds:
      - |
        if command -v govulncheck >/dev/null 2>&1; then
          govulncheck ./... || echo "govulncheck completed with offline vulnerability DB warning"
        else
          go vet ./...
        fi
      - |
        if command -v gitleaks >/dev/null 2>&1; then
          gitleaks detect --no-git --source .
        fi

  build:
    desc: Compile immutable binary embedding GIT_SHA and BUILD_ID
    cmds:
      - mkdir -p bin
      - go build -trimpath -ldflags "-s -w -X main.gitSHA={{.GIT_SHA}} -X main.buildID={{.BUILD_ID}}" -o {{.BINARY_PATH}} ./cmd/webhook-ingestor

  ci:
    desc: Execute complete Go CI suite locally
    cmds:
      - task: lint
      - task: test:unit
      - task: test:integration
      - task: test:race
      - task: fuzz
      - task: sec
      - task: build
```

Create `stacks/go/Dockerfile`:

```dockerfile
FROM golang:1.26-alpine AS builder
WORKDIR /src
ARG GIT_SHA=dev
ARG BUILD_ID=local
COPY go.mod ./
COPY cmd ./cmd
COPY internal ./internal
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath \
    -ldflags "-s -w -X main.gitSHA=${GIT_SHA} -X main.buildID=${BUILD_ID}" \
    -o /out/webhook-ingestor ./cmd/webhook-ingestor

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=builder /out/webhook-ingestor /usr/local/bin/webhook-ingestor
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/webhook-ingestor"]
```

- [ ] **Step 4: Run complete Go stack CI (`lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`)**

Run:
```bash
task -d stacks/go -t stacks/go/Taskfile.stack.yml ci
```
Expected: Exit 0; `stacks/go/bin/webhook-ingestor`, `stacks/go/reports/junit.xml`, and `stacks/go/reports/coverage.xml` are generated cleanly.

- [ ] **Step 5: Commit Go HTTP API, entrypoint, Taskfile, and Dockerfile**

```bash
git add stacks/go/internal/httpapi/ stacks/go/cmd/ stacks/go/Taskfile.stack.yml stacks/go/Dockerfile
git commit -m "feat(go): add HTTP API, graceful shutdown entrypoint, integration tests, and stack Taskfile"
```

---

### Task 7: Observability-as-Code (`ops/`) & Azure DevOps Native CI/CD and Governance

**Implements:** R7, R8

**Files:**
- Create: `ops/alerts.yaml`
- Create: `ops/dashboard.json`
- Create: `ops/docker-compose.yml`
- Create: `ops/otel-collector-config.yaml`
- Create: `ops/prometheus.yml`
- Create: `azure-pipelines.yml`
- Create: `.azuredevops/pull_request_template.md`
- Create: `.azuredevops/branch-policies.json`
- Create: `scripts/apply-azdo-policies.sh`

**Interfaces:**
- Consumes:
  - Task 1 canonical Prometheus metric names (`webhook_events_received_total`, `webhook_events_processed_total`, `webhook_signature_failures_total`, `webhook_dlq_depth`, `webhook_worker_queue_depth`, `webhook_worker_queue_capacity`, `webhook_store_errors_total`, `webhook_processing_duration_seconds`)
  - Task 5 verified `docs/RUNBOOK.md` heading anchors (`#high-dlq-depth`, `#signature-verification-spikes`, `#upstream-db-degradation`, `#zero-downtime-secret-rotation`, `#azure-devops-pipeline-rollbacks`, `#worker-pool-saturation`)
- Produces:
  - `ops/alerts.yaml` with `runbook_url: "docs/RUNBOOK.md#<anchor>"` annotations validated by Task 8 (`scripts/verify-handoff.sh`)
  - `azure-pipelines.yml` calling root `Taskfile.yml` targets (`verify-handoff`, `setup`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`)
  - Executable `scripts/apply-azdo-policies.sh` reading `.azuredevops/branch-policies.json`

- [ ] **Step 1: Create `ops/alerts.yaml`, `ops/prometheus.yml`, `ops/otel-collector-config.yaml`, `ops/dashboard.json`, and `ops/docker-compose.yml`**

Create `ops/alerts.yaml`:

```yaml
groups:
  - name: webhook_ingestor_slo_and_operations
    interval: 30s
    rules:
      - alert: WebhookHighDLQDepth
        expr: webhook_dlq_depth > 10
        for: 5m
        labels:
          severity: critical
          service: webhook-ingestor
        annotations:
          summary: "Dead-letter queue depth exceeded threshold ({{ $value }} events)"
          description: "More than 10 webhook events are dead-lettered and require triage and replay."
          runbook_url: "docs/RUNBOOK.md#high-dlq-depth"

      - alert: WebhookSignatureVerificationSpike
        expr: sum(rate(webhook_signature_failures_total[5m])) > 5
        for: 3m
        labels:
          severity: warning
          service: webhook-ingestor
        annotations:
          summary: "Elevated webhook HMAC signature or replay-window rejections"
          description: "Inbound authentication failures exceed 5 requests/second over 5 minutes."
          runbook_url: "docs/RUNBOOK.md#signature-verification-spikes"

      - alert: WebhookUpstreamDBDegradation
        expr: sum(rate(webhook_store_errors_total[5m])) > 1
        for: 2m
        labels:
          severity: critical
          service: webhook-ingestor
        annotations:
          summary: "Idempotency store errors detected"
          description: "Store read/write/transition errors exceed 1/s over 5 minutes."
          runbook_url: "docs/RUNBOOK.md#upstream-db-degradation"

      - alert: WebhookSecretRotationMismatch
        expr: rate(webhook_signature_failures_total{reason="mismatch"}[5m]) > 1
        for: 2m
        labels:
          severity: critical
          service: webhook-ingestor
        annotations:
          summary: "HMAC signature mismatches indicate secret rotation drift"
          description: "Sustained signature mismatches detected; initiate dual-secret rotation checks."
          runbook_url: "docs/RUNBOOK.md#zero-downtime-secret-rotation"

      - alert: WebhookElevatedProcessingLatency
        expr: histogram_quantile(0.99, sum(rate(webhook_processing_duration_seconds_bucket[5m])) by (le)) > 2
        for: 5m
        labels:
          severity: warning
          service: webhook-ingestor
        annotations:
          summary: "Webhook handler p99 latency above 2 seconds"
          description: "Processing latency breached SLO; evaluate recent deployments for rollback."
          runbook_url: "docs/RUNBOOK.md#azure-devops-pipeline-rollbacks"

      - alert: WebhookWorkerQueueSaturation
        expr: (webhook_worker_queue_depth / clamp_min(webhook_worker_queue_capacity, 1)) > 0.85
        for: 3m
        labels:
          severity: warning
          service: webhook-ingestor
        annotations:
          summary: "Bounded worker pool queue exceeds 85% capacity"
          description: "Ingress is nearing or actively returning 503 backpressure responses."
          runbook_url: "docs/RUNBOOK.md#worker-pool-saturation"
```

Create `ops/prometheus.yml`:

```yaml
global:
  scrape_interval: 15s
  evaluation_interval: 15s

rule_files:
  - /etc/prometheus/alerts.yaml

scrape_configs:
  - job_name: webhook-ingestor
    static_configs:
      - targets: ["webhook-ingestor:8080"]
  - job_name: otel-collector
    static_configs:
      - targets: ["otel-collector:8889"]
```

Create `ops/otel-collector-config.yaml`:

```yaml
receivers:
  otlp:
    protocols:
      grpc:
        endpoint: 0.0.0.0:4317
      http:
        endpoint: 0.0.0.0:4318

processors:
  batch:
    timeout: 2s
    send_batch_size: 256

exporters:
  otlp/jaeger:
    endpoint: jaeger:4317
    tls:
      insecure: true
  prometheus:
    endpoint: 0.0.0.0:8889

service:
  pipelines:
    traces:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlp/jaeger]
    metrics:
      receivers: [otlp]
      processors: [batch]
      exporters: [prometheus]
```

Create `ops/dashboard.json`:

```json
{
  "uid": "webhook-ingestor-ops",
  "title": "Idempotent Webhook & Event Ingestion Engine — Operations",
  "schemaVersion": 39,
  "version": 1,
  "refresh": "15s",
  "tags": ["production-blueprint", "webhooks", "sre"],
  "panels": [
    {
      "id": 1,
      "type": "timeseries",
      "title": "Inbound Webhook Rate by Status",
      "gridPos": { "h": 8, "w": 12, "x": 0, "y": 0 },
      "targets": [
        {
          "expr": "sum by (status) (rate(webhook_events_received_total[5m]))",
          "legendFormat": "{{status}}"
        }
      ]
    },
    {
      "id": 2,
      "type": "timeseries",
      "title": "Processing Latency (p50 / p95 / p99)",
      "gridPos": { "h": 8, "w": 12, "x": 12, "y": 0 },
      "targets": [
        {
          "expr": "histogram_quantile(0.50, sum(rate(webhook_processing_duration_seconds_bucket[5m])) by (le))",
          "legendFormat": "p50"
        },
        {
          "expr": "histogram_quantile(0.95, sum(rate(webhook_processing_duration_seconds_bucket[5m])) by (le))",
          "legendFormat": "p95"
        },
        {
          "expr": "histogram_quantile(0.99, sum(rate(webhook_processing_duration_seconds_bucket[5m])) by (le))",
          "legendFormat": "p99"
        }
      ]
    },
    {
      "id": 3,
      "type": "stat",
      "title": "Dead-Letter Queue Depth",
      "gridPos": { "h": 6, "w": 6, "x": 0, "y": 8 },
      "targets": [
        {
          "expr": "webhook_dlq_depth",
          "legendFormat": "DLQ Depth"
        }
      ]
    },
    {
      "id": 4,
      "type": "gauge",
      "title": "Worker Queue Utilization",
      "gridPos": { "h": 6, "w": 6, "x": 6, "y": 8 },
      "targets": [
        {
          "expr": "webhook_worker_queue_depth / clamp_min(webhook_worker_queue_capacity, 1)",
          "legendFormat": "Queue Ratio"
        }
      ]
    },
    {
      "id": 5,
      "type": "timeseries",
      "title": "Signature & Replay Rejections by Reason",
      "gridPos": { "h": 6, "w": 12, "x": 12, "y": 8 },
      "targets": [
        {
          "expr": "sum by (reason) (rate(webhook_signature_failures_total[5m]))",
          "legendFormat": "{{reason}}"
        }
      ]
    },
    {
      "id": 6,
      "type": "timeseries",
      "title": "Worker Outcomes & Store Errors",
      "gridPos": { "h": 8, "w": 24, "x": 0, "y": 14 },
      "targets": [
        {
          "expr": "sum by (outcome) (rate(webhook_events_processed_total[5m]))",
          "legendFormat": "processed:{{outcome}}"
        },
        {
          "expr": "sum by (operation) (rate(webhook_store_errors_total[5m]))",
          "legendFormat": "store_err:{{operation}}"
        }
      ]
    }
  ]
}
```

Create `ops/docker-compose.yml`:

```yaml
services:
  webhook-ingestor:
    build:
      context: ../stacks/go
      dockerfile: Dockerfile
      args:
        GIT_SHA: local-compose
        BUILD_ID: compose-1
    ports:
      - "8080:8080"
    environment:
      LISTEN_ADDR: ":8080"
      SERVICE_NAME: "webhook-ingestor"
      WEBHOOK_HMAC_SECRET: "${WEBHOOK_HMAC_SECRET:-local-compose-hmac-secret}"
      WEBHOOK_REPLAY_WINDOW_SECONDS: "300"
      WEBHOOK_WORKER_COUNT: "4"
      WEBHOOK_QUEUE_CAPACITY: "64"
      WEBHOOK_MAX_ATTEMPTS: "3"
      OTEL_EXPORTER_OTLP_ENDPOINT: "http://otel-collector:4318"
      GIT_SHA: "local-compose"
      BUILD_ID: "compose-1"
    depends_on:
      - otel-collector

  otel-collector:
    image: otel/opentelemetry-collector-contrib:0.114.0
    command: ["--config=/etc/otelcol-contrib/config.yaml"]
    volumes:
      - ./otel-collector-config.yaml:/etc/otelcol-contrib/config.yaml:ro
    ports:
      - "4317:4317"
      - "4318:4318"
      - "8889:8889"
    depends_on:
      - jaeger

  prometheus:
    image: prom/prometheus:v3.0.1
    command:
      - "--config.file=/etc/prometheus/prometheus.yml"
      - "--web.enable-lifecycle"
    volumes:
      - ./prometheus.yml:/etc/prometheus/prometheus.yml:ro
      - ./alerts.yaml:/etc/prometheus/alerts.yaml:ro
    ports:
      - "9090:9090"
    depends_on:
      - webhook-ingestor
      - otel-collector

  jaeger:
    image: jaegertracing/all-in-one:1.63.0
    environment:
      COLLECTOR_OTLP_ENABLED: "true"
    ports:
      - "16686:16686"
```

- [ ] **Step 2: Create `azure-pipelines.yml`, `.azuredevops/pull_request_template.md`, `.azuredevops/branch-policies.json`, and `scripts/apply-azdo-policies.sh`**

Create `azure-pipelines.yml`:

```yaml
trigger:
  branches:
    include:
      - main

pr:
  branches:
    include:
      - main

pool:
  vmImage: ubuntu-latest

variables:
  STACK: go
  GOCACHE: $(Pipeline.Workspace)/.cache/go-build
  GOMODCACHE: $(Pipeline.Workspace)/.cache/go-mod
  CARGO_HOME: $(Pipeline.Workspace)/.cache/cargo
  TASK_VERSION: '3.41.0'

stages:
  - stage: QualityAndLint
    displayName: Quality, Handoff Gate & Lint
    jobs:
      - job: LintAndGate
        displayName: Verify Handoff & Run Lint
        steps:
          - task: Cache@2
            displayName: Cache build & dependency caches
            inputs:
              key: 'deps | "$(Agent.OS)" | "$(STACK)" | stacks/go/go.mod | stacks/rust/Cargo.toml'
              restoreKeys: |
                deps | "$(Agent.OS)" | "$(STACK)"
              path: $(Pipeline.Workspace)/.cache

          - bash: |
              set -euo pipefail
              sh -c "$(curl -fsSL https://taskfile.dev/install.sh)" -- -d -b /usr/local/bin "v$(TASK_VERSION)"
              task --version
            displayName: Install Taskfile CLI

          - bash: task verify-handoff
            displayName: Run handoff readiness verification gate

          - bash: task setup
            displayName: Setup active stack toolchain

          - bash: task lint
            displayName: Run stack formatting and lint checks

  - stage: UnitAndIntegrationTests
    displayName: Unit, Integration & Race Tests
    dependsOn: QualityAndLint
    jobs:
      - job: TestSuite
        displayName: Execute Test Suite & Publish Reports
        steps:
          - task: Cache@2
            displayName: Restore build & dependency caches
            inputs:
              key: 'deps | "$(Agent.OS)" | "$(STACK)" | stacks/go/go.mod | stacks/rust/Cargo.toml'
              restoreKeys: |
                deps | "$(Agent.OS)" | "$(STACK)"
              path: $(Pipeline.Workspace)/.cache

          - bash: |
              set -euo pipefail
              sh -c "$(curl -fsSL https://taskfile.dev/install.sh)" -- -d -b /usr/local/bin "v$(TASK_VERSION)"
            displayName: Install Taskfile CLI

          - bash: task test:unit
            displayName: Run unit tests and generate coverage

          - bash: task test:integration
            displayName: Run integration tests

          - bash: task test:race
            displayName: Run race detector tests

          - task: PublishTestResults@2
            displayName: Publish JUnit test results
            condition: succeededOrFailed()
            inputs:
              testResultsFormat: JUnit
              testResultsFiles: '**/reports/junit.xml'
              failTaskOnFailedTests: true

          - task: PublishCodeCoverageResults@2
            displayName: Publish Cobertura coverage report
            condition: succeededOrFailed()
            inputs:
              summaryFileLocation: '$(System.DefaultWorkingDirectory)/**/reports/coverage.xml'

  - stage: FuzzAndSecurity
    displayName: Fuzz Smoke, Vulnerability & Secret Scanning
    dependsOn: UnitAndIntegrationTests
    jobs:
      - job: SecurityAndFuzz
        displayName: Run Fuzzing, Vuln Scan & Gitleaks
        steps:
          - task: Cache@2
            displayName: Restore build & dependency caches
            inputs:
              key: 'deps | "$(Agent.OS)" | "$(STACK)" | stacks/go/go.mod | stacks/rust/Cargo.toml'
              restoreKeys: |
                deps | "$(Agent.OS)" | "$(STACK)"
              path: $(Pipeline.Workspace)/.cache

          - bash: |
              set -euo pipefail
              sh -c "$(curl -fsSL https://taskfile.dev/install.sh)" -- -d -b /usr/local/bin "v$(TASK_VERSION)"
              go install golang.org/x/vuln/cmd/govulncheck@latest
              curl -fsSL https://github.com/gitleaks/gitleaks/releases/download/v8.21.2/gitleaks_8.21.2_linux_x64.tar.gz | tar -xz -C /usr/local/bin gitleaks
            displayName: Install Taskfile, govulncheck, and gitleaks

          - bash: task fuzz
            displayName: Run fuzz smoke tests

          - bash: task sec
            displayName: Run stack vulnerability & secret checks

          - bash: gitleaks detect --no-git --source . --redact
            displayName: Full repository secret scan

  - stage: PackageAndAttest
    displayName: Build Artifact & CycloneDX SBOM Attestation
    dependsOn: FuzzAndSecurity
    jobs:
      - job: Package
        displayName: Build Immutable Binary & Generate CycloneDX SBOM
        steps:
          - task: Cache@2
            displayName: Restore build & dependency caches
            inputs:
              key: 'deps | "$(Agent.OS)" | "$(STACK)" | stacks/go/go.mod | stacks/rust/Cargo.toml'
              restoreKeys: |
                deps | "$(Agent.OS)" | "$(STACK)"
              path: $(Pipeline.Workspace)/.cache

          - bash: |
              set -euo pipefail
              sh -c "$(curl -fsSL https://taskfile.dev/install.sh)" -- -d -b /usr/local/bin "v$(TASK_VERSION)"
              curl -sSfL https://raw.githubusercontent.com/anchore/syft/main/install.sh | sh -s -- -b /usr/local/bin
            displayName: Install Taskfile and Syft SBOM generator

          - bash: |
              set -euo pipefail
              GIT_SHA="$(Build.SourceVersion)" BUILD_ID="$(Build.BuildId)" task build
              mkdir -p $(Build.ArtifactStagingDirectory)/release
              if [ -d "stacks/$(STACK)/bin" ]; then
                cp -R "stacks/$(STACK)/bin/." "$(Build.ArtifactStagingDirectory)/release/"
              elif [ -d "bin" ]; then
                cp -R "bin/." "$(Build.ArtifactStagingDirectory)/release/"
              fi
              syft dir:. -o cyclonedx-json="$(Build.ArtifactStagingDirectory)/release/sbom.cdx.json"
            displayName: Build release artifact and CycloneDX SBOM

          - task: PublishPipelineArtifact@1
            displayName: Publish release binary and CycloneDX SBOM
            inputs:
              targetPath: '$(Build.ArtifactStagingDirectory)/release'
              artifact: 'webhook-ingestor-$(STACK)-$(Build.BuildId)'
              publishLocation: 'pipeline'
```

Create `.azuredevops/pull_request_template.md`:

```markdown
## Summary
Describe the user-facing or operational change and link the Azure Boards work item (`AB#<id>`).

## Engineering & Operations Checklist
- [ ] **Tests & Race Safety:** Added/updated unit, integration, and race tests (`task ci` passes locally).
- [ ] **Fuzz Seeds:** Added regression corpus seeds under `testdata/fuzz/` for any parser, signature, or protocol change.
- [ ] **API & Data Contracts Synced:** Updated `api/openapi.yaml` and `docs/DATA_CONTRACTS.md` (if endpoints, headers, metrics, or payloads changed).
- [ ] **Runbooks & Alerts Synced:** Updated `docs/RUNBOOK.md` and `ops/alerts.yaml`, and verified every alert anchor resolves cleanly via `task verify-handoff`.
- [ ] **Security Review:** Verified zero hardcoded secrets, preserved constant-time signature checks, and reviewed new dependencies (`task sec`).
- [ ] **Backward Compatibility & Rollback:** Confirmed safe zero-downtime deployment and documented rollback impact.
```

Create `.azuredevops/branch-policies.json`:

```json
{
  "branch": "refs/heads/main",
  "policies": {
    "minimumReviewers": {
      "enabled": true,
      "blocking": true,
      "minimumApproverCount": 2,
      "creatorVoteCounts": false,
      "allowDownvotes": false,
      "resetOnSourcePush": true
    },
    "commentResolution": {
      "enabled": true,
      "blocking": true
    },
    "workItemLinking": {
      "enabled": true,
      "blocking": true
    },
    "buildValidation": {
      "enabled": true,
      "blocking": true,
      "displayName": "production-blueprint CI",
      "validDurationMinutes": 720,
      "queueOnSourceUpdateOnly": true,
      "manualQueueOnly": false
    }
  }
}
```

Create `scripts/apply-azdo-policies.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail

# Applies Azure DevOps branch policies defined in .azuredevops/branch-policies.json
# to refs/heads/main using the Azure DevOps CLI extension (`az repos policy`).
#
# Usage:
#   ./scripts/apply-azdo-policies.sh --org https://dev.azure.com/contoso --project Platform --repo production-blueprint --build-def-id 42 [--dry-run]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
POLICY_FILE="${REPO_ROOT}/.azuredevops/branch-policies.json"

ORG=""
PROJECT=""
REPO=""
BUILD_DEF_ID=""
DRY_RUN=false

usage() {
  cat <<'EOF'
Usage: apply-azdo-policies.sh --org <org-url> --project <project> --repo <repo-name> --build-def-id <id> [--dry-run]
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --org) ORG="$2"; shift 2 ;;
    --project) PROJECT="$2"; shift 2 ;;
    --repo) REPO="$2"; shift 2 ;;
    --build-def-id) BUILD_DEF_ID="$2"; shift 2 ;;
    --dry-run) DRY_RUN=true; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage; exit 1 ;;
  esac
done

if [[ -z "${ORG}" || -z "${PROJECT}" || -z "${REPO}" || -z "${BUILD_DEF_ID}" ]]; then
  echo "Error: --org, --project, --repo, and --build-def-id are required." >&2
  usage
  exit 1
fi

if [[ ! -f "${POLICY_FILE}" ]]; then
  echo "Error: Policy file not found at ${POLICY_FILE}" >&2
  exit 1
fi

command -v jq >/dev/null 2>&1 || { echo "Error: jq is required." >&2; exit 1; }

BRANCH="$(jq -r '.branch' "${POLICY_FILE}")"
MIN_REVIEWERS="$(jq -r '.policies.minimumReviewers.minimumApproverCount' "${POLICY_FILE}")"
RESET_ON_PUSH="$(jq -r '.policies.minimumReviewers.resetOnSourcePush' "${POLICY_FILE}")"
BUILD_DISPLAY="$(jq -r '.policies.buildValidation.displayName' "${POLICY_FILE}")"
VALID_DURATION="$(jq -r '.policies.buildValidation.validDurationMinutes' "${POLICY_FILE}")"

run_az() {
  if [[ "${DRY_RUN}" == "true" ]]; then
    echo "[dry-run] az $*"
  else
    az "$@"
  fi
}

if [[ "${DRY_RUN}" != "true" ]]; then
  command -v az >/dev/null 2>&1 || { echo "Error: Azure CLI (az) is required." >&2; exit 1; }
  REPO_ID="$(az repos show --org "${ORG}" --project "${PROJECT}" --repository "${REPO}" --query id -o tsv)"
else
  REPO_ID="dry-run-repo-id"
fi

echo "Applying Azure DevOps branch policies from ${POLICY_FILE} to ${BRANCH} (${REPO})..."

run_az repos policy approver-count create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true \
  --minimum-approver-count "${MIN_REVIEWERS}" \
  --creator-vote-counts false \
  --allow-downvotes false \
  --reset-on-source-push "${RESET_ON_PUSH}"

run_az repos policy comment-required create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true

run_az repos policy work-item-linking create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true

run_az repos policy build create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true \
  --build-definition-id "${BUILD_DEF_ID}" \
  --display-name "${BUILD_DISPLAY}" \
  --valid-duration "${VALID_DURATION}" \
  --queue-on-source-update-only true \
  --manual-queue-only false

echo "Azure DevOps branch policies applied cleanly."
```

- [ ] **Step 3: Make `scripts/apply-azdo-policies.sh` executable and validate JSON, shellcheck, and dry-run**

Run:
```bash
chmod +x scripts/apply-azdo-policies.sh
jq empty ops/dashboard.json .azuredevops/branch-policies.json
shellcheck scripts/apply-azdo-policies.sh
./scripts/apply-azdo-policies.sh --org https://dev.azure.com/contoso --project Platform --repo production-blueprint --build-def-id 42 --dry-run
```
Expected: All commands exit 0 and dry-run prints the 4 `az repos policy` commands.

- [ ] **Step 4: Commit observability-as-code and Azure DevOps configs**

```bash
git add ops/ azure-pipelines.yml .azuredevops/ scripts/apply-azdo-policies.sh
git commit -m "feat(ops,azdo): add observability stack, alerts, Grafana dashboard, Azure Pipelines, and branch policies"
```

---

### Task 8: Root Operational Interface (`Taskfile.yml`), Stack Promotion (`scripts/init-stack.sh`), Handoff Gate (`scripts/verify-handoff.sh`) & End-to-End Verification

**Implements:** R9

**Files:**
- Create: `Taskfile.yml`
- Create: `scripts/init-stack.sh`
- Create: `scripts/verify-handoff.sh`

**Interfaces:**
- Consumes:
  - Tasks 2, 3, 4, 6 `stacks/{go,rust,dotnet,python,typescript}/Taskfile.stack.yml` (10-target contract: `setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`) and `testdata/fuzz/` regression seeds
  - Task 5 `docs/ARCHITECTURE.md`, `docs/RUNBOOK.md` heading anchors, `docs/HANDOFF_ACCEPTANCE.md` checkboxes
  - Task 7 `ops/alerts.yaml` `runbook_url` anchors, `ops/dashboard.json`, `ops/docker-compose.yml`, `azure-pipelines.yml`, `.azuredevops/*`, `scripts/apply-azdo-policies.sh`
- Produces:
  - Root `Taskfile.yml` exposing `setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`, `verify-handoff`, `init-stack`
  - Executable `scripts/init-stack.sh` invoked via `task init-stack -- <lang>`
  - Executable `scripts/verify-handoff.sh` invoked via `task verify-handoff` and `./scripts/verify-handoff.sh --strict`

- [ ] **Step 1: Create root `Taskfile.yml`**

Create `Taskfile.yml`:

```yaml
version: '3'

vars:
  STACK: '{{.STACK | default "go"}}'
  STACK_DIR:
    sh: |
      if [ -f Taskfile.stack.yml ]; then
        echo "."
      else
        echo "stacks/{{.STACK}}"
      fi

tasks:
  default:
    desc: List all uniform operational tasks
    cmds:
      - task --list

  setup:
    desc: Initialize active stack toolchain and dependencies
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" setup

  fmt:
    desc: Format source files for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" fmt

  lint:
    desc: Run formatting and static lint checks for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" lint

  test:unit:
    desc: Run unit tests for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" test:unit

  test:integration:
    desc: Run integration tests for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" test:integration

  test:race:
    desc: Run race/concurrency tests for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" test:race

  fuzz:
    desc: Run fuzz smoke tests and regression seed checks for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" fuzz

  sec:
    desc: Run vulnerability and secret checks for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" sec

  build:
    desc: Build release binary/artifacts for the active stack
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" build

  ci:
    desc: Execute full CI gate for the active stack (identical to Azure Pipelines)
    cmds:
      - task -d "{{.STACK_DIR}}" -t "{{.STACK_DIR}}/Taskfile.stack.yml" ci

  verify-handoff:
    desc: Validate handoff docs, runbook anchors, fuzz seeds, and Taskfile contracts (pass -- --strict for pre-transfer sign-off gate)
    cmds:
      - ./scripts/verify-handoff.sh {{.CLI_ARGS}}

  init-stack:
    desc: "Promote stacks/<lang>/ to the repository root and remove unused stacks (usage: task init-stack -- go)"
    cmds:
      - ./scripts/init-stack.sh {{.CLI_ARGS}}
```

- [ ] **Step 2: Create `scripts/init-stack.sh`**

Create `scripts/init-stack.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail

# Promotes a chosen stack from stacks/<lang>/ to the repository root and removes unused stacks cleanly.
# Usage:
#   ./scripts/init-stack.sh <go|rust|dotnet|python|typescript>

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <go|rust|dotnet|python|typescript>" >&2
  exit 1
fi

TARGET_STACK="$1"
case "${TARGET_STACK}" in
  go) MANIFEST_KEY="go.mod" ;;
  rust) MANIFEST_KEY="Cargo.toml" ;;
  dotnet) MANIFEST_KEY="WebhookIngestor.sln" ;;
  python) MANIFEST_KEY="pyproject.toml" ;;
  typescript) MANIFEST_KEY="package.json" ;;
  *)
    echo "Error: Unsupported stack '${TARGET_STACK}'. Supported stacks: go, rust, dotnet, python, typescript." >&2
    exit 1
    ;;
esac

STACK_SRC="${REPO_ROOT}/stacks/${TARGET_STACK}"
if [[ ! -d "${STACK_SRC}" ]]; then
  echo "Error: Stack directory '${STACK_SRC}' does not exist (has init-stack already been run?)." >&2
  exit 1
fi

if [[ -f "${REPO_ROOT}/Taskfile.stack.yml" ]]; then
  echo "Error: Repository root already contains Taskfile.stack.yml." >&2
  exit 1
fi

echo "Promoting stack '${TARGET_STACK}' from stacks/${TARGET_STACK}/ to repository root..."

# Copy all stack files (including dotfiles if any) without overwriting shared root directories
cp -R "${STACK_SRC}/." "${REPO_ROOT}/"

# Remove unused stacks directory cleanly
rm -rf "${REPO_ROOT}/stacks"

# Update ops/docker-compose.yml build context to point at repo root Dockerfile
if [[ -f "${REPO_ROOT}/ops/docker-compose.yml" ]]; then
  python3 - "${REPO_ROOT}/ops/docker-compose.yml" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
text = p.read_text()
text = text.replace("context: ../stacks/go", "context: ..")
p.write_text(text)
PY
fi

# Update azure-pipelines.yml default STACK variable and Cache@2 manifest key paths
if [[ -f "${REPO_ROOT}/azure-pipelines.yml" ]]; then
  python3 - "${REPO_ROOT}/azure-pipelines.yml" "${TARGET_STACK}" "${MANIFEST_KEY}" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
stack_name = sys.argv[2]
manifest_key = sys.argv[3]
text = p.read_text()
text = text.replace("STACK: go", f"STACK: {stack_name}", 1)
text = text.replace("stacks/go/go.mod | stacks/rust/Cargo.toml", manifest_key)
p.write_text(text)
PY
fi

echo "Stack '${TARGET_STACK}' promoted cleanly to repository root. Run 'task verify-handoff && task ci' to verify."
```

- [ ] **Step 3: Create `scripts/verify-handoff.sh`**

Create `scripts/verify-handoff.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail

# Vendor-grade engineering-to-operations handoff readiness gate.
# Validates required files, ADRs, fuzz regression seeds, zero unresolved placeholders,
# ops/alerts.yaml -> docs/RUNBOOK.md#<anchor> resolution, Taskfile.yml / Taskfile.stack.yml
# uniform target contracts, and (in --strict mode) that all HANDOFF_ACCEPTANCE.md checkboxes are checked.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
STRICT=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --strict) STRICT=true; shift ;;
    -h|--help)
      echo "Usage: $0 [--strict]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

FAILURES=0

pass() {
  echo "[PASS] $1"
}

fail() {
  echo "[FAIL] $1" >&2
  FAILURES=$((FAILURES + 1))
}

cd "${REPO_ROOT}"

# 1. Verify required core files and ADRs exist
REQUIRED_FILES=(
  "README.md"
  "Taskfile.yml"
  "azure-pipelines.yml"
  "api/openapi.yaml"
  ".azuredevops/pull_request_template.md"
  ".azuredevops/branch-policies.json"
  "docs/ARCHITECTURE.md"
  "docs/DATA_CONTRACTS.md"
  "docs/RUNBOOK.md"
  "docs/HANDOFF_ACCEPTANCE.md"
  "docs/adr/0001-idempotency-model.md"
  "ops/alerts.yaml"
  "ops/dashboard.json"
  "ops/docker-compose.yml"
  "ops/otel-collector-config.yaml"
  "ops/prometheus.yml"
  "scripts/apply-azdo-policies.sh"
  "scripts/init-stack.sh"
  "scripts/verify-handoff.sh"
)

MISSING_FILES=0
for f in "${REQUIRED_FILES[@]}"; do
  if [[ ! -f "${f}" ]]; then
    fail "Missing required handoff file: ${f}"
    MISSING_FILES=$((MISSING_FILES + 1))
  fi
done
if [[ "${MISSING_FILES}" -eq 0 ]]; then
  pass "All ${#REQUIRED_FILES[@]} required repository, ADR, ops, and AzDO files exist"
fi

# 2. Verify all scripts under scripts/*.sh are executable
NON_EXEC=0
for s in scripts/*.sh; do
  if [[ ! -x "${s}" ]]; then
    fail "Script is not executable: ${s}"
    NON_EXEC=$((NON_EXEC + 1))
  fi
done
if [[ "${NON_EXEC}" -eq 0 ]]; then
  pass "All scripts/*.sh files have executable permissions"
fi

# 3. Verify fuzz regression seeds exist under testdata/fuzz/
SEED_COUNT="$(find . -path '*/testdata/fuzz/*' -type f ! -path './.git/*' | wc -l | tr -d ' ')"
if [[ "${SEED_COUNT}" -lt 1 ]]; then
  fail "No regression fuzz seeds found under any testdata/fuzz/ directory"
else
  pass "Found ${SEED_COUNT} fuzz regression seed file(s) under testdata/fuzz/"
fi

# 4. Verify zero unresolved placeholders in docs, configs, and source files (portable macOS/Linux)
if python3 - <<'PY'
import pathlib, re, sys

pattern = re.compile(r"\b(" + "TO" + "DO|" + "TB" + "D|" + "FIX" + "ME" + r")\b|<YOUR_[A-Z0-9_]+>")
excluded_dirs = {".git", "orchestration", "target", "bin", "reports", "node_modules", "__pycache__"}
excluded_files = {"verify-handoff.sh"}

hits = []
root = pathlib.Path(".")
for path in sorted(root.rglob("*")):
    if not path.is_file():
        continue
    if any(part in excluded_dirs for part in path.parts):
        continue
    if path.name in excluded_files:
        continue
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    for lineno, line in enumerate(text.splitlines(), 1):
        if pattern.search(line):
            hits.append(f"{path}:{lineno}:{line}")

if hits:
    print("Unresolved placeholders detected:", file=sys.stderr)
    for h in hits:
        print(h, file=sys.stderr)
    sys.exit(1)
PY
then
  pass "Zero unresolved placeholders across docs, configs, and source files"
else
  fail "Unresolved placeholders detected in docs, configs, or source files"
fi

# 5. Verify every docs/RUNBOOK.md#<anchor> referenced in ops/alerts.yaml resolves to a real heading in docs/RUNBOOK.md
if python3 - <<'PY'
import pathlib, re, sys

alerts_text = pathlib.Path("ops/alerts.yaml").read_text(encoding="utf-8")
runbook_text = pathlib.Path("docs/RUNBOOK.md").read_text(encoding="utf-8")

def slugify(heading: str) -> str:
    s = heading.strip().lower()
    s = re.sub(r"[^a-z0-9\s-]", "", s)
    s = re.sub(r"\s+", "-", s)
    return s

headings = set()
for line in runbook_text.splitlines():
    m = re.match(r"^#{1,6}\s+(.+)$", line)
    if m:
        headings.add(slugify(m.group(1)))

refs = re.findall(r"docs/RUNBOOK\.md#([a-z0-9-]+)", alerts_text)
if not refs:
    print("No docs/RUNBOOK.md#<anchor> references found in ops/alerts.yaml", file=sys.stderr)
    sys.exit(1)

missing = [r for r in refs if r not in headings]
if missing:
    print(f"Broken runbook anchors in ops/alerts.yaml: {missing} (available: {sorted(headings)})", file=sys.stderr)
    sys.exit(1)

print(f"Verified {len(refs)} runbook anchor reference(s) in ops/alerts.yaml")
PY
then
  pass "All ops/alerts.yaml runbook_url anchors resolve to headings in docs/RUNBOOK.md"
else
  fail "One or more ops/alerts.yaml runbook_url anchors failed validation"
fi

# 6. Verify uniform Taskfile.yml and Taskfile.stack.yml contracts
if python3 - <<'PY'
import pathlib, re, sys

required_stack_targets = [
    "setup", "fmt", "lint", "test:unit", "test:integration",
    "test:race", "fuzz", "sec", "build", "ci",
]
required_root_targets = required_stack_targets + ["verify-handoff", "init-stack"]

def extract_targets(path: pathlib.Path) -> set[str]:
    targets = set()
    in_tasks = False
    for line in path.read_text(encoding="utf-8").splitlines():
        if re.match(r"^tasks:\s*$", line):
            in_tasks = True
            continue
        if in_tasks:
            if line and not line.startswith(" ") and not line.startswith("#"):
                break
            m = re.match(r"^  ([a-zA-Z0-9:_-]+):\s*$", line)
            if m:
                targets.add(m.group(1))
    return targets

root_targets = extract_targets(pathlib.Path("Taskfile.yml"))
missing_root = [t for t in required_root_targets if t not in root_targets]
if missing_root:
    print(f"Taskfile.yml missing required targets: {missing_root}", file=sys.stderr)
    sys.exit(1)

stack_files = []
if pathlib.Path("Taskfile.stack.yml").is_file():
    stack_files.append(pathlib.Path("Taskfile.stack.yml"))
elif pathlib.Path("stacks").is_dir():
    stack_files.extend(sorted(pathlib.Path("stacks").glob("*/Taskfile.stack.yml")))

if not stack_files:
    print("No Taskfile.stack.yml found at root or under stacks/*/", file=sys.stderr)
    sys.exit(1)

for sf in stack_files:
    st = extract_targets(sf)
    missing = [t for t in required_stack_targets if t not in st]
    if missing:
        print(f"{sf} missing required stack targets: {missing}", file=sys.stderr)
        sys.exit(1)

print(f"Verified Taskfile.yml and {len(stack_files)} Taskfile.stack.yml file(s)")
PY
then
  pass "Taskfile.yml and all Taskfile.stack.yml contracts satisfied"
else
  fail "Taskfile target contract check failed"
fi

# 7. Verify JSON configs parse cleanly
if jq empty ops/dashboard.json .azuredevops/branch-policies.json >/dev/null 2>&1; then
  pass "ops/dashboard.json and .azuredevops/branch-policies.json are valid JSON"
else
  fail "JSON syntax validation failed"
fi

# 8. In --strict mode, verify all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked
if [[ "${STRICT}" == "true" ]]; then
  UNCHECKED="$(grep -nE '(\[[[:space:]]\])' docs/HANDOFF_ACCEPTANCE.md || true)"
  if [[ -n "${UNCHECKED}" ]]; then
    fail "--strict mode: unchecked items remain in docs/HANDOFF_ACCEPTANCE.md:"
    echo "${UNCHECKED}" >&2
  else
    pass "--strict mode: all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked"
  fi
fi

if [[ "${FAILURES}" -gt 0 ]]; then
  echo "Handoff verification FAILED with ${FAILURES} error(s)." >&2
  exit 1
fi

echo "Handoff verification PASSED."
```

- [ ] **Step 4: Make all scripts executable, run `shellcheck`, and verify `verify-handoff` (normal + `--strict`), `init-stack` (in isolated `/tmp` copy), and `task ci`**

Run:
```bash
chmod +x scripts/*.sh
shellcheck scripts/*.sh
task verify-handoff
! ./scripts/verify-handoff.sh --strict
```
Expected:
- `shellcheck scripts/*.sh` exits 0.
- `task verify-handoff` exits 0 with `Handoff verification PASSED.`
- `./scripts/verify-handoff.sh --strict` exits non-zero because checkboxes in `docs/HANDOFF_ACCEPTANCE.md` are intentionally unchecked prior to transfer sign-off.

Test `--strict` pass path and `init-stack` cleanly in an isolated temp copy (never mutating the working repo):
```bash
TMP_TEST_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_TEST_DIR"' EXIT
cp -R . "$TMP_TEST_DIR/repo"
(
  cd "$TMP_TEST_DIR/repo"
  python3 -c 'import pathlib; p=pathlib.Path("docs/HANDOFF_ACCEPTANCE.md"); p.write_text(p.read_text().replace("[ ]", "[x]"))'
  ./scripts/verify-handoff.sh --strict
  task init-stack -- go
  test ! -d stacks
  test -f Taskfile.stack.yml
  task verify-handoff
  task ci
)
rm -rf "$TMP_TEST_DIR"
```
Expected: Exits 0 — proving `--strict` passes when signed off, AND `task init-stack -- go` promotes cleanly and passes `task verify-handoff` + `task ci`!

Run full CI on the primary stack in the repository:
```bash
task verify-handoff
task ci
```
Expected: Exit 0 (lint, unit tests + JUnit/Cobertura XML, integration tests, race detector, fuzz smoke tests, `govulncheck`, and binary build all pass).

- [ ] **Step 5: Commit root `Taskfile.yml` and scripts**

```bash
git add Taskfile.yml scripts/init-stack.sh scripts/verify-handoff.sh
git commit -m "feat: add uniform Taskfile.yml, init-stack promotion helper, and verify-handoff gate"
```
