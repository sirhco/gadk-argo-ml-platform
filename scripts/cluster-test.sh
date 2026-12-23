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

# Unique, so that runs do not use each other's cluster, registry or image.
name="lab-test-$$-$RANDOM"
# Before cleanup is set up, which removes only what this run made.
taken=$(docker ps --all --quiet --filter "name=$name")
if [ -n "$taken" ]; then
  echo "cluster test: there are containers named $name already" >&2
  exit 1
fi
work=$(mktemp -d)
export KUBECONFIG="$work/kubeconfig" KUBECACHEDIR="$work/kube-cache" KUBERC=off
built=
started=
pids=()
cleanup() {
  # What still runs would make more of what is removed here.
  for pid in $started; do kill -- "-$pid" 2>/dev/null || true; done
  wait
  kind delete cluster --name "$name" >/dev/null 2>&1 || true
  docker rm --force --volumes "$name-registry" >/dev/null 2>&1 || true
  [ -z "$built" ] || docker image rm "$built" >/dev/null 2>&1 || true
  [ ! -s "$work/pushed" ] || docker image rm "$(cat "$work/pushed")" >/dev/null 2>&1 || true
  rm -rf "${work:?}"
}
trap cleanup EXIT
fail() {
  echo "cluster test: $1" >&2
  exit 1
}
# Runs a function in the background, in a process group of its own, so that cleanup can end all of it.
start() {
  set -m
  "$@" &
  set +m
  pids+=($!)
  started="$started $!"
}
# Waits for background jobs; `wait` alone would hide that one failed.
join() {
  local pid bad=0
  for pid in "$@"; do wait "$pid" || bad=1; done
  [ "$bad" = 0 ] || fail "a step failed, see above"
}

# 1. Cluster, registry, image and lab, side by side.
prepare_cluster() {
  kind create cluster --name "$name" --image "$node" --wait 120s >"$work/kind.log" 2>&1 ||
    { cat "$work/kind.log" >&2; fail "no cluster"; }
}
prepare_image() {
  if [ -z "${IMAGE:-}" ]; then
    docker build --quiet --load --tag "$name:latest" . >/dev/null
  fi
  docker run --detach --name "$name-registry" --publish 127.0.0.1::5000 "$registry" >/dev/null
  local host
  host=$(docker port "$name-registry" 5000/tcp | head -n 1)
  host=localhost:${host##*:}
  echo "$host/runner:test" >"$work/pushed"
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
  mkdir "$work/bin"
  cp "$(cat "$work/lab-path")" "$work/bin/lab"
}
[ -n "${IMAGE:-}" ] || built="$name:latest"
start prepare_cluster
start prepare_image
start prepare_lab
join "${pids[@]}"
# The process groups are gone, and others can get their IDs.
pids=() started=
export PATH="$work/bin:$PATH"
admin=(kubectl --context "kind-$name")
docker network connect kind "$name-registry"
docker exec "$name-control-plane" sh -c "mkdir -p /etc/containerd/certs.d/registry.test:5000 &&
  printf '[host.\"http://%s:5000\"]\n' '$name-registry' >/etc/containerd/certs.d/registry.test:5000/hosts.toml"

# In the Secret of each team. No output and nothing in the bucket may have it.
key="key-$RANDOM$RANDOM$RANDOM"

# 2. What the guide tells the operator to do, for two teams, each through an overlay.
for team in team-a team-b; do
  mkdir -p "$work/overlays/$team"
  cp -R deploy/experiments "$work/overlays/base-$team"
  printf 'namespace: %s\nresources: [../base-%s]\n' "$team" "$team" >"$work/overlays/$team/kustomization.yaml"
  "${admin[@]}" apply -k "$work/overlays/$team" >/dev/null
  "${admin[@]}" --namespace "$team" create secret generic experiment-keys --from-literal=STORED_KEY="$key" >/dev/null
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
env:
  STORAGE_EMULATOR_HOST: "gcs.storage:4443"
  GOOGLE_CLOUD_PROJECT: test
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
  has-key:
    provider: openai
    model: m
    base_url: http://127.0.0.1:9/v1
    api_key_env: STORED_KEY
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
  sed 's/model: slow }/model: has-key }/g; s/^runs: 20$/runs: 1/' "$experiments/slow.yaml" >"$experiments/key.yaml"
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
state_is() { # <folder> <job> <state, or other text in its line>
  (cd "$work/$1" && lab jobs 2>/dev/null) | grep -F -- "$2" | grep -qF -- "$3"
}
missing() { # <namespace> <kind/name>
  local left
  left=$("${admin[@]}" --namespace "$1" get "$2" --ignore-not-found --output name) && [ -z "$left" ]
}

# 4. The scenarios, side by side.
follows_to_the_end() {
  expect 0 offline team-a submit support-bot offline
  contains offline.out "report: gs://evals/team-a/experiments/offline-"
  local job record hash inputs
  job=$(head -n 1 "$work/offline.out")
  [ "$("${admin[@]}" --namespace team-a get configmap "$job" --output 'jsonpath={.metadata.ownerReferences[0].name}')" = "$job" ] ||
    fail "the ConfigMap has no owner"
  expect 0 logs team-a logs "$job"
  contains logs.out "report: gs://"
  state_is team-a "$job" "done" || fail "lab jobs does not show the finished job"
  # Step 5 looks for this name.
  state_is team-a "$job" ada-lovelace || fail "lab jobs does not show who ran the job"
  expect 1 stop-finished team-a stop "$job"
  # The same files give the same hash as here.
  expect 0 local team-a experiment support-bot offline --out "$work/local"
  record=$(objects team-a/runs/offline- | head -n 1)
  object "$record" >"$work/record.json"
  hash=$(jq -er .inputs_sha256 "$work/record.json")
  [ "$hash" = "$(jq -r .inputs_sha256 "$work"/local/runs/*.json)" ] ||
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
  local pods=("${admin[@]}" --namespace team-a get pods --selector "batch.kubernetes.io/job-name=$job" --output name)
  # A Job that tries again gets this condition only after its last try. Its second pod comes after 10 seconds.
  "${admin[@]}" --namespace team-a wait --for=condition=Failed "job/$job" --timeout=60s >/dev/null ||
    { "${pods[@]}" >&2; fail "a job that failed once has not ended; it has the pods above"; }
  [ "$("${pods[@]}" | wc -l | tr -d ' ')" = 1 ] || fail "a job that failed does not have exactly one pod"
}
stops_when_told() {
  # Kubernetes must not expand a `$` in arguments and settings.
  # shellcheck disable=SC2016 # taken as it is
  local job pod follower stopper text='a$(GOOGLE_CLOUD_PROJECT)$$b'
  cp -R "$work/team-a" "$work/literal"
  sed -i.bak "s|^reports: .*|&/$text|" "$work/literal/cluster.yaml"
  echo "  OTEL_EXPORTER_OTLP_PROTOCOL: '$text'" >>"$work/literal/cluster.yaml"
  # The one who submitted the job sees it stop too.
  expect 4 slow literal submit support-bot slow &
  follower=$!
  until_true "the job has output" grep -q "at most" "$work/slow.out"
  job=$(head -n 1 "$work/slow.out")
  state_is literal "$job" running || fail "lab jobs does not show the running job"
  pod=$("${admin[@]}" --namespace team-a get pods --selector "batch.kubernetes.io/job-name=$job" \
    --output 'jsonpath={.items[0].metadata.name}')
  # The image has no shell, so this reads the environment of the process on the node.
  # shellcheck disable=SC2016 # expanded there
  docker exec "$name-control-plane" sh -c '
    id=$(crictl ps --quiet --label "io.kubernetes.pod.name=$1")
    pid=$(crictl inspect --output go-template --template "{{.info.pid}}" "$id")
    tr "\0" "\n" <"/proc/$pid/environ"' sh "$pod" >"$work/slow.environ"
  contains slow.environ "OTEL_EXPORTER_OTLP_PROTOCOL=$text"
  expect 4 slow-stop literal stop "$job" &
  stopper=$!
  until_true "the job is stopping" state_is literal "$job" stopping
  join "$follower" "$stopper"
  contains slow-stop.out "report: gs://evals/team-a/$text/experiments/slow-"
  object "$(objects "team-a/$text/runs/slow-" | head -n 1)" | jq -e '.interrupted == true' >/dev/null ||
    fail "the report of a stopped job is not marked"
}
uses_a_stored_key() {
  # The runner starts no model without its key, so that the calls failed shows that it had one.
  expect 2 stored-key team-a submit support-bot key
  contains stored-key.out "every run failed"
  contains stored-key.out "report: gs://evals/team-a/experiments/key-"
  if grep -qF "cannot start" "$work/stored-key.err"; then fail "a job with a stored key cannot start"; fi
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
  local first follower second
  expect 0 first team-b submit support-bot slow --detach
  [ "$(wc -l <"$work/first.out" | tr -d ' ')" = 1 ] || fail "--detach prints more than the name"
  first=$(cat "$work/first.out")
  until_true "the first job runs" state_is team-b "$first" running
  expect 4 first-logs team-b logs "$first" &
  follower=$!
  until_true "the first job is followed" grep -q "at most" "$work/first-logs.out"
  expect 0 second team-b submit support-bot offline &
  second=$!
  until_true "the second waits" grep -q "waiting for room" "$work/second.err"
  expect 1 third team-b submit support-bot offline
  contains third.err "ask the operator"
  expect 4 first-stop team-b stop "$first"
  join "$follower" "$second"
  contains first-logs.out "report: gs://"
  contains second.err "state: done"
}
takes_many_files() {
  # Close to both limits: 1,000,000 bytes of contents, and as much for the paths.
  local dir="$work/big" long folder
  cp -R "$work/team-a" "$dir"
  long=$(printf 'd%.0s' $(seq 200))
  folder="agents/support-bot/$long/$long/$long/$long"
  mkdir -p "$dir/$folder"
  for i in $(seq 1001 2070); do printf '%0920d' 0 >"$dir/$folder/$i"; done
  expect 0 big big submit support-bot offline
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
start follows_to_the_end
start stops_at_its_budget
start stops_when_told
start uses_a_stored_key
start cannot_start key team-a no-key MISSING_KEY
start cannot_start image no-image offline missing
start waits_for_room
start takes_many_files
start permissions
join "${pids[@]}"
started=

# 5. Who ran it is nowhere in the bucket, and the key is nowhere at all.
mkdir "$work/bucket"
objects "" >"$work/bucket/names"
[ -s "$work/bucket/names" ] || fail "the bucket is empty"
while read -r path; do
  object "$path" >"$work/bucket/${path//\//_}" </dev/null
done <"$work/bucket/names"
if grep -rl ada-lovelace "$work/bucket" >&2; then fail "these files name the user"; fi
if grep -rlF -- "$key" "$work/bucket" "$work"/*.out "$work"/*.err >&2; then fail "these files have the key"; fi
echo "cluster test: ok"
