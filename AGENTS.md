# AGENTS.md — AI Coding & Operations Agent Contract

This repository (`production-blueprint`) is designed for both human engineers and AI coding/operations agents. Follow every rule below verbatim before editing code, opening pull requests, or assisting during incidents.

## 1. Canonical Commands (Never Drift from `Taskfile.yml`)

Always run build, format, lint, test, race, fuzz, security, and handoff checks through `Taskfile.yml` so local execution matches Azure Pipelines (`azure-pipelines.yml`) and GitHub Actions (`.github/workflows/ci.yml`):

```bash
task verify-handoff      # Validate docs, forge governance, runbook anchors, fuzz seeds, Taskfile contracts, skills, zero placeholders
task ci                  # Full CI gate on default stack (go)
STACK=rust task ci       # Full CI gate on Rust 2024 stack
STACK=python task ci     # Full CI gate on Python 3.13+ stack
STACK=typescript task ci # Full CI gate on TypeScript / Node 24+ stack
```

Tool versions are pinned in `mise.toml`. Never weaken linters, skip `-race`, ignore security gate failures, or bypass `scripts/verify-handoff.sh`.

## 2. Non-Negotiable Architecture & Security Invariants

1. **Authenticate before parsing:** Verify `X-Webhook-Signature` (constant-time HMAC-SHA256 across primary and optional secondary secrets) and `X-Webhook-Timestamp` replay window before JSON unmarshalling or state writes.
2. **Deterministic idempotency & 503 rollback:** Maintain strict transitions (`Received -> Processing -> Succeeded | DeadLettered`, and `DeadLettered -> Received` exclusively via DLQ replay). If bounded queue enqueue fails (`503`), roll back newly created `Received` records and revert failed DLQ replays cleanly so upstream retries are never dropped as duplicates.
3. **Bounded memory & backpressure:** Keep worker queues and telemetry span buffers bounded (never introduce unbounded slices/vecs or fire-and-forget goroutines/tasks).
4. **OTLP-first telemetry:** Push traces (`/v1/traces`) and metrics (`/v1/metrics`) via OTLP/HTTP to `OTEL_EXPORTER_OTLP_ENDPOINT` periodically and on graceful `SIGTERM`/`SIGINT` drain; emit structured JSON logs carrying `trace_id`, `span_id`, `event_id`, `idempotency_key`. Keep `GET /metrics` for local triage.
5. **Zero committed secrets or placeholders:** Never commit raw secrets, tokens, keys, or unresolved placeholder markers. Keep `docs/HANDOFF_ACCEPTANCE.md` sign-off checkboxes unchecked (`[ ]`) in template repos.

## 3. Mandatory Co-Change Rules

| If you modify... | You must also update in the same PR... |
|---|---|
| Any HTTP route, header, status code, or payload schema | `api/openapi.yaml` and `docs/DATA_CONTRACTS.md` |
| Any OTLP metric name or label | `docs/DATA_CONTRACTS.md`, `ops/alerts.yaml`, `ops/dashboard.json`, and both `stacks/go/` and `stacks/rust/` |
| Any alert in `ops/alerts.yaml` | Matching heading anchor in `docs/RUNBOOK.md` (verified by `task verify-handoff`) |
| Any parser, signature verifier, or wire decoder | Regression seed under `testdata/fuzz/` and fuzz/unit tests |
| Any stack's `Taskfile.stack.yml` | Preserve all 10 uniform targets (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`) |
| Any new LLM/GenAI capability added to a derived service | Follow `docs/adr/0002-ai-service-guardrails.md` (golden `evals/`, token/cost budgets, `gen_ai.*` telemetry) |

## 4. Shared Repo Skills (`.agents/skills/`)

Load the relevant skill before performing these recurring workflows:
- `.agents/skills/incident-triage/SKILL.md` — Read-only Day-2 incident triage mapped to `docs/RUNBOOK.md`.
- `.agents/skills/add-endpoint/SKILL.md` — Contract-first endpoint/feature delivery workflow.
- `.agents/skills/handoff-audit/SKILL.md` — Pre-transfer vendor handoff acceptance audit.

## 5. Safe Automation & Data Handling Boundaries

- **Autonomous (read-only / local):** Reading code, running `task verify-handoff`, running tests/fuzzers, drafting PRs, and querying read-only diagnostics (`/healthz`, `/readyz`, `/v1/dlq`, `/metrics`).
- **Human-approval required (mutating / production):** Replaying DLQ items (`POST /v1/dlq/{key}/replay`), rotating Key Vault secrets, triggering Azure Pipelines / GitHub Actions rollbacks, applying branch policies (`apply-azdo-policies.sh` / `apply-gh-rulesets.sh` without `--dry-run`), or deleting resources.
- **PII & Secret Redaction:** Never paste raw production webhook payloads, customer PII, bearer tokens, or Key Vault secret values into external LLM prompts or issue comments. Redact payloads to metadata (`event_id`, `idempotency_key`, `trace_id`, `state`, `attempts`, `last_error`) first.
