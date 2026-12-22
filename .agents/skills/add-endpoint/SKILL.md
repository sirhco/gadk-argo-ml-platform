---
name: add-endpoint
description: Contract-first steps for changing a route, team file format, metric or limit, keeping the API contract, docs, seeds, alerts, runbook and examples in step.
---

# Change a contract

Use this for a new or changed route, file format, metric or limit.

1. **Write the contract.**
   - Route: `api/openapi.yaml`, with every status code. Prefer a change in gadk when the route is one of gadk's.
   - Route, file format, metric or limit: `docs/DATA_CONTRACTS.md`.
   - Metric or its labels: also the queries in `ops/alerts.yaml` and `ops/dashboard.json`.
   - New way to fail: an alert in `ops/alerts.yaml`. Every new or changed alert needs its section in `docs/RUNBOOK.md`.
2. **Write failing tests.**
   - Integration tests in `crates/runtime/tests/`, using `fake` models. Cover the refusal as well as the success: 401 before the body is read, 503 when full, and an error that names the limit.
   - Limit: tests for `/run`, `/run_sse` and experiments.
   - File format: an `ok-` and a `bad-` seed in `crates/runtime/testdata/fuzz/<kind>/`.
3. **Implement it.** Keep the rules in section 2 of `AGENTS.md`.
4. **Update what shows the format:** `examples/team` and the templates in `crates/lab`.
5. **Run** `task ci` and `task verify-handoff`, then complete the pull request template.
