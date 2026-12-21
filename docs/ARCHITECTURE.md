# System Architecture

## 1. Purpose & Design Invariants

`production-blueprint` implements an **Idempotent Webhook & Event Ingestion Engine** wrapped in a polyglot engineering-to-operations template. An unfamiliar SRE or engineering team taking ownership after vendor handoff must be able to reason about failure modes without inspecting internal source code line-by-line.

### Non-Negotiable Runtime Invariants

1. **Authenticate before parsing:** Inbound requests on `POST /v1/webhooks/events` pass raw-body HMAC-SHA256 verification and replay-window timestamp validation (`abs(now - ts) <= 300s`) before JSON unmarshalling or state writes.
2. **At-most-once execution per `Idempotency-Key`:** Duplicate deliveries with an identical SHA-256 `payload_hash` return `200 OK` (`deduplicated: true`) without re-enqueuing. Reusing a key with a divergent payload returns `409 Conflict`.
3. **Bounded memory & explicit backpressure:** The worker pool uses a fixed-capacity channel (`WEBHOOK_QUEUE_CAPACITY`). When saturated, ingress immediately sheds load with `503 Service Unavailable` so upstream senders apply backoff instead of causing OOM kills.
4. **Deterministic state machine:** Events follow strict transitions (`Received -> Processing -> Succeeded | DeadLettered`, and `DeadLettered -> Received` exclusively via `POST /v1/dlq/{idempotency_key}/replay`). See `docs/adr/0001-idempotency-model.md`.
5. **Graceful termination:** On `SIGTERM` or `SIGINT`, `/readyz` flips to `503 Service Unavailable`, HTTP ingress stops accepting new connections, and in-flight workers drain up to `SHUTDOWN_TIMEOUT_SECONDS` before final OTLP trace/metric flush and exit.
6. **Zero local/CI drift:** Local developers, `azure-pipelines.yml`, and `.github/workflows/ci.yml` invoke the exact same `Taskfile.yml` targets across every language stack.

## 2. Component Topology & State Machine

```mermaid
stateDiagram-v2
  [*] --> Received: "Valid signed POST /v1/webhooks/events"
  Received --> Processing: "Worker claims queued event"
  Processing --> Succeeded: "Handler returns OK (terminal)"
  Processing --> Received: "Retryable error (attempts < max)"
  Processing --> DeadLettered: "Retries exhausted (attempts >= max)"
  DeadLettered --> Received: "POST /v1/dlq/{key}/replay"
  Succeeded --> [*]
```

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
 (trace_id, event_id,                     (local triage)     (/v1/traces + /v1/metrics ->
   idempotency_key)                                           OTel Collector -> Aspire /
                                                              Azure Monitor / AWS / GCP / SaaS)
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

Use `task init-stack -- <lang> [--forge azdo|github|both] [--mode reference|minimal]` to promote one stack (full webhook reference or stripped-down minimal starter from `templates/minimal/`) to the repository root and prune unused stacks/forges cleanly.

## 4. Build Provenance & OTLP-First Observability

- Every release binary embeds `GIT_SHA` and `BUILD_ID` (from Azure Pipelines `Build.SourceVersion`/`Build.BuildId` or GitHub Actions `github.sha`/`github.run_id`) and surfaces them on `GET /healthz` and in every JSON log line.
- **OTLP-first telemetry:** Services push OTLP/HTTP traces (`/v1/traces`) and metrics (`/v1/metrics`) periodically (`OTEL_EXPORT_INTERVAL_SECONDS`, default `15`s) and on graceful shutdown to `OTEL_EXPORTER_OTLP_ENDPOINT`. Switching backends (Azure Monitor, AWS CloudWatch/X-Ray, Google Cloud Operations, Datadog, Honeycomb, Grafana Cloud) requires editing only `exporters:` in `ops/otel-collector-config.yaml` with zero application code changes. `GET /metrics` remains available for lightweight local `curl` triage without requiring a Prometheus server.
- **Recommended production Collector topologies:**
  - **Kubernetes (AKS / EKS / GKE):** Deploy the OTel Collector as a **node-level DaemonSet** (or cloud-managed OTel agent) plus an optional Gateway for centralized tail-sampling and PII redaction — avoiding the per-pod overhead of sidecars.
  - **Managed PaaS / Serverless (Azure Container Apps, Cloud Run, Lambda):** Point `OTEL_EXPORTER_OTLP_ENDPOINT` at the platform's managed OTLP agent or vendor OTLP/HTTPS endpoint.
  - **Standalone PaaS with no Collector (App Service / Functions):** Swap only the startup exporter wiring to the cloud provider's OpenTelemetry Distro while keeping standard OTel instrumentation in application code.
- **Local observability:** `docker compose -f ops/docker-compose.yml up --build` runs 3 containers (`webhook-ingestor` -> `otel-collector` -> **Aspire Dashboard** at `http://localhost:18888`) displaying traces, metrics, and logs in one UI.
