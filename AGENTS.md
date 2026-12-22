# AGENTS.md: rules for people and coding agents

Follow these rules when you change this repository or help with an incident.

## 1. Commands

Run checks through `Taskfile.yml`, which CI uses too. `mise.toml` pins the tools.

```bash
task ci               # lint, tests, seeds, security, build
task verify-handoff   # docs, runbook anchors, seeds, tasks, skills, no placeholders
```

Never weaken a lint, skip a test, ignore a failed security check or bypass `scripts/verify-handoff.sh`.

## 2. Rules the code must keep

1. **Authenticate first.** A request without valid credentials gets 401 before its body is read and never takes a run slot. Only `runner serve --local` has no authentication, and it listens only on a loopback address.
2. **Bound everything.** Concurrent runs, model calls, tokens and time per run, and the cost of an experiment all have limits. A run that reaches one ends with an error naming it. Never add an unbounded queue or a task nothing waits for.
3. **Configuration, not code, defines an agent.** Files reject unknown keys. Agents name models and tools; only `models.yaml` and `tools.yaml` say what those are. Agents cannot start programs.
4. **Experiments never touch live systems.** They use the `test` endpoint of every tool.
5. **Telemetry over OTLP.** Logs are JSON with `trace_id`, `agent`, `git_sha` and `build_id`. Never log message content, tool arguments or credentials.
6. **No secrets in files.** Files name environment variables. Leave no unresolved placeholder markers, and keep the checkboxes in `docs/HANDOFF_ACCEPTANCE.md` unchecked until a real transfer.
7. **gadk problems are fixed in gadk**, not worked around here. Only its owner publishes it.

## 3. Change these together

| If you change | Also change, in the same pull request |
|---|---|
| A route, status code or request format | `api/openapi.yaml`, `docs/DATA_CONTRACTS.md` |
| A file format | `docs/DATA_CONTRACTS.md`, a seed in `crates/runtime/testdata/fuzz/`, `examples/team`, the templates in `crates/lab` |
| A metric or its labels | `docs/DATA_CONTRACTS.md`, `ops/alerts.yaml`, `ops/dashboard.json` |
| An alert | Its section in `docs/RUNBOOK.md` |
| A limit | `docs/DATA_CONTRACTS.md`, and tests for `/run`, `/run_sse` and experiments |
| A CI job's name | `.github/ruleset.json` |
| How the platform is split or delivered | An ADR in `docs/adr/` |

## 4. Skills

Load the matching skill from `.agents/skills/` before you start:

- `add-endpoint`: change a route, file format, metric or limit.
- `incident-triage`: read-only investigation of a running agent.
- `handoff-audit`: check readiness before a transfer.

## 5. What an agent may do alone

- **Alone:** read code, run the tasks above, use `lab` with `fake` models or test endpoints, read `/healthz` and `/readyz`, draft pull requests.
- **With a person's approval:** anything that changes production, including deployments, rollbacks, moving a deployed `production` prompt label, rotating secrets, applying `scripts/apply-gh-rulesets.sh` without `--dry-run`, and deleting resources. Also experiments that call paid models.
- **Never:** paste conversations, personal data, tokens or secrets into prompts, issues or logs. Share only `trace_id`, session ID, agent name, outcome and limit name.
