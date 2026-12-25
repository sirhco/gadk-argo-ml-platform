# Runbook

For whoever is on call for an agent. Each alert in `ops/alerts.yaml` links to a section here.

Set `SERVICE_URL` first. Queries are PromQL; logs are JSON lines with `trace_id`, `agent`, `git_sha` and `build_id`. Message content is not logged, and should not be copied into tickets. A line that says `text left out; written by <module>, line <n>` comes from a library whose text could hold content. Its level and place are all there is; look for the cause in the trace with the same `trace_id`.

```bash
curl -fsS "$SERVICE_URL/healthz"                       # the process answers
curl -sS -w ' %{http_code}\n' "$SERVICE_URL/readyz"    # 200 ready, 503 starting or draining
```

`/readyz` does not check Postgres or the model provider.

**An agent has two names.** Alerts, logs and the label `agent` have the `name` in its `agent.yaml`, such as `support_bot`. `<agent>` in the commands here, the objects in the cluster and the label `revision` have the name of its folder, such as `support-bot`.

The queries mix environments that report to one Prometheus. For one environment, add `revision=~"<namespace>[.].*"` to every selector.

## High Error Rate

**Alert:** `AgentHighErrorRate`

For an agent deployed with Argo CD or Flux, first run `kubectl -n <namespace> describe rollout <agent>-agent`, where `<agent>` is [the folder's name](#runbook), not the one in the alert. When it is `Degraded`, or `Paused` for more than 10 minutes, see [Canary Went Back](#canary-went-back) or [Canary Is Paused](#canary-is-paused). When a canary is running and its new pods are the cause, [stop it](DELIVERY.md#go-on-stop-or-go-back).

**Check**

1. Which limit, if any: `sum by (limit) (rate(agent_limit_hits_total[5m]))`.
2. When it started, and what changed then. `git_sha` in the logs identifies the runner image. Prompts and the rest of the agent folder change without it, so look at their Git history too.
3. A failing trace, for a model or tool call that failed. If none did, the response names a limit or the session database's error: in the body of the 500, or in the `event: error` frame of `/run_sse`. For every other cause it only points to the trace.

**Causes and fixes**

- *Model provider errors (429 or 5xx).* Check the provider's status and quota. If the model has no `fallback` in `models.yaml`, add one, as an [urgent fix](#urgent-fixes).
- *A tool fails.* Contact its owner. A failed call goes back to the model, which may work around it, so the run can end `ok`. The logs show `execute_tool failed`; the trace names the tool. An MCP server that cannot list its tools fails the run.
- *Postgres is unreachable.* Runs fail but the pods stay ready. Traces and logs do not name the cause; the response to the client does. Restore the database; no restart is needed.
- *A client overlaps its runs.* The response says `stale session error`: another run wrote to the same session in the meantime. Clients must wait for the answer before they send the next message of a session; retry the failed one.
- *A limit is reached.* See [Runs Reach a Limit](#runs-reach-a-limit).
- *A new version.* [Roll back](#roll-back).

**Done when** the error share stays below 5% for 10 minutes.

## High Latency

**Alert:** `AgentHighLatency`

First look for a canary, as in [High Error Rate](#high-error-rate).

**Check** a slow trace: is the time in model calls, in tool calls, or in many small steps?

**Causes and fixes**

- *Slow model.* Check the provider's status. Consider a faster model, compared first with `lab experiment`. If it cannot wait for a canary, it is an [urgent fix](#urgent-fixes).
- *Slow tool.* Contact its owner.
- *Many steps.* A prompt or model change can make an agent loop. Compare the number of `generate_content` spans with an older trace, and [roll back](#roll-back) if it grew.

**Done when** the 95th percentile is back to normal.

## Shedding Requests

**Alert:** `AgentSheddingRequests`

Every run slot is in use, so new runs get 503 with `Retry-After`. This protects the pods; clients should retry.

**Check** whether traffic rose (`sum by (agent) (rate(agent_runs_total[5m]))`) or runs became slower (see [High Latency](#high-latency)).

**Causes and fixes**

- *More traffic.* Add replicas. For an agent deployed with Argo CD or Flux, they are in `deploy/<env>/agents/<agent>/kustomization.yaml`, and a change has no canary. Raise `max_concurrent_runs` in `deploy.yaml` only if memory allows, as an [urgent fix](#urgent-fixes).
- *Slower runs.* Fix the latency; more slots only hide it.
- *One client.* Ask it to slow down or limit it at the gateway.
- *Clients that do not read their answers.* An answer keeps its slot until it has been sent, at most until `run_timeout_seconds` after the run started or 5 seconds after it ended, whichever is later. The logs then show `the client did not read its answer in time; closing the connection`. Such a run still counts with its own outcome and duration, so latency looks normal. Fix the client.

**Done when** no requests have been refused for 10 minutes.

## High Token Use

**Alert:** `AgentHighTokenUse`

**Check** tokens per run: `sum by (agent) (rate(gen_ai_client_token_usage_sum[15m])) / sum by (agent) (rate(agent_runs_total[15m]))`. The dashboard shows input and output tokens separately.

**Causes and fixes**

- *More runs, same tokens per run.* It is traffic. Confirm it is expected.
- *More input tokens per run.* Long conversations, a longer prompt or larger tool results.
- *More output tokens per run.* A prompt or model change. [Roll back](#roll-back) if it was not intended.
- *Spending must stop now.* Each step needs a person's approval.
  1. Revoke the model's key at the provider or, for Vertex AI, remove the role of the agent's service account, which can take some minutes. New model calls then fail, without a `fallback`, for everything that uses the same access: other agents and environments, experiments, and programs outside the platform. A live session that is already open may go on until its pod is replaced. This needs no deploy, and no GitOps tool undoes it, because neither is in Git.
  2. Lower `max_total_tokens`, `max_model_calls` and `max_concurrent_runs` in `deploy.yaml`, and set `max_live_sessions` to 0, because the other limits do not bound live sessions. Bring this out as an [urgent fix](#urgent-fixes), from its step 1: a canary would keep the old limits for 20 minutes, and go back when runs reach the new ones, which counts as errors.
  3. When no pod has the old limits any more, give the access back. A new key needs [a restart](#rotate-a-secret).

  If users must not be cut off, start with step 2.

**Done when** use is back to normal or the new level is accepted.

## Runs Reach a Limit

A run that reaches a limit ends with `limit reached: <name> (<value>)`.

| Limit | Usual cause |
|---|---|
| `max_model_calls` | The agent repeats a step, often after a tool error |
| `max_total_tokens` | Long conversations or large tool results |
| `run_timeout_seconds` | A slow or stuck model or tool |

A run also ends when its model replies `without token counts`, because `max_total_tokens` could not be checked. The error names the model. Make its server report `usage`, also in streams, or use another model.

Find the cause in a trace before raising a limit in `deploy.yaml`. If a higher limit cannot wait for a canary, it is an [urgent fix](#urgent-fixes).

## Prompt Does Not Change

A new prompt should be in use within 60 seconds of the file changing on disk.

1. Look for `prompt registry refresh failed` in the logs. It names the problem. The last good prompts stay in use.
2. Run `lab validate <agent>` on the version that was deployed.
3. Check that the file in the pod changed. Kubernetes can take over a minute to update a mounted ConfigMap, and never updates one mounted with `subPath`.

## Does Not Start

The runner prints the reason to stderr and exits 1.

| Message | Fix |
|---|---|
| A file name and a key | Fix the file. `lab validate` finds the same problem, except in the team's own `platform.yaml`, which it does not read. Without an agent's name it also checks `deploy/`. |
| `environment variable … is not set` | Set it in the deployment. |
| `session database: …` | Check the database URL and network access. |
| `telemetry: …` | Fix the variable `OTEL_EXPORTER_OTLP_ENDPOINT`, or the one for a single signal such as `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`. It must be an http or https URL with a host. |
| `… is fake` | The agent uses a test model. Name a real one. |
| `auth: is required` or `sessions: is required` | Complete `platform.yaml`. |

## Urgent Fixes

For a changed limit, model, tool or image that cannot wait for a canary, which takes 20 minutes and can pause or go back. Needs a person's approval. A prompt has no canary: see [Roll Back](#roll-back). These steps follow from the source of Argo Rollouts 1.11.0 and have not been tried on a cluster.

An agent deployed in another way has no canary from here: deploy the fix as usual, and check that every old pod is gone. For all others:

1. Run `kubectl argo rollouts get rollout <agent>-agent -n <namespace>`.
   - `Healthy`, and the last merge to `deploy/<env>/` has arrived: go on.
   - Anything else, such as `Paused`, `Progressing` or `Degraded`: **Git has a version that is not checked or has failed, and step 6 would give it to every user.** Do [the steps below](#leave-out-a-failed-version) instead of steps 2 and 3.
2. Make the fix in a clean checkout, and run `lab deploy <agent> <env>`.
3. Run `git add deploy && git diff --cached deploy/<env>`. If it has more than the fix, `agents/` has changes that were never deployed: undo it, and do [the steps below](#leave-out-a-failed-version).
4. Merge it, and let the tool look at Git now:
   - Argo CD: `kubectl -n argocd annotate application <namespace>.<agent> argocd.argoproj.io/refresh=normal --overwrite`
   - Flux: `kubectl -n <namespace> annotate gitrepository agents reconcile.fluxcd.io/requestedAt="$(date +%s)" --overwrite`
5. Wait until the command of step 1 shows a higher revision than before. In an environment without a canary, go on with step 7.
6. Run `kubectl argo rollouts promote <agent>-agent -n <namespace> --full`. It skips every check. **Never run it before step 5:** it could bring out the failed version.
7. Watch until the new revision is `stable` and no old pod is left. Old pods first finish their runs, for up to `drain_timeout_seconds`. If new pods do not get ready, see [Agent Does Not Get Ready](#agent-does-not-get-ready). Nothing compares the versions now, so watch the errors yourself.

### Leave Out a Failed Version

If the fix is for the version whose canary is unfinished or went back, nothing is urgent: [stop it](DELIVERY.md#go-on-stop-or-go-back), merge a revert, and deploy the fixed version with a canary.

Otherwise build the fix on the version that serves now, not on what `agents/`, another environment or the last commit has.

1. Make a separate checkout, and go to the team folder in it, the one with `models.yaml`:

   ```bash
   git fetch origin && git worktree add -b urgent-fix ../urgent-fix origin/main
   ```

2. Set `ns`, `env` and `agent`, and find the commit whose files and image the `stable` pods have:

   ```bash
   ns=<namespace> env=<env> agent=<agent>
   rs=$agent-agent-$(kubectl -n $ns get rollout $agent-agent -o jsonpath='{.status.stableRS}')
   files=$(kubectl -n $ns get replicaset $rs -o jsonpath='{.spec.template.spec.volumes[0].projected.sources[0].configMap.name}')
   image=$(kubectl -n $ns get replicaset $rs -o jsonpath='{.spec.template.spec.containers[0].image}')
   stable= old=$(mktemp -d)
   for c in $(git log --format=%h -- deploy/$env); do
     rm -rf "$old/deploy"; git archive $c deploy/$env | tar -x -C "$old"
     all=$(kubectl kustomize "$old/deploy/$env/agents/$agent" 2>/dev/null)
     if grep -qF "name: ${files:-none}" <<<"$all" && grep -qF "image: ${image:-none}" <<<"$all"; then stable=$c
     elif [ -n "$stable" ]; then break; fi
   done
   echo "stable: $stable"
   ```

   If it finds none, stop here: revert the failed version, and give the fix a canary.
3. Take the agent from that commit. This changes `agents/` only in this checkout:

   ```bash
   rm -rf "$old/deploy" agents/$agent && git archive $stable deploy/$env | tar -x -C "$old"
   cp -R "$old/deploy/$env/agents/$agent/files/agent" agents/$agent
   cp "$old/deploy/$env/agents/$agent/files/models.yaml" models.yaml
   ```

4. Look for the failed version in the environment's own files:

   ```bash
   git diff $stable -- deploy/$env/*.yaml deploy/$env/specs deploy/$env/agents/$agent/kustomization.yaml
   ```

   Take back what belongs to it with `git restore --source $stable -- <file>`. After `environment.yaml`, run `lab env update $env`: the image and the settings change for every agent there.
5. Make the fix in `agents/$agent`, `models.yaml` or the environment's files, and run `lab deploy $agent $env`, without `--from`.
6. Compare with the version that serves now:

   ```bash
   git add deploy && git diff --cached $stable -- deploy/$env/*.yaml deploy/$env/base deploy/$env/specs deploy/$env/agents/$agent
   ```

   Only the fix, `lab.json` and prompts may differ. Prompts have no canary, so users have them already, and their `production` labels stay as they are.
7. Commit only `deploy/`, open a pull request, and go on with step 4 above.
8. Afterwards make the same fix in `agents/`, and take the failed version out there and in the environment it came from. Until then the next deploy brings it back, and loses the fix.

## Canary Went Back

The Rollout is `Degraded`, and Argo CD or Flux shows the agent as degraded. The old version serves everyone, so users are not affected. The commands need the plugin of Argo Rollouts; [the guide](DELIVERY.md#go-on-stop-or-go-back) has them all.

1. Find the check that failed: `kubectl -n <namespace> get analysisruns --sort-by=.metadata.creationTimestamp`, then `kubectl -n <namespace> describe analysisrun <name>` for the agent's last one. Its name is `<agent>-agent-<hash>-<revision>-<step>`. The hash is that of the new version, also in its argument `new`. The revision must be the one in the annotation `rollout.argoproj.io/revision` that `kubectl -n <namespace> describe rollout <agent>-agent` shows; otherwise this attempt had no check, and none failed. The hash cannot tell: a version that is tried again has the same one. After a failed check the new pods are gone, and the pods that you see are old ones.
2. Act on the name of the check:

| Check | Do |
|---|---|
| `errors` | Follow [High Error Rate](#high-error-rate) for the runs of the new version: add `revision="<namespace>.<agent>.<hash>"` to the queries, with the hash from step 1, and set their time to that of the AnalysisRun. They look back 5 minutes, so soon afterwards they are empty. |
| `slowest-runs` | Follow [High Latency](#high-latency) with the same hash and time. |
| Any, with `Error` instead of `Failed` | Prometheus did not answer. Repair it. The version may be good. |
| None failed, and the condition `Progressing` of the Rollout has the reason `RolloutAborted` | A person stopped it, and its pods are gone. Ask why. |
| None failed, and the reason is `ProgressDeadlineExceeded` | See [Agent Does Not Get Ready](#agent-does-not-get-ready). |

3. Merge a revert, also when the version is good: Git must say what runs. It takes effect without a canary. To try the version again, merge it again.

## Canary Is Paused

The Rollout is `Paused`. For up to 10 minutes after each step this is normal. If it stays, the reason is `InconclusiveAnalysisRun`: the new pods had too few runs to judge.

1. Look at what they had: `sum by (outcome) (agent_runs_total{revision="<namespace>.<agent>.<hash>"})`. The hash is in the name of the agent's last AnalysisRun, as in [Canary Went Back](#canary-went-back).
2. With a person's approval, go on with `kubectl argo rollouts promote <agent>-agent -n <namespace>`, or merge a revert.
3. The 20 runs must reach the new pods, which at first are one of four. If this agent often has fewer than about 80 runs in 10 minutes, lower `min-runs` in its `kustomization.yaml`.

## Agent Does Not Get Ready

New pods do not become ready. After 10 minutes the Rollout is `Degraded`, and its condition `Progressing` has the reason `ProgressDeadlineExceeded`; old pods keep serving. If the reason is `RolloutAborted`, the version was stopped, and it is normal that it has no pods: see [Canary Went Back](#canary-went-back).

1. `kubectl -n <namespace> describe pod <pod>` shows why it does not start.

| Message | Do |
|---|---|
| `secret "<agent>-keys" not found` or `couldn't find key` | Create the Secret or the key. `files/patch.yaml` lists the names. The pod then starts by itself. |
| `configmap "<agent>-files-…" not found` | It was deleted by hand. The GitOps tool makes the one of the version in Git again, Flux within 10 minutes. For an older version, check out its commit and apply that ConfigMap from the output of `kubectl kustomize deploy/<env>/agents/<agent>`, with a person's approval. |
| `ErrImagePull` or `ImagePullBackOff` | Check the digest in `environment.yaml`, and whether the cluster may pull the image. |
| `Insufficient cpu` or `memory` | Add nodes, or lower `resources` in the agent's `kustomization.yaml`. |

2. If the container starts and ends, read its log with `kubectl -n <namespace> logs <pod> --previous` and see [Does Not Start](#does-not-start).
3. If there are no new pods, and the version was not stopped, the GitOps tool has not applied the version. Old pods can still run. The tool says why:
   - Argo CD: `kubectl -n argocd describe application <namespace>.<agent>`, and `applicationset agents.<namespace>` when there is no such object.
   - Flux: `kubectl -n <namespace> describe kustomizations.kustomize.toolkit.fluxcd.io agent-<agent>`, and `root` when there is no such object.

   `not permitted in project` and `forbidden` mean that the agent's folder has an object that agents may not have. Remove it. An `Application` that was refused can take five minutes to go away after its folder is removed.

## Experiment Job Does Not Finish

For jobs of `lab submit`. `lab jobs` shows the state and its cause, and `lab logs <job>` the output, until the job is removed 24 hours after its end. [The contract](DATA_CONTRACTS.md#on-a-cluster) lists the states, and [the guide](CLUSTER.md) covers the setup.

| State or message | Do |
|---|---|
| `waiting for room` | Wait, or stop another job. Kubernetes tries again with growing pauses, so it can take minutes after a place is free. |
| `waiting for a node` | Wait for the cluster to add one. If none comes, `cpu` or `memory` in `cluster.yaml` may be more than any node has. |
| `cannot start` with `couldn't find key` | Add the key to the Secret, or fix its name in `models.yaml` or `tools.yaml`. |
| `cannot start` with `secret "…" not found` | Create the Secret, or fix `keys_secret` or `google_credentials_secret` in `cluster.yaml`. |
| `cannot start` with `ErrImagePull` or `ImagePullBackOff` | Check the digest in `cluster.yaml`, and whether the cluster may pull the image. |
| `failed` | `lab logs <job>` has the runner's message. `unexpected argument` means that the image is older than `lab`. |
| `failed` with `storing the inputs` | No model was called. The message has the cause: often the service account cannot sign in or may not create objects in the bucket, or the bucket's name is wrong. |
| `failed` with `storing the report failed` or `storing its run record failed` | The upload was not confirmed, but the files may be in the bucket. Look there for the names in the message before you run the experiment again. The model calls are paid for. |
| `lost` | Look in the bucket first, in `experiments/` under `reports`, for a report that starts with the experiment's name and has the time of this job. Without one, the results are lost. The model calls are paid for either way. |
| `lost` with `OOMKilled` | The same, and raise `memory` in `cluster.yaml` before you run it again. |
| `lost` with `DeadlineExceeded` | The pod was still there 10 minutes after the time limit. If `lab logs <job>` has no output, its image took too long to arrive and nothing ran. Otherwise the runner did not stop: look in the bucket as above, keep the log and report it. |
| `lab` says that the result is unknown | The job or its pod was deleted. Look in the bucket, as for `lost`. |

`lab submit` deletes a job of its own that cannot start, so submit it again after the fix. A job that was submitted with `--detach` stays, and can start by itself after a fix in the cluster. A change in the team's files needs a new job.

`lab stop <job>` removes a job whose image or pod is stuck. If its node is lost, `lab stop` follows the pod for as long as Kubernetes keeps it. Ctrl-C ends the waiting, and the job goes once the pod does.

## Roll Back

Needs a person's approval.

For an agent deployed with Argo CD or Flux, the steps are the same for both tools:

- *Prompt.* In a clean checkout, run `lab prompt use <agent> <prompt> <old version> --in <env>`, and merge that change. Running pods pick it up, up to three minutes after the tool has applied it.
- *Anything else, during a canary or after it went back.* Revert the commit in `deploy/<env>/`, and merge it. The old pods are still there and take over at once.
- *Anything else, after the canary finished.* The same, but the old version is then a new one with its own canary, over 20 minutes. To skip it, merge the revert and go on from step 4 of [Urgent Fixes](#urgent-fixes), but only when step 1 there showed `Healthy` before the merge.

For an agent deployed in another way:

- *Prompt.* In a clean checkout, point the label at the old version in the prompt's file, and merge that change. Running pods pick it up.
- *Anything else.* Revert the commit that changed the agent folder or the image, merge and deploy.

Confirm the rollback:

- *Image.* `git_sha` in the logs is the old one.
- *Prompt or agent folder.* The files mounted in the pod match the reverted commit. The image has no shell, so read the ConfigMap or volume they come from. Prompts are reread within 60 seconds of the file changing; other files are read only when a pod starts.
- *Either.* Hold one conversation with `task smoke`, and check that the answer is what the old version gives. Outside local mode, set `TOKEN`, and set `USER_ID` to the token's `sub` unless `act_as_users` is true.

## Shutdown Takes Too Long

A pod that stops serves for `drain_delay_seconds`, then waits up to `drain_timeout_seconds` for active runs and live sessions, then ends them within two seconds and sends its telemetry in at most five. Set `terminationGracePeriodSeconds` to the sum plus at least 10 seconds, or Kubernetes stops the pod before it has sent its telemetry.

- `drain timed out; closing active requests` in the logs: some were still active. Clients of runs got an error that says `the server is shutting down`; live sessions were cut off.
- `a live session did not close`: it was still connecting to its model. It ends with the process.

## Rotate a Secret

Needs a person's approval.

1. Add the new value beside the old one at the provider.
2. Update the environment variable that `models.yaml`, `tools.yaml` or `platform.yaml` names, and restart the pods. Secrets are read only at startup. For an agent deployed with Argo CD or Flux, change the Secret `<agent>-keys`, then delete its pods one at a time, each when the one before has a ready replacement. That is no new version, so there is no canary.
3. Check that runs succeed, then revoke the old value.
