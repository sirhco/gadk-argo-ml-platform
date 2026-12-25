---
name: incident-triage
description: Read-only investigation of a running agent from health checks, metrics, logs and traces, leading to the matching docs/RUNBOOK.md section, with human approval before any change.
---

# Triage an incident

Read-only. Never deploy, roll back, move a prompt label or rotate a secret without a person's approval. Never copy conversations, tokens or personal data; share only `trace_id`, session ID, agent, outcome and limit name.

1. Ask for `SERVICE_URL`; do not guess it. Then:

   ```bash
   curl -fsS "$SERVICE_URL/healthz"
   curl -sS -w ' %{http_code}\n' "$SERVICE_URL/readyz"
   ```

2. Match the signal to a section of `docs/RUNBOOK.md`:

   | Signal | Section |
   |---|---|
   | `agent.runs` with outcome `error` | `#high-error-rate` |
   | `agent.run.duration` rising | `#high-latency` |
   | 503 with `Retry-After`, `agent.requests.shed` | `#shedding-requests` |
   | `gen_ai.client.token.usage` rising | `#high-token-use` |
   | `limit reached: …`, `agent.limit.hits` | `#runs-reach-a-limit` |
   | An old prompt still in use | `#prompt-does-not-change` |
   | The process exits at startup | `#does-not-start` |
   | A Rollout that is `Degraded` | `#canary-went-back` |
   | A Rollout that stays `Paused` | `#canary-is-paused` |
   | New pods that do not become ready | `#agent-does-not-get-ready` |

3. Report the `git_sha` and `build_id` from the logs, one or two `trace_id` values, the likely cause with its evidence, the runbook's fix, and how to confirm it worked.
4. Wait for approval before anything that changes the system.
