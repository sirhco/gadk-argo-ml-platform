# AGENTS.md: rules for people and coding agents

Follow these rules when you change this repository or help with an incident.

## 1. Commands

Run checks through `Taskfile.yml`, which CI uses too. `mise.toml` pins the tools.

```bash
task ci               # lint, tests, seeds, security, build
task verify-handoff   # docs, runbook anchors, seeds, tasks, skills, no placeholders
task test:cluster     # experiments on a kind cluster of its own; needs Docker
task test:delivery    # deploys with Argo CD and with Flux on kind clusters of its own; needs Docker
```

Never weaken a lint, skip a test, ignore a failed security check or bypass `scripts/verify-handoff.sh`.

## 2. Rules the code must keep

1. **Authenticate first.** A request without valid credentials gets 401 before its body is read and never takes a run slot. Only `/healthz` and `/readyz` need no credentials. Local mode (`lab serve` and `runner serve --local`) has no authentication and listens only on a loopback address.
2. **Bound everything.** Concurrent runs, model calls, tokens and time per run, and the cost of an experiment all have limits. A run that reaches its call, token or time limit ends with an error: `limit reached: …`, or `run timed out after …` for the time limit in an experiment. When every run slot is in use, a new run gets 503. Never add an unbounded queue or a task nothing waits for.
3. **Configuration, not code, defines an agent.** Files reject unknown keys. Agents name models and remote tools; only `models.yaml` and `tools.yaml` say what those are. Agents cannot start programs.
4. **Experiments never use live endpoints.** They call every remote tool in `tools.yaml` at its `test` endpoint.
5. **Telemetry over OTLP.** Logs are JSON with `trace_id`, `agent`, `git_sha` and `build_id`. Never log message content, tool arguments or credentials. On SIGTERM or SIGINT the server drains, then sends its remaining telemetry before it exits.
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
| A task in `Taskfile.yml` | Keep the standard names (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `test:cluster`, `test:delivery`, `fuzz`, `sec`, `build`, `ci`). Update the list in `scripts/verify-handoff.sh`, `.github/workflows/ci.yml`, and the docs and skills that name the task |
| `cluster.yaml`, the job or the researcher role | `docs/DATA_CONTRACTS.md`, `docs/CLUSTER.md`, `deploy/experiments/`, `scripts/cluster-test.sh` |
| `environment.yaml`, the templates in `crates/lab/templates/deploy/`, or what `lab` writes to `deploy/` | `docs/DATA_CONTRACTS.md`, `docs/DELIVERY.md`, `crates/lab/tests/expected/`, `examples/team/deploy/`, `scripts/delivery-test.sh` |
| A query of the canary | `scripts/query-test.sh` |
| A CI job's name | `.github/ruleset.json` |
| How the platform is split or delivered | An ADR in `docs/adr/` |

## 4. Skills

Load the matching skill from `.agents/skills/` before you start:

- `add-endpoint`: change a route, file format, metric or limit.
- `incident-triage`: read-only investigation of a running agent.
- `handoff-audit`: check readiness before a transfer.

## 5. What an agent may do alone

- **Alone:** read code, run the tasks above, use `lab` with `fake` models only and without `--live-tools`, use `lab submit` with `fake` models only, on a cluster it created for a test, use `lab env`, `lab deploy` and `lab prompt use`, which only write files, read `/healthz` and `/readyz`, draft pull requests.
- **With a person's approval:** anything that changes production, including deployments, rollbacks, promoting or aborting a canary, merging a change to `deploy/`, moving a deployed `production` prompt label, rotating secrets, applying `scripts/apply-gh-rulesets.sh` without `--dry-run`, and deleting resources. Also anything that calls a paid model or uses `--live-tools`, and `lab submit`, `lab stop` and `kubectl` on any other cluster. A canary that goes back by itself needs no approval.
- **Never:** paste conversations, personal data, tokens or secrets into prompts, issues or logs. Share only `trace_id`, session ID, agent name, outcome and limit name.
