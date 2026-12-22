---
name: handoff-audit
description: Audit whether this repository or an agent on it is ready to move to another team, using verify-handoff, the acceptance checklist, CI governance and the secret inventory.
---

# Audit a handoff

Read-only. Report what is missing; do not check boxes for people.

1. Run `task verify-handoff` and `task ci`. Both must pass.
2. Run `./scripts/verify-handoff.sh --strict`. It lists the unchecked items in `docs/HANDOFF_ACCEPTANCE.md`.
3. Compare the secret table there with every `url_env`, `api_key_env` and `bearer_env` in the team's files, with `OPENAI_API_KEY` if an `openai` model sets no `api_key_env`, and with `OTEL_EXPORTER_OTLP_HEADERS` if the collector needs credentials. Flag any that is missing or has no owner, rotation or expiry date (UTC). Also flag any that has expired or expires within 30 days, and point to `docs/RUNBOOK.md#rotate-a-secret`. Never print a value.
4. Compare the job names in `.github/workflows/ci.yml` with the required checks in `.github/ruleset.json`, and run `./scripts/apply-gh-rulesets.sh --repo <owner/repo> --dry-run`.
5. For each agent, run `lab validate` and check that its limits and evals are its own, not only the defaults.

End with a short table: item, ready or not, who must act.
