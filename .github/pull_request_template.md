## Summary
What changes for users or operators? Link the issue (`Closes #<id>`).

## Checklist
- [ ] `task ci` and `task verify-handoff` pass locally.
- [ ] New behavior has tests; a change to a file format has a seed in `crates/runtime/testdata/fuzz/`.
- [ ] Routes, file formats and metrics match `api/openapi.yaml` and `docs/DATA_CONTRACTS.md`.
- [ ] New or changed alerts have a section in `docs/RUNBOOK.md`.
- [ ] No secrets, and no message content or tool arguments in logs.
- [ ] A person has read any AI-written change.
- [ ] The change can be rolled back; if not, the summary says so.
