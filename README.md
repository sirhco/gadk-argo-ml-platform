# production-blueprint

[![CI](https://github.com/sirhco/production-blueprint/actions/workflows/ci.yml/badge.svg)](https://github.com/sirhco/production-blueprint/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

Vendor-grade polyglot repository template (Azure DevOps + GitHub Actions) establishing an engineering-to-operations handoff standard. Designed so an unfamiliar engineering or SRE team—and their AI coding/ops agents—can clone the repository, verify invariants, deploy through CI/CD, and operate the service at 2:00 AM with zero tribal knowledge.

```mermaid
flowchart LR
  Sender["Upstream Webhook Sender"] -->|"POST /v1/webhooks/events (HMAC-SHA256 + Timestamp)"| API["HTTP API + Replay Guard"]
  API -->|"RegisterOrGet (SHA-256 hash)"| Store["Idempotency Store (FSM)"]
  API -->|"Bounded Queue (503 backpressure + rollback)"| Pool["Bounded Worker Pool (Backoff + Jitter)"]
  Pool -->|"Exhausted Retries"| DLQ["Dead-Letter Queue (/v1/dlq & /replay)"]
  Pool -->|"OTLP /v1/traces + /v1/metrics"| Collector["OTel Collector"]
  Collector -->|"Local Dev"| Aspire["Aspire Dashboard (:18888)"]
  Collector -->|"Production"| Cloud["Azure Monitor / AWS / GCP / Datadog"]
```

## Repository Architecture

| Path | Responsibility |
|---|---|
| `Taskfile.yml` | Uniform operational interface (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `fuzz`, `sec`, `build`, `ci`, `verify-handoff`, `init-stack`) |
| `AGENTS.md` & `.agents/skills/` | Cross-agent engineering/ops contract, safe automation boundaries, and shared skills (`incident-triage`, `add-endpoint`, `handoff-audit`) |
| `mise.toml` & `.devcontainer/` | Hermetic toolchain version pins and zero-setup VS Code / GitHub Codespaces DevContainer |
| `SECURITY.md` & `LICENSE` | Vulnerability disclosure policy, remediation SLAs, SLSA provenance releases, and MIT License |
| `api/openapi.yaml` | Versioned OpenAPI 3.1 HTTP/JSON contract for the Webhook & Event Ingestion Engine |
| `stacks/go/` | Primary reference engine (Go 1.26+, pure stdlib, OTLP `/v1/traces` + `/v1/metrics` push + `GET /metrics`) |
| `stacks/rust/` | Primary reference engine (Rust 2024, Axum + Tokio, OTLP `/v1/traces` + `/v1/metrics` push + `GET /metrics`) |
| `stacks/dotnet/` | Polyglot stack overlay (.NET 10 / C#) implementing identical `Taskfile.stack.yml` contract |
| `stacks/python/` | Polyglot stack overlay (Python 3.13+) implementing identical `Taskfile.stack.yml` contract |
| `stacks/typescript/` | Polyglot stack overlay (TypeScript / Node 24+) implementing identical `Taskfile.stack.yml` contract |
| `templates/minimal/` | Stripped-down production service starters (`go`, `rust`) without webhook domain code (`--mode minimal`) |
| `azure-pipelines.yml` & `.azuredevops/` | 4-stage Azure Pipelines workflow calling `Taskfile.yml`, PR template, and `main` branch policies |
| `.github/` | 4-stage GitHub Actions workflow calling `Taskfile.yml`, PR template, `CODEOWNERS`, Dependabot, and `main` ruleset |
| `docs/` | Architecture, data contracts, ADR-0001 (idempotency), ADR-0002 (AI service guardrails), symptom-driven Day-2 runbooks, and formal handoff acceptance checklist |
| `ops/` | OTLP-first Collector config (Azure Monitor / AWS / GCP / Datadog / OTLP), Aspire Dashboard Compose stack, backend-neutral SLO/alert catalog, and operations dashboard JSON |
| `scripts/` | `verify-handoff.sh`, `init-stack.sh`, `smoke-test.sh`, `apply-azdo-policies.sh`, and `apply-gh-rulesets.sh` |

## Quick Start

```bash
# 1. Verify handoff completeness (docs, forge governance, anchors, fuzz seeds, Taskfile contracts, zero placeholders)
task verify-handoff

# 2. Run the full local CI suite on the default Go primary stack
task ci

# 3. Run CI against another stack before promoting
STACK=rust task ci
STACK=python task ci
STACK=typescript task ci

# 4. Run the lightweight OTLP observability stack (service + OTel Collector + Aspire Dashboard at http://localhost:18888)
docker compose -f ops/docker-compose.yml up --build

# 5. Run the live end-to-end smoke test & DLQ replay drill against a running instance
task smoke
```

## Promoting a Single Stack, Forge, and Mode (`init-stack`)

When instantiating a production service from this template, promote your chosen language stack, optionally select a minimal starter shell (`--mode minimal`), and prune the unused CI/CD forge (`--forge azdo|github`):

```bash
# Full webhook reference engine on Azure DevOps
task init-stack -- go --forge azdo

# Minimal production service starter (no webhook domain code) on GitHub Actions
task init-stack -- go --forge github --mode minimal

# Rust 2024 minimal starter on GitHub Actions
task init-stack -- rust --forge github --mode minimal

# Supported stacks: go | rust | dotnet | python | typescript
# Supported forges: azdo | github | both (default: both)
# Supported modes:  reference | minimal (default: reference)
```

## Day-2 Operations & Handoff Gates

- Architecture & invariants: `docs/ARCHITECTURE.md`
- Canonical wire & telemetry contracts: `docs/DATA_CONTRACTS.md`
- Incident playbooks: `docs/RUNBOOK.md`
- Transfer acceptance checklist: `docs/HANDOFF_ACCEPTANCE.md`
- Pre-transfer strict gate (verifies every acceptance checkbox is signed off):

```bash
./scripts/verify-handoff.sh --strict
```
