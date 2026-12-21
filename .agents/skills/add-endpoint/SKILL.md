---
name: add-endpoint
description: Contract-first workflow for adding or modifying an HTTP endpoint, payload schema, or metric in production-blueprint while keeping OpenAPI, data contracts, fuzz seeds, runbooks, and polyglot stacks synchronized.
---

# Add Endpoint (Contract-First) Skill

Use this skill whenever adding a new route, changing a request/response schema, or introducing a new operational metric.

## Procedure

1. **Update contracts first:**
   - Edit `api/openapi.yaml` with the exact path, headers, request schema, and error responses (`400`, `401`, `409`, `503` as applicable).
   - Update `docs/DATA_CONTRACTS.md` if wire headers, state transitions, structured log fields, or OTLP/Prometheus metric names change.
   - If the change introduces a new failure mode or alert, add the alert to `ops/alerts.yaml` and a matching `Symptom -> Triage Commands -> Root Cause -> Mitigation -> Verification` playbook heading in `docs/RUNBOOK.md`.

2. **Write failing tests & fuzz seeds first (TDD):**
   - Add an integration test verifying happy path, invalid input (`400`), auth/conflict errors, and trace propagation (`traceparent`).
   - If the endpoint parses untrusted input, add a fuzz test and commit regression corpus seeds under `testdata/fuzz/`.
   - Run `task test:unit` / `task test:integration` to verify the new test fails before implementation.

3. **Implement minimal, invariant-preserving code:**
   - Authenticate before parsing; cap request bodies at `1 MiB` (`1048576` bytes).
   - Emit structured JSON logs with `trace_id`, `span_id`, `event_id`, and `idempotency_key` (where applicable), and record OTLP span/metric telemetry.
   - Keep `stacks/go/` and `stacks/rust/` at full parity when modifying primary reference behavior.

4. **Run full verification gates before opening a PR:**
   ```bash
   task verify-handoff
   task ci
   ```
   If modifying Rust or other stacks as well, run `STACK=rust task ci` (and other touched stacks) and complete every item in the PR template.
