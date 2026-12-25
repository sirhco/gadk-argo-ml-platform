#!/usr/bin/env bash
# Delivers agents with Argo CD or Flux on a kind cluster of its own, from a Git server and a registry
# beside it. Set IMAGE to use a test image already built. It never uses another cluster: the
# kubeconfig is in a temporary folder.
set -euo pipefail
cd "$(dirname "$0")/.."

tool=${1:-}
case "$tool" in
  argo-cd | flux) ;;
  *) echo "Usage: $0 <argo-cd|flux>" >&2; exit 1 ;;
esac
if ! docker info >/dev/null 2>&1; then
  if [ -n "${CI:-}" ]; then
    echo "delivery test: Docker is required in CI" >&2
    exit 1
  fi
  echo "delivery test: skipped, Docker is not available"
  exit 0
fi

node=kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5
registry=registry:3@sha256:5632e29d4a6e320ed59c1a137df0eb5180f5902d27f737f7ff0e337b5c4efa04
python=python:3-alpine@sha256:13776e2caf0d34b5e76aedb7cec8682d4912b694e2cfda15ec7391124c1d211b

# Unique, so that runs do not use each other's cluster, containers or image.
name="lab-delivery-$$-$RANDOM"
# Before cleanup is set up, which removes only what this run made.
if [ -n "$(docker ps --all --quiet --filter "name=$name")" ]; then
  echo "delivery test: there are containers named $name already" >&2
  exit 1
fi
work=$(mktemp -d)
export KUBECONFIG="$work/kubeconfig" KUBECACHEDIR="$work/kube-cache" KUBERC=off
# Git must not use the settings, hooks or signing keys of the person who runs this.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
built=
started=
pids=()
cleanup() {
  # What still runs would make more of what is removed here.
  for pid in $started; do kill -- "-$pid" 2>/dev/null || true; done
  wait
  kind delete cluster --name "$name" >/dev/null 2>&1 || true
  docker rm --force --volumes "$name-registry" "$name-git" >/dev/null 2>&1 || true
  [ -z "$built" ] || docker image rm "$built" >/dev/null 2>&1 || true
  [ ! -s "$work/pushed" ] || docker image rm "$(cat "$work/pushed")" >/dev/null 2>&1 || true
  rm -rf "${work:?}"
}
trap cleanup EXIT
fail() {
  echo "delivery test, $tool: $1" >&2
  if [ -s "$KUBECONFIG" ]; then
    kubectl get rollouts,analysisruns,pods --all-namespaces >&2 || true
    kubectl get applications --all-namespaces --output yaml 2>/dev/null | tail -n 60 >&2 || true
    kubectl get kustomizations.kustomize.toolkit.fluxcd.io --all-namespaces >&2 2>/dev/null || true
  fi
  exit 1
}
# For everything after the build, which depends on what Docker has cached.
limit=1200
in_time() { [ "$SECONDS" -lt "$limit" ] || fail "took longer than 20 minutes"; }
say() {
  in_time
  echo "$(date +%T) $1"
}
# Runs a function in the background, in a process group of its own, so that cleanup can end all of it.
start() {
  set -m
  "$@" &
  set +m
  pids+=($!)
  started="$started $!"
}
join() {
  local pid bad=0
  for pid in "${pids[@]}"; do wait "$pid" || bad=1; done
  [ "$bad" = 0 ] || fail "a step failed, see above"
  # The process groups are gone, and others can get their IDs.
  pids=() started=
}
until_true() { # <seconds> <what> <command>
  local end=$((SECONDS + $1)) what=$2
  shift 2
  until "$@" >/dev/null 2>&1; do
    [ "$SECONDS" -lt "$end" ] || fail "waited too long: $what"
    in_time
    sleep 1
  done
}

# 1. Cluster, images, Git server, manifests and lab, side by side.
prepare_cluster() {
  kind create cluster --name "$name" --image "$node" --wait 120s >"$work/kind.log" 2>&1 ||
    { cat "$work/kind.log" >&2; fail "no cluster"; }
}
prepare_image() {
  if [ -z "${IMAGE:-}" ]; then
    # The runner's own Dockerfile, with the server that has a fixed token as its program.
    sed 's|--package runner && cp target/release/runner|--package runtime --example test_server \&\& cp target/release/examples/test_server|' \
      Dockerfile >"$work/Dockerfile"
    grep -qF "examples/test_server /runner" "$work/Dockerfile" || fail "the Dockerfile has another build command"
    docker build --quiet --load --tag "$name:latest" --file "$work/Dockerfile" . >/dev/null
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
prepare_git() {
  mkdir "$work/git"
  git init --quiet --bare --initial-branch main "$work/git/team.git"
  git -C "$work/git/team.git" config http.receivepack true
  docker run --detach --name "$name-git" --user "$(id -u):$(id -g)" --publish 127.0.0.1::8000 \
    --volume "$work/git:/git" --volume "$PWD/scripts/delivery:/support:ro" --env HOME=/tmp \
    --entrypoint sleep "$python" infinity >/dev/null
  docker exec --user 0 "$name-git" apk add --quiet --no-cache git git-daemon
  docker exec --detach "$name-git" python -u /support/support.py git
}
# The release files, checked, with every image by digest.
fetch() { # <file> <sha256> <url>
  curl --silent --show-error --fail --location --retry 3 --output "$work/$1" "$3"
  [ "$(shasum -a 256 "$work/$1" | cut -d ' ' -f 1)" = "$2" ] || fail "$3 is not the known file"
  sed -i.bak \
    -e 's|image: quay.io/argoproj/argocd:v3.6.7$|&@sha256:a7a33ec4006a976e962585ba7333777e5c065ba92e7860b4d5f8a91f6e826910|' \
    -e 's|image: public.ecr.aws/docker/library/redis:8.10.1-alpine$|image: redis:8.10.1-alpine@sha256:ef216d85ec44f4fdf7c0e6df2d1757a4734ed32fbb278cabd3181b5a27353b79|' \
    -e 's|image: quay.io/argoproj/argo-rollouts:v1.11.0$|&@sha256:33929dffd2f74bb328e16b0575c821a5afcee0c032465145b6ffd2ba491212fb|' \
    -e 's|image: ghcr.io/fluxcd/source-controller:v1.10.3$|&@sha256:bd319b86a104e1e9ead3b72031f6c34effb667d05392e5ac6dda2b3ada53637d|' \
    -e 's|image: ghcr.io/fluxcd/kustomize-controller:v1.10.3$|&@sha256:1602681c9415de22d3dd9164b9e12713716e82856e1010c383b5f6dd3d5ccf4d|' \
    -e 's|image: ghcr.io/fluxcd/notification-controller:v1.10.2$|&@sha256:74d21c931e072ab5ec8880f4b83a1cc3d243e530b20633183deea125a1069098|' \
    "$work/$1"
}
prepare_manifests() {
  fetch rollouts.yaml 8ba1b15e22b4d1a38b12893af295fa803a925ac456aac8dda97f7149fdddcffc \
    https://github.com/argoproj/argo-rollouts/releases/download/v1.11.0/install.yaml
  if [ "$tool" = argo-cd ]; then
    fetch tool.yaml 4ef58c3726ada9932de025ac6891cf473e2aefacfbf4d70b63a44f287947094f \
      https://raw.githubusercontent.com/argoproj/argo-cd/v3.6.7/manifests/core-install.yaml
  else
    fetch tool.yaml 428a968ef6b2bcb3c2b9b99ec03add8cf2384374c2df3fedb2e8c32e3c8fc374 \
      https://github.com/fluxcd/flux2/releases/download/v2.10.2/install.yaml
  fi
}
prepare_lab() {
  cargo build --quiet --locked --package lab --message-format json-render-diagnostics |
    jq -r 'select(.executable != null and .target.name == "lab") | .executable' >"$work/lab-path"
  mkdir "$work/bin"
  cp "$(cat "$work/lab-path")" "$work/bin/lab"
}
echo "$(date +%T) prepare"
[ -n "${IMAGE:-}" ] || built="$name:latest"
for step in cluster image git manifests lab; do start "prepare_$step"; done
join
export PATH="$work/bin:$PATH"
docker network connect kind "$name-registry"
docker network connect kind "$name-git"
docker exec "$name-control-plane" sh -c "mkdir -p /etc/containerd/certs.d/registry.test:5000 &&
  printf '[host.\"http://%s:5000\"]\n' '$name-registry' >/etc/containerd/certs.d/registry.test:5000/hosts.toml"
git_ip=$(docker inspect "$name-git" --format '{{.NetworkSettings.Networks.kind.IPAddress}}')
git_port=$(docker port "$name-git" 8000/tcp | head -n 1)

# 2. What the guide asks of the operator: the tools, and Flux's four flags.
SECONDS=0
say "install"
ns=agents-staging
if [ "$tool" = argo-cd ]; then
  tool_ns=argocd
else
  tool_ns=flux-system
  python3 - "$work/tool.yaml" <<'PY'
import re, sys

path = sys.argv[1]
kept = []
for doc in open(path, encoding="utf-8").read().split("\n---\n"):
    # The delivery uses only the first two. Without the third, each event they send blocks for 40 s.
    name = re.search(r"^kind: Deployment\nmetadata:\n(?:  .*\n)*?  name: (\S+)", doc, flags=re.M)
    if name and name[1] not in ("source-controller", "kustomize-controller", "notification-controller"):
        continue
    if name and name[1] == "kustomize-controller":
        flags = [
            "--feature-gates=CancelHealthCheckOnNewRevision=true",
            "--concurrent=20",
            "--default-service-account=default",
            "--no-cross-namespace-refs=true",
        ]
        doc, count = re.subn(
            r"^( *)- --watch-all-namespaces",
            lambda m: "\n".join(f"{m[1]}- {flag}" for flag in flags) + f"\n{m[0]}",
            doc,
            flags=re.M,
        )
        assert count == 1, "the arguments of kustomize-controller look different"
    kept.append(doc)
open(path, "w", encoding="utf-8").write("\n---\n".join(kept))
PY
fi
for space in support argo-rollouts argocd; do kubectl create namespace "$space" >/dev/null; done
kubectl --namespace support create configmap support --from-file scripts/delivery/support.py >/dev/null
kubectl --namespace support apply -f scripts/delivery/support.yaml >/dev/null
kubectl --namespace argo-rollouts apply --server-side -f "$work/rollouts.yaml" >/dev/null
if [ "$tool" = argo-cd ]; then
  kubectl --namespace argocd apply --server-side -f "$work/tool.yaml" >/dev/null
else
  kubectl apply --server-side -f "$work/tool.yaml" >/dev/null
fi
for space in support argo-rollouts "$tool_ns"; do
  kubectl --namespace "$space" wait --for=condition=Available deployments --all --timeout=240s >/dev/null ||
    fail "$space does not get ready"
done

# 3. A team with its agents, and an environment made by lab.
# `main` has the canary, `quiet` no users, `slow` gets a slower version, `large` has much text, and the
# others have no Secret.
team="$work/team"
stuck=(stuck-1 stuck-2 stuck-3 stuck-4 stuck-5)
mkdir "$team"
git -C "$team" init --quiet --initial-branch main
git -C "$team" remote add origin "http://$git_port/team.git"
cat >"$team/models.yaml" <<'EOF'
models:
  good: { provider: openai, model: good, base_url: "http://model.support:8000/v1", api_key_env: MODEL_KEY }
  bad: { provider: openai, model: bad, base_url: "http://model.support:8000/v1", api_key_env: MODEL_KEY }
  slow: { provider: openai, model: slow, base_url: "http://model.support:8000/v1", api_key_env: MODEL_KEY }
EOF
echo 'tools: {}' >"$team/tools.yaml"
cat >"$team/platform.yaml" <<'EOF'
auth: { type: google_oidc, audience: a, allowed_service_accounts: [test@example.com] }
sessions: { url_env: SESSION_DATABASE_URL }
drain_delay_seconds: 3
drain_timeout_seconds: 10
EOF
save_prompt() { # <agent> <text>
  echo "$2" >"$work/prompt.txt"
  in_team lab prompt save "$1" main --file "$work/prompt.txt"
}
for agent in main quiet slow large "${stuck[@]}"; do
  mkdir -p "$team/agents/$agent/prompts"
  printf 'name: bot\nmodel: good\ninstruction_prompt: main\n' >"$team/agents/$agent/agent.yaml"
  cat >"$team/agents/$agent/prompts/main.yaml" <<'EOF'
name: main
labels: { production: 1 }
versions:
  - { name: main, version: 1, template: Answer number one., config: null, meta: { created_at: "2026-12-21T09:30:00Z", author: "", message: "", hash: "" } }
EOF
done
python3 - "$team/agents/large/prompts/main.yaml" <<'PY'
import sys

path = sys.argv[1]
text = open(path, encoding="utf-8").read()
open(path, "w", encoding="utf-8").write(text.replace("Answer number one.", "Answer. " * 50_000))
PY
in_team() { (cd "$team" && "$@" 2>&1) >"$work/out" || { cat "$work/out" >&2; fail "$*"; }; }
in_team lab env new staging --gitops "$tool" --repository "http://$git_ip:8000/team.git" \
  --image "registry.test:5000/runner@$(cat "$work/digest")" --prometheus http://prometheus.support:9090 \
  --otlp-endpoint http://prometheus.support:9090/api/v1/otlp
deploy() { # <agent>
  local own="$team/deploy/staging/agents/$1/kustomization.yaml" first=
  [ -e "$own" ] || first=yes
  in_team lab deploy "$1" staging
  [ -n "$first" ] || return 0
  # What the team may change: short pauses, and little CPU for a small machine.
  cat >>"$own" <<'EOF'
patches:
  - target: { kind: Rollout }
    patch: |
      - { op: replace, path: /spec/strategy/canary/steps/1/pause/duration, value: 60s }
      - { op: replace, path: /spec/strategy/canary/steps/4/pause/duration, value: 20s }
      - { op: replace, path: /spec/template/spec/containers/0/resources, value: { requests: { cpu: 10m, memory: 32Mi } } }
      - { op: add, path: /spec/template/spec/containers/0/env/-, value: { name: OTEL_METRIC_EXPORT_INTERVAL, value: "5000" } }
EOF
}
# Asks the tool to look at Git now.
sync() {
  local now
  now=$(date +%s)
  if [ "$tool" = argo-cd ]; then
    kubectl --namespace argocd annotate applicationsets --all argocd.argoproj.io/application-set-refresh=true --overwrite >/dev/null
    kubectl --namespace argocd annotate applications --all argocd.argoproj.io/refresh=normal --overwrite >/dev/null 2>&1 || true
  else
    kubectl --namespace "$ns" annotate gitrepositories --all "reconcile.fluxcd.io/requestedAt=$now" --overwrite >/dev/null
  fi
}
merge() { # <message>
  in_team lab validate
  in_team git add --all
  in_team git commit --quiet --message "$1"
  in_team git push --quiet origin main
  sync
  say "merged: $1"
}
revert() {
  in_team git revert --no-edit HEAD
  in_team git push --quiet origin main
  sync
  say "merged: a revert"
}

# What the scenarios look at.
rollout() { # <agent> <jsonpath>
  kubectl --namespace "$ns" get rollout "$1-agent" --output "jsonpath=$2"
}
# The name of the hashed ConfigMap that Git asks for.
wanted_files() {
  kubectl kustomize "$team/deploy/staging/agents/$1" | sed -n "s/^  name: \($1-files-.*\)/\1/p"
}
has_files() { # <agent>: the Rollout has what Git says, and Argo Rollouts has seen it
  [ "$(rollout "$1" '{.spec.template.spec.volumes[0].projected.sources[0].configMap.name}')" = "$(wanted_files "$1")" ] &&
    [ "$(rollout "$1" '{.metadata.generation}')" = "$(rollout "$1" '{.status.observedGeneration}')" ]
}
phase_is() { has_files "$1" && [ "$(rollout "$1" '{.status.phase}')" = "$2" ]; }
is_paused_by() { phase_is "$1" Paused && rollout "$1" '{.status.pauseConditions[*].reason}' | grep -q "$2"; }
hash_of() { rollout "$1" '{.status.stableRS}'; }
pods() { # <agent> [hash]
  kubectl --namespace "$ns" get pods --output name \
    --selector "app.kubernetes.io/instance=$1${2:+,rollouts-pod-template-hash=$2}" | sort
}
ready_pods() {
  kubectl --namespace "$ns" get replicaset "$1-agent-$2" --output 'jsonpath={.status.readyReplicas}'
}
analyses() { kubectl --namespace "$ns" get analysisruns --output name | grep -c "/$1-agent-" || true; }
ask() { # <agent>
  kubectl --namespace support exec deployment/model -- python /support/support.py ask "http://$1-agent.$ns"
}
answers() { # <agent> <text>: every pod has it, as far as 12 connections tell
  for _ in $(seq 12); do ask "$1" | grep -qF -- "$2" || return 1; done
}
query() { # <PromQL>
  kubectl get --raw "/api/v1/namespaces/support/services/prometheus:9090/proxy/api/v1/query?query=$(jq -rn --arg q "$1" '$q|@uri')" |
    jq -r '.data.result'
}
users() { # <agent> <conversations per second>
  kubectl --namespace support create deployment "users-$1" --image "$python" --dry-run=client --output json \
    -- python -u /support/support.py users |
    jq --arg agent "http://$1-agent.$ns" --arg rate "$2" '.spec.template.spec |= (
      .volumes = [{name: "support", configMap: {name: "support"}}] |
      .containers[0].volumeMounts = [{name: "support", mountPath: "/support"}] |
      .containers[0].env = [{name: "AGENT", value: $agent}, {name: "RATE", value: $rate}])' |
    kubectl --namespace support apply -f - >/dev/null
  kubectl --namespace support rollout status "deployment/users-$1" --timeout=60s >/dev/null
}
no_errors_for() { # <agent> <seconds>
  sleep "$2"
  kubectl --namespace support logs "deployment/users-$1" --since "${2}s" >"$work/users-$1.log"
  grep -q '^ok' "$work/users-$1.log" || fail "$1 has no users"
  if grep '^error' "$work/users-$1.log" >&2; then fail "users of $1 got errors"; fi
}
use_model() { # <agent> <model>
  printf 'name: bot\nmodel: %s\ninstruction_prompt: main\n' "$2" >"$team/agents/$1/agent.yaml"
  deploy "$1"
}

in_team kubectl apply -k deploy/staging/setup
for agent in main quiet slow large; do
  kubectl --namespace "$ns" create secret generic "$agent-keys" --from-literal=MODEL_KEY=none \
    --from-literal=SESSION_DATABASE_URL=postgres://postgres@postgres.support:5432/postgres >/dev/null
done

# 4. Scenario 6: agents that never get ready do not hold up the others. Scenarios 1 and 5: first deploys.
for agent in "${stuck[@]}"; do deploy "$agent"; done
merge "five agents without a Secret"
stuck_are_there() {
  sync
  for agent in "${stuck[@]}"; do [ -n "$(pods "$agent")" ] || return 1; done
}
until_true 120 "the stuck agents are deployed" stuck_are_there
for agent in main quiet slow large; do deploy "$agent"; done
merge "four agents"
for agent in main quiet slow large; do until_true 180 "$agent is healthy" phase_is "$agent" Healthy; done
ready=$(rollout "${stuck[0]}" '{.status.readyReplicas}')
[ -z "$ready" ] || fail "an agent without its Secret is ready"
[ "$(kubectl --namespace "$ns" get configmap large-prompts --output json | wc -c)" -gt 400000 ] ||
  fail "the large prompt is not whole"
# Pods can be ready a moment before the node sends the connections of their Service to them.
until_true 30 "the Service of main takes connections" ask main
ask main | grep -qF "Answer number one." || fail "main does not answer with its prompt"
signin=$(kubectl --namespace support exec deployment/model -- python /support/support.py signin "http://main-agent.$ns")
[ "$signin" = "401 401 200" ] || fail "without, with a wrong and with the right token main answers $signin"
users main 6
users slow 6

if [ "$tool" = flux ]; then
  as="system:serviceaccount:$ns:flux-agents"
  for denied in "get secrets" "create roles.rbac.authorization.k8s.io" "create pods"; do
    # shellcheck disable=SC2086 # two words
    [ "$(kubectl auth can-i $denied --namespace "$ns" --as "$as" || true)" = no ] || fail "flux-agents can $denied"
  done
  [ "$(kubectl auth can-i create configmaps --namespace default --as "$as" || true)" = no ] ||
    fail "flux-agents can change another namespace"
fi

# The scenarios of `main`. Every step here changes only that agent, and the steps of the others are
# merged between them, because there is one Git history.
say "scenario 1: a good canary; scenario 3: too few runs; scenario 8: a slower version"
first=$(hash_of main)
slow_before=$(hash_of slow)
quiet_before=$(hash_of quiet)
echo "limits: { max_model_calls: 7 }" >"$team/agents/main/deploy.yaml"
deploy main
echo "limits: { max_model_calls: 7 }" >"$team/agents/quiet/deploy.yaml"
deploy quiet
merge "good versions of main and quiet"
quiet_commit=$(git -C "$team" rev-parse HEAD)
use_model slow slow
merge "a slower version of slow"
slow_commit=$(git -C "$team" rev-parse HEAD)
until_true 90 "the canary of main starts" is_paused_by main CanaryPauseStep
[ "$(ready_pods main "$first")" = 3 ] || fail "old pods are missing during a canary"
until_true 240 "the good canary completes" phase_is main Healthy
good=$(hash_of main)
[ "$good" != "$first" ] || fail "the good version is not the stable one"
query "agent_runs_total{revision=\"$ns.main.$good\"}" | jq --exit-status 'length > 0' >/dev/null ||
  fail "Prometheus has no runs with the revision"
until_true 240 "the slower version goes back" phase_is slow Degraded
[ "$(hash_of slow)" = "$slow_before" ] || fail "the slower version became the stable one"
until_true 120 "the version without runs pauses" is_paused_by quiet InconclusiveAnalysisRun

say "scenario 3: a prompt change during the pause, then a revert"
save_prompt quiet "Answer number two."
deploy quiet
in_team lab prompt use quiet main 2 --in staging
merge "a prompt of quiet"
prompt_is_there() {
  kubectl --namespace "$ns" get configmap quiet-prompts --output 'jsonpath={.data}' | grep -q "number two"
}
until_true 30 "the prompt reaches the cluster during a pause" prompt_is_there
until_true 180 "the prompt reaches the pods" answers quiet "Answer number two."
is_paused_by quiet InconclusiveAnalysisRun || fail "a prompt change ended the pause"
# Undoes only what these two agents got.
# It also removes files that were not there then.
in_team git restore --source "$quiet_commit~1" --staged --worktree -- deploy/staging/agents/quiet agents/quiet
in_team git restore --source "$slow_commit~1" --staged --worktree -- deploy/staging/agents/slow agents/slow
merge "the old versions of quiet and slow"
until_true 60 "a revert ends the pause" phase_is quiet Healthy
until_true 60 "a revert after a stop is healthy" phase_is slow Healthy
[ "$(hash_of quiet)" = "$quiet_before" ] || fail "quiet does not have its old pods"

say "scenario 4: lab prompt use"
save_prompt main "Answer number three."
deploy main
merge "a new prompt version of main"
before=$(pods main)
in_team lab prompt use main main 2 --in staging
merge "main uses it"
until_true 210 "the new prompt answers" answers main "Answer number three."
[ "$(pods main)" = "$before" ] || fail "a prompt change replaced pods"

say "scenario 2: a version whose model fails"
runs=$(analyses main)
use_model main bad
merge "a bad version"
until_true 90 "the canary starts" is_paused_by main CanaryPauseStep
old=$(pods main "$good" | head -n 1)
kubectl --namespace "$ns" delete "$old" --wait=false >/dev/null
replaced() { [ "$(ready_pods main "$good")" = 3 ] && ! pods main "$good" | grep -qF "$old"; }
until_true 60 "an old pod is replaced during a canary" replaced
until_true 180 "the bad version goes back" phase_is main Degraded
[ "$(hash_of main)" = "$good" ] || fail "the bad version became the stable one"
bad=$(rollout main '{.status.currentPodHash}')
only_old() {
  local all old_ones
  all=$(pods main) && old_ones=$(pods main "$good") || return 1
  [ "$all" = "$old_ones" ]
}
until_true 60 "the bad pods are gone" only_old
no_errors_for main 15
[ "$(analyses main)" = $((runs + 1)) ] || fail "not exactly one analysis stopped the bad version"
revert
until_true 60 "the revert is healthy" phase_is main Healthy
[ "$(analyses main)" = $((runs + 1)) ] || fail "the revert ran a canary"

say "scenario 2: a bad version, reverted during its first pause"
echo "limits: { max_model_calls: 8 }" >"$team/agents/main/deploy.yaml"
use_model main bad
merge "another bad version"
until_true 90 "the canary starts" is_paused_by main CanaryPauseStep
revert
# Less than the pause.
until_true 40 "the revert is healthy" phase_is main Healthy
[ "$(analyses main)" = $((runs + 1)) ] || fail "the reverted version got an analysis"

say "scenario 2: the same bad version, after its model was repaired"
kubectl --namespace support exec deployment/model -- \
  python -c 'import urllib.request as u; u.urlopen(u.Request("http://127.0.0.1:8000/repair", b"{}"))'
echo "limits: { max_model_calls: 7 }" >"$team/agents/main/deploy.yaml"
use_model main bad
merge "the bad version again"
until_true 240 "the repaired version completes" phase_is main Healthy
[ "$(hash_of main)" = "$bad" ] || fail "the same version has another hash"

say "scenario 8: Prometheus is off; scenario 9: what an agent folder may not do"
kubectl --namespace support scale deployment/prometheus --replicas 0 >/dev/null
echo "limits: { max_model_calls: 9 }" >"$team/agents/main/deploy.yaml"
deploy main
evil="$team/deploy/staging/agents"
mkdir "$evil/evil-role" "$evil/evil-space"
echo 'resources: [object.yaml]' | tee "$evil/evil-role/kustomization.yaml" >"$evil/evil-space/kustomization.yaml"
cat >"$evil/evil-role/object.yaml" <<'EOF'
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: evil }
rules: [{ apiGroups: ["*"], resources: ["*"], verbs: ["*"] }]
EOF
cat >"$evil/evil-space/object.yaml" <<'EOF'
apiVersion: v1
kind: ConfigMap
metadata: { name: evil, namespace: default }
EOF
in_team lab env update staging
refused=(evil-role evil-space)
if [ "$tool" = flux ]; then
  gitops="$team/deploy/staging/gitops"
  sed 's/^metadata: .*/metadata: { name: agent-evil-account, namespace: '"$ns"' }/; /serviceAccountName/d' \
    "$gitops/agent-evil-space.yaml" >"$gitops/agent-evil-account.yaml"
  sed -i.bak 's/^resources: \[/&"agent-evil-account.yaml", /' "$gitops/kustomization.yaml"
  rm "$gitops/kustomization.yaml.bak"
  refused+=(evil-account)
fi
# `lab validate` refuses these folders, so this does without it.
in_team git add --all
in_team git commit --quiet --message "evil agents"
in_team git push --quiet origin main
sync
is_refused() { # <agent>
  if [ "$tool" = argo-cd ]; then
    kubectl --namespace argocd get application "$ns.$1" --output 'jsonpath={.status.operationState.message}' | grep -q "not permitted"
  else
    kubectl --namespace "$ns" get kustomizations.kustomize.toolkit.fluxcd.io "agent-$1" \
      --output 'jsonpath={.status.conditions[?(@.type=="Ready")].message}' | grep -qi forbidden
  fi
}
for agent in "${refused[@]}"; do until_true 90 "$agent is refused" is_refused "$agent"; done
# Assigned first, here and below: a call that fails must not count as "not there".
found=$(kubectl get clusterrole evil --ignore-not-found --output name)
[ -z "$found" ] || fail "there is an evil ClusterRole"
found=$(kubectl --namespace default get configmap evil --ignore-not-found --output name)
[ -z "$found" ] || fail "there is an evil ConfigMap in another namespace"
until_true 240 "a canary without Prometheus goes back" phase_is main Degraded
[ "$(hash_of main)" = "$bad" ] || fail "a version nobody could check became the stable one"

say "scenario 7: the cleanup script spares files in use"
# main is Degraded: its Rollout names the files of the failed version, and only a ReplicaSet those of
# the pods that serve.
files_path='{.spec.template.spec.volumes[0].projected.sources[0].configMap.name}'
failed_files=$(rollout main "$files_path")
stable_files=$(kubectl --namespace "$ns" get replicaset "main-agent-$bad" --output "jsonpath=$files_path")
if [ -z "$failed_files" ] || [ -z "$stable_files" ] || [ "$failed_files" = "$stable_files" ]; then
  fail "the failed and the stable version of main do not have files of their own: '$failed_files', '$stable_files'"
fi
kubectl --namespace "$ns" create configmap unused-files --from-literal=a=b >/dev/null
kubectl --namespace "$ns" label configmap unused-files lab/files=hashed >/dev/null
all_there() { kubectl --namespace "$ns" get configmap "$@" >/dev/null; }
all_there "$failed_files" "$stable_files" || fail "files that main uses are missing"
listed=$(scripts/clean-old-files.sh "$ns") || fail "the cleanup script failed"
grep -qxF unused-files <<<"$listed" || fail "the cleanup script does not list an unused ConfigMap"
for name_in_use in "$failed_files" "$stable_files"; do
  if grep -qxF -- "$name_in_use" <<<"$listed"; then fail "the cleanup script lists $name_in_use, which is in use"; fi
done
all_there unused-files || fail "the cleanup script deleted without --delete"
scripts/clean-old-files.sh "$ns" --delete >/dev/null || fail "the cleanup script failed"
found=$(kubectl --namespace "$ns" get configmap unused-files --ignore-not-found --output name)
[ -z "$found" ] || fail "the cleanup script left an unused ConfigMap"
all_there "$failed_files" "$stable_files" || fail "the cleanup script deleted files in use"
[ "$(ready_pods main "$bad")" = 3 ] || fail "main lost pods after the cleanup"

say "scenario 7: remove agents, at last the only one"
remove() { # <agents>
  for agent in "$@"; do rm -r "$team/deploy/staging/agents/$agent"; done
  in_team lab env update staging
}
gone() { # <agents>
  local left
  sync
  for agent in "$@"; do
    left=$(kubectl --namespace "$ns" get rollout "$agent-agent" --ignore-not-found --output name) || return 1
    [ -z "$left" ] || return 1
  done
}
remove quiet slow large evil-role evil-space "${stuck[@]}"
merge "only main is left"
until_true 120 "the removed agents are gone" gone quiet slow large "${stuck[@]}"
[ "$(ready_pods main "$bad")" = 3 ] || fail "removing others changed main"
remove main
merge "no agent is left"
until_true 120 "the last agent is gone" gone main
nothing_runs() {
  local left
  left=$(kubectl --namespace "$ns" get pods,replicasets.apps --output name) && [ -z "$left" ]
}
until_true 120 "its pods are gone" nothing_runs
kubectl --namespace "$ns" create configmap other --from-literal=a=b >/dev/null
scripts/clean-old-files.sh "$ns" --delete >/dev/null
found=$(kubectl --namespace "$ns" get configmaps --selector lab/files=hashed --output name)
[ -z "$found" ] || fail "the cleanup script left files that nothing uses"
kubectl --namespace "$ns" get configmap other >/dev/null || fail "the cleanup script deleted something else"
say "delivery test, $tool: ok"
