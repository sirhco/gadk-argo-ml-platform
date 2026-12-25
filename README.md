# Agent platform

Define an AI agent as a folder of files, try it, compare versions of it and serve it. No Rust needed to write an agent, and no cluster needed to start.

The platform is built on [gadk](https://github.com/sirhco/gadk-rust), a community Rust agent development kit. One small compiled runner loads any agent folder, so a prompt or model change never needs a rebuild.

> **In active development.** Commands, file formats and setup can change between versions, and nothing has been tried on Google Cloud yet.
>
> Stage 3 of 4 has begun: experiments run on your machine or on a Kubernetes cluster, and agents are delivered with Argo CD or Flux and canary releases. Gradual prompt rollouts and Google Cloud infrastructure come later. See [ADR-0004](docs/adr/0004-four-stages.md).

## Try it

```bash
mise install                               # the pinned tools
cargo install --locked --path crates/lab   # the `lab` command

mkdir my-team && cd my-team
lab new my-bot                    # an agent that needs no cloud account
lab run my-bot "Hello"
lab experiment my-bot first       # compare two prompts
lab serve my-bot                  # http://127.0.0.1:8080
```

To use a real model, add it to `models.yaml` and name it in the agent's `agent.yaml`. The generated files show how.

Keep API keys in your shell's environment or in a file outside this checkout, never in a `.env` file here. Git ignores `.env`, but `task sec` still scans it and fails when it holds a real key: a key inside the checkout is easily copied into an image, an archive or a coding agent's context.

[examples/team](examples/team) is a complete team folder. Its experiment also needs no cloud account:

```bash
cd examples/team                  # in this checkout
lab validate
lab experiment support-bot offline
```

One variant passes and the other fails, because it answers without looking the order up. The log line `execute_tool failed` is expected: no order service runs at the tool's test endpoint.

## What a team writes

```text
models.yaml                 the models agents may use, with prices
tools.yaml                  the remote tools agents may use
cluster.yaml                optional: where experiments run on a cluster
agents/my-bot/
  agent.yaml                the agent: model, prompt, tools, sub-agents
  prompts/main.yaml         prompt versions and which one is in production
  evals/smoke.yaml          test conversations
  experiments/first.yaml    variants to compare
  deploy.yaml               optional limits
deploy/staging/             optional: an environment, mostly written by `lab`
```

[docs/DATA_CONTRACTS.md](docs/DATA_CONTRACTS.md) describes every file. To run experiments on a cluster, see [docs/CLUSTER.md](docs/CLUSTER.md). To deploy agents, see [docs/DELIVERY.md](docs/DELIVERY.md).

| Command | Result |
|---|---|
| `lab new <agent>` | Create an agent folder |
| `lab validate [agent]` | Check one agent, or all and every environment, without calling anything |
| `lab run <agent> [message] [--live-tools]` | Send one message, or chat |
| `lab experiment <agent> <name> [--out <folder or gs:// URL>]` | Compare variants and store a report. Ctrl-C stops it and keeps what has finished. |
| `lab submit <agent> <name> [--detach]` | Run the experiment on a cluster and follow it. Ctrl-C ends only the following. |
| `lab jobs` | List the jobs on the cluster |
| `lab logs <job>` | Print a job's output and follow it |
| `lab stop <job>` | Stop a job, which keeps what has finished |
| `lab prompt save <agent> <prompt> --file <path> [--label production]` | Add a prompt version |
| `lab env new <env> --gitops <argo-cd or flux> …` | Create an environment in `deploy/` |
| `lab env update <env> [--image <image>]` | Write its shared files again |
| `lab deploy <agent> <env> [--from <env>]` | Write an agent's files for an environment |
| `lab prompt use <agent> <prompt> <version> --in <env>` | Use a prompt version in an environment |
| `lab serve <agent> [--live-tools] [--listen <address>]` | Serve on this machine |

`lab run` and `lab serve` use the test endpoints of tools, unless given `--live-tools`.

Exit codes: 0 success, 1 invalid input, 2 failure while running, 3 stopped by the cost cap, 4 stopped by a signal with a partial report.

## Call a served agent

Create a session, then send messages to it:

```bash
curl -X POST localhost:8080/apps/my_bot/users/me/sessions/s1 -H 'Content-Type: application/json' -d '{}'
curl -X POST localhost:8080/run_sse -H 'Content-Type: application/json' -d '{
  "appName": "my_bot", "userId": "me", "sessionId": "s1",
  "newMessage": {"role": "user", "parts": [{"text": "Hello"}]}
}'
```

`/run` returns all events at once. The full API is in [api/openapi.yaml](api/openapi.yaml).

## Work on the platform

| Path | Contents |
|---|---|
| `crates/runtime` | The library: loading, serving, limits and experiments |
| `crates/runner` | The container's binary: `serve`, `validate`, `experiment` |
| `crates/lab` | The researcher's command |
| `examples/team` | An example team folder |
| `deploy/experiments` | What an operator applies for each team that runs experiments on a cluster |
| `docs/` | [Architecture](docs/ARCHITECTURE.md), [experiments on a cluster](docs/CLUSTER.md), [delivery](docs/DELIVERY.md), [contracts](docs/DATA_CONTRACTS.md), [runbook](docs/RUNBOOK.md), decisions and the [handoff checklist](docs/HANDOFF_ACCEPTANCE.md) |
| `ops/` | Alerts, a dashboard and a local telemetry viewer |

```bash
task ci               # what CI runs
task verify-handoff   # docs, runbook anchors, seeds and tasks
```

[AGENTS.md](AGENTS.md) holds the rules for people and coding agents. MIT licensed; gadk is Apache-2.0.
