## Summary
What changes for users or operators? Link the issue (`Closes #<id>`).

## Checklist
- [ ] `task ci` and `task verify-handoff` pass locally.
- [ ] New behavior has tests; a change to a file format has a seed in `crates/runtime/testdata/fuzz/`.
- [ ] Routes, file formats, metrics and limits match `api/openapi.yaml` and `docs/DATA_CONTRACTS.md`.
- [ ] A changed file format is also changed in `examples/team` and the templates in `crates/lab`.
- [ ] A changed metric or label is also changed in the queries of `ops/alerts.yaml` and `ops/dashboard.json`.
- [ ] A changed limit has tests for `/run`, `/run_sse` and experiments.
- [ ] New or changed alerts have a section in `docs/RUNBOOK.md`.
- [ ] A renamed CI job is also renamed in `.github/ruleset.json`.
- [ ] A change to how the platform is split or delivered has an ADR in `docs/adr/`.
- [ ] No secrets, and no message content or tool arguments in logs.
- [ ] A person has read any AI-written change.
- [ ] The change can be rolled back; if not, the summary says so.
