# Agent Runtime and Local Lab Design (Stage 1 of 4)

## Goal

Let an ML researcher define a gadk agent as a folder of files, run it, compare variants of it and
serve it, all locally and without writing Rust. The runner built here is the same image that later
stages run on GKE.

## Context

**This repository** is an unmodified copy of the `production-blueprint` template.

- `stacks/{go,rust,dotnet,python,typescript}/` and `templates/minimal/{go,rust}/` hold a webhook
  service in several languages. `Taskfile.yml` delegates ten targets to
  `stacks/<STACK>/Taskfile.stack.yml`.
- `scripts/verify-handoff.sh` requires `docs/adr/0001-idempotency-model.md` and
  `scripts/init-stack.sh`, at least one file under a `testdata/fuzz/` directory, valid runbook
  anchors in `ops/alerts.yaml`, and the ten targets plus `init-stack` in `Taskfile.yml`.
- `api/openapi.yaml`, `docs/{ARCHITECTURE,DATA_CONTRACTS,RUNBOOK,HANDOFF_ACCEPTANCE}.md`,
  `ops/*`, `scripts/smoke-test.sh` and `.agents/skills/*` describe the webhook service.
- `docs/adr/0002-ai-service-guardrails.md` sets the six guardrails for LLM services.
- CI exists twice: `azure-pipelines.yml` with `.azuredevops/` and `scripts/apply-azdo-policies.sh`,
  and `.github/workflows/{ci,release}.yml` with `scripts/apply-gh-rulesets.sh`.
  `.github/ruleset.json` requires four CI job names.
- `mise.toml` pins Rust 1.88.

**gadk** is the workspace at `../adk-rust` (`github.com/sirhco/gadk-rust`), version 0.6.0, Rust
1.95 minimum. It is a community project modelled on Google's ADK, not a Google release.

- `crates/gadk-configurable` loads agents from YAML (`Registry::from_config`), with classes
  `LlmAgent`, `LoopAgent`, `ParallelAgent`, `SequentialAgent` and `Workflow`. It is
  `publish = false`, as is its dependency `crates/gadk-goyaml`, and it also contains the
  `conformance` module and the `adkcli` binary.
  - `to_llm_agent_config` in `src/agents.rs` rejects non-Gemini models and always passes
    `GOOGLE_API_KEY`, so it cannot use Workload Identity.
  - Unknown top-level YAML keys are collected in `additional_properties` and ignored. Unknown nested
    keys, such as those in `tools` or `generate_content_config`, are dropped silently.
  - `Registry::from_config` stops at the first error. `AgentFactory` receives a file's bytes and
    directory but not its name.
  - Its `McpToolset` supports only a child process (`McpTransport::Command`).
    `Registry::register_toolset_factory` allows others to be added.
- `gadk-mcp` supports remote servers through `McpTransport::StreamableHttp`, and `gadk-openapi`
  builds a toolset from an OpenAPI document.
- `gadk-server`: `rest::Server::router()` returns an `axum::Router` with `/run`, `/run_sse`,
  `/run_live` and session routes. Authentication runs before the handler decodes the body. It has
  `/health`, which always succeeds, and no readiness route. A run against a missing session fails;
  clients create the session first. `get_runner` leaves `RunConfig::max_llm_calls` at its default.
  `ServerConfig::max_live_sessions` of zero means no cap. `ServerConfig::sse_write_timeout` defaults
  to 120 s and aborts the connection without an error frame. A run error becomes an `event: error`
  frame on `/run_sse` and a 500 with the error text on `/run`.
- `gadk-engine`'s `AgentTool` runs its agent in a nested runner with a new invocation ID.
- `gadk-launcher`'s web mode drains when its `CancellationToken` fires, but nothing in gadk
  handles SIGTERM.
- `gadk-prompts`: `FileStore` keeps versions, labels and rollouts in one YAML file per prompt.
  `PromptRegistry` polls it, and `PromptInstruction::into_provider` yields an
  `InstructionProvider`, which `LlmAgentConfig::instruction_provider` accepts.
- `gadk-eval-monitor`: `run_experiment` takes a synchronous `build` closure, `ReportStore`
  stores the report, and `gadk-console --reports` displays it. `gadk-eval`'s `Evaluator` creates its
  own runners with no plugins and a default `run_timeout` of 120 s. The `gadk-eval experiment` command
  covers a single Gemini agent without tools.
- `gadk-guard`: `PriceTable::from_yaml` and `TokenUsage::cost` price model calls.
- `gadk-model`: `FallbackLlm` tries models in order and should stay within one backend family. It marks
  replies with `MODEL_LABEL_KEY` only when given labels.
  The Gemini, OpenAI and Anthropic clients each already retry with backoff.
- `gadk-session-database`: `DatabaseSessionService::connect` accepts `sqlite:` and, with the
  `postgres` feature, `postgres:` URLs. `auto_migrate` creates the tables.
- A fix for `FileStore` loading each prompt three times from a ConfigMap volume is on the branch
  `fix/prompts-configmap-mount`, uncommitted and unreleased.

## Scope and Non-Goals

- In:
  - gadk changes: the ConfigMap fix, a published YAML loader with pluggable models and
    instructions, evaluator plugins, SIGTERM handling and a readiness handle.
  - Removal of the webhook service, extra language stacks and Azure DevOps files, and a rewrite of
    the remaining docs, checks and CI for this product.
  - The `runtime`, `runner` and `lab` crates, one container image and one example agent.
- Out, in later stages: running experiments on a cluster, GCS uploads, `lab promote`, Helm,
  Argo CD, canaries, Terraform, GKE, publishing the image, prompt guards, BigQuery analytics.
- Out entirely: hosting models, GPUs, training, notebooks, custom Kubernetes controllers, a web UI
  for launching experiments.
- Out for stage 1 only: the built-in tools `AgentTool`, `LongRunningFunctionTool` and `McpToolset`;
  authentication through Identity-Aware Proxy; and limits on live (WebSocket) sessions beyond a
  connection cap.

## Global Constraints

- Rust edition 2024; `rust-version = "1.95"`; toolchain pinned to 1.99.1 in `mise.toml` and CI.
- gadk crates from crates.io at `0.6.1` or later within `0.6`. Until 0.6.1 is published, a git
  dependency pinned to a full commit SHA is allowed on the feature branch, never on `main`.
- gadk changes for 0.6.1 are additive: no public item removed, renamed or changed in signature,
  and no public field added to a struct that callers can build with a literal. `gadk-configurable`
  and `gadk-goyaml` are exempt, because they have never been published.
- Only the owner publishes gadk, pushes to its remote or merges to its `main`.
- This repository stays MIT licensed. gadk is Apache-2.0.
- `unsafe_code = "forbid"` in every crate here; `cargo clippy -- -D warnings` passes.
- GitHub Actions is the only CI system.
- Tests and CI need no cloud credentials and make no model calls.
- Docs describe gadk as a community Rust ADK, never as a Google product.
- `lab` is the CLI name; the image and binary are named `runner`.
- No secret values in any config file; files name environment variables instead.

## Requirements

**gadk (repository `../adk-rust`)**

- R1: `FileStore` loads each prompt in a Kubernetes ConfigMap volume exactly once and sees updates
  made by swapping the `..data` link.
- R2: `gadk-configurable` and `gadk-goyaml` can be published to crates.io, and the `gadk` façade
  exposes the loader as `gadk::configurable` behind a non-default feature `configurable`. The
  conformance code and `adkcli` compile only with a `conformance` feature.
- R3: A caller can give the loader a model resolver, which receives the YAML `model` text and the
  agent's name and returns the model or an error. With one set, `is_gemini_model` and `GOOGLE_API_KEY` are not consulted.
- R4: A caller can give the loader an instruction resolver, used for a new `LlmAgent` key
  `instruction_prompt`. Setting both `instruction` and `instruction_prompt`, or using
  `instruction_prompt` with no resolver, is a load error naming the file.
- R5: A caller can turn on strict mode, in which an unknown key at any depth of any agent file is a
  load error naming the file and the key's path. Free-form maps, such as a tool's `args`, are exempt.
- R6: With no resolver and strict mode off, loader behavior is unchanged for files that do not use
  `instruction_prompt`.
- R7: `gadk-server` provides a shutdown future that completes on SIGTERM or SIGINT, and a readiness
  handle whose route answers 200 when ready and 503 otherwise. The launcher's web mode drains on
  either signal.
- R33: `gadk-eval`'s `Evaluator` accepts a plugin configuration that applies to every run.

**Repository**

- R8: `stacks/`, `templates/`, `azure-pipelines.yml`, `.azuredevops/`,
  `scripts/apply-azdo-policies.sh`, `scripts/init-stack.sh`, `docs/adr/0001-idempotency-model.md`
  and the old plan `docs/orchestration/plans/2026-12-11-production-blueprint.md` are gone, and no
  file outside `docs/orchestration/` contains the words webhook, Azure or azdo.
- R9: `task ci` and `task verify-handoff` pass on a clean checkout, and GitHub Actions runs the
  same Taskfile targets. `Taskfile.yml` keeps the ten target names.

**Agent folder and platform files**

- R10: `lab validate` accepts a valid team folder. For an invalid one it exits 1 and reports every
  file with a problem, naming the file and at least its first offending field, without calling a
  model or a tool endpoint.
- R11: Agents refer to models only by names in `models.yaml` and to remote tools only by names in
  `tools.yaml`. An unknown name fails validation.
- R12: `models.yaml` supports the providers `gemini_vertex`, `anthropic_vertex`, `openai` (with an
  optional `base_url`) and `fake`. Vertex providers use Application Default Credentials,
  and take their project from an optional `project` key, else `GOOGLE_CLOUD_PROJECT`.
- R13: `runner serve` refuses to start with a `fake` model outside local mode.

**Serving**

- R14: `runner serve` serves gadk's REST, SSE and session routes, plus `/healthz` and `/readyz`.
- R15: Local mode is `runner serve --local`: it ignores `platform.yaml`, keeps sessions in memory, uses
  no authentication and listens only on a loopback address. Without `--local`, `platform.yaml` is
  required, and `serve` refuses to start unless it configures an authenticator and a Postgres URL.
- R16: A request without valid credentials gets 401 before its body is parsed, and never uses a
  concurrency slot.
- R17: When `max_concurrent_runs` runs are active, another run request gets 503 with `Retry-After`,
  and a slot is held until the response body ends or the client disconnects.
- R18: Every run, served or in an experiment, is bounded by model calls, total tokens and wall-clock
  time. A run that reaches one of these ends with an error naming the limit and starts no further
  model call. On `/run_sse` the error is a final `event: error` frame. On `/run` it is a 500, or a 504
  for the time limit. In experiments the time limit covers a whole case and is reported with gadk's
  text `run timed out after …`; the other two limits are named as when serving.
- R34: Each model call requests at most `max_output_tokens_per_call` output tokens. A reply cut short by
  this is returned as is and is not an error.
- R19: A model with a `fallback` uses it when the primary fails before producing output with 408,
  429, 500, 502, 503, 504, a transport error or an empty response. The runtime adds no retries of its
  own.
- R20: On SIGTERM, `/readyz` turns 503, new requests are still accepted for `drain_delay_seconds`,
  active streams get up to `drain_timeout_seconds` to finish, telemetry is flushed and the process
  exits 0.
- R21: A prompt file changed on disk is used by new requests within 60 seconds without a restart. If a
  file cannot be parsed, or a prompt or label the agent uses is gone, that is logged and the last
  good set of prompts stays in use.
- R22: Logs are JSON on stdout with `trace_id`, `agent`, `git_sha` and `build_id`. Traces and
  metrics are exported over OTLP when `OTEL_EXPORTER_OTLP_ENDPOINT` is set. Message content, tool
  arguments and credentials are not logged by default.
- R23: `/run_live` answers 404 unless `max_live_sessions` is above zero, in which case that many
  connections are allowed.

**Experiments**

- R24: `lab experiment <agent> <name>` runs 2 to 10 variants that may differ in the root agent's model,
  a prompt version or the agent file, and stores a report that `gadk-console` displays. A model
  variant on a root agent that has no model fails validation.
- R25: Before any model call, the command prints the number of runs. It requires a price for every
  model it will use, the judge and simulator included.
- R26: Once the recorded cost reaches `max_cost_usd`, no new model call starts, the partial report is
  stored and the command exits 3. A reply without token counts is an error, since its cost is unknown.
- R27: Each stored report has a run record with: the SHA-256 described in Part D, the Git commit and
  whether the tree was dirty (both null outside Git), the runner version, total cost, whether the cost
  cap stopped it, and for each variant its agent file, its prompt versions, and the provider and model
  ID of every model name its agents use.
- R28: Experiments use the `test` endpoint of every tool. A tool without one fails validation of the
  experiment.

**Researcher commands and image**

- R29: `lab new <agent>` creates a folder that passes `lab validate` and whose experiment runs with
  the `fake` provider.
- R30: `lab run <agent> [message]` sends one message, or reads messages from stdin until end of file,
  using the same runtime code as `serve`.
- R31: `lab prompt save <agent> <prompt> --file <path> [--label <label>]` adds a prompt version and
  optionally moves the label to it.
- R32: The container image runs as a non-root user on a distroless base, has no shell, and is under
  150 MB uncompressed.

## Design

### Part A: gadk changes

Work happens in `../adk-rust` on feature branches, with changelog entries under `[Unreleased]`.

- **`crates/gadk-prompts/src/file.rs`** (R1): already written; it needs only a commit.
- **`crates/gadk-configurable`** (R2 to R6): add a builder that yields the existing `Registry`.

  ```rust
  Registry::builder()
      // async resolve(model: &str, agent_name: &str) -> Result<Arc<dyn Llm>, ConfigError>
      .model_resolver(Arc<dyn ModelResolver>)
      // resolve(prompt: &str) -> Result<InstructionProvider, ConfigError>
      .instruction_resolver(Arc<dyn InstructionResolver>)
      .allowed_tools(["exit_loop", ...])   // any other tool name is a load error
      .strict(true)
      .build()
  ```

  The two traits live in a new `src/resolve.rs`. `to_llm_agent_config` uses the model resolver when
  present, otherwise today's Gemini path. Strict mode is a decode option in `gadk-goyaml` that reports
  the path of any key no field accepts. The first decode, which only reads `agent_class`, stays
  non-strict. `from_config_with_ctx` adds the file name to the error. `allowed_tools` is enforced in
  `resolve_tool_reference`, so it also covers a workflow node's `tool_code`. A
  public `Registry::check_file(path)` parses one agent or workflow-node file strictly, including nodes
  inside `edges`, without loading its sub-agents or building models. `conformance` becomes a feature that `adkcli` requires, and dependencies used only by it
  become optional. The README drops its "internal crate" wording.
- **`crates/gadk-server/src/lifecycle.rs`** (R7): `shutdown_signal()`, and
  `Readiness::{new, set_ready, router(path)}`. The caller merges the readiness router, so
  `ServerConfig` does not change.
- **`crates/gadk-eval/src/evaluator.rs`** (R33): `Evaluator::plugin_config(PluginConfig)`, passed to the
  runner built in `src/run.rs`. The default stays empty.
- **`crates/gadk-launcher/src/web/mod.rs`** (R7): cancel on `shutdown_signal()` as well as on the
  caller's token.

### Part B: repository cleanup

The repository becomes one Cargo workspace:

```text
crates/runtime/    library: config, models, tools, limits, sessions, server, experiments
crates/runner/     binary: serve, validate, experiment
crates/lab/        binary: the researcher CLI
examples/team/     models.yaml, tools.yaml, platform.yaml, agents/support-bot/
Dockerfile
```

- `Taskfile.yml` implements the ten targets directly with cargo. `fuzz` replays seeds through the
  parser tests. `test:race` runs the tests with `--test-threads=8`, as the Rust stack does today. `sec`
  runs `cargo audit` and `gitleaks`, both pinned in `mise.toml`, and fails when either is missing.
- `scripts/verify-handoff.sh` keeps its file, script, seed, placeholder, runbook-anchor, Taskfile,
  skill and strict-mode checks, with the lists updated and the Azure and stack branches removed.
- `api/openapi.yaml`, `docs/*.md`, `ops/*`, `scripts/smoke-test.sh`, `README.md`, `SECURITY.md`,
  `AGENTS.md`, `.agents/skills/*`, `.devcontainer/`, `.github/*`, `.gitignore` and `mise.toml` are
  rewritten for this product. The four CI job names in `.github/ruleset.json` keep their names; the
  polyglot job is removed.
- `AGENTS.md` keeps these principles, restated for agents: authenticate before parsing, bounded
  concurrency, OTLP telemetry, no committed secrets, contract and docs changed together, and human
  approval for production changes. Rules about idempotency, HMAC and dead letters are removed.
- ADR-0002 is amended: its wording is made agent-specific, and it records each guardrail's status.
  - Met in this stage: versioned prompts and evals, token, latency and cost limits, and telemetry.
  - Changed: client retries plus a fallback model replace the circuit breaker.
  - Moved to stage 4: evals that block a merge.
  - Left to each team, and stated in the handoff checklist: redacting personal data before it reaches a
    model, and validating structured output.
- New ADRs record the config-first agent format (0003) and the four-stage split with
  its two rollout mechanisms (0004).

### Part C: files a team writes

```yaml
# models.yaml
models:
  default-fast:
    provider: gemini_vertex        # gemini_vertex | anthropic_vertex | openai | fake
    model: gemini-3.8-flash
    location: us                   # Vertex providers only
    project: my-project            # Vertex providers only; default GOOGLE_CLOUD_PROJECT
    price: { input: 0.10, output: 0.40 }   # illustrative USD per 1M tokens; optional
    fallback: default-backup       # optional; same provider, one level only
  local-llm:                       # how a self-hosted model joins later
    provider: openai
    model: my-model
    base_url: http://models.internal/v1
    api_key_env: LOCAL_LLM_KEY     # required when base_url is set
```

```yaml
# tools.yaml
tools:
  orders:
    type: mcp                      # mcp | openapi
    endpoints: { live: https://orders.example/mcp, test: https://orders-test.example/mcp }
    auth: { bearer_env: ORDERS_TOKEN }     # optional
  tickets:
    type: openapi
    spec: specs/tickets.yaml       # path relative to tools.yaml
    endpoints: { live: https://tickets.example, test: https://tickets-test.example }
```

```yaml
# platform.yaml: used by `runner serve` outside local mode
listen: 0.0.0.0:8080
auth:
  type: google_oidc
  audience: https://agents.example
  allowed_service_accounts: [gateway@my-project.iam.gserviceaccount.com]
  act_as_users: true               # callers may name any user_id; default false: only themselves
sessions: { url_env: SESSION_DATABASE_URL }
drain_delay_seconds: 5
drain_timeout_seconds: 300
```

An agent folder contains:

- `agent.yaml`, plus any sub-agent or alternative agent files.
- `prompts/<name>.yaml` in `FileStore` format. Names contain no `/`, and the files total less than
  900 KiB, so they fit in one ConfigMap.
- `evals/*.yaml` in `gadk-eval` format.
- `experiments/<name>.yaml`.
- `deploy.yaml`, optional. In this stage its only key is `limits`:

| Key | Default |
|---|---|
| `max_concurrent_runs` | 16 |
| `max_model_calls` | 20 |
| `max_output_tokens_per_call` | 4096 |
| `max_total_tokens` | 200000 |
| `run_timeout_seconds` | 300 |
| `max_live_sessions` | 0 |

In `agent.yaml`, `instruction_prompt` names a prompt and uses its `production` label. A remote tool
is written as `- name: RemoteTool` with `args: { endpoint: orders, tools: [lookup_order] }`, where
`tools` is an optional filter. The allowed built-in tools are `exit_loop`, `google_search`,
`url_context`, `google_maps_grounding` and `ExampleTool`. These three are rejected on every load, not
only by `validate`:

- `McpToolset`, because it runs arbitrary programs.
- `AgentTool`, because its nested runs would escape the run limits. Use `sub_agents` instead.
- `LongRunningFunctionTool`, because it needs functions compiled into the runner.

All files reject unknown keys.

An experiment file:

```yaml
set: ../evals/smoke.yaml
runs: 3                            # runs per case, 1-20, default 1
max_cost_usd: 5                    # required
judge: default-smart               # default: the first variant's root model; required if it has none
simulator: default-fast            # optional; default: the judge
variants:                          # 2-10; the first is the baseline
  - { name: current }
  - { name: new-prompt, prompt: { version: 8 } }   # `name:` selects a prompt other than the root's
  - { name: bigger-model, model: default-smart }   # the root agent only; sub-agents keep theirs
  - { name: with-search, agent: agent.search.yaml }
```

### Part D: `crates/runtime`

| Module | Purpose | Depends on |
|---|---|---|
| `config` | Typed, strict parsing of every team file; collects all errors | serde |
| `models` | `ModelCatalog`: builds a named model and implements `ModelResolver` | gadk model crates |
| `tools` | `ToolCatalog`: the `RemoteTool` factory; picks `live` or `test` endpoints | gadk-mcp, gadk-openapi |
| `agent` | `AgentBundle::load(dir, options)`: builds one agent | `config`, `models`, `tools`, gadk-configurable |
| `limits` | Per-run limits as a gadk plugin and model wrapper; request limiter | gadk-agent |
| `cost` | `CostMeter` shared by all models of an experiment | gadk-guard |
| `sessions` | In-memory or Postgres session service | gadk-session-database |
| `serve` | Router, middleware, readiness and drain | gadk-server |
| `experiment` | Loads variants, runs them, stores report and run record | gadk-eval-monitor |
| `telemetry` | JSON logs, OTLP setup, metrics | gadk-telemetry |

**Loading.** `AgentBundle::load` uses a new `Registry` in strict mode each time, because a `Registry`
caches agents. Experiments therefore load all variants first, then hand them to the synchronous
`build` closure. A model variant is applied by the `ModelResolver`, which returns the replacement when
the agent name is the root's.

**Validation** checks every file on its own, using `Registry::check_file` for agent files, and collects
the errors. It then loads each agent file whose own and referenced files are good, with stand-ins for
models and tools so that nothing is contacted.

**Model wrappers, outermost first:** output-token cap, `FallbackLlm`, cost meter (experiments only),
provider client. Every model is wrapped in a `FallbackLlm`, even without a fallback, and labelled with
its `models.yaml` name. Each client in the chain has its own meter, which checks the cap before every
call and prices it by that client's `models.yaml` entry, so a failed first model is charged too.
The cap lowers the request's `max_output_tokens` when it is absent or larger. Token counts come only
from non-partial responses, because streamed chunks can repeat them.

**Run limits.** A plugin keeps counters per invocation, which `sub_agents` share. Its before-model
callback returns an error once the call count, token total or time limit is reached. For a model call
that never returns, a middleware around `/run` and `/run_sse` drops the run at the deadline and sends
the 504 or the error frame itself. gadk's own `sse_write_timeout` is set to `Timeout::Disabled`.

In experiments the same plugin is passed through `Evaluator::plugin_config`, with its time check off.
`Evaluator::run_timeout` covers a whole case, so it is set to `run_timeout_seconds` times the largest
number of turns in the set. A `simulate` case counts as its `max_turns`.

**Request path:** `/healthz` and `/readyz` bypass everything. For all others the order is
authentication, live-route check, concurrency limiter for `/run` and `/run_sse`, then the gadk router.
The limiter's permit moves into the response body. The gadk router keeps its own authenticator, so
its per-user authorization still works. Tokens are therefore verified twice, which is cheap because
signing keys are cached.

**Prompt reload.** A `PromptStore` wrapper around `FileStore` checks that every prompt and label the
agent uses is present, and returns an error if not. It forwards `load_all_with_rollouts`, so rollouts
are kept. `PromptRegistry` then keeps its last good snapshot.
The refresh interval is gadk's default of 30 seconds.

**Input hash.** SHA-256 over the sorted relative paths and contents of the agent folder, the experiment
and its eval set, `models.yaml`, `tools.yaml` and any OpenAPI specs they name. Results stored in the
output folder are left out.

**Startup.** Any config, database or migration error exits 1 before listening. `/readyz` reports ready
only once the listener is bound and prompts are loaded. It does not check Postgres afterwards, so a
short database outage does not remove every replica at once.

**Metrics:** `agent.runs` (labels `agent`, `outcome`), `agent.run.duration`, `agent.requests.shed`,
`agent.limit.hits` (label `limit`) and `gen_ai.client.token.usage`. `ops/alerts.yaml` covers error
rate, latency, shedding and token use, each with a runbook section.

**Experiment output.** The default is `.lab/reports`, which Git ignores. The run record is written to
`runs/<report name>` beside gadk's `experiments/` directory, so the console ignores it.

### Part E: commands

`runner` and `lab` both call `crates/runtime`. `runner` takes explicit paths, for use in containers:

| Command | Flags |
|---|---|
| `runner serve` | `--agent <dir>`, `--models <file>`, `--tools <file>`, `--platform <file>`, `--local`, `--listen <addr>` (only with `--local`, default `127.0.0.1:8080`), `--test-tools` |
| `runner validate` | `--agent <dir>`, `--models <file>`, `--tools <file>` |
| `runner experiment` | as `validate`, plus `--name <experiment>` and `--out <dir>` |

`lab` finds the team root by searching upward for `models.yaml`, and agents under `agents/`:

| Command | Result |
|---|---|
| `lab new <agent>` | Creates an agent folder, and `models.yaml` and `tools.yaml` if absent. Refused in a subfolder of a team |
| `lab validate [agent]` | Checks one agent or all |
| `lab run <agent> [message]` | Chats in the terminal with in-memory sessions |
| `lab serve <agent> [--listen <addr>]` | Runs `serve` in local mode, by default on `127.0.0.1:8080` |
| `lab experiment <agent> <name> [--out <dir>]` | Runs an experiment and prints the summary |
| `lab prompt save …` | Adds a prompt version through `FileStore` |

`runner serve` uses `live` tool endpoints unless given `--test-tools`. `lab run` and `lab serve` use
`test` endpoints unless given `--live-tools`. Exit codes: 0
success, 1 invalid input, 2 runtime failure, 3 stopped by the cost cap, 4 an experiment interrupted by
Ctrl-C or SIGTERM, whose partial report is stored, 130 ended at once by a second signal. Failing eval
cases do not change the exit code; comparing variants is the purpose of the command.

### Testing

- Unit tests per module, and parser seeds under `crates/runtime/testdata/fuzz/`.
- Integration tests start the server with the `fake` provider, whose YAML entry can script replies,
  delays, token counts and errors. They call the `runtime` library, which lets a test combine an
  injected authenticator with the `fake` provider; only the `runner` binary enforces R13. They cover authentication, shedding, each limit, fallback,
  streaming, prompt reload and drain.
- The Postgres test runs against a container in CI, and locally when `TEST_DATABASE_URL` is set.
- The image test needs Docker and runs in CI and through `task test:integration`, which skips it with a
  message when Docker is absent locally. It runs `validate` on `examples/team`. It then runs `serve`
  without `--local` beside a Postgres container, using a fixture with `google_oidc` and an `openai`
  model at an unused address. From the host it expects 200 from `/healthz` and `/readyz` and 401 from
  `/run`.

## Acceptance Criteria

gadk checks run in `../adk-rust`; the rest run here.

- R1 → test `file_store_reads_a_configmap_volume_once_and_sees_its_updates` passes.
- R2 → `cargo publish --dry-run --workspace` succeeds, and `cargo tree -p gadk --features configurable`
  lists `gadk-configurable`, and `cargo tree -e normal -p gadk-configurable` does not list `gadk-launcher`.
- R3 → a loader test resolves `model: anything` through a stub with no `GOOGLE_API_KEY` set.
- R4 → loader tests cover the resolved prompt, both keys set, and no resolver.
- R5 → loader tests with a misspelled top-level key in a sub-agent file, and with
  `generate_content_config: {max_output_tokens: 5}`, each fail naming the file and key path.
- R6 → existing `gadk-configurable` tests pass unmodified with `--all-features`.
- R7 → a test sends SIGTERM to a child launcher process with an open request; the request completes and
  the process exits 0. A route test sees 200, then 503.
- R33 → a `gadk-eval` test counts calls to a plugin callback during `Evaluator::run`.
- R8 → the listed paths do not exist, and
  `git grep -liE 'webhook|azure|azdo' -- ':!docs/orchestration'` prints nothing.
- R9 → `task ci` and `task verify-handoff` exit 0, locally and in GitHub Actions.
- R10 → a CLI test on a folder with errors in two agent files and one eval file exits 1 and names all
  three files and fields,
  with a stub HTTP server recording no requests.
- R11 → CLI tests with an unknown model name and an unknown tool name exit 1.
- R12 → unit tests build each provider from YAML and check its backend, location and base URL.
- R13 → `runner serve` without `--local` on a `fake` model exits 1.
- R14 → integration tests create a session, then call `/run`, `/run_sse`, `/healthz` and `/readyz`.
- R15 → startup tests: no `platform.yaml`, no authenticator, no Postgres URL, and `--local` with
  `--listen 0.0.0.0:8080` each exit 1.
- R16 → with every slot in use, a request with invalid JSON and no credentials gets 401.
- R17 → with a limit of 1 and a delayed reply, a second run gets 503 with `Retry-After`; after the first
  client disconnects, a third succeeds.
- R18 → for each of the three limits, tests through `/run`, `/run_sse` and an experiment check the named
  error and the number of fake model calls. The experiment time-limit test expects `run timed out after`.
  The time-limit tests use a model call that never returns.
- R34 → a test reads the `max_output_tokens` the fake model received, for an absent, a larger and a
  smaller requested value.
- R19 → a scripted 429 on the primary produces the fallback's reply, with one call to each.
- R20 → a process test sends SIGTERM during a stream: `/readyz` gives 503, the stream completes, the
  OTLP stub receives the final span and the exit code is 0.
- R21 → a test swaps a ConfigMap-style directory and sees the new prompt within 60 seconds; an invalid
  file, and a valid file without the `production` label, each leave the old prompt in use.
- R22 → a test parses every log line as JSON, finds the four fields on run lines, and finds neither the
  message text nor the token.
- R23 → `/run_live` gives 404 by default; with a cap of 1, a second connection is refused.
- R24 → an experiment test with a model, a prompt and an agent-file variant stores a report that
  `ReportStore::find_experiment` reads back; a model variant on a `SequentialAgent` root exits 1.
- R25 → the run count is printed before the first fake call; a model without a price exits 1.
- R26 → a low cap gives exit code 3, a stored report and no fake calls after the cap is reached; a reply without
  token counts is reported as an error.
- R27 → the test for R24 checks every run-record field.
- R28 → an experiment test reaches only the stub `test` endpoint; removing that endpoint exits 1.
- R29 → a test runs `lab new`, `lab validate` and the created experiment in an empty directory.
- R30 → CLI tests cover one message and two lines on stdin.
- R31 → a test saves a version with a label, and `FileStore` reads both back.
- R32 → `docker image inspect` shows a non-root user and a size under 150 MB, and running `/bin/sh` in the
  image fails.

## Risks

- **Two repositories.** Part A must be released before `main` here can depend on it. Mitigation: the
  plan has three phases, each with its own passing gate: gadk changes, repository cleanup, then
  runtime and CLI. The feature branch may pin a commit SHA until the release.
- **The YAML loader becomes a public API.** Its format follows ADK, which limits churn. Only the
  builder, the resolvers and `instruction_prompt` are new, and the crate stays pre-1.0.
- **The cost cap can be exceeded** by calls already in flight. The number is bounded by eval
  concurrency, and the docs state it.
- **Clients must create a session before a run.** This matches ADK clients. The OpenAPI file and the
  README example show both calls.
- **Live sessions lack token and time limits.** They are off by default for that reason.
- **`gadk-console` could change its report format.** The runtime writes reports only through
  `ReportStore`, from the same gadk release.
