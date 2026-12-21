# Engineering-to-Operations Handoff Acceptance Checklist

This document is the formal transfer gate between the delivering engineering team and the receiving production operations / SRE team.

- Standard check (`task verify-handoff`): validates document completeness, anchor integrity, fuzz seeds, Taskfile contracts, and zero unresolved placeholders.
- Pre-transfer release gate (`./scripts/verify-handoff.sh --strict`): requires **every checkbox below to be checked (`[x]`)** before final ownership sign-off.

---

## 1. Ownership Transfer & On-Call Readiness

- [ ] Primary service owner assigned in service catalog (`Platform Reliability Team — Service Owner`).
- [ ] Secondary / escalation engineering team assigned (`Core Integrations Engineering`).
- [ ] PagerDuty / Opsgenie escalation policy linked to cloud alert routes (Azure Monitor / CloudWatch / Datadog / Grafana) for all rules in `ops/alerts.yaml`.
- [ ] Production alert routing verified end-to-end with a synthetic alert firing to the receiving on-call rotation.
- [ ] Access to production telemetry dashboards (`ops/dashboard.json` imported in Grafana / Azure Managed Grafana) verified for all receiving SREs.

## 2. CI/CD Forge Governance, Permissions & Branch Protection

- [ ] Receiving operations security group granted admin/maintainer permissions on the active CI/CD forge (Azure DevOps project and/or GitHub repository).
- [ ] Vendor / contractor temporary contributor accounts scheduled for offboarding on transfer date.
- [ ] Branch protection applied to `refs/heads/main` via `./scripts/apply-azdo-policies.sh` (`.azuredevops/branch-policies.json`) and/or `./scripts/apply-gh-rulesets.sh` (`.github/ruleset.json`) enforcing build validation, minimum 2 reviewers, and conversation resolution.
- [ ] Active CI/CD pipeline (`azure-pipelines.yml` and/or `.github/workflows/ci.yml`) executed end-to-end across all four stages (`QualityAndLint`, `UnitAndIntegrationTests`, `FuzzAndSecurity`, `PackageAndAttest`) with published JUnit, Cobertura, and CycloneDX SBOM artifacts.
- [ ] Container registry push/pull workload identities verified without static personal access tokens (PATs).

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
- [ ] AI-assisted operations boundaries (`AGENTS.md` and `.agents/skills/`) reviewed with receiving SREs, including PII/secret redaction before external AI usage and human-approval gates on mutating triage actions.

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
| KT-02 | Local Dev, `Taskfile.yml`, `AGENTS.md`, Testing & Fuzzing | `Taskfile.yml`, `AGENTS.md`, `mise.toml`, `stacks/go/Taskfile.stack.yml`, `stacks/rust/Taskfile.stack.yml` | `wiki://handoff/production-blueprint/kt-02` | [ ] |
| KT-03 | Azure Pipelines / GitHub Actions CI/CD, SBOM & Branch Policies | `azure-pipelines.yml`, `.github/workflows/ci.yml`, `.azuredevops/branch-policies.json`, `.github/ruleset.json` | `wiki://handoff/production-blueprint/kt-03` | [ ] |
| KT-04 | Day-2 Runbooks, Alerts, OTLP Tracing, Skills & Secret Rotation | `docs/RUNBOOK.md`, `.agents/skills/`, `ops/alerts.yaml`, `ops/dashboard.json`, `ops/docker-compose.yml` | `wiki://handoff/production-blueprint/kt-04` | [ ] |

## 6. Final Transfer Sign-Off

| Role | Representative | Team | Sign-Off Status | Date (UTC) |
|---|---|---|---|---|
| Delivering Tech Lead | Principal Engineer (Delivery) | Vendor Delivery Engineering | [ ] | `2026-12-11` |
| Receiving Engineering Manager | Engineering Manager (Platform) | Core Integrations Engineering | [ ] | `2026-12-11` |
| Receiving SRE / Operations Lead | Staff SRE (On-Call Lead) | Platform Reliability Team | [ ] | `2026-12-11` |
| Security & Compliance Reviewer | Principal AppSec Engineer | Cloud Security | [ ] | `2026-12-11` |
