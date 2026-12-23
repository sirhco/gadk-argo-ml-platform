# Architecture

## Overview

An agent is a folder of files. One compiled program, the runner, loads a folder and serves it, checks it or runs experiments on it. `lab` is the same library behind a command for researchers.

```mermaid
flowchart LR
  Files["Agent folder, models.yaml, tools.yaml"] --> Runtime["crates/runtime"]
  Lab["lab (laptop)"] --> Runtime
  Lab -->|"kubectl"| Job["Job (runner)"]
  Job --> Runtime
  Runner["runner (container)"] --> Runtime
  Runtime --> gadk["gadk crates"]
  gadk --> Models["Vertex AI, OpenAI-compatible servers"]
  gadk --> Tools["MCP and OpenAPI tools"]
  Runtime --> Sessions["Postgres sessions"]
  Runtime --> OTLP["OTLP collector"]
  Runtime --> Reports["Experiment reports: folder or bucket"]
```

| Module of `crates/runtime` | Purpose |
|---|---|
| `config` | Reads each file strictly |
| `models` | Builds the models in `models.yaml`, with fallback and an output cap |
| `tools` | Builds the tools in `tools.yaml`, live or test |
| `agent` | Builds one agent from its folder |
| `validate` | Checks a folder without contacting anything |
| `limits` | Bounds the calls, tokens and time of each run |
| `cost` | Adds up what an experiment spends |
| `serve` | The HTTP server and its run slots |
| `run` | The task that drives one run to its end, whether or not the client reads, and holds its slot until the answer is sent |
| `connection` | Connections, their time limits and the drain |
| `chat` | A conversation without a server |
| `experiment` | Compares variants and records what was compared |
| `inputs` | The files an experiment depends on, and their hash |
| `output` | Stores reports, run records and inputs in a folder or a bucket |
| `sessions`, `telemetry`, `metrics` | Stored conversations; logs, traces and metrics |
| `commands` | What `runner` and `lab` share |

## A request

1. `/healthz` and `/readyz` answer without authentication.
2. Every other request is authenticated before its body is read.
3. `/run` and `/run_sse` take a run slot, or get 503 with `Retry-After`. The slot is held until the whole answer has been sent or the client leaves. A client that is still reading at the deadline, or five seconds after the run ended if that is later, loses the connection, which frees the slot.
4. gadk runs the agent. A plugin counts model calls and tokens; the server ends the run at its deadline.
5. A model that fails before it answers is replaced once by its fallback.

## Prompts

The server rereads prompt files every 30 seconds, so a changed Kubernetes ConfigMap takes effect without a restart. If a file is broken, or a prompt in use has lost its `production` label, the last good prompts stay in use and a warning is logged.

## Shutdown

On SIGTERM, `/readyz` answers 503 at once. The server keeps accepting requests for `drain_delay_seconds`, so load balancers can notice, then lets active runs and live sessions finish for up to `drain_timeout_seconds`, and ends those that are left within two more seconds. It sends its remaining telemetry and exits 0.

Set the pod's `terminationGracePeriodSeconds` to the sum of both plus at least 10 seconds, for these two and for sending telemetry.

## Experiments

An experiment runs the same conversations against 2 to 10 variants, which differ in the root agent's model, a prompt version or the agent file. The cost of every model call is added up, the judge's included. When it reaches `max_cost_usd`, no new call starts. Calls already in flight finish, so the total can exceed the cap by up to four conversations' calls.

Each report has a run record beside it with a hash of the inputs, the Git commit, and the prompt versions and models of each variant.

On a cluster the same runner does the same work. `lab submit` creates one Job and sends the files as a ConfigMap. Kubernetes does not run a failed Job again, and removes it a day after its end. `lab` talks to the cluster only through `kubectl`. The runner stores a copy of the inputs in the bucket before the first model call, and the report at the end. [The guide](CLUSTER.md) covers the setup.

## Decisions

- [ADR-0002](adr/0002-ai-service-guardrails.md): guardrails for model calls
- [ADR-0003](adr/0003-config-first-agents.md): agents are configuration
- [ADR-0004](adr/0004-four-stages.md): four stages and two ways to roll out
