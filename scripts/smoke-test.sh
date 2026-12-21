#!/usr/bin/env bash
set -euo pipefail

# Executable smoke-test & game-day drill harness for the Idempotent Webhook & Event Ingestion Engine.
# Verifies /healthz, /readyz, HMAC rejection (401), valid ingestion (202), deduplication (200),
# payload-hash conflict (409), async processing to Succeeded, DLQ inspection (/v1/dlq),
# DLQ replay (/v1/dlq/{key}/replay), and /metrics.
#
# Usage:
#   SERVICE_URL=http://127.0.0.1:8080 WEBHOOK_HMAC_SECRET=local-compose-hmac-secret ./scripts/smoke-test.sh

SERVICE_URL="${SERVICE_URL:-http://127.0.0.1:8080}"
WEBHOOK_HMAC_SECRET="${WEBHOOK_HMAC_SECRET:-local-compose-hmac-secret}"
RUN_TAG="smoke-$(date +%s)-$$"

command -v curl >/dev/null 2>&1 || { echo "Error: curl is required." >&2; exit 1; }
command -v jq >/dev/null 2>&1 || { echo "Error: jq is required." >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "Error: python3 is required." >&2; exit 1; }

sign_payload() {
  local ts="$1"
  local body="$2"
  python3 - "$WEBHOOK_HMAC_SECRET" "$ts" "$body" <<'PY'
import hashlib, hmac, sys
secret, ts, body = sys.argv[1].encode(), sys.argv[2].encode(), sys.argv[3].encode()
print("v1=" + hmac.new(secret, ts + b"." + body, hashlib.sha256).hexdigest())
PY
}

assert_status() {
  local label="$1"
  local expected="$2"
  local actual="$3"
  if [[ "${actual}" != "${expected}" ]]; then
    echo "[FAIL] ${label}: expected HTTP ${expected}, got HTTP ${actual}" >&2
    exit 1
  fi
  echo "[PASS] ${label} (HTTP ${actual})"
}

echo "Running end-to-end smoke test against ${SERVICE_URL} (tag=${RUN_TAG})..."

# 1. /healthz provenance & /readyz
HEALTH_JSON="$(curl -fsS "${SERVICE_URL}/healthz")"
echo "${HEALTH_JSON}" | jq -e '.status == "ok" and (.git_sha | length > 0) and (.build_id | length > 0)' >/dev/null
echo "[PASS] /healthz OK (git_sha=$(echo "${HEALTH_JSON}" | jq -r '.git_sha'), build_id=$(echo "${HEALTH_JSON}" | jq -r '.build_id'))"

READY_CODE="$(curl -sS -o /dev/null -w '%{http_code}' "${SERVICE_URL}/readyz")"
assert_status "/readyz ready" "200" "${READY_CODE}"

# 2. Invalid signature must be rejected (401) before parsing
NOW_TS="$(date +%s)"
GOOD_KEY="${RUN_TAG}-ok"
GOOD_BODY="{\"event_id\":\"evt-${GOOD_KEY}\",\"event_type\":\"order.created\",\"source\":\"smoke-test\",\"payload\":{\"amount\":100}}"
BAD_SIG_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${SERVICE_URL}/v1/webhooks/events" \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Timestamp: ${NOW_TS}" \
  -H "X-Webhook-Signature: v1=0000000000000000000000000000000000000000000000000000000000000000" \
  -H "Idempotency-Key: ${GOOD_KEY}" \
  -d "${GOOD_BODY}")"
assert_status "invalid HMAC signature rejected" "401" "${BAD_SIG_CODE}"

# 3. Valid signed webhook -> 202 Accepted
GOOD_SIG="$(sign_payload "${NOW_TS}" "${GOOD_BODY}")"
ACCEPT_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${SERVICE_URL}/v1/webhooks/events" \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Timestamp: ${NOW_TS}" \
  -H "X-Webhook-Signature: ${GOOD_SIG}" \
  -H "Idempotency-Key: ${GOOD_KEY}" \
  -d "${GOOD_BODY}")"
assert_status "valid signed webhook accepted" "202" "${ACCEPT_CODE}"

# 4. Exact duplicate -> 200 OK (deduplicated: true)
DUP_RESP="$(curl -sS -w '\n%{http_code}' -X POST "${SERVICE_URL}/v1/webhooks/events" \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Timestamp: ${NOW_TS}" \
  -H "X-Webhook-Signature: ${GOOD_SIG}" \
  -H "Idempotency-Key: ${GOOD_KEY}" \
  -d "${GOOD_BODY}")"
DUP_CODE="$(echo "${DUP_RESP}" | tail -n 1)"
DUP_JSON="$(echo "${DUP_RESP}" | sed '$d')"
assert_status "duplicate delivery deduplicated" "200" "${DUP_CODE}"
echo "${DUP_JSON}" | jq -e '.deduplicated == true' >/dev/null

# 5. Same Idempotency-Key with different payload -> 409 Conflict
CONFLICT_BODY="{\"event_id\":\"evt-${GOOD_KEY}\",\"event_type\":\"order.created\",\"source\":\"smoke-test\",\"payload\":{\"amount\":999}}"
CONFLICT_SIG="$(sign_payload "${NOW_TS}" "${CONFLICT_BODY}")"
CONFLICT_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${SERVICE_URL}/v1/webhooks/events" \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Timestamp: ${NOW_TS}" \
  -H "X-Webhook-Signature: ${CONFLICT_SIG}" \
  -H "Idempotency-Key: ${GOOD_KEY}" \
  -d "${CONFLICT_BODY}")"
assert_status "payload hash mismatch rejected" "409" "${CONFLICT_CODE}"

# 6. Wait for async worker completion -> Succeeded
SUCCEEDED=false
for _ in $(seq 1 30); do
  STATE="$(curl -fsS "${SERVICE_URL}/v1/events/${GOOD_KEY}" | jq -r '.state')"
  if [[ "${STATE}" == "Succeeded" ]]; then
    SUCCEEDED=true
    break
  fi
  sleep 0.1
done
if [[ "${SUCCEEDED}" != "true" ]]; then
  echo "[FAIL] Event ${GOOD_KEY} did not reach Succeeded state" >&2
  exit 1
fi
echo "[PASS] Event ${GOOD_KEY} transitioned asynchronously to Succeeded"

# 7. Permanent failure -> DeadLettered -> /v1/dlq inspection -> /v1/dlq/{key}/replay
DLQ_KEY="${RUN_TAG}-dlq"
DLQ_BODY="{\"event_id\":\"evt-${DLQ_KEY}\",\"event_type\":\"order.created\",\"source\":\"smoke-test\",\"payload\":{\"simulate_failure\":\"permanent\"}}"
DLQ_SIG="$(sign_payload "${NOW_TS}" "${DLQ_BODY}")"
DLQ_INGEST_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${SERVICE_URL}/v1/webhooks/events" \
  -H "Content-Type: application/json" \
  -H "X-Webhook-Timestamp: ${NOW_TS}" \
  -H "X-Webhook-Signature: ${DLQ_SIG}" \
  -H "Idempotency-Key: ${DLQ_KEY}" \
  -d "${DLQ_BODY}")"
assert_status "permanent-failure drill event accepted" "202" "${DLQ_INGEST_CODE}"

DEAD_LETTERED=false
for _ in $(seq 1 50); do
  STATE="$(curl -fsS "${SERVICE_URL}/v1/events/${DLQ_KEY}" | jq -r '.state')"
  if [[ "${STATE}" == "DeadLettered" ]]; then
    DEAD_LETTERED=true
    break
  fi
  sleep 0.1
done
if [[ "${DEAD_LETTERED}" != "true" ]]; then
  echo "[FAIL] Event ${DLQ_KEY} did not reach DeadLettered state" >&2
  exit 1
fi
curl -fsS "${SERVICE_URL}/v1/dlq" | jq -e --arg k "${DLQ_KEY}" '.items | any(.idempotency_key == $k)' >/dev/null
echo "[PASS] Event ${DLQ_KEY} visible in GET /v1/dlq"

REPLAY_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -X POST "${SERVICE_URL}/v1/dlq/${DLQ_KEY}/replay")"
assert_status "DLQ replay accepted" "202" "${REPLAY_CODE}"

# 8. Local /metrics triage check
curl -fsS "${SERVICE_URL}/metrics" | grep -q 'webhook_events_received_total'
echo "[PASS] /metrics exposes canonical webhook telemetry"

echo "Smoke test PASSED cleanly."
