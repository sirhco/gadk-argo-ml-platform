# Delivery

Brings an agent to a cluster through reviewed pull requests, with Argo CD or Flux. A new version of an agent first gets a few pods, and goes back by itself when it fails more often or gets slower than the old one.

`lab` only writes files. Nothing reaches a cluster until they are merged. What each file holds is in [the contract](DATA_CONTRACTS.md#deployenv).

> This has been tested on kind clusters with Argo CD 3.6.7, Flux 2.10.2, Argo Rollouts 1.11.0 and Prometheus 3.17.0, with a fixed token in place of Google's sign-in. It has not been tried on Google Cloud. It needs a runner later than 0.2.0: older ones do not report the version of their metrics, so every canary pauses.
>
> No test on a cluster covers `promote`, `promote --full`, `abort`, an environment without a canary, a private repository, a team folder below the root of its repository, a collector between the agents and Prometheus, or deleting `setup/`.

## Set up an environment

For the operator. An environment is a folder in `deploy/`, such as `staging`, and a namespace. Use one GitOps tool per cluster.

### 1. Install the tools

- Argo CD with its ApplicationSet controller, or Flux with its source-controller, kustomize-controller and notification-controller. Without the last one, every change waits 40 seconds or more.
- [Argo Rollouts](https://argo-rollouts.readthedocs.io), under both, and its plugin for `kubectl` on the machines of the people on call.
- Postgres, for the sessions.
- For canaries: Prometheus, and an OpenTelemetry collector that takes OTLP over HTTP and gives the metrics of [the contract](DATA_CONTRACTS.md#4-telemetry) to Prometheus with unit and type in their names, as Prometheus does itself. The canary reads exactly `agent_runs_total` and `agent_run_duration_seconds_bucket`. Without the first, every canary pauses; without the second, a slower version goes through unnoticed. Prometheus can also take them itself, with `--web.enable-otlp-receiver` and the endpoint `http://<prometheus>:9090/api/v1/otlp`. The attribute `service.instance.id` must become a label, such as `instance`, or the counters of several pods overwrite each other. Use one Prometheus per environment, or add `revision=~"<namespace>[.].*"` to every selector in the alerts, the dashboard and the runbook's queries: they sum by agent, and would take staging and production for one. The canary itself needs no filter.

**Flux needs four flags** on its kustomize-controller:

| Flag | Without it |
|---|---|
| `--feature-gates=CancelHealthCheckOnNewRevision=true` | A revert waits until the canary ends, up to 45 minutes |
| `--concurrent=20`, or more than the number of agents and environments on the cluster | Each canary or pause occupies one of 4 workers, so 4 of them hold up everything else |
| `--default-service-account=default` | An entry in `gitops/` without an account is applied with the controller's own rights |
| `--no-cross-namespace-refs=true` | An entry can use a source of another namespace |

They change Flux for everyone who uses it on this cluster. After the third, a `Kustomization` without `serviceAccountName` is applied as the account `default` of its namespace: first give each of Flux's own an account that may do its work. After the fourth, sources must be in the namespace of what uses them. If your cluster cannot have the last two, whoever can merge into `gitops/` has the rights of the controller.

This shows which are set:

```bash
kubectl -n flux-system get deployment kustomize-controller \
  -o jsonpath='{range .spec.template.spec.containers[0].args[*]}{@}{"\n"}{end}'
```

The account `default` in the environment's namespace must have no role.

### 2. Create the files

In the team folder, the one with `models.yaml`:

```bash
lab env new staging --gitops flux \
  --repository https://github.com/my-org/my-team.git \
  --image ghcr.io/sirhco/gadk-ml-platform/runner@sha256:<digest> \
  --prometheus http://prometheus.monitoring:9090 \
  --otlp-endpoint http://collector.monitoring:4318
```

The digest is in the release notes. If the team folder is not the root of the repository, add `--path examples/team`. `--no-canary` makes an environment that replaces its pods one after the other as new ones get ready, without comparing them, and needs no Prometheus.

Then set this environment's own addresses in `deploy/staging/platform.yaml` and `tools.yaml`. They began as copies of the team's; without a `platform.yaml` there, you get an example to fill in.

### 3. Give access to the repository

- **Argo CD:** add the repository with `argocd repo add` or a Secret, as for any other.
- **Flux:** for a private one, set `repository_secret` in `environment.yaml` to the name of a Secret and run `lab env update staging`. Create that Secret in the environment's namespace once step 4 has made it, with credentials that may only read.

### 4. Merge, then apply `setup/`

Merge `deploy/staging/` first, because the tool reads it from Git. Then, once:

```bash
kubectl apply -k deploy/staging/setup
```

It creates the namespace and what the tool needs to find the agents there. The tool may only manage agents in this namespace: no Secrets, no roles, nothing elsewhere.

**The agents of one environment are not isolated from each other.** An agent's own `kustomization.yaml` can make its pods read any Secret of the namespace or use another service account there, and `lab validate` accepts that. Reviewers must read each change to that file for it. Give agents that must not share secrets environments of their own.

### 5. Store each agent's keys

An agent named `my-bot` reads the Secret `my-bot-keys`. Its keys are the variables that the agent's models and tools and `sessions.url_env` in `platform.yaml` name. `files/patch.yaml` lists them after the first deploy. Read the values from files, so that they are not in your shell's history:

```bash
kubectl -n agents-staging create secret generic my-bot-keys \
  --from-file=SESSION_DATABASE_URL=./url --from-file=MODEL_KEY=./key
```

The files must not end with a line break. On Google Cloud, bind the service account `my-bot-agent` instead of storing a key for Vertex AI.

## Deploy an agent

```bash
lab deploy my-bot staging
git add deploy/staging && git commit -m "deploy my-bot to staging"
```

Open a pull request. `files/` holds the agent as its pods will read it, so the review shows every change. CI should run `lab validate`, which also checks that nobody edited these files by hand, and then `kubectl kustomize deploy/<env>/agents/<agent>` for each agent. That contacts no cluster, and finds mistakes in your own `kustomization.yaml`, of which `lab validate` reads only `resources`.

Nothing in `deploy/<env>/` may be a link. Argo CD and Flux do not follow links in a repository, and Argo CD would delete the agents that it no longer finds.

The first deploy also writes `deploy/staging/agents/my-bot/kustomization.yaml`. It is yours: change the replicas, CPU, memory and the thresholds of the canary there. No command changes it again.

After the first deploy, send the agent a message and wait two minutes. Then `count(agent_run_duration_seconds_bucket{revision=~"<namespace>[.]<agent>[.].*"})` must return a value in Prometheus, and `agent_runs_total` in its place too. Without the first, no canary notices a slower version.

**To production**, bring what staging has, not what `agents/` has now:

```bash
lab deploy my-bot production --from staging
```

It takes the agent and `models.yaml` from staging, and `platform.yaml` and `tools.yaml` from production.

### What happens after the merge

A change to a prompt that the agent already has reaches the running pods, up to three minutes after the tool has applied it. Everything else starts new pods. The first deploy of an agent starts all of them at once. After that, in an environment with a canary:

1. One new pod beside three old ones, for 10 minutes. Then the first check.
2. Half of the pods, for 10 minutes. Then the second check.
3. All pods.

| A check finds | Then |
|---|---|
| Fewer than 20 runs on the new pods | It pauses until a person decides |
| More than 5% of the runs failed, and more than twice the share of the old pods | It goes back |
| The slowest runs (95th percentile) take more than 1.5 times as long as those of the old pods | It goes back |
| No answer from Prometheus, five times in a row | It goes back |

The 20 runs must reach the new pods. At first these are one of four, so an agent with fewer than about 80 runs in 10 minutes pauses. Lower the first number, `min-runs`, in its `kustomization.yaml`, or go on by hand. During a canary, requests of one conversation can reach old and new pods.

After a canary went back, Git still has the new version, and the tool shows the agent as degraded. Merge a revert.

**No alert says that a canary is paused or went back**, so someone must watch it after the merge. [The runbook](RUNBOOK.md#canary-went-back) has the steps for both.

## Change a prompt

A deploy brings new versions of a prompt but leaves the environment on the version it uses. It says when they differ. To use the new one:

```bash
lab prompt use my-bot main 2 --in staging
```

Commit it and open a pull request. There is no canary for a prompt: every conversation gets the new version. Try it in staging first.

Versions never change, so a deploy refuses one that has another text than the environment's. Put the old text of that version back in `agents/`, then save the new text with `lab prompt save`; the message has the details. When prompt files of an environment are missing or were edited by hand, or its `kustomization.yaml` or `lab.json` is missing, get them back from Git: a deploy does not know what was there, and refuses. When a merge left a `lab.json` that cannot be read, a deploy works, except with `--from` this environment, and lists the production version of each prompt for you to check. A prompt that the agent no longer has stays in the environment, because old pods may still read it.

## Go on, stop or go back

These change production, so they need a person's approval. `<ns>` is the environment's namespace.

| When | Do |
|---|---|
| Watch a canary | `kubectl argo rollouts get rollout my-bot-agent -n <ns> --watch` |
| It is paused, and you are sure of it | `kubectl argo rollouts promote my-bot-agent -n <ns>` |
| Stop it now | `kubectl argo rollouts abort my-bot-agent -n <ns>`, then merge a revert |
| It has not finished, or went back | Merge a revert. The old pods are still there, so it takes effect at once |
| It has finished | Merge a revert, which is a new version with a canary of its own, over 20 minutes. `kubectl argo rollouts promote my-bot-agent -n <ns> --full` skips that, but only once `get rollout` shows the new canary: before that it does nothing, and reports success |
| A fix cannot wait for a canary | [Urgent Fixes](RUNBOOK.md#urgent-fixes) in the runbook |
| Only a prompt is bad | `lab prompt use my-bot main 1 --in production`, and merge it |

A person who changes the cluster by hand sees it undone: the tool restores what Git says.

## Update the runner or a setting

```bash
lab env update staging --image ghcr.io/sirhco/gadk-ml-platform/runner@sha256:<digest>
```

It writes `base/`, `setup/` and, for Flux, `gitops/` again. Every agent of the environment then gets new pods, each with its own canary. Do the same without `--image` after you change `environment.yaml` or install another version of `lab`. When it says that `setup/` changed, the operator must apply it again. When it names an agent that needs a new deploy, run the command it prints.

A change to an environment's `platform.yaml`, `tools.yaml` or `specs/` reaches an agent only with a new deploy: `lab deploy my-bot staging --from staging`. `lab validate` prints a note until then.

In one cluster, never give two environments the same namespace: they would overwrite each other's objects. `lab` cannot see that.

**Argo CD:** do not change `path` in `environment.yaml` without care. A path that matches nothing deletes every agent of the environment.

### Change the tool or the namespace

After a change of `gitops` or `namespace`, the old root object stays in the cluster: Argo CD's `ApplicationSet`, or Flux's `Kustomization` `root`. **Deleting it deletes the agents that it manages, running pods included:**

- After a change of `namespace`, these are the agents in the old namespace. Until you delete it they run on as they were, without further changes. The ones in the new namespace are not touched.
- After a change of `gitops` alone, these are the agents that serve now, because both tools manage the same objects. The new tool makes them again, but until then nothing answers.

So never change `gitops` without `namespace`. These steps follow from the files and the tools' documentation; they have not been tested:

1. Install the new tool, if it changes, and [give it access to the repository](#3-give-access-to-the-repository). Change `environment.yaml`: `repository_secret` is only for Flux, so set it for a private repository or remove it. Run `lab env update staging` and the deploys that it prints, and merge.
2. Apply `setup/`. Create the agents' Secrets in the new namespace and, for Flux, the one that `repository_secret` names. On Google Cloud, bind the service accounts of the new namespace, because the old bindings do not count there.
3. Wait until every agent is healthy there, and its callers use the new address, `my-bot-agent.<new namespace>`.
4. Delete the old root object, and wait until the old agents are gone:
   - Argo CD: `kubectl -n argocd delete applicationset agents.<old namespace>`. When its `Application` objects are gone too, `kubectl -n argocd delete appproject agents.<old namespace>`. Not before: without the project, Argo CD cannot delete them.
   - Flux: `kubectl -n <old namespace> delete kustomizations.kustomize.toolkit.fluxcd.io root`.
5. Delete the old namespace, which also deletes its Secrets and, for Flux, the `GitRepository` and the accounts.

## Remove an agent

```bash
rm -r deploy/staging/agents/my-bot
lab env update staging
```

Merge it. Its pods and objects go; its sessions stay in Postgres. Delete its Secret by hand. Flux leaves the ConfigMaps with its files, for the cleanup below.

## Clean up old files

A deploy that changes more than prompts leaves a ConfigMap with the files of the old version, because old pods and a revert need it. This script, in the platform's repository, lists those that nothing uses any more, and with `--delete` deletes them. It needs `jq`:

```bash
scripts/clean-old-files.sh agents-staging
```

It prints the context of `kubectl` first, and stops when there is none. Check it in the list before you use `--delete`. **Never use `--delete` while a deploy or a revert is in progress in the namespace:** it could delete files that the new pods are about to need.

## Remove an environment

Remove its agents as above and wait until their pods are gone. With Argo CD, also wait until `kubectl -n argocd get applications` shows none whose name starts with `agents-staging.`: the next step deletes the `AppProject`, without which Argo CD cannot delete them. Then delete what `setup/` made, which includes the namespace with its Secrets:

```bash
kubectl delete -k deploy/staging/setup
```

Last, remove `deploy/staging/` and merge that.
