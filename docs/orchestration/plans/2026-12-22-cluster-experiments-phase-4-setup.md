# Cluster Experiments, Phase 4: Setup and Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give operators the files and guide to set up a team, prove everything on a kind cluster in CI, and publish the image.

**Architecture:** `deploy/experiments` is a plain Kustomize folder. `scripts/cluster-test.sh` creates a cluster of its own, follows the guide's steps for two teams and runs every command as a researcher, with scenarios side by side. The release workflow pushes the image it has tested.

**Tech Stack:** Kustomize (in `kubectl`), kind 0.33.0 with Kubernetes 1.37.0, bash, GitHub Actions, ghcr.io.

**Phases:** this is phase 4 of 4 for `docs/orchestration/specs/2026-12-22-cluster-experiments-design.md`. It needs phases 2 and 3.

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

Also: work on branch `feat/cluster-experiments`. Run commands through `mise exec --` or an activated mise. Run `kubectl` only with the kubeconfig that the test makes, never with the user's. Remove only containers, images and clusters that the test made. Do not push or tag.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R23: setup files and guide | Task 1, Task 3 |
| R24: the researcher role | Task 1, Task 2 (proof) |
| R25: the quota | Task 1, Task 2 (proof) |
| R26: the image | Task 4 |
| R2, R5, R7, R10 to R14, R16, R18: proof on a cluster | Task 2 |

The other requirements belong to phases 1 to 3.

---

### Task 1: The operator's files

**Implements:** R23, R24, R25

**Files:**
- Create: `deploy/experiments/kustomization.yaml`, `namespace.yaml`, `service-account.yaml`, `role.yaml`, `quota.yaml`, `network-policy.yaml`
- Modify: `mise.toml` — `kind`, `kubectl`

**Interfaces:**
- Consumes: the names in `ClusterFile`'s defaults (phase 3): service account `experiment`.
- Produces: `kubectl apply -k deploy/experiments`; the Role `researcher`; the ResourceQuota `experiments`.

- [ ] **Step 1: Pin the tools.** In `mise.toml`:

```toml
kind = "0.33.0"
kubectl = "1.38.0"
```

Run: `mise install`

- [ ] **Step 2: Write the files**

`deploy/experiments/kustomization.yaml`:

```yaml
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
namespace: experiments
resources:
  - namespace.yaml
  - service-account.yaml
  - role.yaml
  - quota.yaml
  - network-policy.yaml
```

`deploy/experiments/namespace.yaml`:

```yaml
apiVersion: v1
kind: Namespace
metadata:
  name: experiments
  labels:
    pod-security.kubernetes.io/enforce: restricted
```

`deploy/experiments/service-account.yaml`:

```yaml
apiVersion: v1
kind: ServiceAccount
metadata:
  name: experiment
automountServiceAccountToken: false
```

`deploy/experiments/role.yaml`:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: researcher
rules:
  - apiGroups: [batch]
    resources: [jobs]
    verbs: [create, get, list, delete]
  - apiGroups: [""]
    resources: [configmaps]
    verbs: [create]
  - apiGroups: [""]
    resources: [pods]
    verbs: [get, list, watch]
  - apiGroups: [""]
    resources: [pods/log]
    verbs: [get]
  - apiGroups: [""]
    resources: [events]
    verbs: [list]
```

`deploy/experiments/quota.yaml`:

```yaml
apiVersion: v1
kind: ResourceQuota
metadata:
  name: experiments
spec:
  hard:
    # Unfinished pods. Jobs beyond that wait.
    pods: "10"
    # Finished jobs count until they are removed after a day.
    count/jobs.batch: "200"
```

`deploy/experiments/network-policy.yaml`:

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: no-incoming
spec:
  podSelector: {}
  policyTypes: [Ingress]
```

- [ ] **Step 3: Check that an overlay renames everything**

```bash
o=$(mktemp -d) && cp -R deploy/experiments "$o/base" && mkdir "$o/team-a"
printf 'namespace: team-a\nresources: [../base]\n' > "$o/team-a/kustomization.yaml"
kubectl kustomize "$o/team-a" | grep -E '^kind|namespace: |name: '
```

Expected: a Namespace named `team-a`, five other objects with `namespace: team-a`, and no `namespace: experiments`.

- [ ] **Step 4: Commit**

```bash
git add deploy mise.toml && git commit -m "feat(deploy): a namespace for experiments"
```

---

### Task 2: The test on a cluster

**Implements:** the acceptance criteria of R2, R5, R7, R10 to R14, R16, R18, R23 to R25

**Files:**
- Create: `scripts/cluster-test.sh` (executable)
- Modify: `Taskfile.yml` — `test:cluster`
- Modify: `.github/workflows/ci.yml` — job `ClusterTest`
- Modify: `.github/ruleset.json` — `Cluster Test`
- Modify: `scripts/verify-handoff.sh` — `REQUIRED_FILES`, `required`
- Modify: `AGENTS.md` — sections 1, 3 and 5

**Interfaces:**
- Consumes: `deploy/experiments` (Task 1); `lab submit|jobs|logs|stop` with the exit codes of phase 3; `examples/team`; the `Dockerfile`.
- Produces: `task test:cluster`; `IMAGE=<image> scripts/cluster-test.sh` tests an image already built.

- [ ] **Step 1: Write the test.** `scripts/cluster-test.sh`:

```bash
#!/usr/bin/env bash
# Runs experiments on a kind cluster of its own, with a stand-in for Cloud Storage and signed in as a
# researcher. Set IMAGE to test a runner image already built. It never uses another cluster: the
# kubeconfig is in a temporary folder.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker info >/dev/null 2>&1; then
  if [ -n "${CI:-}" ]; then
    echo "cluster test: Docker is required in CI" >&2
    exit 1
  fi
  echo "cluster test: skipped, Docker is not available"
  exit 0
fi

node=kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5
registry=registry:3@sha256:5632e29d4a6e320ed59c1a137df0eb5180f5902d27f737f7ff0e337b5c4efa04
gcs=fsouza/fake-gcs-server:1.56.1@sha256:797ce226d62f947c009dc40246b30cfb456b8473d8241407f9d6f2c04e4d69ef

name="lab-test-$$"
work=$(mktemp -d)
export KUBECONFIG="$work/kubeconfig"
built=
cleanup() {
  kind delete cluster --name "$name" >/dev/null 2>&1 || true
  docker rm --force --volumes "$name-registry" >/dev/null 2>&1 || true
  [ -z "$built" ] || docker image rm "$built" >/dev/null 2>&1 || true
  rm -rf "${work:?}"
}
trap cleanup EXIT
fail() {
  echo "cluster test: $1" >&2
  exit 1
}
# Waits for background jobs; `wait` alone would hide that one failed.
join() {
  local pid bad=0
  for pid in "$@"; do wait "$pid" || bad=1; done
  [ "$bad" = 0 ] || fail "a step failed, see above"
}

# 1. Cluster, registry, image and lab, side by side.
mkdir "$work/bin"
prepare_image() {
  if [ -z "${IMAGE:-}" ]; then
    docker build --quiet --load --tag "$name:latest" . >/dev/null
  fi
  docker run --detach --name "$name-registry" --publish 127.0.0.1::5000 "$registry" >/dev/null
  local host
  host=$(docker port "$name-registry" 5000/tcp | head -n 1)
  host=localhost:${host##*:}
  docker tag "${IMAGE:-$name:latest}" "$host/runner:test"
  for _ in $(seq 60); do
    curl --silent --fail "http://$host/v2/" >/dev/null && break
    sleep 0.5
  done
  docker push --quiet "$host/runner:test" >/dev/null
  docker image inspect "$host/runner:test" --format '{{range .RepoDigests}}{{println .}}{{end}}' |
    sed -n "s|^$host/runner@||p" >"$work/digest"
  docker image rm "$host/runner:test" >/dev/null
  [ -s "$work/digest" ] || fail "the pushed image has no digest"
}
prepare_lab() {
  cargo build --quiet --locked --package lab --message-format json-render-diagnostics |
    jq -r 'select(.executable != null and .target.name == "lab") | .executable' >"$work/lab-path"
  cp "$(cat "$work/lab-path")" "$work/bin/lab"
}
[ -n "${IMAGE:-}" ] || built="$name:latest"
kind create cluster --name "$name" --image "$node" --wait 120s >"$work/kind.log" 2>&1 &
cluster_pid=$!
prepare_image &
image_pid=$!
prepare_lab &
lab_pid=$!
join "$cluster_pid" "$image_pid" "$lab_pid"
export PATH="$work/bin:$PATH"
admin=(kubectl --context "kind-$name")
docker network connect kind "$name-registry"
docker exec "$name-control-plane" sh -c "mkdir -p /etc/containerd/certs.d/registry.test:5000 &&
  printf '[host.\"http://%s:5000\"]\n' '$name-registry' >/etc/containerd/certs.d/registry.test:5000/hosts.toml"

# 2. What the guide tells the operator to do, for two teams, each through an overlay.
for team in team-a team-b; do
  mkdir -p "$work/overlays/$team"
  cp -R deploy/experiments "$work/overlays/base-$team"
  printf 'namespace: %s\nresources: [../base-%s]\n' "$team" "$team" >"$work/overlays/$team/kustomization.yaml"
  "${admin[@]}" apply -k "$work/overlays/$team" >/dev/null
  "${admin[@]}" --namespace "$team" create secret generic experiment-keys --from-literal=UNUSED_KEY=unused >/dev/null
  "${admin[@]}" --namespace "$team" create rolebinding researchers --role=researcher \
    --serviceaccount=default:ada-lovelace >/dev/null
done
"${admin[@]}" --namespace team-b patch resourcequota experiments --type merge \
  --patch '{"spec":{"hard":{"pods":"1","count/jobs.batch":"2"}}}' >/dev/null
"${admin[@]}" --namespace default create serviceaccount ada-lovelace >/dev/null
kubectl config set-credentials ada --token="$("${admin[@]}" --namespace default create token ada-lovelace --duration 1h)" >/dev/null
kubectl config set-context researcher --cluster="kind-$name" --user=ada >/dev/null
kubectl config use-context researcher >/dev/null

"${admin[@]}" apply -f - >/dev/null <<EOF
apiVersion: v1
kind: Namespace
metadata: { name: storage }
---
apiVersion: v1
kind: Pod
metadata: { name: gcs, namespace: storage, labels: { app: gcs } }
spec:
  containers:
    - name: gcs
      image: $gcs
      args: [-scheme=http, -port=4443, -backend=memory]
      readinessProbe: { httpGet: { path: /_internal/healthcheck, port: 4443 }, periodSeconds: 1 }
---
apiVersion: v1
kind: Service
metadata: { name: gcs, namespace: storage }
spec: { selector: { app: gcs }, ports: [{ port: 4443 }] }
EOF
"${admin[@]}" --namespace storage wait --for=condition=Ready pod/gcs --timeout=120s >/dev/null
storage=/api/v1/namespaces/storage/services/gcs:4443/proxy
echo '{"name":"evals"}' >"$work/bucket.json"
"${admin[@]}" create --raw "$storage/storage/v1/b?project=test" -f "$work/bucket.json" >/dev/null
# The names in a folder of the bucket, and one object by its name.
objects() {
  "${admin[@]}" get --raw "$storage/storage/v1/b/evals/o?prefix=$1" | jq -r '.items[]?.name'
}
object() {
  "${admin[@]}" get --raw "$storage/storage/v1/b/evals/o/${1//\//%2F}?alt=media"
}

# 3. A team folder. Each team has its own place in the bucket.
team_folder() { # <namespace>
  local dir="$work/$1"
  cp -R examples/team "$dir"
  cat >"$dir/cluster.yaml" <<EOF
namespace: $1
image: registry.test:5000/runner@$(cat "$work/digest")
reports: gs://evals/$1
cpu: 100m
memory: 128Mi
env: { STORAGE_EMULATOR_HOST: "gcs.storage:4443" }
EOF
  cat >>"$dir/models.yaml" <<'EOF'
  slow:
    provider: fake
    model: slow
    price: { input: 1, output: 1 }
    replies: [{ text: Shipped., delay_ms: 20000 }]
  needs-key:
    provider: openai
    model: m
    base_url: http://127.0.0.1:9/v1
    api_key_env: MISSING_KEY
    price: { input: 1, output: 1 }
EOF
  local experiments="$dir/agents/support-bot/experiments"
  sed 's/^max_cost_usd: 1$/max_cost_usd: 0.0000001/' "$experiments/offline.yaml" >"$experiments/budget.yaml"
  cat >"$experiments/slow.yaml" <<'EOF'
set: ../evals/smoke.yaml
runs: 20
max_cost_usd: 1
judge: slow
variants: [{ name: a, model: slow }, { name: b, model: slow }]
EOF
  sed 's/model: slow }\]/model: needs-key }]/; s/^runs: 20$/runs: 1/' "$experiments/slow.yaml" >"$experiments/no-key.yaml"
}
team_folder team-a
team_folder team-b
cp -R "$work/team-a" "$work/no-image"
sed -i.bak 's|5000/runner@|5000/missing@|' "$work/no-image/cluster.yaml"

# Runs lab in a team folder and checks its exit code. Its output is in $work/<name>.out and .err.
expect() { # <exit code> <name> <folder> <arguments>
  local want=$1 name=$2 dir=$3 code=0
  shift 3
  (cd "$work/$dir" && lab "$@") >"$work/$name.out" 2>"$work/$name.err" || code=$?
  if [ "$code" != "$want" ]; then
    cat "$work/$name.out" "$work/$name.err" >&2
    fail "$name: exit code $code, not $want"
  fi
}
contains() { # <file> <text>
  grep -qF -- "$2" "$work/$1" || { cat "$work/$1" >&2; fail "$1 lacks: $2"; }
}
until_true() { # <what> <command>
  local what=$1
  shift
  for _ in $(seq 120); do
    if "$@" >/dev/null 2>&1; then return; fi
    sleep 1
  done
  fail "waited too long: $what"
}
state_is() { # <folder> <job> <state>
  (cd "$work/$1" && lab jobs 2>/dev/null) | grep -F -- "$2" | grep -qF -- "$3"
}
missing() { # <namespace> <kind/name>
  [ -z "$("${admin[@]}" --namespace "$1" get "$2" --ignore-not-found --output name)" ]
}

# 4. The scenarios, side by side.
follows_to_the_end() {
  expect 0 offline team-a submit support-bot offline
  contains offline.out "report: gs://evals/team-a/experiments/offline-"
  local job record inputs
  job=$(head -n 1 "$work/offline.out")
  [ "$("${admin[@]}" --namespace team-a get configmap "$job" --output 'jsonpath={.metadata.ownerReferences[0].name}')" = "$job" ] ||
    fail "the ConfigMap has no owner"
  expect 0 logs team-a logs "$job"
  contains logs.out "report: gs://"
  state_is team-a "$job" "done" || fail "lab jobs does not show the finished job"
  expect 1 stop-finished team-a stop "$job"
  # The same files give the same hash as here.
  (cd "$work/team-a" && lab experiment support-bot offline --out "$work/local") >/dev/null 2>&1
  record=$(objects team-a/runs/offline- | head -n 1)
  object "$record" >"$work/record.json"
  [ "$(jq -r .inputs_sha256 "$work/record.json")" = "$(jq -r .inputs_sha256 "$work"/local/runs/*.json)" ] ||
    fail "the hash differs from a local run"
  inputs=$(jq -r .inputs "$work/record.json")
  object "team-a/inputs/$inputs" | jq -j '.files["agent/agent.yaml"].text' |
    cmp - "$work/team-a/agents/support-bot/agent.yaml" || fail "the saved inputs differ"
  # The files go with the job, which goes by itself.
  "${admin[@]}" --namespace team-a patch job "$job" --type merge --patch '{"spec":{"ttlSecondsAfterFinished":1}}' >/dev/null
  until_true "the job is removed" missing team-a "job/$job"
  until_true "its files are removed" missing team-a "configmap/$job"
}
stops_at_its_budget() {
  expect 3 budget team-a submit support-bot budget
  local job
  job=$(head -n 1 "$work/budget.out")
  [ "$("${admin[@]}" --namespace team-a get pods --selector "batch.kubernetes.io/job-name=$job" --output name | wc -l | tr -d ' ')" = 1 ] ||
    fail "a job that failed has more than one pod"
}
stops_when_told() {
  local job follower stopper
  # The one who submitted the job sees it stop too.
  expect 4 slow team-a submit support-bot slow &
  follower=$!
  until_true "the job has output" grep -q "at most" "$work/slow.out"
  job=$(head -n 1 "$work/slow.out")
  state_is team-a "$job" running || fail "lab jobs does not show the running job"
  expect 4 slow-stop team-a stop "$job" &
  stopper=$!
  until_true "the job is stopping" state_is team-a "$job" stopping
  join "$follower" "$stopper"
  contains slow-stop.out "report: gs://"
  object "$(objects team-a/runs/slow- | head -n 1)" | jq -e '.interrupted == true' >/dev/null ||
    fail "the report of a stopped job is not marked"
}
cannot_start() { # <name> <folder> <experiment> <cause>
  expect 0 "$1-detached" "$2" submit support-bot "$3" --detach
  local job logs
  job=$(cat "$work/$1-detached.out")
  expect 2 "$1-logs" "$2" logs "$job" &
  logs=$!
  expect 2 "$1" "$2" submit support-bot "$3"
  contains "$1.err" "cannot start"
  contains "$1.err" "$4"
  until_true "$1: the job is removed" missing team-a "job/$(head -n 1 "$work/$1.out")"
  join "$logs"
  state_is "$2" "$job" "cannot start" || fail "$1: lab logs removed the job"
  expect 0 "$1-stop" "$2" stop "$job"
  contains "$1-stop.err" "nothing ran"
}
waits_for_room() {
  expect 0 first team-b submit support-bot slow --detach
  [ "$(wc -l <"$work/first.out" | tr -d ' ')" = 1 ] || fail "--detach prints more than the name"
  until_true "the first job runs" state_is team-b "$(cat "$work/first.out")" running
  expect 0 second team-b submit support-bot offline &
  local second=$!
  until_true "the second waits" grep -q "waiting for room" "$work/second.err"
  expect 1 third team-b submit support-bot offline
  contains third.err "ask the operator"
  expect 4 first-stop team-b stop "$(cat "$work/first.out")"
  join "$second"
  contains second.err "state: done"
}
permissions() {
  local answer
  for denied in "get secrets" "create pods/exec" "update resourcequotas" "update roles" "create rolebindings" "update serviceaccounts" "create pods"; do
    # shellcheck disable=SC2086 # two words
    answer=$(kubectl --context researcher --namespace team-a auth can-i $denied || true)
    [ "$answer" = no ] || fail "a researcher can $denied"
  done
  if "${admin[@]}" --namespace team-a run root --image=busybox >"$work/root.log" 2>&1; then
    fail "the namespace takes a pod that breaks the restricted level"
  fi
  contains root.log 'violates PodSecurity "restricted'
}
pids=()
follows_to_the_end & pids+=($!)
stops_at_its_budget & pids+=($!)
stops_when_told & pids+=($!)
cannot_start key team-a no-key MISSING_KEY & pids+=($!)
cannot_start image no-image offline missing & pids+=($!)
waits_for_room & pids+=($!)
permissions & pids+=($!)
join "${pids[@]}"

# 5. Who ran it is nowhere in the bucket.
for path in $(objects ""); do
  if object "$path" | grep -q ada-lovelace; then fail "$path names the user"; fi
done
echo "cluster test: ok"
```

- [ ] **Step 2: Run it**

```bash
chmod +x scripts/cluster-test.sh && shellcheck scripts/cluster-test.sh && time scripts/cluster-test.sh
```

Expected: `cluster test: ok` in under five minutes with a built image; two of them are the time a start problem must last. A trial of phases 1 to 3 passed this script in 2 minutes 40 seconds on 2026-12-22. If a scenario fails, its output is printed. Fix the program, not the scenario, unless the scenario contradicts the spec. Then check that nothing is left: `kind get clusters` and `docker ps` show no `lab-test-`.

- [ ] **Step 3: Show that it can fail.** In a scratch copy, remove `watch` from the verbs of `pods` in `role.yaml`, and in another set `"readOnlyRootFilesystem": false` and drop `capabilities` in `job.rs`. The first run must fail in `follows_to_the_end`, the second because the namespace refuses the pod. Run both side by side, then discard the copies.

- [ ] **Step 4: Add the task and the CI job.** In `Taskfile.yml`, after `test:race`:

```yaml
  test:cluster:
    desc: Run experiments on a kind cluster made for the test, when Docker is available
    cmds:
      - ./scripts/cluster-test.sh
```

It is not part of `task ci`, which must stay quick on a laptop. In `ci.yml`, after `UnitAndIntegrationTests`:

```yaml
  ClusterTest:
    name: Cluster Test
    needs: QualityAndLint
    runs-on: ubuntu-latest
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v7
      - uses: jdx/mise-action@v5
      - uses: actions/cache@v6
        with:
          path: |
            ~/.cargo/registry
            ~/.cargo/git
            target
          key: cluster-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
          restore-keys: cluster-${{ runner.os }}-
      - run: task test:cluster
```

In `.github/ruleset.json` add `{ "context": "Cluster Test" }` after `Unit, Integration & Race Tests`. The ruleset is applied by a person, later.

- [ ] **Step 5: Governance.** In `scripts/verify-handoff.sh`, add `scripts/cluster-test.sh`, `deploy/experiments/kustomization.yaml`, `examples/team/cluster.yaml` and `docs/adr/0005-argo-cd-or-flux.md` to `REQUIRED_FILES`, and `test:cluster` to `required`. In `AGENTS.md`:

- Section 1, in the code block: `task test:cluster     # experiments on a kind cluster of its own; needs Docker`
- Section 3, row "A task in `Taskfile.yml`": `test:cluster` after `test:race`. New row: "`cluster.yaml`, the job or the researcher role | `docs/DATA_CONTRACTS.md`, `docs/CLUSTER.md`, `deploy/experiments/`, `scripts/cluster-test.sh`".
- Section 5, "Alone": "use `lab submit` with `fake` models only, on a cluster it created for a test". "With a person's approval": "`lab submit`, `lab stop` and `kubectl` on any other cluster".

- [ ] **Step 6: Check and commit**

```bash
task lint && task verify-handoff
git add -A && git commit -m "test: run experiments on a kind cluster"
```

---

### Task 3: The guide

**Implements:** R23 (what the operator adds)

**Files:**
- Create: `docs/CLUSTER.md`
- Modify: `docs/RUNBOOK.md` — a section after "Does Not Start"
- Modify: `docs/ARCHITECTURE.md` — the diagram, "Experiments"
- Modify: `README.md` — the stage note, "What a team writes", the table of paths
- Modify: `docs/adr/0004-four-stages.md` — "(this stage)"
- Modify: `scripts/verify-handoff.sh` — `docs/CLUSTER.md` in `REQUIRED_FILES`

**Interfaces:**
- Consumes: the names in `deploy/experiments` (Task 1) and the commands of phase 3.
- Produces: the anchor `docs/RUNBOOK.md#experiment-job-does-not-finish`.

- [ ] **Step 1: Write `docs/CLUSTER.md`**

````markdown
# Experiments on a cluster

`lab submit` runs an experiment as a Kubernetes job, with the files as they are on the laptop, and stores its report in Cloud Storage. This guide is for the operator who sets that up, and for the researcher who uses it.

It needs Kubernetes 1.28 or later, and nothing that has to be installed in the cluster.

## Set up a team

Each team gets a namespace of its own.

> Everyone who can create jobs in a namespace can use every key in it. Kubernetes works that way. Give each team its own namespace, its own keys and spending limits at the model provider.

1. Create the namespace, the job's service account, the researcher role, the quota and the network policy. Use a release tag, so that later changes do not surprise you:

   ```bash
   mkdir team-a && cat > team-a/kustomization.yaml <<'EOF'
   namespace: team-a
   resources:
     - https://github.com/sirhco/gadk-ml-platform//deploy/experiments?ref=v0.2.0
   EOF
   kubectl apply -k team-a
   ```

2. Store the keys. Each key of the Secret is the name of an environment variable that `models.yaml` or `tools.yaml` names. Read them from files, so that they do not end up in the shell's history:

   ```bash
   kubectl -n team-a create secret generic experiment-keys --from-file=OPENAI_API_KEY=./openai.key
   ```

   A job gets only the keys that its experiment needs.

3. Allow the researchers in:

   ```bash
   kubectl -n team-a create rolebinding researchers --role=researcher --group=team-a@example.com
   ```

   They can create, list, follow and stop jobs. They cannot read Secrets, start a shell in a pod or change the quota.

4. Create a bucket, and let the jobs' service account create objects in it, and nothing else. On GKE with Workload Identity Federation:

   ```bash
   gcloud storage buckets create gs://team-a-evals --location=us --uniform-bucket-level-access
   gcloud storage buckets add-iam-policy-binding gs://team-a-evals \
     --role=roles/storage.objectCreator \
     --member="principal://iam.googleapis.com/projects/PROJECT_NUMBER/locations/global/workloadIdentityPools/PROJECT_ID.svc.id.goog/subject/ns/team-a/sa/experiment"
   ```

   For Gemini or Claude on Vertex AI, give the same member `roles/aiplatform.user` on the project.

   Whoever can read the bucket can read the prompts and conversations of every experiment, because a copy of the inputs is stored there too.

5. Give the team its `cluster.yaml`, which goes beside `models.yaml`:

   ```yaml
   namespace: team-a
   image: ghcr.io/sirhco/gadk-ml-platform/runner@sha256:…   # from the release notes
   reports: gs://team-a-evals/lab
   env: { GOOGLE_CLOUD_PROJECT: my-project }
   ```

   [Contracts](DATA_CONTRACTS.md) lists every key.

### The image

The release notes give the image's digest. The package on ghcr.io must be public, or the cluster needs a pull secret:

```bash
kubectl -n team-a create secret docker-registry ghcr --docker-server=ghcr.io --docker-username=USER --docker-password="$(cat token)"
kubectl -n team-a patch serviceaccount experiment -p '{"imagePullSecrets":[{"name":"ghcr"}]}'
```

### Without Workload Identity

On another cluster, store a Google credentials file and name the Secret in `cluster.yaml` as `google_credentials_secret`. Prefer credentials of Workload Identity Federation over a service account key, which does not expire:

```bash
kubectl -n team-a create secret generic google --from-file=credentials.json
```

### Network

The jobs accept no connections. Outgoing ones are open, because experiments call models, tools at their `test` endpoints and Cloud Storage. Add a policy of your own if your cluster can restrict them by name.

## Run an experiment

```bash
lab submit my-bot first            # follow it; Ctrl-C ends only the following
lab submit my-bot first --detach   # print the job's name
lab jobs
lab logs <job>
lab stop <job>                     # keeps what has finished
gadk-console --reports gs://team-a-evals/lab
```

`lab` uses `kubectl` and its current context, which it prints first. `--context` chooses another.

Hidden files, those whose name starts with `.`, never leave the laptop. The other files of the agent folder are sent, with `models.yaml`, `tools.yaml` and the documents it names, so keep keys out of them.

## Limits

| Limit | Value | Where |
|---|---|---|
| Unfinished jobs | 10 | `deploy/experiments/quota.yaml`. More wait and start by themselves, which can take a few minutes after a place is free. |
| Jobs in all | 200 | The same file. Finished ones count until they are removed after 24 hours. |
| Time of one experiment | 1 hour | `time_limit_seconds` in `cluster.yaml`, at most a day |
| Cost of one experiment | | `max_cost_usd` in the experiment |
| Size of its files | 1,000,000 bytes | Fixed, because a ConfigMap holds no more |

When a job waits or fails, see [the runbook](RUNBOOK.md#experiment-job-does-not-finish).

## Remove a team

This deletes the namespace with its jobs and keys. The bucket stays.

```bash
kubectl delete -k team-a
```
````

- [ ] **Step 2: The runbook.** After "Does Not Start":

```markdown
## Experiment Job Does Not Finish

For jobs of `lab submit`. `lab jobs` shows the state and its cause; [the contract](DATA_CONTRACTS.md) lists the states.

| State | Do |
|---|---|
| `waiting for room` | Wait, or stop another job. Kubernetes tries again with growing pauses, so it can take minutes after a place is free. |
| `waiting for a node` | Wait for the cluster to add one. If none comes, `cpu` or `memory` in `cluster.yaml` is more than any node has. |
| `cannot start` with `couldn't find key` | Add the key to the Secret, or fix its name in `models.yaml` or `tools.yaml`. |
| `cannot start` with `ErrImagePull` or `ImagePullBackOff` | Check the digest in `cluster.yaml`, and whether the cluster may pull the image. |
| `failed` | `lab logs <job>` has the runner's message. `unexpected argument` means that the image is older than `lab`. |
| `failed` with `storing the inputs` | The service account cannot create objects in the bucket. No model was called. |
| `lost` with `OOMKilled` | Raise `memory` in `cluster.yaml`. The results are lost, and the model calls are paid for. |
| `lost` with `DeadlineExceeded` | The runner did not stop at its time limit. Keep the log and report it. |

A job whose image, pod or node is stuck can be removed with `lab stop <job>`.
```

- [ ] **Step 3: The other documents.** `README.md`: the note becomes "Stage 2 of 4: experiments run on your machine or on a Kubernetes cluster. Later stages add GitOps delivery with Argo CD or Flux, canary releases, and Google Cloud infrastructure." with its link; add `cluster.yaml   optional: where experiments run on a cluster` to the tree, and the rows `deploy/experiments` ("What an operator applies for each team that runs experiments on a cluster") and a link to `docs/CLUSTER.md`. `docs/ARCHITECTURE.md`: in the diagram `Lab -->|"kubectl"| Job["Job (runner)"]`, `Job --> Runtime` and `Reports["Experiment reports: folder or bucket"]`; in "Experiments" the paragraph: "On a cluster the same runner does the same work. `lab submit` sends the files as a ConfigMap to one Job, which Kubernetes runs once, never twice after a failure, and removes a day later. `lab` talks to the cluster only through `kubectl`. The runner stores a copy of the inputs in the bucket before the first model call, and the report at the end. [The guide](CLUSTER.md) covers the setup." ADR-0004: remove "(this stage)".

- [ ] **Step 4: Check every command of the guide** against the script of Task 2: the same names, verbs and files. Run `task verify-handoff`.
Expected: `Handoff verification PASSED.`

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "docs: set up and use experiments on a cluster"
```

---

### Task 4: Publish the image

**Implements:** R26

**Files:**
- Modify: `.github/workflows/release.yml` — `permissions`, new steps

**Interfaces:**
- Consumes: `scripts/image-test.sh` and `scripts/cluster-test.sh`, which test `IMAGE` when it is set; the `Dockerfile`'s arguments `GIT_SHA` and `BUILD_ID`.
- Produces: `ghcr.io/sirhco/gadk-ml-platform/runner`, tagged with the release, its digest in the release notes.

- [ ] **Step 1: Change the workflow.** Add `packages: write` to `permissions`. After the attestation of `dist/*`:

```yaml
      - name: Build and test the image
        env:
          IMAGE: ghcr.io/sirhco/gadk-ml-platform/runner:${{ github.ref_name }}
        run: |
          docker build --load --platform linux/amd64 --tag "$IMAGE" \
            --build-arg GIT_SHA="$GITHUB_SHA" --build-arg BUILD_ID="$GITHUB_RUN_ID" .
          ./scripts/image-test.sh
          ./scripts/cluster-test.sh
      - name: Push the image
        id: image
        env:
          IMAGE: ghcr.io/sirhco/gadk-ml-platform/runner
          GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}
        run: |
          echo "$GH_TOKEN" | docker login ghcr.io --username "$GITHUB_ACTOR" --password-stdin
          docker push "$IMAGE:$GITHUB_REF_NAME"
          digest=$(docker image inspect "$IMAGE:$GITHUB_REF_NAME" --format '{{range .RepoDigests}}{{println .}}{{end}}' |
            sed -n "s|^$IMAGE@||p")
          test -n "$digest"
          echo "digest=$digest" >> "$GITHUB_OUTPUT"
      - uses: actions/attest-build-provenance@v4
        with:
          subject-name: ghcr.io/sirhco/gadk-ml-platform/runner
          subject-digest: ${{ steps.image.outputs.digest }}
          push-to-registry: true
```

The last step becomes:

```yaml
      - name: Create the GitHub release
        env:
          GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}
          DIGEST: ${{ steps.image.outputs.digest }}
        run: |
          printf 'Runner image, for `cluster.yaml`:\n\n    ghcr.io/sirhco/gadk-ml-platform/runner@%s\n' "$DIGEST" > notes.md
          gh release create "${GITHUB_REF_NAME}" dist/* --title "${GITHUB_REF_NAME}" --notes-file notes.md --generate-notes
```

- [ ] **Step 2: Check what can be checked without a release**

```bash
docker build --load --tag "runner-release-check:$$" --build-arg GIT_SHA=test --build-arg BUILD_ID=1 .
IMAGE="runner-release-check:$$" ./scripts/image-test.sh & a=$!
IMAGE="runner-release-check:$$" ./scripts/cluster-test.sh & b=$!
wait $a && wait $b && docker image rm "runner-release-check:$$"
ruby -ryaml -e 'YAML.load_file(ARGV[0])' .github/workflows/release.yml
```

Expected: `image test: ok`, `cluster test: ok`, and no YAML error. The push itself is first seen at the first release, which the owner makes.

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/release.yml && git commit -m "ci: publish the runner image"
```

---

### Task 5: The whole stage

**Implements:** the last two acceptance criteria

**Files:** none

- [ ] **Step 1: Run everything**, in parallel where the parts are independent, each with its own `CARGO_TARGET_DIR`: `task lint`, `task test:unit`, `task test:integration`, `task test:race` (with a Postgres of its own in `TEST_DATABASE_URL`), `task fuzz`, `task sec`, `task build`, `task test:cluster`, `task verify-handoff`.
Expected: all exit 0.

- [ ] **Step 2: Hand over to the owner.** The controller reports, and asks before each of these: pushing the branch and opening the pull request; making the package public after the first release; and one run on GKE with Workload Identity and a real bucket, with `fake` models, which checks the create-only role and the sign-in of a new pod. Stage 2 is finished after that run.
