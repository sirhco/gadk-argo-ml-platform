# ADR-0002: Production Guardrails for AI & LLM-Backed Services

- **Status:** Accepted (Conditional — applies whenever a derived service invokes LLMs or AI agents)
- **Date:** 2026-12-13
- **Owners:** Platform Engineering, Production Operations & AppSec
- **Supersedes:** None

## Context

The core `production-blueprint` reference engine is deliberately deterministic and zero-LLM-dependency so non-AI backend services remain lightweight, offline-testable, and free of external vendor lock-in. However, many services instantiated from this template will incorporate generative AI models (classification, extraction, summarization, RAG, or agentic tool calls).

Without explicit engineering-to-operations standards, LLM-backed services fail silently in production through prompt regressions, runaway token spend, prompt-injection data exfiltration, opaque latency spikes, and missing vendor fallback paths.

## Decision

Any derived service that invokes an LLM or AI agent **must** implement six operational guardrails in addition to the baseline `production-blueprint` invariants:

1. **Versioned Prompts & Golden Eval Suites (`evals/`):**
   - Prompts and system instructions are versioned in source control (never hand-edited in cloud consoles without Git review).
   - Golden evaluation datasets live under `evals/` (analogous to `testdata/fuzz/`) and run in CI with deterministic quality/accuracy floor thresholds; regressions block merge.

2. **Structured Output Validation & Trust Boundaries:**
   - Treat all LLM outputs as **untrusted input** (identical to inbound webhooks). Validate against a strict JSON Schema / typed struct before passing to downstream state transitions, database writes, or external tool calls.
   - Separate system instructions from untrusted user/webhook content to mitigate prompt injection; never grant an LLM autonomous access to mutating administrative endpoints without explicit policy checks or human approval.

3. **Token, Latency & Cost Budgets:**
   - Enforce per-request `max_tokens`, hard request timeouts, bounded retry counts (with backoff + jitter), and per-tenant/global spend rate limits so retry storms cannot cause unbounded provider bills.
   - Implement a circuit breaker and degraded fallback behavior (deterministic fallback, cached response, or DLQ deferral) when the upstream model provider returns `429`/`5xx`.

4. **OpenTelemetry GenAI Semantic Conventions:**
   - Emit OTLP spans and metrics following OpenTelemetry `gen_ai.*` semantic conventions (`gen_ai.system`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `gen_ai.response.finish_reasons`) correlated with `trace_id`, `event_id`, and `idempotency_key`.
   - Export via the same `OTEL_EXPORTER_OTLP_ENDPOINT` collector pipeline (`ops/otel-collector-config.yaml`) with zero backend lock-in.

5. **PII & Secret Redaction Before Model Egress:**
   - Redact secrets, credentials, and unnecessary PII prior to sending payloads to external model endpoints, and document model provider data-retention/zero-data-retention (ZDR) posture in `docs/HANDOFF_ACCEPTANCE.md`.

6. **Runbook & Alert Coverage:**
   - Add alerts to `ops/alerts.yaml` (and matching playbooks in `docs/RUNBOOK.md`) for provider error/429 spikes, token spend anomalies, and eval-drift/schema-validation failure spikes.

## Consequences

- **Positive:** Non-AI services stay zero-dependency and fast, while AI-powered services built from this blueprint inherit clear, auditable production readiness criteria from day one.
- **Negative:** Teams adding LLM calls must budget upfront effort for `evals/` golden fixtures, schema validation, and cost/fallback alerts before production handoff.
