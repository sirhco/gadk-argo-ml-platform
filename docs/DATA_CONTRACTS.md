# Contracts

What other systems and people rely on: the HTTP API, the files a team writes, and the telemetry. Change this document in the same pull request as the behavior.

## 1. HTTP API

[api/openapi.yaml](../api/openapi.yaml) lists the routes. The names of request fields follow the ADK API, so ADK clients work.

- `appName` is the `name` in the root agent's `agent.yaml`, not the folder's name.
- **Create a session before a run.** A run in a session that does not exist gets 404.
- **Credentials:** `Authorization: Bearer <Google ID token>` for the `audience` in `platform.yaml`, from a service account it allows. In local mode there are none.
- **Who may act for whom:** `userId` must be the `sub` of the caller's token, unless `act_as_users` is true. For a service account that is its numeric unique ID, not the email listed in `platform.yaml`.

| Status | Meaning |
|---|---|
| 400 | The body or the WebSocket handshake is not valid |
| 401 | No valid token; the body was not read |
| 403 | The token is valid but its service account is not allowed, the caller may not act as this user, or the browser origin is not allowed |
| 404 | No such session, or live sessions are off |
| 500 | The run or the session database failed; the body says why |
| 503 | Every run slot is in use; retry after the seconds in `Retry-After`. Without that header: on `/run_live`, every live session is in use; on `/run` and `/run_sse`, the server shut down during the run, which may have done part of its work. |
| 504 | The run reached `run_timeout_seconds` |

`/run_sse` can fail before the run starts, with 400, 401, 403, 404, 500 or 503. Once the run starts it answers 200 and sends each event as `data: <JSON>`. A run that fails later ends with this frame:

```text
event: error
data: {"error":"limit reached: max_model_calls (20)"}
```

A stream that stops without a last frame, or whose connection closes early, was cut off. A run ends at its limits whether or not the client reads, and a client that is too slow may then miss events but not that last frame, if it goes on reading.

**Connections** are HTTP/1.1. The server closes a connection that does not send its first request head within 30 seconds, and one whose next request does not start within `run_timeout_seconds` plus 620 seconds of the start of the last one. A load balancer that reuses idle connections must drop them before 620 seconds.

`/healthz` answers 200 while the process runs. `/readyz` answers 200 when it accepts traffic, else 503.

## 2. Team files

Every file rejects unknown keys. No file holds a secret: keys ending in `_env` name environment variables. A name or URL that is set must not be empty. A parse error gives the file, line and column. Except in agent files, it names an unknown key only if that looks like one of ours (lowercase letters and `_`), and never shows a value. Errors in agent files come from gadk and can quote part of a value, so agent files must hold no secrets.

### `models.yaml`

| Key under `models.<name>` | Meaning |
|---|---|
| `provider` | `gemini_vertex`, `anthropic_vertex`, `openai` or `fake` |
| `model` | The provider's model ID |
| `location`, `project` | Vertex providers only. `project` defaults to `GOOGLE_CLOUD_PROJECT`. They use Application Default Credentials. |
| `base_url` | `openai` only: the http or https URL of a compatible server, called through its Chat Completions API. It must report token counts (`usage`), also in streams, or runs fail; see `max_total_tokens`. Without it, OpenAI's Responses API is used. |
| `api_key_env` | `openai` only. Default `OPENAI_API_KEY`; required with `base_url`. |
| `price` | `{ input, output }` in USD per million tokens. Required for a model an experiment uses. |
| `fallback` | Another model of the same provider, used when this one fails before it answers. One level only. |
| `replies` | `fake` only: what it answers, in order. The last reply repeats. |

A `fake` model answers from its script and is refused outside local mode. A reply can set `text`, `echo_instruction`, `delay_ms`, `hang`, `tokens: { input, output }`, `no_tokens`, `error: { code, message }` or `call: { name, args }`.

### `tools.yaml`

| Key under `tools.<name>` | Meaning |
|---|---|
| `type` | `mcp` or `openapi` |
| `endpoints` | `{ live, test }`, as http or https URLs. Experiments need `test`. |
| `spec` | `openapi` only: the OpenAPI document, relative to `tools.yaml` |
| `auth` | Optional: `{ bearer_env }`. The `test` endpoint gets the same token as the live one, so the token must be acceptable there. |

### `platform.yaml`

| Key | Meaning |
|---|---|
| `listen` | Default `0.0.0.0:8080` |
| `auth` | Required: `type: google_oidc`, `audience`, `allowed_service_accounts`, and `act_as_users` (default false) |
| `sessions` | Required: `{ url_env }`, naming the variable with the `postgres://` URL |
| `drain_delay_seconds` | Default 5, at most 86400. New requests are still served during this time. |
| `drain_timeout_seconds` | Default 300, at most 86400. Active runs and live sessions are ended after it. |

### Agent folder

| File | Contents |
|---|---|
| `agent.yaml`, and other agent files | [ADK agent configuration](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-configurable) |
| `prompts/<name>.yaml` | One prompt's versions and labels. Written by `lab prompt save`. All prompts together stay under 900 KiB. `created_at` is an RFC 3339 time; a rollout has a `version` of 1 or more and a `percent` of 1 to 99. |
| `evals/<name>.yaml` | [Test conversations](https://github.com/sirhco/gadk-rust/tree/main/crates/gadk-eval#eval-set-format) |
| `experiments/<name>.yaml` | Variants to compare |
| `deploy.yaml` | Optional limits |

In agent files:

- Every agent in the tree has its own name, and each agent has one parent.
- `model` is a name in `models.yaml`.
- `instruction_prompt` names a prompt and uses its `production` version. It replaces `instruction`.
- A remote tool is `- { name: RemoteTool, args: { endpoint: <name in tools.yaml>, tools: [<optional filter>] } }`.
- The built-in tools are `exit_loop`, `google_search`, `url_context`, `google_maps_grounding` and `ExampleTool`. `McpToolset`, `AgentTool` and `LongRunningFunctionTool` are refused; use `RemoteTool` and `sub_agents`.
- Keys inside `generate_content_config` are lowercase without separators, such as `maxoutputtokens`.

### `deploy.yaml`

| Key under `limits` | Default | Bounds |
|---|---|---|
| `max_concurrent_runs` | 16 | Active runs in one process. At most 10000. |
| `max_model_calls` | 20 | Model calls in one run, sub-agents included. At most 500, where gadk stops every run. Leave `ADK_MAX_LLM_CALLS`, which changes that, unset. |
| `max_output_tokens_per_call` | 4096 | Output tokens requested from the model. A reply cut short is not an error. |
| `max_total_tokens` | 200000 | Tokens in one run. Checked before each model call. A reply counts as the total its model reports or the sum of its input, output, thinking and tool-use tokens, whichever is larger. A complete reply without token counts ends the run with an error that names the model. |
| `run_timeout_seconds` | 300 | Time of one run. At most 86400. In an experiment, times the number of turns in the longest conversation. |
| `max_live_sessions` | 0 | WebSocket sessions on `/run_live`. 0 turns them off. Other limits do not bound them; only a drain ends them. |

### Experiment

| Key | Meaning |
|---|---|
| `set` | The eval set, relative to this file |
| `runs` | Runs of each conversation, 1 to 20, default 1 |
| `max_cost_usd` | Required. No model call starts once this is spent. |
| `judge` | The model that grades. Default: the first variant's root model. Required when that variant's root agent has no model. |
| `simulator` | The model that plays the user. Default: the judge. |
| `variants` | 2 to 10; the first is the baseline |

A variant has a `name` and any of `model` (the root agent's), `prompt: { version, name }` (default: the root agent's prompt) and `agent` (another agent file, relative to the agent folder and inside it: no absolute path, no `..`, no link that leads out).

## 3. Experiment output

Reports go to `.lab/reports`, which Git ignores, or to `--out`:

- `experiments/<report>.json` is gadk's report. Browse it with `gadk-console --reports <folder>`.
- `runs/<report>.json` records the inputs: `inputs_sha256`, `git_commit`, `git_dirty`, `runner_version`, `total_cost_usd`, `cost_cap_reached`, and for each variant its `agent_file`, `prompts` and `models`.

`inputs_sha256` covers the agent folder, `models.yaml`, `tools.yaml` and the OpenAPI documents it names.

## 4. Telemetry

Set `OTEL_EXPORTER_OTLP_ENDPOINT` to export traces, metrics and gadk's event records over OTLP/HTTP.

| Metric | Type | Labels |
|---|---|---|
| `agent.runs` | Counter | `agent`, `outcome` |
| `agent.run.duration` | Histogram, seconds | `agent`, `outcome` |
| `agent.requests.shed` | Counter | `agent` |
| `agent.limit.hits` | Counter | `agent`, `limit` |
| `gen_ai.client.token.usage` | Histogram, tokens | `agent`, `gen_ai.token.type` (`input`, `output`) |

`outcome` is `ok`, `error`, `rejected` (the request was not valid) or `cancelled` (the client left). A run ended by a shutdown, or that broke off, is an `error`. The duration of a run does not include sending an answer that is complete. `agent.run.duration` has bucket boundaries on a scale of seconds, 60 among them. `output` tokens include thinking tokens.

Logs are JSON lines on stdout, at level INFO and above. Each has `timestamp`, `level`, `target`, `message`, `agent`, `git_sha` and `build_id`; lines about a run also have `trace_id`. The last two come from the environment variables `GIT_SHA` and `BUILD_ID`, which the image sets.

Message content, tool arguments and credentials are not logged. The error text of a failed model or tool call can quote them, so it is only in the trace. The text of a live session's warnings can too, so the log only gives the place in gadk that wrote it. gadk adds message content to exported records only when `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` is set.
