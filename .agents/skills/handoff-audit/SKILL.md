---
name: handoff-audit
description: Audit engineering-to-operations handoff readiness before transferring repository ownership, running verify-handoff (--strict), inspecting Key Vault/Entra secret expiry dates, and checking game-day, KT, and governance sign-offs.
---

# Handoff Readiness Audit Skill

Use this skill before vendor transfer, production launch, or periodic operational readiness reviews.

## Procedure

1. **Run automated baseline and strict handoff gates:**
   ```bash
   task verify-handoff
   ./scripts/verify-handoff.sh --strict
   ```
   - `task verify-handoff` must pass with exit `0`.
   - `./scripts/verify-handoff.sh --strict` lists every remaining unchecked item in `docs/HANDOFF_ACCEPTANCE.md`.

2. **Audit secret inventory & expiration posture:**
   - Inspect Section 3 of `docs/HANDOFF_ACCEPTANCE.md`.
   - Confirm zero raw secret values, tokens, or connection strings appear anywhere in the repository (`task sec`).
   - Flag any Key Vault secret whose `Current Expiration (UTC)` is within 30 days or past due, and direct operators to `docs/RUNBOOK.md#zero-downtime-secret-rotation`.

3. **Verify CI/CD & branch protection parity:**
   - Confirm at least one forge (`azure-pipelines.yml` and/or `.github/workflows/ci.yml`) invokes `Taskfile.yml` directly across all four stages (`QualityAndLint`, `UnitAndIntegrationTests`, `FuzzAndSecurity`, `PackageAndAttest`).
   - Confirm branch governance policy configs (`.azuredevops/branch-policies.json` and/or `.github/ruleset.json`) enforce at least 2 reviewers, comment resolution, and required CI checks, and test the policy script with `--dry-run`.

4. **Verify active stack CI:**
   ```bash
   task ci
   ```
   Report a concise pass/fail readiness scorecard listing blockers (unchecked acceptance criteria, expiring secrets, failing tests/scans) before sign-off.
