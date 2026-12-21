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
