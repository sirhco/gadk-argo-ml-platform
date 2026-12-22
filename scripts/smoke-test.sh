#!/usr/bin/env bash
# Runs one conversation against a running agent.
#
# SERVICE_URL  default http://127.0.0.1:8080, where `lab serve` listens
# TOKEN        a bearer token; required unless the server runs in local mode
# MESSAGE      default "Hello"
# USER_ID      default "smoke"; with TOKEN, set it to the token's `sub`, unless the server's
#              platform.yaml has `act_as_users: true`
set -euo pipefail

SERVICE_URL="${SERVICE_URL:-http://127.0.0.1:8080}"
MESSAGE="${MESSAGE:-Hello}"
USER_ID="${USER_ID:-smoke}"
auth=()
if [ -n "${TOKEN:-}" ]; then
  auth=(--header "Authorization: Bearer ${TOKEN}")
fi

call() { curl --silent --show-error --fail-with-body --max-time 60 "${auth[@]+"${auth[@]}"}" "$@"; }

call "${SERVICE_URL}/healthz" >/dev/null
echo "[PASS] /healthz"
call "${SERVICE_URL}/readyz" >/dev/null
echo "[PASS] /readyz"

app="$(call "${SERVICE_URL}/list-apps" | jq --raw-output '.[0]')"
session="smoke-$(date +%s)-$$"
call --request POST --header 'Content-Type: application/json' --data '{}' \
  "${SERVICE_URL}/apps/${app}/users/${USER_ID}/sessions/${session}" >/dev/null
echo "[PASS] created session ${session} for ${app}"

body="$(jq --null-input --arg app "$app" --arg user "$USER_ID" --arg session "$session" \
  --arg text "$MESSAGE" \
  '{appName: $app, userId: $user, sessionId: $session, newMessage: {role: "user", parts: [{text: $text}]}}')"
events="$(call --request POST --header 'Content-Type: application/json' --data "$body" "${SERVICE_URL}/run")"
jq --exit-status 'any(.[]; any(.content.parts[]?; (.text // "") != ""))' <<<"$events" >/dev/null \
  || { echo "[FAIL] /run returned no text" >&2; exit 1; }
echo "[PASS] /run"

stream="$(call --no-buffer --request POST --header 'Content-Type: application/json' --data "$body" "${SERVICE_URL}/run_sse")"
if grep --quiet '^event: error' <<<"$stream" || ! grep --quiet '^data: ' <<<"$stream"; then
  echo "[FAIL] /run_sse did not stream a clean run" >&2
  exit 1
fi
echo "[PASS] /run_sse"
