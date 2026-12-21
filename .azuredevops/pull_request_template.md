## Summary
Describe the user-facing or operational change and link the Azure Boards work item (`AB#<id>`).

## Engineering & Operations Checklist
- [ ] **Tests & Race Safety:** Added/updated unit, integration, and race tests (`task ci` passes locally).
- [ ] **Fuzz Seeds:** Added regression corpus seeds under `testdata/fuzz/` for any parser, signature, or protocol change.
- [ ] **API & Data Contracts Synced:** Updated `api/openapi.yaml` and `docs/DATA_CONTRACTS.md` (if endpoints, headers, metrics, or payloads changed).
- [ ] **Runbooks & Alerts Synced:** Updated `docs/RUNBOOK.md` and `ops/alerts.yaml`, and verified every alert anchor resolves cleanly via `task verify-handoff`.
- [ ] **Security Review:** Verified zero hardcoded secrets, preserved constant-time signature checks, and reviewed new dependencies (`task sec`).
- [ ] **AI-Assisted Code Review:** Human-reviewed any AI-generated diffs for security/concurrency invariants, verified no hallucinated dependencies, and confirmed local `task ci` execution.
- [ ] **Backward Compatibility & Rollback:** Confirmed safe zero-downtime deployment and documented rollback impact.
