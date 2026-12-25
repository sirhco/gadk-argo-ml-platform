# Delivery Design (Stage 3a)

## Goal

Let a team bring an agent to staging and then to production through reviewed pull requests, with Argo CD or Flux and a canary that goes back by itself. This is the first half of stage 3 of ADR-0004. The second half, 3b, adds gradual prompt rollouts with an automatic rollback and gets its own spec.

## Context

- `lab` (`crates/lab/src/main.rs`) has the commands `new`, `validate`, `run`, `serve`, `experiment`, `submit`, `jobs`, `logs`, `stop` and `prompt save`. None of them writes Kubernetes files.
- `lab submit` collects a team's files in `crates/lab/src/files.rs`: it refuses hidden files, links that leave the team folder, and agent files behind a link inside the agent folder, and loads the files again from a copy to prove that nothing is missing. It builds its objects in `crates/lab/src/job.rs`, with keys `f0`, `f1`, … because a ConfigMap key cannot contain `/`.
- `runner serve --agent --models --tools --platform` (`crates/runner/src/main.rs`) calls `commands::serve_platform` (`crates/runtime/src/commands.rs`). It needs a Google ID token on every request, refuses `fake` models, and creates or extends the tables in Postgres at startup (`crates/runtime/src/sessions.rs`). gadk's migration only adds tables and columns, and several processes may run it at once.
- The runner rereads prompt files every 30 seconds. All other files are read at startup. `validate` limits all prompts of an agent to 900 KiB (`crates/runtime/src/validate.rs`).
- `crates/runtime/src/metrics.rs` records the metrics of `docs/DATA_CONTRACTS.md`, section 4, with the label `agent`. Nothing tells the pods of one version from those of another.
- `serve::serve` (`crates/runtime/src/serve.rs`) takes a `ServeConfig` with any gadk `Authenticator`, so another program can run the same server with another sign-in.
- `deploy/experiments/` is a Kustomize folder. `scripts/cluster-test.sh` shows the pattern for a test on a kind cluster of its own.
- ADR-0004 and ADR-0005 name Helm, leave the canary tool open, and say that CI builds an image and changes its digest. This spec replaces those points.

### What a trial showed

On 2026-12-24 a throwaway kind cluster ran Argo CD 3.6.7, Flux 2.10.2, Argo Rollouts 1.11.0 and Prometheus 3.17.0 with the real runner in local mode.

| Finding | Consequence |
|---|---|
| Both tools delete the old, hashed ConfigMap as soon as the canary starts. Old pods can then not start again | Those ConfigMaps are never pruned (R14) |
| With the files kept, an old pod deleted during a canary was replaced, and going back worked, with both tools | |
| Flux holds back every new commit, reverts included, until the canary ends or its timeout passes. With the kustomize-controller's flag `--feature-gates=CancelHealthCheckOnNewRevision=true`, off by default, a revert took 5 seconds | The guide requires the flag, and the test uses it (R19) |
| Argo CD cannot apply a ConfigMap over 256 KiB, because it copies it into an annotation. `ServerSideApply=true` solves this | Every `Application` sets it (R17) |
| Flux understands a Rollout with a health rule on `status.phase` and `status.observedGeneration` | R18 |
| A prompt in a ConfigMap with a fixed name, mounted in one projected volume with the other files, reached running pods without a restart | R13 |
| When an agent is removed, Argo CD deletes the kept ConfigMaps too, Flux leaves them | The cleanup script (R21) |

A second trial the same day, on another throwaway cluster, used the files that a prototype of `lab` wrote. A small stand-in ran instead of the runner.

| Finding | Consequence |
|---|---|
| With both tools, the root objects created each agent's `Application` or `Kustomization`, and all objects below were applied with the narrow accounts | |
| An agent folder with a ClusterRole, one with an object in another namespace, and with Flux an entry without an account and one with a source elsewhere were all refused | R17, R18 |
| With an empty list in `gitops/`, Flux removes the last agent. Argo CD does so without one | |
| Argo CD repeats a refused sync for about five minutes and applies no fix before that. With `retry.refresh: true`, a merged fix arrived after 21 seconds | Every `Application` sets it (R17) |
| An `Application` that was refused can take those five minutes to go away after its folder is removed | The runbook says so |
| Without its notification-controller, Flux waits 40 seconds or more for each change | The guide requires it |

## Scope and Non-Goals

- In: `lab env new`, `lab env update`, `lab deploy`, `lab prompt use`; checks of `deploy/` in `lab validate`; the Kubernetes files; adapters for Argo CD and Flux; the canary; a metric label for the version; a delivery test with both tools; a guide and runbook steps; the changes to ADR-0004, ADR-0005 and `AGENTS.md`.
- Out, in 3b: a share of sessions for a new prompt, the check that compares prompts, a rollback pull request that merges by itself, any change to `.github/ruleset.json` other than the new required check.
- Out, in stage 4: Terraform, Workload Identity setup, public addresses and gateways, evals that block a merge, automatic promotion.
- Out: autoscaling, traffic splitting by a gateway, installing Argo CD, Flux, Argo Rollouts, Prometheus or Postgres, image updaters, Helm, creating Secrets, running Git or `kubectl` from the new commands.

## Global Constraints

- `AGENTS.md` applies in full, including strict parsing, no secrets in files, and no weakened checks.
- Rust edition 2024, `rust-version = "1.95"`, toolchain 1.100.1. gadk 0.6.2 from crates.io; this stage needs no gadk change.
- Tested versions: Argo CD v3.6.7, Flux v2.10.2, Argo Rollouts v1.11.0, Prometheus v3.17.0, kind node v1.37.0. The delivery test pins them, images by digest.
- Kustomize merges lists of a Rollout by replacing them. So patches to a Rollout are JSON 6902 patches of single fields.
- Everything outside `gitops/` and `setup/` is the same for both tools, except the annotations of R14, which are set for both at once.
- The new commands write files only. They never run Git or `kubectl` and never contact a cluster.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create. The test-only server is never part of a release or of the runner image.

## Requirements

### Environments

- R1: `lab env new <env> --gitops <argo-cd|flux> --repository <url> --image <name>@sha256:<digest>` creates `deploy/<env>/` as in the layout under Design. Other options: `--path` (the team folder in the repository, default `.`), `--branch` (default `main`), `--namespace` (default `agents-<env>`), `--prometheus <url>`, `--otlp-endpoint <url>`, `--no-canary`. Without `--no-canary`, `--prometheus` and `--otlp-endpoint` are required. It refuses an environment that exists, and leaves nothing behind when it fails. An environment's name follows the rule for agent names.
- R2: `environment.yaml` is read strictly, as in the table under Design.
- R3: `lab env update <env> [--image <name>@sha256:<digest>]` writes `base/`, `setup/` and `gitops/` again from `environment.yaml` with the files of this `lab`. When `setup/` changed, it says that the operator must apply it again. It changes no file of an agent, `platform.yaml` or `tools.yaml`.

### Deploying

- R4: `lab deploy <agent> <env>` checks the agent with the environment's `tools.yaml` and `platform.yaml`, then writes `deploy/<env>/agents/<agent>/files/` and, with Flux, the agent's entry in `gitops/`. `files/` holds the agent folder without `evals/`, `experiments/` and names that start with `.`, the team's `models.yaml`, and the environment's `platform.yaml`, `tools.yaml` and the OpenAPI documents it names.
- R5: `lab deploy <agent> <env> --from <other>` takes the agent folder and `models.yaml` from `deploy/<other>/agents/<agent>/files/` instead. `<other>` may be `<env>` itself, which only brings in changed `platform.yaml` and `tools.yaml`.
- R6: The first deploy also writes the team's own `deploy/<env>/agents/<agent>/kustomization.yaml`. No command changes that file later.
- R7: A deploy adds the source's new prompt versions to the environment and leaves the environment's labels as they are. A prompt or a label that the environment does not have yet is taken from the source. The `rollouts` key of a prompt file is never copied, and until stage 3b a prompt file in `deploy/` with entries there is refused. The command prints, for each prompt, the version its `production` label has and the newest version, when they differ.
- R8: A deploy fails with exit code 1 when a version has another `template` or `config` in the source than in the environment. Where only `meta` differs, the environment's stays. A prompt that the source no longer has stays, and a note says so.
- R9: `lab prompt use <agent> <prompt> <version> --in <env>` points the `production` label in the environment at a version that is there, and changes nothing else but the checksum of R11.
- R10: A deploy is refused with exit code 1, before anything is written, for: a `fake` model the agent uses, fallbacks included; files that are not UTF-8; more than 1,000,000 bytes without prompts, or prompts over the limit of `validate`; the links and hidden files that `lab submit` refuses; any link in `deploy/<env>/`, because Argo CD and Flux do not follow links in a repository; files or prompts of an environment that are missing or were edited by hand and that the deploy would keep or copy; an OpenAPI document outside `deploy/<env>/`; a `listen` other than `0.0.0.0:8080`; a variable that is both a key and a setting in `env`.
- R11: `lab validate` without an agent also checks every folder in `deploy/` that has an `environment.yaml`, and ignores the others, such as `deploy/experiments/`. It checks `environment.yaml`, `platform.yaml` and `tools.yaml`; for each agent, that `files/` loads and that its files match the checksums in `files/lab.json`; and that `base/`, `setup/` and `gitops/` are what this `lab` would write for the environment and its agents. It contacts nothing.
- R12: A command that fails while it writes leaves the old `files/` in place.

### In the cluster

- R13: A change to a prompt reaches running pods without new pods. A change to any other file of the agent, to the image or to a setting starts new pods.
- R14: Hashed ConfigMaps carry `argocd.argoproj.io/sync-options: Prune=false`, `argocd.argoproj.io/compare-options: IgnoreExtraneous` and `kustomize.toolkit.fluxcd.io/prune: disabled`.
- R15: Each agent has a Rollout with 3 replicas by default, a Service of type ClusterIP, a ServiceAccount, a PodDisruptionBudget with `maxUnavailable: 1`, an AnalysisTemplate when the environment has a canary, and a NetworkPolicy that admits only port 8080. Its pods have no Kubernetes token and the security settings of stage 2's Job, spread over nodes when possible, use `/healthz` and `/readyz`, and get `terminationGracePeriodSeconds` of the drain delay plus the drain timeout plus 10.
- R16: From the Secret `<agent>-keys`, pods get exactly the variables that the agent's models, fallbacks, tools and `sessions.url_env` name, each as a reference. Besides these they get only `env` from `environment.yaml` and the variables of the canary section. Git holds no value of them.
- R17: With Argo CD, one `ApplicationSet` in `setup/` makes one `Application` for each folder in `agents/`. Its template fixes the `AppProject`, which admits only this repository, the environment's namespace and the kinds of R15 and ConfigMaps. So a merged change cannot choose another project. Each `Application` has automated sync with pruning and self-healing, without `allowEmpty`, so that a folder that renders nothing by mistake does not delete a running agent. It has the option `ServerSideApply=true`, `retry` with `refresh: true`, and the finalizer `resources-finalizer.argocd.argoproj.io`. There is no `gitops/` folder.
- R18: With Flux, each agent is one `Kustomization` in `gitops/` with `prune: true`, `wait: true`, a timeout of 45 minutes and the health rule under Design. Its service account may only manage the kinds of R15 and ConfigMaps in the environment's namespace. The root `Kustomization` has `prune: true` and `wait: false`.
- R19: One agent that is broken, or in a canary, does not keep another from being deployed. A revert that is merged during a canary, during a pause or after a stop is applied without waiting for the canary.

### Canary

- R20: In an environment with a canary, a new version runs as in the steps under Design. It goes back to the old pods by itself, pauses for a person, or goes on, by the rules there. An environment without one replaces its pods as they get ready.
- R21: `scripts/clean-old-files.sh` lists the ConfigMaps of a namespace with the label `lab/files: hashed` that neither a ReplicaSet nor the current template of a Rollout names. It deletes them only with `--delete`. It prints the kubectl context first.
- R22: Every metric in `docs/DATA_CONTRACTS.md`, section 4, has the label `revision` when the environment variable `AGENT_REVISION` is set, with its value. Without the variable the label is absent.

### Tests and documents

- R23: `task test:delivery` runs the scenarios under Design on kind clusters of its own, once with each tool. Without Docker it is skipped, except in CI. CI runs both as the one required job "Delivery Test".
- R24: `docs/DELIVERY.md` tells an operator how to set up an environment with each tool, and a team how to deploy, promote, change a prompt, go on or stop during a pause, revert and remove an agent. `docs/RUNBOOK.md` has the steps for a stopped canary, a paused canary, an agent that does not get ready, and a rollback, for both tools.
- R25: ADR-0004, ADR-0005, `AGENTS.md`, `docs/DATA_CONTRACTS.md`, `docs/ARCHITECTURE.md` and `scripts/verify-handoff.sh` say what this spec changes, as listed under Design.

## Design

### Layout

```text
deploy/<env>/
  environment.yaml       written by `lab env new`; a person may edit it, then runs `lab env update`
  platform.yaml          a person's
  tools.yaml, specs/     a person's
  setup/                 applied once by the operator: namespace, access, root object
  base/                  written by lab: Kubernetes files shared by the agents
  gitops/                Flux only, written by lab: `agent-<agent>.yaml` for each agent, and a kustomization.yaml that lists them
  agents/<agent>/
    kustomization.yaml   the team's: replicas, CPU and memory, thresholds
    files/               written by lab
```

Agents are in `agents/`, so that an agent can be called `base` or `setup`. `lab env new` copies the team's `platform.yaml` (or a commented template when there is none), `tools.yaml` and the OpenAPI documents it names; a person then sets the environment's own addresses. The documents go to `specs/`, and the copy of `tools.yaml` names them there.

`environment.yaml`:

| Key | Meaning |
|---|---|
| `gitops` | `argo-cd` or `flux` |
| `repository`, `branch` | What the tool reads: a URL with `https://`, `ssh://` or `http://`. `git@host:path` is refused, because Flux does not take it. `lab env new` warns about `http://`, which is meant for tests |
| `path` | The team folder, with `models.yaml`, relative to the root of the repository. Default `.`. An absolute path and `..` are refused; `./` at the start and `/` at the end are dropped |
| `repository_secret` | Optional, Flux only: the Secret with the credentials for the repository. Argo CD keeps its own |
| `namespace` | Where the agents run |
| `image` | The runner, `<name>@sha256:<digest>` |
| `canary` | `true` or `false` |
| `prometheus` | URL that Argo Rollouts asks; required with a canary |
| `env` | Plain settings: `GOOGLE_CLOUD_PROJECT`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_PROTOCOL`. The endpoint is required with a canary; it is an http or https URL without a user name, a password or a query. The protocol may only be `http/protobuf`, the one the runner sends |

### Files of an agent

`files/` is a Kustomize folder over `../../../base`:

- the copied files, readable in a review: `agent/`, `models.yaml`, `tools.yaml`, `platform.yaml` and the OpenAPI documents;
- `kustomization.yaml`: the namespace, `namePrefix: <agent>-`, and two generated ConfigMaps. `files` has a hashed name and keys `f0`, `f1`, … . `prompts` has a fixed name;
- `patch.yaml`: JSON 6902 patches that set the labels and selectors `app.kubernetes.io/instance: <agent>`, the list of volumes and the grace period, append the Secret references of R16 to the container's `env`, and append the agent's name to the arguments of each analysis step. `base/` has everything else: the image, probes, security settings, and in `env` the settings of `environment.yaml` and the variables of the canary section. So `lab env update` brings a changed setting to every agent, in new pods;
- `lab.json`: the version of `lab`, the source (`agents` or an environment), and the SHA-256 of every other file in `files/`.

The key of a prompt is its path below `prompts/` with `.SLASH.` for each `/`. Prompt names have no capitals, so two prompts never share a key. Keys do not depend on the other prompts, because old pods read the same ConfigMap during a canary; this is also why a deploy never removes a prompt (R8). Both ConfigMaps are in one projected volume at `/team`.

A new prompt file changes the volume and so starts new pods. A new version in an existing file does not.

`files/` is written to a new folder beside the old one, checked by loading it, and then takes its place (R12). Loading it is also what proves that nothing is missing, as `lab submit` does.

The team's `kustomization.yaml` starts with commented JSON 6902 patches for the replicas and for the container's `resources`, and one for each threshold, which replaces a single value, `/spec/args/<n>/value`, of the AnalysisTemplate. The thresholds come first in that list, in a fixed order; `namespace`, `agent`, `new` and `old` follow.

| Object | Name |
|---|---|
| Rollout, Service, ServiceAccount, PodDisruptionBudget, NetworkPolicy | `<agent>-agent` |
| AnalysisTemplate | `<agent>-canary` |
| ConfigMaps | `<agent>-files-<hash>`, `<agent>-prompts` |
| Secret, made by the operator | `<agent>-keys` |
| `AppProject` and `ApplicationSet`, in `argocd` | `agents.<namespace>` |
| `Application`, in `argocd` | `<namespace>.<agent>` |
| Flux's `GitRepository`, root and agent `Kustomization`, in the environment's namespace | `agents`, `root`, `agent-<agent>` |

The Service has port 80 and leads to 8080 in the pods.

### Units

| Unit | Does | Depends on |
|---|---|---|
| `crates/runtime/src/config.rs` | `EnvironmentFile`, strict | |
| `crates/lab/src/env.rs` | `env new`, `env update` | templates in `crates/lab/templates/deploy/` |
| `crates/lab/src/deploy.rs` | Collects, checks and writes `files/` | `files.rs` for the rules on links; `AgentBundle::load` |
| `crates/runtime/src/agent.rs`, `experiment.rs` | The rule on agent files behind links and the names of an agent's variables, today `ExperimentPlan::moved_agent_files` and `ExperimentPlan::env_names`, also for an agent without an experiment | |
| `crates/runtime/src/commands.rs` | `refuse_fake_models` becomes public; `serve_platform` is split so that its last part takes any `Authenticator` | |
| `crates/lab/src/render.rs` | Pure functions from an environment and an agent to Kubernetes files | |
| `crates/lab/src/prompt.rs` | `prompt use`, and merging prompts for a deploy | |
| `crates/lab/src/check.rs` | The checks of `deploy/` for `validate` | `render.rs`, `deploy.rs` |
| `crates/runtime/src/metrics.rs` | The `revision` label | |
| `crates/runtime/examples/test_server.rs` | The server with a fixed test token, for the delivery test | that last part of `serve_platform` |

The rules on links in `files.rs` move into functions that both `submit` and `deploy` call.

### Setup by the operator

`setup/` is applied once with `kubectl apply -k`. It has the namespace with `pod-security.kubernetes.io/enforce: restricted`, and:

- **Argo CD:** the `AppProject` and the `ApplicationSet` of R17, with a Git directory generator over `<path>/deploy/<env>/agents/*`, without `<path>/` when `path` is `.`: Argo CD compares the text as it is, and a pattern that matches nothing deletes every agent. `lab env update` prints a warning when `path` changed.
- **Flux:** in the environment's namespace, the `GitRepository`, the account and role of R18, a second account that may manage only `Kustomization` objects there, and the root `Kustomization` that reads `gitops/`.

Flux's kustomize-controller needs four flags. The guide has a command that shows whether they are set, and says what they change for other users of the same Flux.

| Flag | Without it |
|---|---|
| `--feature-gates=CancelHealthCheckOnNewRevision=true` | A revert waits for the canary, up to 45 minutes |
| `--concurrent=<n>`, more than the number of agents and environments on the cluster; the guide starts with 20 | Each canary or pause occupies one of 4 workers, so 4 of them hold up everything else |
| `--default-service-account=default` | An entry in `gitops/` without an account is applied with the controller's own rights |
| `--no-cross-namespace-refs=true` | An entry can use a source of another namespace |

The guide says that Flux's own `Kustomization` objects need an account of their own once the third flag is set. A cluster that cannot have the last two flags gives whoever can merge into `gitops/` the rights of the controller, and the guide says so. The account `default` of the environment's namespace must have no role.

The operator also creates the Secrets and, for Google Cloud, binds the agent's service account.

Flux's health rule, as tried:

```yaml
healthCheckExprs:
  - apiVersion: argoproj.io/v1alpha1
    kind: Rollout
    failed: "has(status.phase) && status.phase == 'Degraded' && status.observedGeneration == string(metadata.generation)"
    current: "has(status.phase) && status.phase == 'Healthy' && status.observedGeneration == string(metadata.generation)"
```

### Canary

Argo Rollouts without a traffic router: the share follows from the number of pods. `maxSurge: 1`, `maxUnavailable: 0`, `revisionHistoryLimit: 3`, `progressDeadlineSeconds: 600`.

1. `setWeight: 25`: with 3 old pods, one new one.
2. Pause 10 minutes, then one analysis.
3. `setWeight: 50`, pause 10 minutes, then one analysis.
4. All pods.

`AGENT_REVISION` is `<namespace>.<agent>.<rollouts-pod-template-hash>`, from the pod's namespace and labels through the downward API. `service.instance.id` is the pod's name, set through `OTEL_RESOURCE_ATTRIBUTES`, so that Prometheus keeps the pods apart. The analysis gets the hashes of the new and the old pods from Argo Rollouts.

In the queries, `NEW` and `OLD` are the revisions. Each name stands for its definition **in parentheses**, because `/` and `*` bind tighter than `or` and `>=`; without them the queries are valid and wrong.

```text
runs(NEW)   = sum(agent_runs_total{revision="NEW"})
bad(NEW)    = sum(agent_runs_total{revision="NEW",outcome="error"}) or vector(0)
runs(OLD)   = sum(increase(agent_runs_total{revision="OLD"}[10m]))
bad(OLD)    = sum(increase(agent_runs_total{revision="OLD",outcome="error"}[10m])) or vector(0)
share(NEW)  = bad(NEW) / runs(NEW)
share(OLD)  = bad(OLD) / (runs(OLD) > 0) or vector(0)
p95(NEW)    = histogram_quantile(0.95, sum by (le) (agent_run_duration_seconds_bucket{revision="NEW"}))
p95(OLD)    = histogram_quantile(0.95, sum by (le) (increase(agent_run_duration_seconds_bucket{revision="OLD"}[10m])))
enough      = runs(NEW) >= bool min-runs
```

New pods are counted since they started, by the current value of their counters, because `increase` misses the first sample of a new series. The same content has the same revision each time it is rolled out. An earlier attempt does not count, because Prometheus drops its series 5 minutes after the last sample and the first check comes after 10. The cost: the runs of a new pod that was replaced are lost.

| Metric | Query | Result |
|---|---|---|
| `enough-runs` | `runs(NEW) or vector(0)` | Good at `min-runs`, 20, or more. Below, it pauses: `failureCondition` is `"false"`, which makes the result inconclusive |
| `errors` | `(enough * (share(NEW) > bool max-error-rate) * (share(NEW) > bool max-error-ratio * share(OLD))) or vector(0)` | 1 goes back. `max-error-rate` is 0.05, `max-error-ratio` 2 |
| `slowest-runs` | `(enough * (p95(NEW) > bool max-time-ratio * p95(OLD))) or vector(0)` | 1 goes back. `max-time-ratio` is 1.5 |

- With fewer than `min-runs` runs, `errors` and `slowest-runs` give 0, so one early error does not stop a version; `enough-runs` pauses it.
- When the old pods had no runs in the last 10 minutes, their error share counts as 0 and `slowest-runs` gives 0.
- When Prometheus gives no answer five times in a row, the version goes back. This is the default of Argo Rollouts, `consecutiveErrorLimit: 4`.
- During a canary, requests of one conversation can reach old and new pods.

After a stop, Git still has the new version. The Rollout is `Degraded` until a person merges a revert, which takes effect without a new canary, because the old pods are still there. After a canary is complete, a revert is a new version and runs its own canary, over 20 minutes; the runbook names `promote --full`, which skips it and needs a person's approval. During a pause a person goes on with the `promote` or stops with the `abort` command of the Argo Rollouts plugin for kubectl, or merges a revert. The guide has all three.

### Failures

| Case | Result |
|---|---|
| Missing Secret or image, or never ready | Old pods keep serving; after 10 minutes the Rollout is `Degraded` |
| Prometheus does not answer | The version goes back |
| A person changes the cluster | The GitOps tool restores what Git says |
| An agent is removed: its folder and, with Flux, its line and entry in `gitops/` | Its objects are deleted, with Flux not the hashed ConfigMaps. Sessions stay in Postgres |
| `files/` edited by hand | `lab validate` fails, and so CI |

### Delivery test

`scripts/delivery-test.sh <argo-cd|flux>` makes a kind cluster and, beside it, a registry and a small Git server over HTTP, like the trial. In the cluster it installs the GitOps tool, Argo Rollouts, Prometheus, Postgres, a stand-in for an OpenAI-compatible model, and a program that sends conversations. The environment is made with `lab env new` and `lab deploy` themselves. A patch in the agent's own `kustomization.yaml` shortens the pauses.

Because the runner accepts only Google's tokens, the image in these clusters holds `test_server.rs`: the same server library, agent loading and arguments as `runner serve`, Postgres included, with one fixed token. `scripts/image-test.sh` goes on testing the released image: it starts, gets ready and answers 401 without credentials.

Scenarios, for each tool:

1. First deploy, then a good canary that completes.
2. A version whose model fails: goes back. An old pod deleted during it is replaced. Users get no error after the stop. A merged revert makes the Rollout healthy without a new canary. Then another bad version, reverted while its first pause still runs. Then the cause of the first failure is fixed in the stand-in model, and the same bad version, merged again, completes; for this the test sets Prometheus's `--query.lookback-delta` to 30 seconds.
3. A version with too few runs: pauses. A prompt change during the pause reaches the cluster within 30 seconds of the test's request to sync, and the pods within 3 minutes of that. A revert ends the pause.
4. `lab prompt use`: the new prompt answers, and the pods are the same as before.
5. Prompts of 400 KB in total are applied.
6. Five more agents that never get ready, because their Secret is missing, do not stop the first from being deployed.
7. Removing agents, at last the only one left. Then the cleanup script lists, and with `--delete` deletes, only unused ConfigMaps.
8. A version that is slower: goes back. Prometheus switched off: goes back.
9. An agent folder, and with Flux an entry in `gitops/` without an account, that asks for a ClusterRole or for an object in another namespace: refused.

Each tool's run has a limit of 20 minutes after the cluster and the image are there, because building the image depends on what is cached. CI runs them on two machines, and "Delivery Test" succeeds only when both do.

### Documents

- **ADR-0004:** stage 3 is split; Kustomize for Helm; a session stays on one prompt version only while the share stays the same; a canary that goes back by itself needs no approval.
- **ADR-0005:** Kustomize for the Helm chart, no `HelmRelease`; the runner's digest changes through `lab env update` and a pull request, and CI builds no image per agent; Argo Rollouts under both.
- **AGENTS.md:** a canary that goes back by itself needs no approval, but promoting or aborting one by hand does; `lab env`, `lab deploy` and `lab prompt use` may be run alone, because they only write files; rows for the deploy files and `test:delivery`.
- **`docs/DATA_CONTRACTS.md`:** `environment.yaml`, the folder `deploy/<env>/`, the label `revision`, `AGENT_REVISION`, the new commands and their exit codes.
- **`docs/ARCHITECTURE.md`:** the path from a deploy to the pods, and the new modules.
- **`scripts/verify-handoff.sh`, `.github/workflows/ci.yml`:** `test:delivery`, and the job "Delivery Test".
- **`.github/ruleset.json`, `docs/HANDOFF_ACCEPTANCE.md`:** "Delivery Test" as the sixth required check.
- **`examples/team/`:** `deploy/staging/` and `deploy/production/` with Flux. The documents say how to make them for Argo CD.
- **`ops/alerts.yaml`, `ops/dashboard.json`:** the queries sum by agent and stay as they are; the dashboard gets a panel of runs by revision.

## Acceptance Criteria

- R1, R3 → a changed `env` in `environment.yaml` and `lab env update` change the rendered pod template of an agent that exists; paths `.` and `examples/team` give the right patterns; tests in `crates/lab/tests/` compare the written folders with stored examples for each tool, with and without a canary, and `kubectl kustomize` renders them.
- R2 → config tests: unknown keys, missing `prometheus` with a canary, and `repository_secret` with Argo CD are refused; a seed in `crates/runtime/testdata/fuzz/`.
- R4, R5, R6 → tests deploy `examples/team` to staging, then production from staging, change the source and the team's file, and compare every file.
- R7, R8, R9 → tests on prompt files: labels stay, new versions arrive, a changed version is refused, a removed prompt stays, `prompt use` changes one label.
- R10 → one test per refused case checks exit code 1, the message, and that no file changed.
- R11 → tests edit a file in `files/`, `base/` and `gitops/` by hand, remove an entry and add one; `lab validate` names each, and ignores a folder without `environment.yaml`.
- R12 → a test makes the last step fail and finds the old `files/` unchanged.
- R13 → scenarios 1 and 4; a rendering test changes `agent.yaml`, the image, a limit and a setting in turn, and the pod template differs each time, but not for a new prompt version.
- R14 → a rendering test, and scenario 2.
- R15, R16 → rendering tests; the kind cluster's `restricted` namespace accepts the pods.
- R17, R18 → rendering tests; scenarios 1, 5, 7 and 9; `kubectl auth can-i` in the Flux run shows that its account may not read Secrets or act in another namespace.
- R19 → scenarios 2, 3 and 6.
- R20 → scenarios 1, 2, 3 and 8; a rendering test for an environment without a canary; stored examples of the complete queries, and a unit test of them with `promtool test rules` for: no new runs, old pods without runs, few runs, and values just below and above each threshold.
- R21 → scenario 7.
- R22 → a unit test in `metrics.rs` with and without the variable; scenario 1 reads the label from Prometheus.
- R23 → `task test:delivery` passes for both tools; the CI job is green.
- R24, R25 → `task verify-handoff`, and a review of the documents against this list.

## Risks

- **The test does not use Google's sign-in.** The parts that differ are small and named, and the image test covers the released program.
- **Low traffic.** Agents with few users pause at every canary. The guide says how to lower `min-runs`; a person can always go on.
- **Coarse times.** The 95th percentile comes from the metric's buckets, so small differences between fast runs are not exact. The ratio can be changed per agent.
- **Shares follow from pods.** With 3 pods the first step is about a quarter of new connections, and long connections shift it.
- **Flux depends on flags that the operator sets.** The guide puts them first, with a command that checks them, and the test runs with them.
- **Whoever can merge decides what runs** in the environment's namespace. Reviews bound this, and R17 and R18 keep it inside that namespace, for Flux only with the last two flags.
- **CI time** grows by up to 20 minutes on two machines.
