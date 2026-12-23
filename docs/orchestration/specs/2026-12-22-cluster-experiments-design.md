# Cluster Experiments Design

## Goal

Let a researcher run an experiment on a Kubernetes cluster from a laptop, with the files as they are now, and find its report in Cloud Storage. This is stage 2 of ADR-0004.

## Context

- `lab experiment` and `runner experiment` both call `commands::experiment` in `crates/runtime/src/commands.rs`. It handles signals and prints the results. Its exit codes are 0 done, 1 wrong setup, 2 failed, 3 cost cap, 4 interrupted, 130 killed (`docs/DATA_CONTRACTS.md`, section 3).
- `ExperimentPlan` in `crates/runtime/src/experiment.rs` loads and checks an experiment, runs it, and writes gadk's report to `experiments/` and a `RunRecord` to `runs/`. `open_output` refuses a URL, because the run record is written as a file. `hash_inputs` hashes every input; `collect_files` skips names that start with `..`. `git_state` calls `git`, which the image does not have.
- `crates/lab/src/main.rs` finds the team folder and has the commands `new`, `validate`, `run`, `serve`, `experiment` and `prompt save`.
- `models.yaml` names keys in `api_key_env` (default `OPENAI_API_KEY` for the `openai` provider), `tools.yaml` in `auth.bearer_env`. Vertex AI uses Google's default credentials and, for a model without `project`, `GOOGLE_CLOUD_PROJECT`.
- gadk 0.6.1: `ReportStore::open` in `crates/gadk-eval-monitor/src/store/mod.rs` accepts `gs://<bucket>[/<prefix>]`, and `gadk-console --reports` reads it. Its Cloud Storage address is a constant in `store/gcs.rs`, and it has no public way to store another file. `GcsOffloader` in `crates/gadk-agentanalytics/src/offload/gcs.rs` already honours `STORAGE_EMULATOR_HOST`.
- `Dockerfile` builds `runner` into a distroless image that runs as user 65532. `.github/workflows/release.yml` publishes the two programs, but no image.
- `scripts/image-test.sh` shows the pattern for tests that need Docker: skipped without it, except in CI, where it is required.

## Scope and Non-Goals

- In: `lab submit`, `lab jobs`, `lab logs`, `lab stop`; `cluster.yaml`; experiment output to `gs://`; a saved copy of the inputs; setup files and a guide for the operator; a published image; a test on a kind cluster; the gadk 0.6.2 change these need.
- Out: queues with priorities, team budgets, schedules, starting jobs from GitHub, one experiment across several pods, saving results while a run is in progress, storage other than Cloud Storage, a web UI, custom controllers.
- Out, in later stages: Helm, Argo CD, Flux (stage 3); Terraform for the bucket and Workload Identity (stage 4).

## Global Constraints

- `AGENTS.md` applies in full. In particular: unknown keys are rejected, files name environment variables and hold no secrets, experiments call tools only at their `test` endpoint, and message content, tool arguments and credentials are never logged.
- Rust edition 2024, `rust-version = "1.95"`; toolchain pinned to 1.100.1 in `mise.toml` and the `Dockerfile`.
- gadk crates come from crates.io, at `0.6.2` once its owner has published it. Until then a feature branch may pin a gadk commit. Only the owner publishes gadk.
- `lab` reaches a cluster only through the `kubectl` program. It never reads kubeconfig files, tokens or Secret values.
- Only built-in Kubernetes resources; no custom resource definitions and nothing specific to GKE except annotations in the guide.
- Kubernetes and `kubectl` 1.28 or later. CI tests the version that kind's pinned node image has.
- Nothing names Argo CD or Flux.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create.

## Requirements

### Files

- R1: `cluster.yaml`, beside `models.yaml`, is read strictly, as in the table under Design. `lab validate` checks it when it exists and still contacts nothing.
- R2: `lab submit` sends exactly the files that the input hash covers, in their places in the team folder. `inputs_sha256` in the run record is the same for a local run and a cluster run of the same files.
- R3: Entries of the agent folder whose name starts with `.` are neither sent nor hashed, so a `.env` file never leaves the laptop. `lab validate`, `lab experiment`, `runner experiment` and `lab submit` refuse, with exit code 1, an experiment whose eval set, agent file or OpenAPI document has such a name or is in such a folder. They check the path as it is written in `set`, `agent` or `spec`: no part of it may start with `.`, except `.` and `..` themselves. `lab submit` also refuses a link that leads to a hidden file or outside the team folder, and an agent file that a link inside the agent folder leads to.
- R4: Files over 1,000,000 bytes in total are refused with exit code 1 before anything is created. The message gives the total, the limit and the five largest files. `lab submit` refuses in the same way any input outside the team folder: an eval set, or an OpenAPI document that `tools.yaml` names. The paths, with 100 bytes more for each file, may also take at most 1,000,000 bytes.

### Submitting and following

- R5: `lab submit <agent> <experiment>` checks the files, then creates one Job and one ConfigMap that the Job owns, so that deleting the Job deletes both. When the ConfigMap cannot be created, or Ctrl-C comes before it is, the Job is deleted again. The Job's annotation `lab/submission` holds a random text, by which `lab submit` knows its own Job when the answer to its creation was lost.
- R6: Every command that contacts a cluster first prints the kubectl context and the namespace to stderr. `--context` chooses another context.
- R7: `lab submit` prints the job's name to stdout, each change of state to stderr, and then the job's output. It exits with the runner's exit code, or 2 when the pod was killed or lost. `--detach` exits 0 once Job and ConfigMap exist.
- R8: Ctrl-C while following ends only `lab`; the job goes on. The message says so and names `lab logs` and `lab stop`. The exit code is 130.
- R9: When the connection breaks, `lab` reconnects and prints no line twice. After 5 minutes without a connection it exits 2, and says that the job goes on.
- R10: When the state is `cannot start` (see States), following ends with exit code 2 and names the cause. `lab submit` then deletes the Job, because it could start later without anyone watching. `lab logs` never deletes a Job. After `--detach`, `lab jobs` shows the cause.
- R11: `lab jobs` lists the jobs that `lab` created in the namespace: name, agent, experiment, who started it, state and age. Who started it is stored only in the cluster: not in the pod, the output, the report, the run record or the saved inputs.
- R12: `lab logs <job>` prints a job's output and follows it until it ends, with the exit code of R7.
- R13: `lab stop <job>` deletes the Job, follows its output to the end and exits with the runner's exit code, normally 4. The partial report is stored, also when `lab` is ended meanwhile. A job whose container never started is deleted with exit code 0 and a note that nothing ran; the last status after the delete decides this, not the one before it. A finished job is left alone, with exit code 1.

### The job

- R14: The Job runs `runner experiment` in one pod and never retries: `backoffLimit: 0`, `restartPolicy: Never`.
- R15: The pod gets only the keys that the experiment's models (variants, judge, simulator and fallbacks) and its agents' tools name, each as a reference to the Secret.
- R16: The pod runs as a non-root user, with a read-only root file system, all capabilities dropped, no privilege escalation, the `RuntimeDefault` seccomp profile, no Kubernetes token, and CPU and memory limits.
- R17: `runner experiment --time-limit <seconds>` stops the experiment as a first signal does: a partial report and exit code 4. The time counts from the start of the program, so waiting for room does not use it up. A signal that comes while the files are still loading is not lost: no model call is made, the report has every run as `interrupted`, and the exit code is 4.
- R18: Finished Jobs, with their ConfigMaps, are removed after 24 hours. Files in the bucket stay.

### Output

- R19: `--out` accepts `gs://<bucket>[/<prefix>]` as well as a folder. The bucket gets `experiments/<report>.json` and `runs/<report>.json`, in the same format as in a folder.
- R20: With a `gs://` output, the inputs are stored under `inputs/` before the first model call, with retries for up to 30 seconds. If that fails, the experiment ends with exit code 1 and no model call has been made. The run record names the file in `inputs`, which is `null` for a folder.
- R21: Storing the report and the run record is retried, as a pair, for up to 30 seconds in total, requests in progress included. It needs only the permission to create objects. When it fails for good, the exit code is 2, and the message says what may be missing, the report or only its run record, and which names to look for in the bucket. (Changed on 2026-12-23, during the work: the message was to say what is missing, but the runner often cannot know whether an upload without an answer was stored.)
- R22: The run record has the Git commit and state of the laptop's checkout.

### Setup and release

- R23: `kubectl apply -k deploy/experiments` creates the namespace `experiments`, which enforces the `restricted` Pod Security level, the job's service account, the researcher role, the quota, and a network policy that denies all incoming connections and leaves outgoing ones open. A Kustomize overlay that sets only `namespace` makes the same for another team. The guide says what the operator adds: the Secret, the role binding, the bucket and the Google sign-in.
- R24: A researcher with that role can use every command of this spec, and cannot read Secrets, start a shell in a pod or change the quota, role or service account.
- R25: The quota allows 10 unfinished pods and 200 Jobs, finished ones included until they are removed. When the Job quota is full, `lab submit` says so. Jobs beyond the pod quota wait and start by themselves.
- R26: The release workflow publishes the image for `linux/amd64` to `ghcr.io/sirhco/gadk-ml-platform/runner`, with provenance, and gives its digest in the release notes.

### gadk 0.6.2

- R27: `ReportStore::open` honours `STORAGE_EMULATOR_HOST` as `GcsOffloader` does: that host, plain HTTP for a bare host, no credentials.
- R28: `ReportStore` has a public method that stores a JSON file unless it exists, in a bucket and in a folder: `pub async fn put_file(&self, path: &str, json: &str) -> Result<bool, MonitorError>`. `path` is relative to the store, with `/` between its parts; an empty part, `.`, `..` or a `\` is an error. `false` means that the name is taken (HTTP 412); any other refusal, 403 included, is an error.

## Design

### `cluster.yaml`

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

### Units

| Unit | What it does | Depends on |
|---|---|---|
| `runtime::config::ClusterFile` | Reads `cluster.yaml` strictly | the existing YAML reader |
| `runtime::experiment` | Lists the inputs with their places in the team folder, names the environment variables the experiment needs, and gives the hash | `AgentBundle`, `Team` |
| `runtime::output` (new) | Where reports, run records and inputs go: a folder or a bucket. Takes over `open_output` and the writing of the run record. | `ReportStore` |
| `lab::kubectl` (new) | Runs `kubectl` with a context and namespace, sends manifests on stdin, reads JSON | the `kubectl` program |
| `lab::job` (new) | Pure functions: inputs and `cluster.yaml` to Job and ConfigMap; a pod, its events and its Job to a state | `serde_json` |
| `lab::cluster` (new) | The four commands, and following a job | `lab::kubectl`, `lab::job` |
| `deploy/experiments/` | The operator's Kubernetes files, with a `kustomization.yaml` | none |
| `docs/CLUSTER.md` | Setup, permissions, Workload Identity, other clusters, removal | none |
| `scripts/cluster-test.sh` | The test on kind, run by `task test:cluster` | Docker, kind, kubectl |

Keeping `lab::job` free of input and output lets tests check manifests and states without a cluster.

### Sending the files

`lab` copies the inputs into a temporary folder with the same layout and loads the `ExperimentPlan` from the copy. That proves the copy is complete, and that the pod will read what was checked. ConfigMap keys cannot contain `/`, so the keys are `f0`, `f1` and so on, in `binaryData`, and the Job's volume maps each to its path. The volume is mounted read-only at `/team`.

`lab` uses `kubectl create`, not `apply`, which would copy the whole ConfigMap into an annotation with a lower size limit. It creates the Job first, because the ConfigMap's owner reference needs the Job's UID. The pod waits until its ConfigMap exists.

### The Job

- Name: `<agent>-<experiment>-<6 random characters>`, lowercase, other characters replaced by `-`, the first part cut to keep it within 63.
- The ConfigMap's owner reference leaves `blockOwnerDeletion` unset, which would need more permissions.
- Label `app.kubernetes.io/managed-by: lab`; annotations for the full agent name, the experiment name and the user name from `kubectl auth whoami`. The user name is for people: whoever creates the Job could change it, so the cluster's audit log is the proof. It is not passed to the pod. Without an answer from `whoami` it is `unknown`, and the job starts anyway.
- Command: `runner experiment --agent /team/agents/<agent> --models /team/models.yaml --tools /team/tools.yaml --name <experiment> --out <reports> --time-limit <seconds> [--git-commit <sha> --git-dirty <bool>]`. The two Git options replace the call to `git`.
- `terminationGracePeriodSeconds: 60`: 10 for the runs in progress, 30 for storing, the rest for telemetry.
- The pod's `activeDeadlineSeconds` is the time limit plus 600, for a runner that hangs. It counts from before the image is pulled, hence the margin. A Job's own deadline would also count the time spent waiting for room.
- `ttlSecondsAfterFinished: 86400`.

### States

The first row that applies counts.

| State | Decided by |
|---|---|
| `done`, `failed`, `over budget`, `stopped` | The container ended with 0, with 1 or 2, with 3, with 4 |
| `lost` | The container ended in any other way (killed for its memory: `OOMKilled`), the pod passed its deadline or was evicted without an exit code, or the Job has failed and its pod is gone |
| `stopping` | The Job or the pod is being deleted |
| `running` | The container runs |
| `cannot start` | A start problem, below, and at least 2 minutes on the clock |
| `waiting for room` | No pod, and the Job's latest `FailedCreate` event says `exceeded quota` |
| `waiting for a node` | The pod's condition `PodScheduled` is not true. A cluster may be adding a node, so this never counts as a failure. |
| `starting` | Anything else |

A start problem is one of these:

- The container waits with `CreateContainerConfigError`, `CreateContainerError`, `ErrImagePull`, `ImagePullBackOff` or `InvalidImageName`.
- The container waits with `ContainerCreating`, and the pod's latest event among `FailedMount`, `Pulling`, `Pulled` and `Created` is `FailedMount`. An old `FailedMount` is normal: the pod can exist before its ConfigMap.
- There is no pod, and the Job's latest `FailedCreate` event has a cause other than the quota.

The clock is the time since `PodScheduled` became true. Without a pod, it is the time since the Job was created or since its last quota event, whichever is later. `lab::job` gets the current time as an argument, so `lab jobs`, which looks only once, and `lab submit` give the same answer. The 2 minutes let a registry recover.

### Following

`lab` reads the Job, its pod and both their events every two seconds until the container runs. Then it follows `kubectl logs --timestamps`. After a break it asks again from the last time it saw and drops the lines it already printed. It removes the timestamps before printing. The end of the output does not mean the end of the run; only the container's status does.

The exit code comes from `kubectl get pod --watch -o json`, started before the output is followed and, in `lab stop`, before the Job is deleted. A deleted pod disappears right after its last status, too fast for asking every two seconds, but the watch delivers that status.

Kubernetes ends every watch after 30 to 60 minutes, and `kubectl` does not start it again. `lab` therefore restarts it each time it ends, until it has seen the container's final status or the pod is gone, and then ends it itself. A pod that was not deleted keeps its status, so only a deletion during such a gap is missed. Then `lab` exits 2 and says that the result is unknown and where reports are.

`lab stop` uses `kubectl delete job --cascade=foreground --wait=false`. The Job then stays, as `stopping`, until its pod is gone, so `lab jobs` and `lab logs` still find it.

Kubernetes joins a container's stdout and stderr. `lab` prints a line that is a JSON object with `timestamp` and `level` to stderr and everything else to stdout. The runner's notes therefore go to stdout, unlike in a local run; the contract says so.

### The researcher role

| Resource | Verbs |
|---|---|
| `jobs` (`batch`) | `create`, `get`, `list`, `delete` |
| `configmaps` | `create` |
| `pods` | `get`, `list`, `watch` |
| `pods/log` | `get` |
| `events` | `list` |

### Output

`runtime::output` writes to a folder as today, including the write test before the run. For a bucket, storing the inputs is that test. It is also the pod's first request to Google, and on GKE the sign-in needs a few seconds in a new pod, hence the retries. Each attempt uses a new random name, and the run record names the one that succeeded: after a lost answer, the old name would count as taken.

The inputs are one JSON file: `inputs/<experiment>-<time>-<8 random characters>.json`, with each name the hash uses and its content as text, or as base64 when it is not UTF-8. `docs/DATA_CONTRACTS.md` describes how to get a file back and how to recompute the hash. The copy holds prompts and eval sets, so whoever can read reports can read those too; the guide says so.

The job may create objects but not replace or delete them, and Cloud Storage can answer a taken name with 403 instead of 412. Each retry therefore waits, for 1, 2, 4 and then 8 seconds, and stores report and run record again under a new time, which gives both a new name. This also covers a run record that fails after its report was stored. If an answer was lost, this can store the same report a few times, which is better than losing it.

### Errors

- `kubectl` missing, not signed in, or not allowed: exit code 1, with `kubectl`'s own message.
- A Job over its quota: exit code 1, and the advice to wait or ask the operator.
- A node that crashes, or a pod killed for its memory: `lab` names the reason. The results are lost and the model calls are paid for; only the inputs are in the bucket.

### Documentation and checks that change

- `docs/DATA_CONTRACTS.md`: `cluster.yaml`, `gs://` output, inputs, the run record's new key, hidden files and the hash, exit codes of the new commands.
- `lab new` writes no `cluster.yaml`: its values come from the operator, and an agent works without it. The guide and `examples/team` have one to copy.
- `docs/ARCHITECTURE.md`, `docs/RUNBOOK.md` (a stuck, failed or lost job), `README.md`, `examples/team/cluster.yaml`, a fuzz seed for `cluster.yaml`.
- `AGENTS.md`: an agent may use `lab submit` alone only with `fake` models on a cluster it created for a test. Anything else needs a person's approval. `test:cluster` joins the standard task names, with `scripts/verify-handoff.sh`.
- `.github/workflows/ci.yml` gets the job `Cluster Test`, and `.github/ruleset.json` its name. It runs beside the later jobs, so CI does not take longer than its slowest path.
- `mise.toml` pins kind and kubectl; the kind node image is pinned by digest. The test pushes the runner image to a registry container connected to kind, so that `cluster.yaml` can name it by digest.
- `release.yml` gets `packages: write`. The guide says that the package must be public, or that the operator adds a pull secret to the job's service account.

### Order of work

1. gadk 0.6.2: R27 and R28. The owner publishes it.
2. The runner's side: R3, R17, R19 to R22.
3. `cluster.yaml` and `lab`: R1, R2, R4 to R16, R18.
4. Setup files, kind test, guide and image: R23 to R26.

## Acceptance Criteria

- R1 → config tests: each key, defaults, bounds, an unknown key, an image without a digest and a forbidden `env` name; `lab validate` reports a broken `cluster.yaml`.
- R2 → the kind test compares `inputs_sha256` of a local run and a cluster run of `examples/team`.
- R3 → a test with a `.env` file in the agent folder finds it in neither the ConfigMap nor the hash; a hidden eval set, agent file and OpenAPI document each exit 1 with all four commands.
- R4 → `lab` tests with a stand-in `kubectl` see no call when the files are too large, or when the eval set or an OpenAPI document is outside the team folder.
- R5 → the kind test finds the owner reference, and no ConfigMap after the Job is deleted; a stand-in `kubectl` that refuses the ConfigMap sees the Job deleted, and so does one that is interrupted before it.
- R6 → `lab` tests check the first stderr line and that `--context` reaches every `kubectl` call.
- R7 → the kind test runs `offline`, sees the summary and exits 0; a run over its cost cap exits 3; `--detach` exits 0 with only the job's name on stdout; a stand-in `kubectl` that reports `OOMKilled` gives 2.
- R8 → a test sends SIGINT to a following `lab`: exit code 130, and no deletion.
- R9 → a stand-in `kubectl` that breaks off mid-output: every line appears once; one that stays away: exit code 2 after the limit, shortened for the test. One whose watch ends mid-run and whose output ends early: `lab` restarts both and still gets the exit code.
- R10 → kind tests with a missing key and an unknown image: exit code 2, the cause, no Job left; with `lab logs` the Job stays. `lab::job` tests: the same reasons for under 2 minutes are `starting`, and so is an early `FailedMount` followed by an image pull of 3 minutes.
- R11 → the kind test lists a running and a finished job; `lab::job` tests cover every state in the table; the user name is in neither the pod's manifest nor any file in the stand-in bucket.
- R12 → the kind test follows a detached job with `lab logs`.
- R13 → the kind test stops a job with slow `fake` replies and gets exit code 4 and finds a partial report with `interrupted: true`; stopping a waiting job exits 0 and a finished one 1. While it stops, `lab jobs` shows `stopping`. A `lab submit` that follows the stopped job exits 4 too.
- R14 → manifest test; the kind test sees one pod after a failed run.
- R15 → manifest test with several models and tools: exactly the named keys, none of an unused model.
- R16 → manifest test; the namespace enforces the `restricted` Pod Security level, so the kind test fails otherwise.
- R17 → a process test with slow `fake` replies and a short limit: exit code 4 and a stored partial report. A SIGTERM during loading: exit code 4 and no `fake` call.
- R18 → manifest test for 86400; the kind test sets a short time on one Job and sees it and its ConfigMap go.
- R19 → a test against a stand-in bucket reads back both files and compares them with a folder run, except for times, names and `inputs`.
- R20 → a stand-in bucket that fails twice: the run goes on. One that always refuses: exit code 1 and no `fake` call; otherwise the inputs give the recorded hash.
- R21 → stand-in buckets that fail twice, answer 403 for a taken name, and always fail: stored; stored under a new name; exit code 2 and a message with the names to look for. One that loses the answer to the run record's upload: a second pair is stored, exit code 0.
- R22 → a process test with both options finds them in the run record.
- R23 → the kind test applies the folder, through an overlay with another namespace, and nothing else but what the guide lists. A pod that breaks the `restricted` level is refused.
- R24 → the kind test runs every command as a researcher, and `kubectl auth can-i` denies the rest.
- R25 → the kind test, with the quota lowered, sees one job wait and then run, and one refused.
- R26 → `scripts/image-test.sh` passes on the image before it is pushed; the first release shows the digest.
- R27, R28 → gadk tests against a local HTTP server, and for a folder.
- All → `task ci`, `task test:cluster` and `task verify-handoff` pass locally and on GitHub.
- Before stage 2 is called finished: one manual run on GKE with Workload Identity and a real bucket, with the owner's approval.

## Risks

- **Everyone who can create Jobs in a namespace can use its keys.** Kubernetes works that way. The guide asks for one namespace per team, with keys and spending limits of its own.
- **Cloud Storage and its stand-in differ**, above all in permissions. The manual run on GKE checks the create-only role.
- **After a slot frees up, Kubernetes may take minutes to start a waiting job**, because it retries with growing pauses. `lab` shows that the job is waiting.
- **A lost pod loses paid results.** Accepted for now; one experiment's cost is capped.
- **`lab` and the image can have different versions.** The image is pinned in `cluster.yaml`, and the run record has the runner's version. An image older than stage 2 fails at once with an unknown option.
- **Kubernetes can, rarely, start a program twice** even without retries. The second run would cost up to `max_cost_usd` again.
- **The kind test makes CI slower and can be flaky.** It waits for conditions rather than fixed times, and runs as its own job.
