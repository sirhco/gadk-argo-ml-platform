# Contracts

What other systems and people rely on: the HTTP API, the files a team writes, and the telemetry. Change this document in the same pull request as the behavior.

## 1. HTTP API

[api/openapi.yaml](../api/openapi.yaml) lists the routes. The names of request fields follow the ADK API, so ADK clients work.

- `appName` is the `name` in the root agent's `agent.yaml`, not the folder's name.
- **Create a session before a run.** A run in a session that does not exist gets 404.
- **One run at a time in a session.** Wait for the answer before the next message. When two runs of a session overlap and sessions are in Postgres, one ends with 500 or an error frame that says `stale session error`, after its model calls have been made and paid for. In memory both succeed, so local mode does not show the mistake.
- **Credentials:** `Authorization: Bearer <Google ID token>` for the `audience` in `platform.yaml`, from a service account it allows. In local mode there are none.
- **Who may act for whom:** `userId` must be the `sub` of the caller's token, unless `act_as_users` is true. For a service account that is its numeric unique ID, not the email listed in `platform.yaml`.
- **Shared state:** state keys that start with `app:` belong to all users of the agent. Unless `act_as_users` is true, a request that brings one gets 403, and nothing is stored or run: in the `state` or the events of a new session, or in the `stateDelta` of `/run` or `/run_sse`. With `act_as_users: true`, every allowed service account may write them, and so change what the agent tells every user. The caller is then responsible for what its own users send. Session keys and `user:` keys work either way.
- **History:** a new session may bring `events`. The model reads them, but they decide nothing about what runs. The next run starts at the root agent, and confirmations, delegations and pauses that were open in the history are lost; ask again.

| Status | Meaning |
|---|---|
| 400 | The body or the WebSocket handshake is not valid |
| 401 | No valid token; the body was not read |
| 403 | The token is valid but its service account is not allowed, the caller may not act as this user or write `app:` state, or the browser origin is not allowed |
| 404 | No such session, or live sessions are off |
| 500 | The run or the session database failed; the body names a limit or the database's error, see below |
| 503 | Every run slot is in use; retry after the seconds in `Retry-After`. Without that header: on `/run_live`, every live session is in use; on `/run` and `/run_sse`, the server shut down during the run, which may have done part of its work. |
| 504 | The run reached `run_timeout_seconds` |

`/run_sse` can fail before the run starts, with 400, 401, 403, 404, 500 or 503. Once the run starts it answers 200 and sends each event as `data: <JSON>`. A run that fails later ends with this frame:

```text
event: error
data: {"error":"limit reached: max_model_calls (20)"}
```

The error text of a run, in a 500 or in that frame, names a limit, a model that reported no token counts, or an error of the session database. Every other failure, such as that of a model or of a tool's server, says only `the run failed; its trace says why`, because the error can quote what the other side answered. The events of a run are different: they hold the results of its tool calls, errors included, as the tool gave them, without the platform's token. A live session that fails closes with the reason `live run failed`.

A stream that stops without a last frame, or whose connection closes early, was cut off. A run ends at its limits whether or not the client reads, and a client that is too slow may then miss events but not that last frame, if it goes on reading.

**Read the answer promptly.** On both routes a run keeps its slot until its answer has been sent or the client leaves. The answer must be read before `run_timeout_seconds` have passed since the run started, or within 5 seconds of the end of the run, whichever is later. Then the server closes the connection, drops the rest of the answer and frees the slot. An answer to `/run` that is shorter than its `Content-Length` was cut off this way, although the run itself was complete.

**Connections** are HTTP/1.1. The server closes a connection that does not send its first request head within 30 seconds, and one whose next request does not start within `run_timeout_seconds` plus 620 seconds of the start of the last one. A load balancer that reuses idle connections must drop them before 620 seconds.

`/healthz` answers 200 while the process runs. `/readyz` answers 200 when it accepts traffic, else 503.

## 2. Team files

Every file rejects unknown keys. No file holds a secret: keys ending in `_env` name environment variables. A name or URL that is set must not be empty. A parse error gives the file, line and column. Except in agent files, it names an unknown key only if that looks like one of ours (lowercase letters and `_`), and never shows a value. Errors in agent files come from gadk and can quote part of a value, so agent files must hold no secrets.

`validate` reports every file with a problem in one run. It needs no environment variables and contacts nothing. It checks each file on its own, so a problem in one file hides none in another, and reports each problem once, at the file to fix. Checks that need several files wait until those files are good: two agents with one name, an error in the graph of a workflow, and what an experiment needs from its agent, such as `test` endpoints and the prices of the agent's own models. So a second run can find more. It does not report names that a broken `models.yaml` or `tools.yaml` should hold. Files and folders whose name starts with `.` are skipped, as `runner serve` does. A Kubernetes ConfigMap volume keeps copies in such folders.

A folder that `runner serve` accepts passes `validate`, and the reverse, but `validate` also checks what the server does not read: agent files that no other file refers to, `evals/`, `experiments/`, and the total size of the prompts.

Agent and prompt files may be links to files inside the agent folder, but not to files outside it.

### `models.yaml`

| Key under `models.<name>` | Meaning |
|---|---|
| `provider` | `gemini_vertex`, `anthropic_vertex`, `openai` or `fake` |
| `model` | The provider's model ID |
| `location`, `project` | Vertex providers only. `location` is required for `anthropic_vertex`; for `gemini_vertex` it defaults to `global`. `project` defaults to `GOOGLE_CLOUD_PROJECT`. They use Application Default Credentials. No other variable decides where calls go: `GOOGLE_CLOUD_LOCATION` and `GOOGLE_VERTEX_BASE_URL`, for example, are not read. |
| `base_url` | `openai` only: the http or https URL, with a host, of a compatible server, called through its Chat Completions API. It must report token counts (`usage`), also in streams, or runs fail; see `max_total_tokens`. Without it, OpenAI's Responses API is used. |
| `api_key_env` | `openai` only. Default `OPENAI_API_KEY`; required with `base_url`. No other `OPENAI_*` variable is read. |
| `price` | `{ input, output }` in USD per million tokens. Required for a model an experiment uses. |
| `fallback` | Another model of the same provider, used when this one fails before it answers: status 408, 429, 500, 502, 503, 504 or Anthropic's 529, a failed connection, a timeout or an empty answer. Other errors, such as 400 or 401, end the call. One level only. |
| `replies` | `fake` only: what it answers, in order. The last reply repeats. |

A `fake` model answers from its script and is refused outside local mode. A reply can set `text`, `echo_instruction`, `delay_ms`, `hang`, `tokens: { input, output }`, `no_tokens`, `error: { code, message }` or `call: { name, args }`.

### `tools.yaml`

| Key under `tools.<name>` | Meaning |
|---|---|
| `type` | `mcp` or `openapi` |
| `endpoints` | `{ live, test }`, as http or https URLs with a host. Experiments need `test`. |
| `spec` | `openapi` only: the OpenAPI document, relative to `tools.yaml` |
| `auth` | Optional: `{ bearer_env }`. The `test` endpoint gets the same token as the live one, so the token must be acceptable there. When an answer repeats the token, `<redacted>` takes its place before the model, a client, the session, a trace or a report gets it. A token of fewer than 8 bytes could be an ordinary word and is only recognized after `Bearer`, so use a longer one. |

### `platform.yaml`

| Key | Meaning |
|---|---|
| `listen` | Default `0.0.0.0:8080` |
| `auth` | Required: `type: google_oidc`, `audience`, `allowed_service_accounts`, and `act_as_users` (default false): whether callers may name any `userId` and write `app:` state, see [HTTP API](#1-http-api) |
| `sessions` | Required: `{ url_env }`, naming the variable with the `postgres://` URL |
| `drain_delay_seconds` | Default 5, at most 86400. New requests are still served during this time. |
| `drain_timeout_seconds` | Default 300, at most 86400. Active runs and live sessions are ended after it. |

### `cluster.yaml`

Optional, beside `models.yaml`. Says where `lab submit` runs experiments. `lab validate` checks it.

| Key | Default | Meaning |
|---|---|---|
| `namespace` | required | The team's namespace |
| `image` | required | The runner image, `<name>@sha256:<digest>` |
| `reports` | required | `gs://<bucket>[/<prefix>]` |
| `service_account` | `experiment` | What the job runs as |
| `keys_secret` | `experiment-keys` | The Secret whose keys are environment variable names |
| `google_credentials_secret` | none | For clusters without Workload Identity: a Secret with the key `credentials.json`, mounted as a file and named in `GOOGLE_APPLICATION_CREDENTIALS` |
| `cpu`, `memory` | `1`, `1Gi` | Request and limit |
| `time_limit_seconds` | 3600 | 60 to 86400 |
| `env` | none | Plain settings. Only `GOOGLE_CLOUD_PROJECT`, `STORAGE_EMULATOR_HOST`, `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_EXPORTER_OTLP_PROTOCOL` are allowed, so that no key ends up here. |

### Agent folder

| File | Contents |
|---|---|
| `agent.yaml`, and other agent files | [ADK agent configuration](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-configurable) |
| `prompts/<name>.yaml` | One prompt's versions and labels. Written by `lab prompt save`. All prompts together stay under 900 KiB. `created_at` is an RFC 3339 time; a rollout has a `version` of 1 or more and a `percent` of 1 to 99. |
| `evals/<name>.yaml` | [Test conversations](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-eval#eval-set-format) |
| `experiments/<name>.yaml` | Variants to compare |
| `deploy.yaml` | Optional limits |

`agent.yaml`, `deploy.yaml`, `prompts`, `evals` and `experiments` have exactly these names. The same name in another case, such as `Deploy.yaml`, is refused, because only some disks would find it.

**Names.** The folder of an agent that `lab` works with is in `agents/`. Its name has lowercase letters, digits and `-`, starts with a letter, does not end with `-`, has at most 40 characters and is not `user`, which gadk reserves. `lab new my-bot` writes `name: my_bot` in `agent.yaml`, because agent names have no `-`; clients of the HTTP API use `my_bot`. A prompt's name has at most 128 lowercase letters, digits, `.`, `_` and `-`, and starts with a letter or digit. It is the file's name without `.yaml`. A prompt in a folder under `prompts/` is named `<folder>/<name>`, and each part follows the same rule; `lab prompt save` does not write to such folders.

The `versions` in a prompt file are in ascending order.

**Saving prompts.** `lab prompt save` rewrites the whole file. It refuses one with YAML comments, which would be lost. Notes belong in a version's `message`.

In agent files:

- Every agent in the tree has its own name, and each agent has one parent.
- `model` is a name in `models.yaml`.
- `instruction_prompt` names a prompt and uses its `production` version. It replaces `instruction`.
- A remote tool is `- { name: RemoteTool, args: { endpoint: <name in tools.yaml>, tools: [<optional filter>] } }`.
- The built-in tools are `exit_loop`, `google_search`, `url_context`, `google_maps_grounding` and `ExampleTool`. `McpToolset`, `AgentTool` and `LongRunningFunctionTool` are refused; use `RemoteTool` and `sub_agents`.
- Keys inside `generate_content_config` are lowercase without separators, such as `maxoutputtokens`. `tools` and `cachedcontent` are refused there, because they could add tools that are not in the lists above.

### `deploy.yaml`

| Key under `limits` | Default | Bounds |
|---|---|---|
| `max_concurrent_runs` | 16 | Active runs in one process, and answers not yet sent. At most 10000. |
| `max_model_calls` | 20 | Model calls in one run, sub-agents included. At most 500, where gadk stops every run. Leave `ADK_MAX_LLM_CALLS`, which changes that, unset. |
| `max_output_tokens_per_call` | 4096 | Output tokens requested from the model. A reply cut short is not an error. |
| `max_total_tokens` | 200000 | Tokens in one run. Checked before each model call. A reply counts as the total its model reports or the sum of its input, output, thinking and tool-use tokens, whichever is larger. A complete reply without token counts ends the run with an error that names the model. |
| `run_timeout_seconds` | 300 | Time of one run, and of reading its answer, for which there are always at least 5 seconds. At most 86400. In an experiment, times the number of turns in the longest conversation. |
| `max_live_sessions` | 0 | WebSocket sessions on `/run_live`. 0 turns them off. Other limits do not bound them; only a drain ends them. |

### Experiment

| Key | Meaning |
|---|---|
| `set` | The eval set, relative to this file |
| `runs` | Runs of each conversation, 1 to 20, default 1 |
| `max_cost_usd` | Required. No model call starts once this is spent, fallbacks, the judge and the simulator included. Calls already in progress finish and are paid for: at most 4 runs at a time, times the number of agents that run in parallel in one run. |
| `judge` | The model that grades. Default: the first variant's root model. Required when that variant's root agent has no model. |
| `simulator` | The model that plays the user. Default: the judge. |
| `variants` | 2 to 10; the first is the baseline |

A variant has a `name` and any of `model` (the root agent's), `prompt: { version, name }` (default: the root agent's prompt) and `agent` (another agent file, relative to the agent folder and inside it: no absolute path, no `..`, no link that leads out).

`set`, a variant's `agent`, the `spec` of a tool, and the sub-agents and workflow nodes that an agent file names, at any depth, may not be a hidden file, one with a part that starts with `.` (`.` and `..` themselves do not count). The rule looks at names: a link with a visible name is followed, wherever it leads, so its content is part of the experiment. What an agent file behind a link names is relative to where the link leads. An experiment is refused when it uses an agent file that has no visible name in the agent folder, or only one in the folders of the output that `inputs_sha256` leaves out. It is also refused when a link in the agent folder leads back to a folder the link is in.

In an experiment every prompt, sub-agents' included, stays at the version its `production` label has at the start, or the version the variant sets. Rollouts do not apply.

### `deploy/<env>/`

An environment: where agents run, and what runs there. [The guide](DELIVERY.md) covers its use. `lab validate` without an agent checks every folder in `deploy/` that has an `environment.yaml`.

```text
deploy/<env>/
  environment.yaml       written by `lab env new`; edit it, then run `lab env update`
  platform.yaml          yours
  tools.yaml, specs/     yours
  setup/                 written by lab, applied once by the operator
  base/                  written by lab: what the agents share
  gitops/                Flux only, written by lab: an entry for each agent
  agents/<agent>/
    kustomization.yaml   yours: replicas, CPU and memory, thresholds
    files/               written by `lab deploy` and `lab prompt use`
```

The name of an environment follows the rule for agent names.

| Key in `environment.yaml` | Default | Meaning |
|---|---|---|
| `gitops` | required | `argo-cd` or `flux` |
| `repository` | required | URL of the repository, with `https://`, `ssh://` or, for tests, `http://`, and without a password. `git@host:path` is refused, because Flux does not take it. |
| `branch` | `main` | The branch that is deployed |
| `path` | `.` | The team folder, relative to the root of the repository. An absolute path and `..` are refused. |
| `repository_secret` | none | Flux only: the Secret with the credentials for the repository |
| `namespace` | required | Where the agents run |
| `image` | required | The runner, `<name>@sha256:<digest>` |
| `canary` | required | Whether a new version starts with a few pods |
| `prometheus` | none | URL that Argo Rollouts asks. Required with a canary. |
| `env` | none | Plain settings. Only `GOOGLE_CLOUD_PROJECT`, `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_EXPORTER_OTLP_PROTOCOL` are allowed, so that no key ends up here. The endpoint is required with a canary; it is an http or https URL without a user name, a password or a query. The protocol may only be `http/protobuf`, the one the runner sends. |

In `deploy/<env>/platform.yaml`, `listen` must be `0.0.0.0:8080`. A prompt file in `deploy/` must have no `rollouts`; a deploy from `agents/` leaves them out.

`files/lab.json` has the version of `lab`, the source (`agents` or an environment), and the SHA-256 of every other file in `files/`.

**What a deploy refuses:** a `fake` model that the agent uses, fallbacks included; files that are not UTF-8, start with a tab, or have a `=` in their path; the characters U+007F to U+009F, U+FFFE and U+FFFF in a file or its name, because Kustomize refuses or changes them; a prompt name too long for a key of a ConfigMap; more than 1,000,000 bytes without the prompts, too many files, or 900 KiB of prompts or more; the [links and hidden files](CLUSTER.md#what-is-sent) that `lab submit` refuses; any link in `deploy/<env>/`, or `deploy/` itself as one; an OpenAPI document outside `deploy/<env>/` or with the name of an agent's file; a folder in `agents/` whose name is no agent name; an agent's folder without its `kustomization.yaml`, `files/`, `lab.json` or a prompt that `lab.json` lists; prompt files edited or added by hand, and with `--from` any file of the source that was edited, added or removed by hand; a prompt version with another text or config than the environment's; a variable that is both a key and a setting, or a key with a name that the platform sets itself, such as `POD_NAME`. A `lab.json` that cannot be read does not stop a deploy, except with `--from` that environment; the deploy then prints the production version of every prompt. A command that is refused changes no file. One that fails while it writes puts the old files back; if it cannot, the message says where they are. Only a `gitops/` that `lab env update` cannot remove after a change to Argo CD leaves the rest updated. `lab validate` also requires `files` in `resources` of an agent's own `kustomization.yaml`, and refuses a second file named `kustomization.yml` or `Kustomization`.

**In the cluster.** The names are fixed:

| Object | Name |
|---|---|
| Rollout, Service (port 80), ServiceAccount, PodDisruptionBudget, NetworkPolicy | `<agent>-agent` |
| AnalysisTemplate | `<agent>-canary` |
| ConfigMaps | `<agent>-files-<hash>`, `<agent>-prompts` |
| Secret, made by the operator | `<agent>-keys`: its keys are the variables that the agent's models, fallbacks, tools and `sessions.url_env` name |
| `AppProject` and `ApplicationSet`, in `argocd` | `agents.<namespace>` |
| `Application`, in `argocd` | `<namespace>.<agent>` |
| Flux's `GitRepository`, root and agent `Kustomization`, in the environment's namespace | `agents`, `root`, `agent-<agent>` |

**Exit codes** of `lab env`, `lab deploy` and `lab prompt use`: 0 success, 1 invalid input, 2 failure while writing.

## 3. Experiment output

Reports go to `.lab/reports`, which Git ignores, or to `--out`:

- `experiments/<report>.json` is gadk's report. Browse it with `gadk-console --project <project> --reports <folder>`.
- `runs/<report>.json` records what ran and what it cost.

`--out` takes a folder or `gs://<bucket>[/<prefix>]`, with Google's default credentials. An experiment that cannot write there fails with exit code 1 before its first model call.

A bucket also gets `inputs/<experiment>-<time>-<random>.json`, a copy of the inputs, before the first model call. It has `inputs_sha256` and `files`: for each name that the hash covers, `text`, or `base64` for a file that is not UTF-8. Whoever can read the bucket can read these prompts and conversations. To get a file back:

    gcloud storage cat gs://<bucket>/<prefix>/inputs/<name> | jq -j '.files["agent/agent.yaml"].text'

To check the hash: for each name in byte order, hash the length of the name as 8 bytes, big-endian, the name, the length of the content in the same way, and the content, all in one SHA-256.

Uploads to a bucket are tried for up to 30 seconds, once for the inputs and once for the report with its run record. One attempt takes at most 15 seconds. When storing the results fails, the exit code is 2, and the message says whether the report or only its run record was not confirmed. An upload can succeed without an answer, so look in the bucket for the names in the message before you run the experiment again. The account needs only the permission to create objects. When an answer is lost, a report can be stored a few times under different names.

Results go to stdout, and warnings to stderr. For each variant with failed runs, a warning gives the number and the kind of the first error. It never quotes the error's text, which can hold message content and is only in the report. The exit code is:

| Code | Meaning |
|---|---|
| 0 | Done. Failing test cases do not change this. |
| 1 | The files or the setup are wrong; nothing ran |
| 2 | Something failed, or every run ended in an error, its own or a scorer's, so there is nothing to compare. In the second case the report is stored. |
| 3 | The cost reached `max_cost_usd`; the partial report is stored |
| 4 | A signal or the time limit stopped it; the partial report is stored |
| 130 | A second signal ended it at once; what was not stored yet is lost. A first signal that comes after the report is stored does not change the exit code, and a second one still ends the sending of telemetry. |

**Stopping.** After the first Ctrl-C or SIGTERM no run and no model call starts. Runs in progress have 10 seconds to finish their calls. Then they are given up, and calls still open are charged as estimates. Runs that did not finish have the error `interrupted` in the report. If every run could still finish, the report is complete and the exit code is not 4. A container needs a termination grace period of more than 15 seconds, for these and for sending telemetry; the default in Kubernetes is 30. With a bucket, storing the results can take 30 seconds more, so allow 60. A signal that comes while the inputs are being stored leaves 10 seconds for that. If they are stored by then, every run is `interrupted`; if not, the exit code is 1 and nothing was run. `runner experiment --time-limit <seconds>` does the same when the time is over, counted from the start of the program. A signal that comes while the files are loading also counts: every run is then `interrupted`.

| Key in `runs/<report>.json` | Meaning |
|---|---|
| `report`, `experiment`, `agent` | The report's file name, the experiment's name and the first variant's root agent |
| `inputs_sha256` | Hash of the inputs, see below |
| `inputs` | The copy of the inputs in `inputs/`; `null` for a folder |
| `git_commit`, `git_dirty` | `null` when Git cannot say, for example outside a checkout. `runner experiment --git-commit <sha> --git-dirty <bool>` sets both, for files that are not in a checkout. |
| `runner_version` | The version of the platform |
| `total_cost_usd` | The cost of all model calls at the prices in `models.yaml` |
| `estimated_calls` | How many calls ended without token counts, for example at a timeout. Each is in the total at an estimate of the most it can have cost: the bytes of its request as input tokens and its output limit as output tokens. The estimate leaves out the contents of files given by URI, text that a search or a URL tool adds, further attempts that gadk makes of the same call, and all candidates after the first when `candidatecount` asks for more. Above 0, the total is partly an estimate. A call is free when every attempt got an error response or could not connect, so that nothing was sent. |
| `cost_cap_reached` | Whether the total reached `max_cost_usd` |
| `interrupted` | Whether a signal or the time limit kept runs from starting or finishing |
| `judge`, `simulator` | The models that grade and play the user: `provider` and `model` by `models.yaml` name, fallbacks included |
| `variants` | For each variant its `name`, `agent_file`, `prompts` (the version of each) and `models` (as for `judge`) |

`inputs_sha256` covers the experiment file and its eval set, wherever they are, every file in the agent folder except entries whose name starts with `.`, `models.yaml`, `tools.yaml` and the OpenAPI documents it names. It does not depend on where the checkout is. It leaves out `experiments/` and `runs/` in the output folder, also when that is in the agent folder.

### On a cluster

`lab submit <agent> <experiment>` sends the files that `inputs_sha256` covers, at most 1,000,000 bytes and all inside the team folder, as a ConfigMap to one Kubernetes Job, which stores its output in the bucket of `cluster.yaml`. The paths of the files, with 100 bytes more for each file, may also take at most 1,000,000 bytes, which is enough for some thousands of files. The hash is the same as for a local run.

A local run follows a link with a visible name wherever it leads. `lab submit` refuses, with exit code 1, a file that a link takes from outside the team folder or from a hidden file or folder in it, so that neither leaves the laptop unseen. It also refuses a path whose `..` leads elsewhere through a link, and a file that is named in two ways, such as `Smoke.yaml` for `smoke.yaml`: in the pod, which has no links, these would be other files.

For the same reason, `lab submit` refuses an agent file that the experiment loads (a variant's, a sub-agent or a workflow node, at any depth) when a link inside the agent folder leads to it, or when its name is written in another case than the file's own. The agent folder itself may be a link, and so may prompts, eval sets and other files that refer to nothing.

The Job and the ConfigMap are removed 24 hours after the end; the files in the bucket stay.

`lab submit`, `lab logs <job>` and `lab stop <job>` print the job's output and end with the exit code of the experiment, as above. Besides:

| Code | Meaning |
|---|---|
| 1 | The files or the setup are wrong, `kubectl` or the cluster refused, the job could not be created, or `lab stop` found a job that had already ended |
| 2 | The job was lost, could not start or was deleted before it started, the cluster was out of reach for 5 minutes, or the result is unknown and may be in the bucket. A job that is out of reach goes on. |
| 130 | Ctrl-C ended `lab`; the job goes on, unless `lab submit` had not printed its name yet or was deleting it. `lab` says what is known. |

A call of `kubectl` that has no answer after 45 seconds, for example because it waits for a login, counts as one without a connection.

`lab stop` exits 0 when the job had not started. `lab submit --detach` exits 0 once the job exists, and `lab submit` deletes a job that cannot start, unless it starts after all. It also deletes a job whose files could not be sent, and one whose creation was not confirmed. When it cannot, it names the job, and `lab stop` deletes it.

A variable may not be both a key that the experiment needs and a setting in `cluster.yaml`: `lab submit` refuses that with exit code 1.

Kubernetes joins a container's stdout and stderr. `lab` prints log lines, which are JSON, to stderr and everything else to stdout, so the runner's notes are on stdout, unlike in a local run.

| State | Meaning |
|---|---|
| `done`, `failed`, `over budget`, `stopped` | The experiment ended with 0, with 1 or 2, with 3, with 4 |
| `lost` | It was killed or its pod is gone; the results are lost, unless the bucket has a report |
| `stopping`, `running`, `starting` | |
| `waiting for room` | The namespace has as many unfinished jobs as it may have |
| `waiting for a node` | No node has room yet; the cluster may be adding one |
| `cannot start` | A cause that has lasted 2 minutes, such as a missing key or image |

## 4. Telemetry

Set `OTEL_EXPORTER_OTLP_ENDPOINT` to export traces, metrics and gadk's event records over OTLP/HTTP. Experiments export them too, without the metrics below. This variable, and those for a single signal such as `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, must be an http or https URL with a host, or the process ends with exit code 1. At exit, sending what is left takes at most 5 seconds; what the collector has not taken by then is lost, and a warning says so.

| Metric | Type | Labels |
|---|---|---|
| `agent.runs` | Counter | `agent`, `outcome` |
| `agent.run.duration` | Histogram, seconds | `agent`, `outcome` |
| `agent.requests.shed` | Counter | `agent` |
| `agent.limit.hits` | Counter | `agent`, `limit` |
| `gen_ai.client.token.usage` | Histogram, tokens | `agent`, `gen_ai.token.type` (`input`, `output`) |

When the environment variable `AGENT_REVISION` is set, every metric also has the label `revision` with its value. `lab deploy` sets it to `<namespace>.<agent>.<hash of the pods>`, by which a canary tells new pods from old ones.

Only a server records these. Experiments run agents with the same names, and must not raise the alerts of the served ones; their cost is in the run record.

`outcome` is `ok`, `error`, `rejected` (the request was not valid) or `cancelled` (the client left). A run ended by a shutdown, or that broke off, is an `error`. The duration of a run does not include sending an answer that is complete. `agent.run.duration` has bucket boundaries on a scale of seconds, 60 among them. `output` tokens include thinking tokens.

Logs are JSON lines, at level INFO and above. They go to stdout when serving, and to stderr in an experiment, whose results are on stdout. Each has `timestamp`, `level`, `target`, `message`, `agent`, `git_sha` and `build_id`; lines about a run also have `trace_id`. The last two come from the environment variables `GIT_SHA` and `BUILD_ID`, which the image sets.

Message content, tool arguments and credentials are not logged. The error text of a failed model or tool call can quote them, so it is only in the trace. So can the lines of other libraries, which can also hold what a server answered or the ID of an MCP session. For that reason only these lines have their text:

- those of the platform, of the prompt registry, of the token check and of the signal handling: whole;
- those of gadk about a failed model call, tool call or agent: the message and `model`, without the error.

Every other line has the level and, as its message, `text left out; written by <module>, line <n>`.

gadk adds message content to exported records only when `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` is set.
