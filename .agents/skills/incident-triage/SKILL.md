---
name: incident-triage
description: Perform read-only Day-2 incident triage for webhook-ingestor using /healthz, /readyz, /v1/dlq, /metrics, and trace_id correlation, mapped directly to docs/RUNBOOK.md playbooks with explicit human-approval gates before mutating actions.
---

# Incident Triage Skill

Use this skill during alerts, latency spikes, DLQ accumulation, or authentication failures.

## Safety & Redaction Rules

1. **Read-only by default:** Never run mutating endpoints (`POST /v1/dlq/{key}/replay`), rotate secrets, or trigger rollbacks without explicit confirmation from the human on-call engineer.
2. **Redact payloads:** Never copy raw customer payloads, PII, or secret values into logs, tickets, or external AI tools. Restrict output to metadata (`idempotency_key`, `event_id`, `trace_id`, `state`, `attempts`, `last_error`).

## Step 1: Gather Read-Only Telemetry

Require `SERVICE_URL` to be set (do not guess production URLs), then run:

```bash
# Build provenance and liveness
curl -fsS "${SERVICE_URL}/healthz" | jq '{status, service, git_sha, build_id, uptime_seconds}'

# Readiness and bounded queue saturation
curl -sS -w '\nHTTP %{http_code}\n' "${SERVICE_URL}/readyz"

# Dead-letter queue summary (metadata only, no raw payload)
curl -fsS "${SERVICE_URL}/v1/dlq" | jq '{count, sample: .items[:5] | map({idempotency_key, event_id, attempts, last_error, trace_id})}'

# Key operational counters and gauges
curl -fsS "${SERVICE_URL}/metrics" | grep -E '^(webhook_dlq_depth|webhook_worker_queue_|webhook_signature_failures_total|webhook_store_errors_total|webhook_events_received_total|webhook_events_processed_total)'
```

## Step 2: Map Symptom to Runbook Playbook

Open `docs/RUNBOOK.md` and jump to the matching anchor (cross-referenced from `ops/alerts.yaml`):

| Observed Signal | Runbook Anchor |
|---|---|
| `webhook_dlq_depth > 10` | `docs/RUNBOOK.md#high-dlq-depth` |
| `webhook_signature_failures_total` spike | `docs/RUNBOOK.md#signature-verification-spikes` |
| `webhook_signature_failures_total{reason="mismatch"}` during rotation | `docs/RUNBOOK.md#zero-downtime-secret-rotation` |
| `webhook_store_errors_total` rising | `docs/RUNBOOK.md#upstream-db-degradation` |
| `webhook_worker_queue_depth / capacity > 0.85` or `503` shedding | `docs/RUNBOOK.md#worker-pool-saturation` |
| Post-deploy latency spike or regression | `docs/RUNBOOK.md#azure-devops-pipeline-rollbacks` |

## Step 3: Propose Mitigation & Wait for Approval

Summarize:
1. Active `git_sha` and `build_id` from `/healthz`.
2. Correlated `trace_id` values and dominant failure reason/metric.
3. Exact mitigation commands from the matched `docs/RUNBOOK.md` playbook.
4. Verification criteria to confirm recovery.

Pause for explicit human on-call approval before executing any mutating command.
