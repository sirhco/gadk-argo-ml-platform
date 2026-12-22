# Handoff checklist

Complete this when the platform, or an agent on it, moves to another team. `task verify-handoff` checks the repository; `./scripts/verify-handoff.sh --strict` also requires every box here to be checked. In this repository the boxes stay unchecked.

## 1. Ownership

- [ ] The receiving team and its on-call rotation are named in `.github/CODEOWNERS` and the service catalog.
- [ ] Every alert in `ops/alerts.yaml` exists in the monitoring system, and a test alert reached the on-call person.
- [ ] The receiving team can open the dashboard, the logs and the traces.

## 2. Repository

- [ ] `scripts/apply-gh-rulesets.sh` has been applied: two reviewers and all four CI checks are required on `main`.
- [ ] CI passes on `main`.
- [ ] Accounts of people who are leaving have been removed.

## 3. Secrets

Record names only, never values. Give the expiry as a UTC date, or write "does not expire".

| Purpose | Environment variable | Where it is stored | Owner | Rotation | Expires (UTC) |
|---|---|---|---|---|---|
| Session database | the `url_env` in `platform.yaml` | | | | |
| Model API keys | each `api_key_env` in `models.yaml`; `OPENAI_API_KEY` for an `openai` model without one | | | | |
| Tool tokens | each `bearer_env` in `tools.yaml` | | | | |
| Telemetry collector credentials | `OTEL_EXPORTER_OTLP_HEADERS` | | | | |

- [ ] The table lists every secret with its owner and expiry, and the receiving team can rotate each one.
- [ ] Alerts are set for 30 days and 7 days before each secret expires.
- [ ] `task sec` passes on the full history and the working tree.

## 4. Each agent

- [ ] Its limits in `deploy.yaml` fit its traffic, and its budget is agreed.
- [ ] Its evals cover the conversations that matter, and the last experiment report has been read.
- [ ] Structured output is validated before another system acts on it.
- [ ] Personal data is removed before it reaches a model, or its use is approved, and the provider's retention terms are known.
- [ ] System instructions are kept apart from content that users, documents or tools supply.
- [ ] Every tool that changes administrative systems has a policy check or a person's approval before each call.
- [ ] Every tool's credentials have the least access that works.
- [ ] The rules for coding agents in `AGENTS.md` have been read.

## 5. Practice

| Exercise | Runbook section | Done |
|---|---|---|
| Fill every run slot; see 503 and recovery | `docs/RUNBOOK.md#shedding-requests` | [ ] |
| Break a prompt file; see the old prompt stay in use | `docs/RUNBOOK.md#prompt-does-not-change` | [ ] |
| Stop a pod during a run; see the run finish | `docs/ARCHITECTURE.md#shutdown` | [ ] |
| Rotate a secret | `docs/RUNBOOK.md#rotate-a-secret` | [ ] |
| Roll back | `docs/RUNBOOK.md#roll-back` | [ ] |

## 6. Sign-off

| Role | Name | Date | Signed |
|---|---|---|---|
| Delivering team | | | [ ] |
| Receiving team | | | [ ] |
| Operations | | | [ ] |
| Security | | | [ ] |
