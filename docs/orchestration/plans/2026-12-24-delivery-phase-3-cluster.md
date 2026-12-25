# Delivery, Phase 3: Cluster Tests and Documents Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use orchestration:sdd (recommended), orchestration:sdd-slim (mechanical low-risk work), or orchestration:exec-plan (separate session) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Prove deliveries with both tools on kind clusters in CI, and tell operators and teams how to use them.

**Architecture:** `scripts/query-test.sh` runs the canary's queries, as `lab` writes them, through `promtool`. `scripts/delivery-test.sh <tool>` makes a cluster, a registry and a Git server, installs the released manifests with their images pinned, and uses `lab` itself for every change it merges. The image holds the example `test_server`, because the runner accepts only Google's tokens.

**Tech Stack:** Rust 1.100.1 (edition 2024), gadk 0.6.2, serde-saphyr, Kustomize in kubectl 1.38.0, Argo Rollouts, Argo CD, Flux, Prometheus, kind 0.33.0, bash, Python 3.13.

**Phases:** this is phase 3 of 3 for `docs/orchestration/specs/2026-12-24-delivery-design.md`: (1) runtime, (2) `lab`, (3) tests on a cluster and documents. Each needs the one before it.

## Global Constraints

- `AGENTS.md` applies in full, including strict parsing, no secrets in files, and no weakened checks.
- Rust edition 2024, `rust-version = "1.95"`, toolchain 1.100.1. gadk 0.6.2 from crates.io; this stage needs no gadk change.
- Tested versions: Argo CD v3.6.7, Flux v2.10.2, Argo Rollouts v1.11.0, Prometheus v3.17.0, kind node v1.37.0. The delivery test pins them, images by digest.
- Kustomize merges lists of a Rollout by replacing them. So patches to a Rollout are JSON 6902 patches of single fields.
- Everything outside `gitops/` and `setup/` is the same for both tools, except the annotations of R14, which are set for both at once.
- The new commands write files only. They never run Git or `kubectl` and never contact a cluster.
- Images are referred to by digest.
- No test uses a cloud account, a paid model or a cluster it did not create. The test-only server is never part of a release or of the runner image.

Also: work on branch `feat/delivery`, made from `docs/delivery-design`. Run commands through `mise exec --` or an activated mise. Use `kubectl` only as `kubectl kustomize`, which contacts nothing, or with the kubeconfig that a test makes, never with the user's. Remove only containers, images and clusters that a test made. Do not push, merge or tag. End every commit message with the attribution line that the session's instructions give, if they give one.

**About the code.** It was written and run before this plan: every task compiled, passed `cargo clippy -- -D warnings` and its tests in this order, in a scratch clone of `57ede56`. A `diff` block is the output of `git diff`: apply it as it is, and look at its context lines rather than its line numbers if a file has moved on. Run `cargo fmt --all` before each commit.

**The delivery test has run.** On 2026-12-24, on a machine with 2 CPUs for Docker, the scripts below passed every scenario with both tools, image build included: 11 minutes with Flux and 11 with Argo CD after the preparation, which took up to 5 minutes. They have not run on GitHub's machines, and nothing here has run on Google Cloud.

**From phase 2.** The code became stricter than its plan: read `git log ce6faa5..7bc679a`. The texts of Task 11 below have the new rules; when a message or a rule differs from them, the code is right.

**From phase 1.** Nothing has tested the sign-in of the example `test_server` yet. In Task 10, the delivery test must also check that a request without a token and one with a wrong token get 401.

## Spec Coverage

| Requirement | Task(s) |
|---|---|
| R13, R14, R17 to R20: proof on a cluster | Task 10 |
| R20: the queries | Task 9 |
| R21: `scripts/clean-old-files.sh` | Task 10 |
| R22: the label's document | Task 11 |
| R23: `task test:delivery` and the CI job | Task 10 |
| R24: `docs/DELIVERY.md`, `docs/RUNBOOK.md` | Task 11 |
| R25: ADRs, `AGENTS.md`, contracts, architecture, `verify-handoff.sh` | Task 11 |

The other requirements belong to phases 1 and 2.

---

### Task 9: The canary's queries

**Implements:** R20

**Files:**
- Modify: `Taskfile.yml`
- Create: `scripts/query-test.sh`

**Interfaces:**
- Consumes: `crates/lab/tests/expected/flux/staging/base/canary.yaml` (phase 2, Task 8), with the metrics `enough-runs`, `errors` and `slowest-runs` in this order.
- Produces: `scripts/query-test.sh`, run by `task test:integration`.

- [ ] **Step 1: Write the test**

Create `scripts/query-test.sh`:

```bash
#!/usr/bin/env bash
# Checks the queries of the canary with Prometheus's own test tool.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker info >/dev/null 2>&1; then
  if [ -n "${CI:-}" ]; then
    echo "query test: Docker is required in CI" >&2
    exit 1
  fi
  echo "query test: skipped, Docker is not available"
  exit 0
fi

prometheus=prom/prometheus:v3.17.0@sha256:a6f2ddb4d32d78318cb4b13444db5bc15121785be19b74599ae1067a9a20761c
work=$(mktemp -d)
# The image has a user of its own.
chmod 755 "$work"
trap 'rm -rf "${work:?}"' EXIT
# The files that `lab` writes, compared with these by crates/lab/tests/deploy.rs.
python3 - crates/lab/tests/expected/flux/staging/base/canary.yaml >"$work/tests.json" <<'PY'
import json, re, sys

text = open(sys.argv[1], encoding="utf-8").read()
defaults = dict(re.findall(r'- \{ name: ([\w-]+), value: "([^"]+)" \}', text))
values = defaults | {"namespace": "ns", "agent": "bot", "new": "NEW", "old": "OLD"}
blocks = re.findall(r"- name: ([\w-]+)\n.*?query: \|\n((?: {12}[^\n]*\n)+)", text, flags=re.S)
queries = {name: re.sub(r"\{\{args\.([\w-]+)\}\}", lambda m: values[m[1]], q) for name, q in blocks}
assert list(queries) == ["enough-runs", "errors", "slowest-runs"], list(queries)


def series(revision, ok, bad=0, buckets=None, grows=False):
    """New pods have had their runs for a while. Old pods have this many more every minute."""
    values = lambda n: f"0+{n}x20" if grows else f"{n}x20"
    label = f'revision="ns.bot.{revision}"'
    out = [(f'agent_runs_total{{{label},outcome="ok"}}', values(ok))]
    if bad:
        out.append((f'agent_runs_total{{{label},outcome="error"}}', values(bad)))
    for le, share in buckets or []:
        name = f'agent_run_duration_seconds_bucket{{{label},le="{le}"}}'
        out.append((name, values(int((ok + bad) * share))))
    return out


def new(ok, bad=0, buckets=None):
    return series("NEW", ok, bad, buckets)


def old(ok, bad=0, buckets=None):
    return series("OLD", ok, bad, buckets, grows=True)


# The 95th percentile is 0.95, and for the other two 1.45 and 1.40 times that, or 1.55 and 1.47.
fast = [("1", 1), ("1.5", 1), ("+Inf", 1)]
just_ok = [("1", 0), ("1.4", 1), ("+Inf", 1)]
too_slow = [("1", 0), ("1.5", 1), ("+Inf", 1)]
# Each with the results of enough-runs, errors and slowest-runs.
cases = [
    ("no new runs", old(10, 0, fast), 0, 0, 0),
    ("no runs at all", [("up", "1x20")], 0, 0, 0),
    ("19 runs, all bad and slow", new(0, 19, too_slow) + old(10, 0, fast), 19, 0, 0),
    ("20 runs, all bad", new(0, 20) + old(10), 20, 1, 0),
    ("20 runs, all good", new(20, 0, fast) + old(10, 0, fast), 20, 0, 0),
    ("5 % bad", new(95, 5) + old(10), 100, 0, 0),
    ("6 % bad", new(94, 6) + old(10), 100, 1, 0),
    ("6 % bad, old 3 %", new(94, 6) + old(97, 3), 100, 0, 0),
    ("7 % bad, old 3 %", new(93, 7) + old(97, 3), 100, 1, 0),
    ("6 % bad, old pods idle", new(94, 6) + old(0), 100, 1, 0),
    ("6 % bad, no old pods", new(94, 6), 100, 1, 0),
    ("a little slower", new(100, 0, just_ok) + old(100, 0, fast), 100, 0, 0),
    ("much slower", new(100, 0, too_slow) + old(100, 0, fast), 100, 0, 1),
    ("much slower, old pods idle", new(100, 0, too_slow) + old(0, 0, fast), 100, 0, 0),
]
tests = [
    {
        "name": name,
        "interval": "1m",
        "input_series": [{"series": s, "values": v} for s, v in data],
        "promql_expr_test": [
            {"expr": q, "eval_time": "15m", "exp_samples": [{"labels": "{}", "value": want}]}
            for q, want in zip(queries.values(), wanted)
        ],
    }
    for name, data, *wanted in cases
]
json.dump({"rule_files": [], "tests": tests}, sys.stdout)
PY
docker run --rm --volume "$work:/work:ro" --entrypoint promtool "$prometheus" test rules /work/tests.json ||
  { echo "query test: failed" >&2; exit 1; }
echo "query test: ok"
```

```bash
chmod +x scripts/query-test.sh
```

- [ ] **Step 2: See that it can fail**

In `crates/lab/tests/expected/flux/staging/base/canary.yaml`, change the value `0.05` to `0.07`.

Run: `./scripts/query-test.sh`

Expected: FAILED, for the case `6 % bad`. Undo the change with `git checkout crates/lab/tests/expected`.

- [ ] **Step 3: Run it**

Run: `./scripts/query-test.sh && shellcheck scripts/*.sh`

Expected: `query test: ok`: 14 cases with 3 queries each.

- [ ] **Step 4: Add it to the task**

Change `Taskfile.yml`:

```diff
@@ -29,10 +29,11 @@ tasks:
       - cargo test --workspace --lib --bins --locked
 
   test:integration:
-    desc: Run the integration tests, and test the image when Docker is available
+    desc: Run the integration tests, and test the image and the canary's queries when Docker is available
     cmds:
       - cargo test --workspace --test '*' --locked
       - ./scripts/image-test.sh
+      - ./scripts/query-test.sh
 
   test:race:
     desc: Run every test with eight threads, to expose shared state
```

- [ ] **Step 5: Commit**

```bash
cargo fmt --all
git add scripts/query-test.sh Taskfile.yml
git commit -m "test: the queries of the canary"
```

---

### Task 10: The delivery test

**Implements:** R13, R14, R17, R18, R19, R20, R21, R23

**Files:**
- Modify: `.github/ruleset.json`
- Modify: `.github/workflows/ci.yml`
- Modify: `Taskfile.yml`
- Modify: `docs/HANDOFF_ACCEPTANCE.md`
- Create: `scripts/clean-old-files.sh`
- Create: `scripts/delivery-test.sh`
- Create: `scripts/delivery/support.py`
- Create: `scripts/delivery/support.yaml`

**Interfaces:**
- Consumes: the commands of phase 2; `test_server` (phase 1, Task 3); the names of objects in the spec's table; the pattern of `scripts/cluster-test.sh`.
- Produces: `scripts/delivery-test.sh <argo-cd|flux>`, with `IMAGE` for a test image that exists; `scripts/clean-old-files.sh <namespace> [--delete]`; `task test:delivery`; the CI job `Delivery Test`.

- [ ] **Step 1: Write the cleanup script**

Create `scripts/clean-old-files.sh`:

```bash
#!/usr/bin/env bash
# Lists the ConfigMaps of a namespace that hold agent files no pod can need any more. With --delete,
# deletes them. Old pods read theirs until a canary ends, and a revert can need it, so neither GitOps
# tool deletes them.
set -euo pipefail

usage() {
  echo "Usage: $0 <namespace> [--delete]"
}
case "${1:-}" in
  -h | --help) usage; exit 0 ;;
  "" | -*) usage >&2; exit 1 ;;
esac
namespace=$1
delete=${2:-}
if [ $# -gt 2 ] || { [ -n "$delete" ] && [ "$delete" != --delete ]; }; then
  usage >&2
  exit 1
fi

echo "context: $(kubectl config current-context), namespace: $namespace" >&2
get() { kubectl --namespace "$namespace" get "$@"; }
# First the ConfigMaps: one that appears later is not looked at. A failed call ends the script, so
# that nothing counts as unused because the cluster did not answer.
maps=$(get configmaps --selector lab/files=hashed --output json)
sets=$(get replicasets.apps --output json)
rollouts=$(get rollouts.argoproj.io --output json)
unused=$(jq --raw-output --null-input \
  --argjson maps "$(jq '[.items[].metadata.name]' <<<"$maps")" \
  --argjson used "$(jq --slurp '[.[].items[].spec.template.spec.volumes[]? |
    .configMap.name?, .projected.sources[]?.configMap.name? | values]' <<<"$sets $rollouts")" \
  '$maps - $used | .[]')
if [ -z "$unused" ]; then
  echo "nothing to delete" >&2
  exit 0
fi
while read -r name; do
  if [ "$delete" = --delete ]; then
    kubectl --namespace "$namespace" delete configmap "$name"
  else
    echo "$name"
  fi
done <<<"$unused"
```

- [ ] **Step 2: Write the stand-ins**

Create `scripts/delivery/support.py`:

```python
"""Stand-ins for the delivery test. The first argument says which one to be.

git    a Git server over HTTP for the repositories in /git
model  an OpenAI-compatible model that answers with its system prompt. "bad" fails until /repair is
       called, "slow" takes a second
users  sends conversations to $AGENT, $RATE each second, and prints how each ended
ask    sends one conversation to the agent in the second argument and prints the answer
"""

import json
import os
import subprocess
import sys
import threading
import time
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def answer(self, status, headers, body):
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Git(Handler):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        body = self.body()
        env = dict(
            os.environ,
            GIT_PROJECT_ROOT="/git",
            GIT_HTTP_EXPORT_ALL="1",
            GIT_CONFIG_COUNT="1",
            GIT_CONFIG_KEY_0="safe.directory",
            GIT_CONFIG_VALUE_0="*",
            GIT_PROTOCOL=self.headers.get("Git-Protocol", ""),
            HTTP_CONTENT_ENCODING=self.headers.get("Content-Encoding", ""),
            PATH_INFO=path,
            QUERY_STRING=query,
            REQUEST_METHOD=self.command,
            CONTENT_TYPE=self.headers.get("Content-Type", ""),
            CONTENT_LENGTH=str(len(body)),
        )
        out = subprocess.run(["git", "http-backend"], input=body, env=env, stdout=subprocess.PIPE)
        head, _, content = out.stdout.partition(b"\r\n\r\n")
        headers = [line.split(": ", 1) for line in head.decode().split("\r\n") if line]
        status = [value for name, value in headers if name == "Status"] or ["200"]
        rest = [(name, value) for name, value in headers if name != "Status"]
        self.answer(int(status[0].split()[0]), rest, content)

    do_POST = do_GET


class Model(Handler):
    repaired = False

    def do_GET(self):
        self.answer(200, [], b"ok")

    def do_POST(self):
        request = json.loads(self.body() or b"{}")
        if self.path == "/repair":
            Model.repaired = True
            return self.answer(200, [], b"ok")
        model = request.get("model")
        time.sleep(1 if model == "slow" else 0.05)
        as_json = [("Content-Type", "application/json")]
        if model == "bad" and not Model.repaired:
            # The client does not try a 400 again.
            return self.answer(400, as_json, b'{"error":{"message":"broken for the test"}}')
        system = [m["content"] for m in request["messages"] if m["role"] in ("system", "developer")]
        # The first ones are gadk's own.
        text = json.dumps(system)
        usage = {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        reply = {"id": "a", "object": "chat.completion", "created": 1, "model": model}
        message = {"role": "assistant", "content": text[-200:]}
        choice = {"index": 0, "finish_reason": "stop"}
        if request.get("stream"):
            reply |= {"object": "chat.completion.chunk", "usage": usage}
            reply["choices"] = [choice | {"delta": message}]
            data = f"data: {json.dumps(reply)}\n\ndata: [DONE]\n\n"
            return self.answer(200, [("Content-Type", "text/event-stream")], data.encode())
        reply |= {"choices": [choice | {"message": message}], "usage": usage}
        self.answer(200, as_json, json.dumps(reply).encode())


def post(url, body):
    # The fixed token of crates/runtime/examples/test_server.rs.
    headers = {"Content-Type": "application/json", "Authorization": "Bearer test-only"}
    request = urllib.request.Request(url, json.dumps(body).encode(), headers)
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def ask(url):
    """One conversation, on connections of its own, so that every pod gets a share of them."""
    session = uuid.uuid4().hex
    post(f"{url}/apps/bot/users/test/sessions/{session}", {})
    message = {"role": "user", "parts": [{"text": "hi"}]}
    run = {"appName": "bot", "userId": "test", "sessionId": session, "newMessage": message}
    events = post(f"{url}/run", run)
    texts = [p.get("text", "") for e in events for p in (e.get("content") or {}).get("parts") or []]
    if not any(texts):
        raise ValueError("no text")
    return " ".join(texts)


def users():
    threads = 8
    # So that they do not all ask at once.
    pause = threads / float(os.environ["RATE"])

    def user(number):
        time.sleep(pause * number / threads)
        while True:
            start = time.time()
            try:
                line = f"ok {ask(os.environ['AGENT'])[-60:]!r}"
            except Exception as e:
                line = f"error {e}"
            print(line, flush=True)
            time.sleep(max(0, pause - (time.time() - start)))

    for number in range(threads):
        threading.Thread(target=user, args=[number]).start()


match sys.argv[1]:
    case "git":
        ThreadingHTTPServer(("", 8000), Git).serve_forever()
    case "model":
        ThreadingHTTPServer(("", 8000), Model).serve_forever()
    case "users":
        users()
    case "ask":
        print(ask(sys.argv[2]))
```

Create `scripts/delivery/support.yaml`:

```yaml
# What the agents of the delivery test talk to. The ConfigMap `support` has support.py.
apiVersion: v1
kind: Service
metadata: { name: prometheus }
spec: { selector: { app: prometheus }, ports: [{ port: 9090 }] }
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: prometheus }
spec:
  selector: { matchLabels: { app: prometheus } }
  template:
    metadata: { labels: { app: prometheus } }
    spec:
      containers:
        - name: prometheus
          image: prom/prometheus:v3.17.0@sha256:a6f2ddb4d32d78318cb4b13444db5bc15121785be19b74599ae1067a9a20761c
          args:
            - --config.file=/etc/prometheus/prometheus.yml
            - --storage.tsdb.path=/prometheus
            - --web.enable-otlp-receiver
            # So that the runs of an earlier attempt are forgotten soon.
            - --query.lookback-delta=30s
          readinessProbe: { httpGet: { path: /-/ready, port: 9090 }, periodSeconds: 1 }
---
apiVersion: v1
kind: Service
metadata: { name: postgres }
spec: { selector: { app: postgres }, ports: [{ port: 5432 }] }
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: postgres }
spec:
  selector: { matchLabels: { app: postgres } }
  template:
    metadata: { labels: { app: postgres } }
    spec:
      containers:
        - name: postgres
          image: postgres:17-alpine@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325
          args: [-c, max_connections=300]
          env: [{ name: POSTGRES_HOST_AUTH_METHOD, value: trust }]
          readinessProbe: { exec: { command: [pg_isready, --host, 127.0.0.1] }, periodSeconds: 1 }
---
apiVersion: v1
kind: Service
metadata: { name: model }
spec: { selector: { app: model }, ports: [{ port: 8000 }] }
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: model }
spec:
  selector: { matchLabels: { app: model } }
  template:
    metadata: { labels: { app: model } }
    spec:
      containers:
        - name: model
          image: python:3-alpine@sha256:13776e2caf0d34b5e76aedb7cec8682d4912b694e2cfda15ec7391124c1d211b
          command: [python, -u, /support/support.py, model]
          readinessProbe: { httpGet: { path: /, port: 8000 }, periodSeconds: 1 }
          volumeMounts: [{ name: support, mountPath: /support }]
      volumes: [{ name: support, configMap: { name: support } }]
```

- [ ] **Step 3: Write the test**

Create `scripts/delivery-test.sh`:

```bash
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
[ "$(rollout "${stuck[0]}" '{.status.readyReplicas}')" = "" ] || fail "an agent without its Secret is ready"
[ "$(kubectl --namespace "$ns" get configmap large-prompts --output json | wc -c)" -gt 400000 ] ||
  fail "the large prompt is not whole"
ask main | grep -qF "Answer number one." || fail "main does not answer with its prompt"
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
[ "$(query "agent_runs_total{revision=\"$ns.main.$good\"}")" != "[]" ] ||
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
only_old() { [ "$(pods main)" = "$(pods main "$good")" ]; }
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
[ -z "$(kubectl get clusterrole evil --ignore-not-found --output name)" ] || fail "there is an evil ClusterRole"
[ -z "$(kubectl --namespace default get configmap evil --ignore-not-found --output name)" ] ||
  fail "there is an evil ConfigMap in another namespace"
until_true 240 "a canary without Prometheus goes back" phase_is main Degraded
[ "$(hash_of main)" = "$bad" ] || fail "a version nobody could check became the stable one"

say "scenario 7: remove agents, at last the only one"
listed=$(scripts/clean-old-files.sh "$ns" 2>/dev/null)
if grep -qxF "$(rollout main '{.spec.template.spec.volumes[0].projected.sources[0].configMap.name}')" <<<"$listed"; then
  fail "the cleanup script lists files in use"
fi
remove() { # <agents>
  for agent in "$@"; do rm -r "$team/deploy/staging/agents/$agent"; done
  in_team lab env update staging
}
gone() { # <agents>
  sync
  for agent in "$@"; do
    [ -z "$(kubectl --namespace "$ns" get rollout "$agent-agent" --ignore-not-found --output name)" ] || return 1
  done
}
remove quiet slow large evil-role evil-space "${stuck[@]}"
merge "only main is left"
until_true 120 "the removed agents are gone" gone quiet slow large "${stuck[@]}"
[ "$(ready_pods main "$bad")" = 3 ] || fail "removing others changed main"
remove main
merge "no agent is left"
until_true 120 "the last agent is gone" gone main
nothing_runs() { [ -z "$(kubectl --namespace "$ns" get pods,replicasets.apps --output name)" ]; }
until_true 120 "its pods are gone" nothing_runs
kubectl --namespace "$ns" create configmap other --from-literal=a=b >/dev/null
scripts/clean-old-files.sh "$ns" --delete >/dev/null
[ -z "$(kubectl --namespace "$ns" get configmaps --selector lab/files=hashed --output name)" ] ||
  fail "the cleanup script left files that nothing uses"
kubectl --namespace "$ns" get configmap other >/dev/null || fail "the cleanup script deleted something else"
say "delivery test, $tool: ok"
```

```bash
chmod +x scripts/clean-old-files.sh scripts/delivery-test.sh
shellcheck scripts/*.sh
```

- [ ] **Step 4: Add the task**

Change `Taskfile.yml`:

```diff
@@ -45,6 +45,14 @@ tasks:
     cmds:
       - ./scripts/cluster-test.sh
 
+  test:delivery:
+    desc: Deliver agents with Argo CD and with Flux on kind clusters made for the test, when Docker is available (add `-- flux` or `-- argo-cd` for one)
+    cmds:
+      - for: { var: TOOLS }
+        cmd: ./scripts/delivery-test.sh {{.ITEM}}
+    vars:
+      TOOLS: '{{.CLI_ARGS | default "argo-cd flux"}}'
+
   fuzz:
     desc: Replay the parser seeds
     cmds:
```

- [ ] **Step 5: Run it, one tool after the other**

A machine with 2 CPUs for Docker has no room for both at once.

Run: `task test:delivery`

Expected: `delivery test, argo-cd: ok` and `delivery test, flux: ok`, each in under 20 minutes after the preparation, which the script enforces. When a scenario fails, find the cause with orchestration:debug first. Never raise a time limit that the spec gives.

- [ ] **Step 6: Add the CI job and the required check**

GitHub shows a matrix job under several names, so `Delivery Test` is a job of its own that needs them.

Change `.github/workflows/ci.yml`:

```diff
@@ -78,6 +78,37 @@ jobs:
           restore-keys: cluster-${{ runner.os }}-
       - run: task test:cluster
 
+  DeliveryTestPerTool:
+    name: Delivery Test (${{ matrix.tool }})
+    needs: QualityAndLint
+    runs-on: ubuntu-latest
+    timeout-minutes: 45
+    strategy:
+      fail-fast: false
+      matrix:
+        tool: [argo-cd, flux]
+    steps:
+      - uses: actions/checkout@v7
+      - uses: jdx/mise-action@v5
+      - uses: actions/cache@v6
+        with:
+          path: |
+            ~/.cargo/registry
+            ~/.cargo/git
+            target
+          key: delivery-${{ runner.os }}-${{ hashFiles('mise.toml', 'Cargo.lock') }}
+          restore-keys: delivery-${{ runner.os }}-
+      - run: task test:delivery -- ${{ matrix.tool }}
+
+  # The required check. It must also fail when a job above was skipped or cancelled.
+  DeliveryTest:
+    name: Delivery Test
+    needs: DeliveryTestPerTool
+    if: always()
+    runs-on: ubuntu-latest
+    steps:
+      - run: test "${{ needs.DeliveryTestPerTool.result }}" = success
+
   FuzzAndSecurity:
     name: Fuzz Smoke, Vulnerability & Secret Scanning
     needs: UnitAndIntegrationTests
```

Change `.github/ruleset.json`:

```diff
@@ -29,6 +29,7 @@
           { "context": "Quality, Handoff Gate & Lint" },
           { "context": "Unit, Integration & Race Tests" },
           { "context": "Cluster Test" },
+          { "context": "Delivery Test" },
           { "context": "Fuzz Smoke, Vulnerability & Secret Scanning" },
           { "context": "Build Artifact & CycloneDX SBOM Attestation" }
         ]
```

Change `docs/HANDOFF_ACCEPTANCE.md`:

```diff
@@ -10,7 +10,7 @@ Complete this when the platform, or an agent on it, moves to another team. `task
 
 ## 2. Repository
 
-- [ ] `scripts/apply-gh-rulesets.sh` has been applied: two reviewers and all five CI checks are required on `main`.
+- [ ] `scripts/apply-gh-rulesets.sh` has been applied: two reviewers and all six CI checks are required on `main`.
 - [ ] CI passes on `main`.
 - [ ] Accounts of people who are leaving have been removed.
 
```

Do not run `scripts/apply-gh-rulesets.sh`: applying it needs the owner's approval.

- [ ] **Step 7: Commit**

```bash
cargo fmt --all
git add scripts Taskfile.yml .github docs/HANDOFF_ACCEPTANCE.md
git commit -m "test: deliver agents with Argo CD and Flux"
```

---

### Task 11: Documents and the example

**Implements:** R22, R24, R25

**Files:**
- Modify: `.agents/skills/incident-triage/SKILL.md`
- Modify: `AGENTS.md`
- Modify: `README.md`
- Test: `crates/lab/tests/deploy.rs`
- Modify: `docs/ARCHITECTURE.md`
- Modify: `docs/DATA_CONTRACTS.md`
- Create: `docs/DELIVERY.md`
- Modify: `docs/RUNBOOK.md`
- Modify: `docs/adr/0004-four-stages.md`
- Modify: `docs/adr/0005-argo-cd-or-flux.md`
- Create: `examples/team/deploy/` (50 files, written by `lab`)
- Modify: `ops/dashboard.json`
- Modify: `scripts/verify-handoff.sh`

**Interfaces:**
- Consumes: everything before.
- Produces: `docs/DELIVERY.md`; the runbook's sections `Canary Went Back`, `Canary Is Paused` and `Agent Does Not Get Ready`; `examples/team/deploy/`.

- [ ] **Step 1: Make the example with `lab`**

```bash
cargo build --package lab
cd examples/team
lab=../../target/debug/lab
image=ghcr.io/sirhco/gadk-ml-platform/runner@sha256:b68384d7facce451ff9def2fd7e8a6d5c431252c73c19cfa9486217b2840f5c2
for env in staging production; do
  $lab env new $env --gitops flux --repository https://github.com/my-org/my-team.git --path examples/team \
    --image $image --prometheus http://prometheus.monitoring:9090 --otlp-endpoint http://collector.monitoring:4318
done
$lab deploy support-bot staging
$lab deploy support-bot production --from staging
$lab validate
```

Expected: `support-bot: ok`, `deploy/production: ok`, `deploy/staging: ok`. The image is release 0.2.0, which does not know the label `revision` yet. The next release changes it with `lab env update`.

- [ ] **Step 2: Keep it current with a test**

Append to the end of `crates/lab/tests/deploy.rs`:

```rust
/// After a change to the templates: `lab env update` and `lab deploy … --from <env>` in the folder.
#[test]
fn the_example_is_what_lab_writes() {
    let said = ok(&repository().join("examples/team"), &["validate"]);
    assert_eq!(
        said,
        "support-bot: ok\ndeploy/production: ok\ndeploy/staging: ok\n"
    );
}
```

Run: `cargo test --package lab --test deploy the_example`

Expected: PASS.

- [ ] **Step 3: Write the guide**

Create `docs/DELIVERY.md`:

````markdown
# Delivery

Brings an agent to a cluster through reviewed pull requests, with Argo CD or Flux. A new version of an agent first gets a few pods, and goes back by itself when it fails more often or gets slower than the old one.

`lab` only writes files. Nothing reaches a cluster until they are merged. What each file holds is in [the contract](DATA_CONTRACTS.md#deployenv).

> This has been tested on kind clusters with Argo CD 3.6.7, Flux 2.10.2, Argo Rollouts 1.11.0 and Prometheus 3.17.0. It has not been tried on Google Cloud. It needs a runner later than 0.2.0: older ones do not report the version of their metrics, so every canary pauses.

## Set up an environment

For the operator. An environment is a folder in `deploy/`, such as `staging`, and a namespace. Use one GitOps tool per cluster.

### 1. Install the tools

- Argo CD with its ApplicationSet controller, or Flux with its source-controller, kustomize-controller and notification-controller. Without the last one, every change waits 40 seconds or more.
- [Argo Rollouts](https://argo-rollouts.readthedocs.io), under both, and its plugin for `kubectl` on the machines of the people on call.
- Postgres, for the sessions.
- For canaries: Prometheus, and an OpenTelemetry collector that takes OTLP over HTTP and gives the metrics to Prometheus with the names of [the contract](DATA_CONTRACTS.md#4-telemetry), `.` written as `_`. Prometheus can also take them itself, with `--web.enable-otlp-receiver` and the endpoint `http://<prometheus>:9090/api/v1/otlp`. The attribute `service.instance.id` must become a label, such as `instance`, or the counters of several pods overwrite each other.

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

Then set this environment's own addresses in `deploy/staging/platform.yaml` and `tools.yaml`. They began as copies of the team's.

### 3. Give access to the repository

- **Argo CD:** add the repository with `argocd repo add` or a Secret, as for any other.
- **Flux:** for a private one, create the Secret in the environment's namespace, set `repository_secret` in `environment.yaml`, and run `lab env update staging`.

### 4. Merge, then apply `setup/`

Merge `deploy/staging/` first, because the tool reads it from Git. Then, once:

```bash
kubectl apply -k deploy/staging/setup
```

It creates the namespace and what the tool needs to find the agents there. The tool may only manage agents in this namespace: no Secrets, no roles, nothing elsewhere.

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

**To production**, bring what staging has, not what `agents/` has now:

```bash
lab deploy my-bot production --from staging
```

It takes the agent and `models.yaml` from staging, and `platform.yaml` and `tools.yaml` from production.

### What happens after the merge

A change to a prompt that the agent already has reaches the running pods, in up to three minutes. Everything else starts new pods:

1. One new pod beside three old ones, for 10 minutes. Then the first check.
2. Half of the pods, for 10 minutes. Then the second check.
3. All pods.

| A check finds | Then |
|---|---|
| Fewer than 20 runs on the new pods | It pauses until a person decides |
| More than 5% of the runs failed, and more than twice the share of the old pods | It goes back |
| The slowest runs (95th percentile) take more than 1.5 times as long as those of the old pods | It goes back |
| No answer from Prometheus, five times in a row | It goes back |

An agent with few users pauses at every canary. Lower the first number, `min-runs`, in its `kustomization.yaml`, or go on by hand. During a canary, requests of one conversation can reach old and new pods.

After a canary went back, Git still has the new version, and the tool shows the agent as degraded. Merge a revert.

## Change a prompt

A deploy brings new versions of a prompt but leaves the environment on the version it uses. It says when they differ. To use the new one:

```bash
lab prompt use my-bot main 2 --in staging
```

Commit it and open a pull request. There is no canary for a prompt: every conversation gets the new version. Try it in staging first.

Versions never change, so a deploy refuses one that has another text than the environment's. Put the old text of that version back in `agents/`, then save the new text with `lab prompt save`; the message has the details. When files of an environment are missing or were edited by hand, get them back from Git: a deploy does not know which versions and labels were there. A prompt that the agent no longer has stays in the environment, because old pods may still read it.

## Go on, stop or go back

These change production, so they need a person's approval. `<ns>` is the environment's namespace.

| When | Do |
|---|---|
| Watch a canary | `kubectl argo rollouts get rollout my-bot-agent -n <ns> --watch` |
| It is paused, and you are sure of it | `kubectl argo rollouts promote my-bot-agent -n <ns>` |
| Stop it now | `kubectl argo rollouts abort my-bot-agent -n <ns>`, then merge a revert |
| It has not finished, or went back | Merge a revert. The old pods are still there, so it takes effect at once |
| It has finished | Merge a revert, which is a new version with a canary of its own, over 20 minutes. `kubectl argo rollouts promote my-bot-agent -n <ns> --full` skips that |
| Only a prompt is bad | `lab prompt use my-bot main 1 --in production`, and merge it |

A person who changes the cluster by hand sees it undone: the tool restores what Git says.

## Update the runner or a setting

```bash
lab env update staging --image ghcr.io/sirhco/gadk-ml-platform/runner@sha256:<digest>
```

It writes `base/`, `setup/` and, for Flux, `gitops/` again. Every agent of the environment then gets new pods, each with its own canary. Do the same without `--image` after you change `environment.yaml` or install another version of `lab`. When it says that `setup/` changed, the operator must apply it again. When it names an agent that needs a new deploy, run the command it prints.

A change to an environment's `platform.yaml`, `tools.yaml` or `specs/` reaches an agent only with a new deploy: `lab deploy my-bot staging --from staging`. `lab validate` prints a note until then.

After a change of `gitops` or `namespace`, the old root objects stay in the cluster and go on managing the agents. Delete them by hand: the `ApplicationSet` and `AppProject` named `agents.<old namespace>`, or Flux's `GitRepository` `agents` and `Kustomization` `root` in the old namespace. Plan it as a move: deleting them can also delete the agents they manage. In one cluster, never give two environments the same namespace: they would overwrite each other's objects. `lab` cannot see that.

**Argo CD:** do not change `path` in `environment.yaml` without care. A path that matches nothing deletes every agent of the environment.

## Remove an agent

```bash
rm -r deploy/staging/agents/my-bot
lab env update staging
```

Merge it. Its pods and objects go; its sessions stay in Postgres. Delete its Secret by hand.

## Clean up old files

Every deploy leaves a ConfigMap with the files of the old version, because old pods and a revert need it. This lists those that nothing uses any more, and with `--delete` deletes them:

```bash
scripts/clean-old-files.sh agents-staging
```

It prints the context of `kubectl` first. Check it.

## Remove an environment

Remove its agents as above and wait until their pods are gone. Then delete what `setup/` made, which includes the namespace with its Secrets:

```bash
kubectl delete -k deploy/staging/setup
```
````

- [ ] **Step 4: Change the runbook, contracts, architecture and decisions**

Change `docs/RUNBOOK.md`:

```diff
@@ -113,6 +113,50 @@ The runner prints the reason to stderr and exits 1.
 | `… is fake` | The agent uses a test model. Name a real one. |
 | `auth: is required` or `sessions: is required` | Complete `platform.yaml`. |
 
+## Canary Went Back
+
+The Rollout is `Degraded`, and Argo CD or Flux shows the agent as degraded. The old version serves everyone, so users are not affected. The commands need the plugin of Argo Rollouts; [the guide](DELIVERY.md#go-on-stop-or-go-back) has them all.
+
+1. Find the check that failed: `kubectl -n <namespace> get analysisruns`, then `kubectl -n <namespace> describe analysisrun <name>`.
+2. Act on its name:
+
+| Check | Do |
+|---|---|
+| `errors` | Follow [High Error Rate](#high-error-rate) for the runs of the new version: add `revision="<namespace>.<agent>.<hash>"` to the queries. The hash is in the name of its pods. |
+| `slowest-runs` | Follow [High Latency](#high-latency) in the same way. |
+| Any, with `Error` instead of `Failed` | Prometheus did not answer. Repair it. The version may be good. |
+| None failed | See [Agent Does Not Get Ready](#agent-does-not-get-ready). |
+
+3. Merge a revert, also when the version is good: Git must say what runs. It takes effect without a canary. To try the version again, merge it again.
+
+## Canary Is Paused
+
+The Rollout is `Paused`. For up to 10 minutes after each step this is normal. If it stays, the reason is `InconclusiveAnalysisRun`: the new pods had too few runs to judge.
+
+1. Look at what they had: `sum by (outcome) (agent_runs_total{revision="<namespace>.<agent>.<hash>"})`.
+2. With a person's approval, go on with `kubectl argo rollouts promote <agent>-agent -n <namespace>`, or merge a revert.
+3. If this agent never has 20 runs in 10 minutes, lower `min-runs` in its `kustomization.yaml`.
+
+## Agent Does Not Get Ready
+
+New pods do not become ready. After 10 minutes the Rollout is `Degraded`; old pods keep serving.
+
+1. `kubectl -n <namespace> describe pod <pod>` shows why it does not start.
+
+| Message | Do |
+|---|---|
+| `secret "<agent>-keys" not found` or `couldn't find key` | Create the Secret or the key. `files/patch.yaml` lists the names. The pod then starts by itself. |
+| `configmap "<agent>-files-…" not found` | It was deleted by hand. Deploy the agent again, or restore the ConfigMap from Git with `kubectl kustomize`. |
+| `ErrImagePull` or `ImagePullBackOff` | Check the digest in `environment.yaml`, and whether the cluster may pull the image. |
+| `Insufficient cpu` or `memory` | Add nodes, or lower `resources` in the agent's `kustomization.yaml`. |
+
+2. If the container starts and ends, read its log and see [Does Not Start](#does-not-start).
+3. If there are no pods, the GitOps tool has not applied the agent. The tool says why:
+   - Argo CD: `kubectl -n argocd describe application <namespace>.<agent>`
+   - Flux: `kubectl -n <namespace> describe kustomizations.kustomize.toolkit.fluxcd.io agent-<agent>`, and `root` when there is no such object.
+
+   `not permitted in project` and `forbidden` mean that the agent's folder has an object that agents may not have. Remove it. An `Application` that was refused can take five minutes to go away after its folder is removed.
+
 ## Experiment Job Does Not Finish
 
 For jobs of `lab submit`. `lab jobs` shows the state and its cause, and `lab logs <job>` the output, until the job is removed 24 hours after its end. [The contract](DATA_CONTRACTS.md#on-a-cluster) lists the states, and [the guide](CLUSTER.md) covers the setup.
@@ -140,6 +184,14 @@ For jobs of `lab submit`. `lab jobs` shows the state and its cause, and `lab log
 
 Needs a person's approval.
 
+For an agent deployed with Argo CD or Flux, the steps are the same for both tools:
+
+- *Prompt.* In a clean checkout, run `lab prompt use <agent> <prompt> <old version> --in <env>`, and merge that change. Running pods pick it up in up to three minutes.
+- *Anything else, during a canary or after it went back.* Revert the commit in `deploy/<env>/`, and merge it. The old pods are still there and take over at once.
+- *Anything else, after the canary finished.* The same, but the old version is then a new one with its own canary, over 20 minutes. `kubectl argo rollouts promote <agent>-agent -n <namespace> --full` skips it.
+
+For an agent deployed in another way:
+
 - *Prompt.* In a clean checkout, point the label at the old version in the prompt's file, and merge that change. Running pods pick it up.
 - *Anything else.* Revert the commit that changed the agent folder or the image, merge and deploy.
 
```

Change `docs/DATA_CONTRACTS.md`:

```diff
@@ -156,6 +156,58 @@ A variant has a `name` and any of `model` (the root agent's), `prompt: { version
 
 In an experiment every prompt, sub-agents' included, stays at the version its `production` label has at the start, or the version the variant sets. Rollouts do not apply.
 
+### `deploy/<env>/`
+
+An environment: where agents run, and what runs there. [The guide](DELIVERY.md) covers its use. `lab validate` without an agent checks every folder in `deploy/` that has an `environment.yaml`.
+
+```text
+deploy/<env>/
+  environment.yaml       written by `lab env new`; edit it, then run `lab env update`
+  platform.yaml          yours
+  tools.yaml, specs/     yours
+  setup/                 written by lab, applied once by the operator
+  base/                  written by lab: what the agents share
+  gitops/                Flux only, written by lab: an entry for each agent
+  agents/<agent>/
+    kustomization.yaml   yours: replicas, CPU and memory, thresholds
+    files/               written by `lab deploy` and `lab prompt use`
+```
+
+The name of an environment follows the rule for agent names.
+
+| Key in `environment.yaml` | Default | Meaning |
+|---|---|---|
+| `gitops` | required | `argo-cd` or `flux` |
+| `repository` | required | URL of the repository, with `https://`, `ssh://` or, for tests, `http://`. `git@host:path` is refused, because Flux does not take it. |
+| `branch` | `main` | The branch that is deployed |
+| `path` | `.` | The team folder, relative to the root of the repository. An absolute path and `..` are refused. |
+| `repository_secret` | none | Flux only: the Secret with the credentials for the repository |
+| `namespace` | required | Where the agents run |
+| `image` | required | The runner, `<name>@sha256:<digest>` |
+| `canary` | required | Whether a new version starts with a few pods |
+| `prometheus` | none | URL that Argo Rollouts asks. Required with a canary. |
+| `env` | none | Plain settings. Only `GOOGLE_CLOUD_PROJECT`, `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_EXPORTER_OTLP_PROTOCOL` are allowed, so that no key ends up here. The endpoint is required with a canary; it is an http or https URL without a user name, a password or a query. The protocol may only be `http/protobuf`, the one the runner sends. |
+
+In `deploy/<env>/platform.yaml`, `listen` must be `0.0.0.0:8080`. A prompt file in `deploy/` must have no `rollouts`.
+
+`files/lab.json` has the version of `lab`, the source (`agents` or an environment), and the SHA-256 of every other file in `files/`.
+
+**What a deploy refuses:** a `fake` model that the agent uses, fallbacks included; files that are not UTF-8, start with a tab, or have a `=` in their path; the characters U+007F to U+009F, U+FFFE and U+FFFF in a file or its name, because Kustomize refuses or changes them; a prompt name too long for a key of a ConfigMap; more than 1,000,000 bytes without the prompts, or 900 KiB of prompts; the links and hidden files that `lab submit` refuses; any link in `deploy/<env>/`, or `deploy/` itself as one; an OpenAPI document outside `deploy/<env>/` or with the name of an agent's file; a folder in `agents/` whose name is no agent name; an agent's folder without its `kustomization.yaml`, `files/`, `lab.json` or a prompt that `lab.json` lists; prompt files edited by hand, and with `--from` any file of the source edited by hand; a prompt version with another text or config than the environment's; a variable that is both a key and a setting, or a key with a name that the platform sets itself, such as `POD_NAME`. A command that fails changes no file. `lab validate` also requires `files` in `resources` of an agent's own `kustomization.yaml`, and refuses a second file named `kustomization.yml` or `Kustomization`.
+
+**In the cluster.** The names are fixed:
+
+| Object | Name |
+|---|---|
+| Rollout, Service (port 80), ServiceAccount, PodDisruptionBudget, NetworkPolicy | `<agent>-agent` |
+| AnalysisTemplate | `<agent>-canary` |
+| ConfigMaps | `<agent>-files-<hash>`, `<agent>-prompts` |
+| Secret, made by the operator | `<agent>-keys`: its keys are the variables that the agent's models, fallbacks, tools and `sessions.url_env` name |
+| `AppProject` and `ApplicationSet`, in `argocd` | `agents.<namespace>` |
+| `Application`, in `argocd` | `<namespace>.<agent>` |
+| Flux's `GitRepository`, root and agent `Kustomization`, in the environment's namespace | `agents`, `root`, `agent-<agent>` |
+
+**Exit codes** of `lab env`, `lab deploy` and `lab prompt use`: 0 success, 1 invalid input, 2 failure while writing.
+
 ## 3. Experiment output
 
 Reports go to `.lab/reports`, which Git ignores, or to `--out`:
@@ -249,6 +301,8 @@ Set `OTEL_EXPORTER_OTLP_ENDPOINT` to export traces, metrics and gadk's event rec
 | `agent.limit.hits` | Counter | `agent`, `limit` |
 | `gen_ai.client.token.usage` | Histogram, tokens | `agent`, `gen_ai.token.type` (`input`, `output`) |
 
+When the environment variable `AGENT_REVISION` is set, every metric also has the label `revision` with its value. `lab deploy` sets it to `<namespace>.<agent>.<hash of the pods>`, by which a canary tells new pods from old ones.
+
 Only a server records these. Experiments run agents with the same names, and must not raise the alerts of the served ones; their cost is in the run record.
 
 `outcome` is `ok`, `error`, `rejected` (the request was not valid) or `cancelled` (the client left). A run ended by a shutdown, or that broke off, is an `error`. The duration of a run does not include sending an answer that is complete. `agent.run.duration` has bucket boundaries on a scale of seconds, 60 among them. `output` tokens include thinking tokens.
```

Change `docs/ARCHITECTURE.md`:

```diff
@@ -64,8 +64,41 @@ Each report has a run record beside it with a hash of the inputs, the Git commit
 
 On a cluster the same runner does the same work. `lab submit` creates one Job and sends the files as a ConfigMap. Kubernetes does not run a failed Job again, and removes it a day after its end. `lab` talks to the cluster only through `kubectl`. The runner stores a copy of the inputs in the bucket before the first model call, and the report at the end. [The guide](CLUSTER.md) covers the setup.
 
+## Delivery
+
+```mermaid
+flowchart LR
+  Agent["agents/"] -->|"lab deploy"| Files["deploy/staging/"]
+  Files -->|"lab deploy --from staging"| Production["deploy/production/"]
+  Files -->|"pull request"| Git["main branch"]
+  Production -->|"pull request"| Git
+  Git --> Tool["Argo CD or Flux"]
+  Tool --> Rollout["Argo Rollouts"]
+  Rollout --> Pods["Pods (runner)"]
+  Pods -->|"metrics with revision"| Prometheus
+  Prometheus -->|"errors and times"| Rollout
+```
+
+`lab` writes plain Kustomize folders and never contacts the cluster or Git. The same files serve both tools; only `setup/` and `gitops/` differ.
+
+An agent's files are in two ConfigMaps. One holds the prompts under a fixed name, so a change reaches running pods. The other holds the rest under a name with a hash, so a change starts new pods. Both appear in one folder in the pod. Neither tool deletes the second kind, because old pods need theirs until a canary ends.
+
+Argo Rollouts gives the new version a quarter of the pods, then half, and compares its errors and times with those of the old pods. [The guide](DELIVERY.md) has the rules.
+
+| Module of `crates/lab` | Purpose |
+|---|---|
+| `env` | Creates and updates an environment |
+| `deploy` | Collects, checks and writes an agent's files |
+| `render` | The Kubernetes files, from an environment and an agent |
+| `stage` | Puts folders in place all at once, or changes nothing |
+| `prompt` | Saves prompt versions, and merges them into an environment |
+| `check` | What `lab validate` checks in `deploy/` |
+
+`crates/runtime/examples/test_server.rs` is the runner's server with a fixed token. Only the delivery test uses it.
+
 ## Decisions
 
 - [ADR-0002](adr/0002-ai-service-guardrails.md): guardrails for model calls
 - [ADR-0003](adr/0003-config-first-agents.md): agents are configuration
 - [ADR-0004](adr/0004-four-stages.md): four stages and two ways to roll out
+- [ADR-0005](adr/0005-argo-cd-or-flux.md): Argo CD or Flux
```

Change `docs/adr/0004-four-stages.md`:

```diff
@@ -13,15 +13,17 @@ Build it in four stages. Each is useful alone.
 
 1. **Local lab.** The agent format, the runner, `lab` and the image.
 2. **Cluster experiments.** The same experiments as Kubernetes jobs, with reports in Cloud Storage.
-3. **Delivery.** Helm, Argo CD or Flux ([ADR-0005](0005-argo-cd-or-flux.md)), and canary releases, tested on a local cluster.
+3. **Delivery**, in two parts. 3a: Kustomize folders, Argo CD or Flux ([ADR-0005](0005-argo-cd-or-flux.md)), and canary releases, tested on a local cluster. 3b: prompt rollouts to a share of sessions, with a rollback that merges by itself.
 4. **Google Cloud.** Terraform for GKE, Workload Identity, promotion between environments, and evals that block a merge.
 
 Two rollout mechanisms, because two kinds of change carry different risks:
 
 - **Code, model, tool and limit changes** roll out as a new pod revision through a canary that is stopped when errors or latency rise.
-- **Prompt changes** roll out inside running pods, through gadk's prompt labels. A share of sessions gets the new version, and a session never switches midway. When a check fails, a pull request that returns to the old version merges by itself.
+- **Prompt changes** roll out inside running pods, through gadk's prompt labels. A share of sessions gets the new version, and a session stays on one version while that share stays the same. When a check fails, a pull request that returns to the old version merges by itself.
 
-That automatic merge does not exist yet. Today `AGENTS.md` requires a person's approval for every rollback, and `.github/ruleset.json` requires two reviews. Stage 3 must change both, for exactly this case: a pull request that only returns a prompt label to its previous version. Until then a person approves it.
+That automatic merge does not exist yet. Today `AGENTS.md` requires a person's approval for every rollback by hand, and `.github/ruleset.json` requires two reviews. Stage 3b must change both, for exactly this case: a pull request that only returns a prompt label to its previous version. Until then a person approves it.
+
+A canary that goes back by itself needs no approval, because it changes nothing in Git and returns to the version that people approved. Promoting or stopping one by hand does.
 
 Delivery uses GitHub Actions for CI, and Argo CD or Flux in the cluster. Sessions are in Postgres, so any pod can continue any conversation.
 
@@ -31,4 +33,4 @@ Serving our own models is not in these stages. Such a server joins through `mode
 
 - Researchers can work from stage 1, before a cluster exists.
 - The agent folder is the contract between stages, so changes to it need care.
-- Operators must know both rollout mechanisms; the runbook will cover each when it is built.
+- Operators must know both rollout mechanisms; the runbook covers each once it is built.
```

Change `docs/adr/0005-argo-cd-or-flux.md`:

```diff
@@ -11,19 +11,17 @@ ADR-0004 planned delivery with Argo CD only. Many teams already run Flux, and a
 
 Support both Argo CD and Flux v2. An operator picks one per cluster.
 
-- **One shared part.** The Helm chart, the values per environment and the agent folders are the same for both tools and name neither.
-- **Two thin parts.** Each tool gets its own small folder with only its own resources: `Application` and `AppProject` for Argo CD; sources, `Kustomization` and `HelmRelease` for Flux.
-- **One flow in Git.** CI builds the image and opens a pull request that changes the digest. Neither tool's image updater is needed, so promotion and rollback work the same way in both.
+- **One shared part.** The Kustomize folders of the agents are the same for both tools. Only annotations that keep old files from being deleted name them, both at once.
+- **Two thin parts.** Each tool gets its own small folder with only its own resources: `Application` and `AppProject` for Argo CD; a source and `Kustomization` objects for Flux. There is no Helm chart: patches of single fields are enough, and the files in Git are what the cluster gets.
+- **One flow in Git.** `lab` writes the files, and a person opens a pull request. CI builds no image per agent. The runner's digest changes in the same way, with `lab env update`. Neither tool's image updater is needed, so promotion and rollback work the same way in both.
 - **Equal support.** Stage 3 runs the same delivery test on a local cluster once with each tool. A feature that works with only one of them is documented as such.
 
 Stage 3 pins the exact versions, starting from the latest stable release of each.
 
-## Open
-
-The canary tool: Argo Rollouts under both, or Argo Rollouts with Argo CD and Flagger with Flux. The stage 3 spec decides.
+- **One canary tool.** Argo Rollouts runs under both, so canaries work the same way and there is one set of runbook steps.
 
 ## Consequences
 
 - Stages 1 and 2 do not change: neither depends on a GitOps tool.
-- Stage 3 grows by one adapter, a second delivery test and a second set of runbook steps.
+- Stage 3 grows by one adapter, a second delivery test and a few runbook steps for each tool.
 - The repository's name should not contain one of the tools. The planned name is `gadk-ml-platform`.
```

- [ ] **Step 5: Change the rules, the readme and the checks**

Change `AGENTS.md`:

````diff
@@ -10,6 +10,7 @@ Run checks through `Taskfile.yml`, which CI uses too. `mise.toml` pins the tools
 task ci               # lint, tests, seeds, security, build
 task verify-handoff   # docs, runbook anchors, seeds, tasks, skills, no placeholders
 task test:cluster     # experiments on a kind cluster of its own; needs Docker
+task test:delivery    # deploys with Argo CD and with Flux on kind clusters of its own; needs Docker
 ```
 
 Never weaken a lint, skip a test, ignore a failed security check or bypass `scripts/verify-handoff.sh`.
@@ -33,8 +34,10 @@ Never weaken a lint, skip a test, ignore a failed security check or bypass `scri
 | A metric or its labels | `docs/DATA_CONTRACTS.md`, `ops/alerts.yaml`, `ops/dashboard.json` |
 | An alert | Its section in `docs/RUNBOOK.md` |
 | A limit | `docs/DATA_CONTRACTS.md`, and tests for `/run`, `/run_sse` and experiments |
-| A task in `Taskfile.yml` | Keep the standard names (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `test:cluster`, `fuzz`, `sec`, `build`, `ci`). Update the list in `scripts/verify-handoff.sh`, `.github/workflows/ci.yml`, and the docs and skills that name the task |
+| A task in `Taskfile.yml` | Keep the standard names (`setup`, `fmt`, `lint`, `test:unit`, `test:integration`, `test:race`, `test:cluster`, `test:delivery`, `fuzz`, `sec`, `build`, `ci`). Update the list in `scripts/verify-handoff.sh`, `.github/workflows/ci.yml`, and the docs and skills that name the task |
 | `cluster.yaml`, the job or the researcher role | `docs/DATA_CONTRACTS.md`, `docs/CLUSTER.md`, `deploy/experiments/`, `scripts/cluster-test.sh` |
+| `environment.yaml`, the templates in `crates/lab/templates/deploy/`, or what `lab` writes to `deploy/` | `docs/DATA_CONTRACTS.md`, `docs/DELIVERY.md`, `crates/lab/tests/expected/`, `examples/team/deploy/`, `scripts/delivery-test.sh` |
+| A query of the canary | `scripts/query-test.sh` |
 | A CI job's name | `.github/ruleset.json` |
 | How the platform is split or delivered | An ADR in `docs/adr/` |
 
@@ -48,6 +51,6 @@ Load the matching skill from `.agents/skills/` before you start:
 
 ## 5. What an agent may do alone
 
-- **Alone:** read code, run the tasks above, use `lab` with `fake` models only and without `--live-tools`, use `lab submit` with `fake` models only, on a cluster it created for a test, read `/healthz` and `/readyz`, draft pull requests.
-- **With a person's approval:** anything that changes production, including deployments, rollbacks, moving a deployed `production` prompt label, rotating secrets, applying `scripts/apply-gh-rulesets.sh` without `--dry-run`, and deleting resources. Also anything that calls a paid model or uses `--live-tools`, and `lab submit`, `lab stop` and `kubectl` on any other cluster.
+- **Alone:** read code, run the tasks above, use `lab` with `fake` models only and without `--live-tools`, use `lab submit` with `fake` models only, on a cluster it created for a test, use `lab env`, `lab deploy` and `lab prompt use`, which only write files, read `/healthz` and `/readyz`, draft pull requests.
+- **With a person's approval:** anything that changes production, including deployments, rollbacks, promoting or aborting a canary, merging a change to `deploy/`, moving a deployed `production` prompt label, rotating secrets, applying `scripts/apply-gh-rulesets.sh` without `--dry-run`, and deleting resources. Also anything that calls a paid model or uses `--live-tools`, and `lab submit`, `lab stop` and `kubectl` on any other cluster. A canary that goes back by itself needs no approval.
 - **Never:** paste conversations, personal data, tokens or secrets into prompts, issues or logs. Share only `trace_id`, session ID, agent name, outcome and limit name.
````

Change `README.md`:

````diff
@@ -6,7 +6,7 @@ The platform is built on [gadk](https://github.com/sirhco/gadk-rust), a communit
 
 > **In active development.** Commands, file formats and setup can change between versions, and nothing has been tried on Google Cloud yet.
 >
-> Stage 2 of 4: experiments run on your machine or on a Kubernetes cluster. Later stages add GitOps delivery with Argo CD or Flux, canary releases, and Google Cloud infrastructure. See [ADR-0004](docs/adr/0004-four-stages.md).
+> Stage 3 of 4 has begun: experiments run on your machine or on a Kubernetes cluster, and agents are delivered with Argo CD or Flux and canary releases. Gradual prompt rollouts and Google Cloud infrastructure come later. See [ADR-0004](docs/adr/0004-four-stages.md).
 
 ## Try it
 
@@ -47,14 +47,15 @@ agents/my-bot/
   evals/smoke.yaml          test conversations
   experiments/first.yaml    variants to compare
   deploy.yaml               optional limits
+deploy/staging/             optional: an environment, mostly written by `lab`
 ```
 
-[docs/DATA_CONTRACTS.md](docs/DATA_CONTRACTS.md) describes every file. To run experiments on a cluster, see [docs/CLUSTER.md](docs/CLUSTER.md).
+[docs/DATA_CONTRACTS.md](docs/DATA_CONTRACTS.md) describes every file. To run experiments on a cluster, see [docs/CLUSTER.md](docs/CLUSTER.md). To deploy agents, see [docs/DELIVERY.md](docs/DELIVERY.md).
 
 | Command | Result |
 |---|---|
 | `lab new <agent>` | Create an agent folder |
-| `lab validate [agent]` | Check one agent or all, without calling anything |
+| `lab validate [agent]` | Check one agent, or all and every environment, without calling anything |
 | `lab run <agent> [message] [--live-tools]` | Send one message, or chat |
 | `lab experiment <agent> <name> [--out <folder or gs:// URL>]` | Compare variants and store a report. Ctrl-C stops it and keeps what has finished. |
 | `lab submit <agent> <name> [--detach]` | Run the experiment on a cluster and follow it. Ctrl-C ends only the following. |
@@ -62,6 +63,10 @@ agents/my-bot/
 | `lab logs <job>` | Print a job's output and follow it |
 | `lab stop <job>` | Stop a job, which keeps what has finished |
 | `lab prompt save <agent> <prompt> --file <path> [--label production]` | Add a prompt version |
+| `lab env new <env> --gitops <argo-cd or flux> …` | Create an environment in `deploy/` |
+| `lab env update <env> [--image <image>]` | Write its shared files again |
+| `lab deploy <agent> <env> [--from <env>]` | Write an agent's files for an environment |
+| `lab prompt use <agent> <prompt> <version> --in <env>` | Use a prompt version in an environment |
 | `lab serve <agent> [--live-tools] [--listen <address>]` | Serve on this machine |
 
 `lab run` and `lab serve` use the test endpoints of tools, unless given `--live-tools`.
@@ -91,7 +96,7 @@ curl -X POST localhost:8080/run_sse -H 'Content-Type: application/json' -d '{
 | `crates/lab` | The researcher's command |
 | `examples/team` | An example team folder |
 | `deploy/experiments` | What an operator applies for each team that runs experiments on a cluster |
-| `docs/` | [Architecture](docs/ARCHITECTURE.md), [experiments on a cluster](docs/CLUSTER.md), [contracts](docs/DATA_CONTRACTS.md), [runbook](docs/RUNBOOK.md), decisions and the [handoff checklist](docs/HANDOFF_ACCEPTANCE.md) |
+| `docs/` | [Architecture](docs/ARCHITECTURE.md), [experiments on a cluster](docs/CLUSTER.md), [delivery](docs/DELIVERY.md), [contracts](docs/DATA_CONTRACTS.md), [runbook](docs/RUNBOOK.md), decisions and the [handoff checklist](docs/HANDOFF_ACCEPTANCE.md) |
 | `ops/` | Alerts, a dashboard and a local telemetry viewer |
 
 ```bash
````

Change `.agents/skills/incident-triage/SKILL.md`:

```diff
@@ -25,6 +25,9 @@ Read-only. Never deploy, roll back, move a prompt label or rotate a secret witho
    | `limit reached: …`, `agent.limit.hits` | `#runs-reach-a-limit` |
    | An old prompt still in use | `#prompt-does-not-change` |
    | The process exits at startup | `#does-not-start` |
+   | A Rollout that is `Degraded` | `#canary-went-back` |
+   | A Rollout that stays `Paused` | `#canary-is-paused` |
+   | New pods that do not become ready | `#agent-does-not-get-ready` |
 
 3. Report the `git_sha` and `build_id` from the logs, one or two `trace_id` values, the likely cause with its evidence, the runbook's fix, and how to confirm it worked.
 4. Wait for approval before anything that changes the system.
```

Change `scripts/verify-handoff.sh`:

```diff
@@ -54,6 +54,7 @@ REQUIRED_FILES=(
   "Dockerfile"
   "examples/team/models.yaml"
   "examples/team/cluster.yaml"
+  "examples/team/deploy/staging/environment.yaml"
   "deploy/experiments/kustomization.yaml"
   "Cargo.lock"
   "Taskfile.yml"
@@ -63,6 +64,7 @@ REQUIRED_FILES=(
   "docs/ARCHITECTURE.md"
   "docs/CLUSTER.md"
   "docs/DATA_CONTRACTS.md"
+  "docs/DELIVERY.md"
   "docs/RUNBOOK.md"
   "docs/HANDOFF_ACCEPTANCE.md"
   "docs/adr/0002-ai-service-guardrails.md"
@@ -81,8 +83,11 @@ REQUIRED_FILES=(
   ".github/dependabot.yml"
   ".github/ruleset.json"
   "scripts/apply-gh-rulesets.sh"
+  "scripts/clean-old-files.sh"
   "scripts/cluster-test.sh"
+  "scripts/delivery-test.sh"
   "scripts/image-test.sh"
+  "scripts/query-test.sh"
   "scripts/smoke-test.sh"
   "scripts/verify-handoff.sh"
 )
@@ -200,7 +205,7 @@ import pathlib, re, sys
 
 required = [
     "setup", "fmt", "lint", "test:unit", "test:integration",
-    "test:race", "test:cluster", "fuzz", "sec", "build", "ci", "verify-handoff", "smoke",
+    "test:race", "test:cluster", "test:delivery", "fuzz", "sec", "build", "ci", "verify-handoff", "smoke",
 ]
 text = pathlib.Path("Taskfile.yml").read_text(encoding="utf-8")
 tasks = text.split("\ntasks:\n", 1)[-1]
```

- [ ] **Step 6: Add the panel**

Change `ops/dashboard.json`:

```diff
@@ -118,6 +118,30 @@
           "legendFormat": "{{gen_ai_token_type}}"
         }
       ]
+    },
+    {
+      "id": 5,
+      "type": "timeseries",
+      "title": "Runs by revision",
+      "description": "During a canary, new pods beside old ones. Failed runs are shown separately.",
+      "gridPos": {
+        "h": 8,
+        "w": 24,
+        "x": 0,
+        "y": 16
+      },
+      "targets": [
+        {
+          "refId": "A",
+          "expr": "sum by (revision) (rate(agent_runs_total{agent=~\"$agent\",revision!=\"\"}[5m]))",
+          "legendFormat": "{{revision}}"
+        },
+        {
+          "refId": "B",
+          "expr": "sum by (revision) (rate(agent_runs_total{agent=~\"$agent\",revision!=\"\",outcome=\"error\"}[5m]))",
+          "legendFormat": "{{revision}} failed"
+        }
+      ]
     }
   ]
 }
```

- [ ] **Step 7: Follow the guide once**

Read `docs/DELIVERY.md` as an operator and compare every command with `lab <command> --help` and `scripts/delivery-test.sh`. Every requirement in the spec's "Documents" section must have its change.

- [ ] **Step 8: Run every check**

Run: `task ci && task verify-handoff && task test:cluster`

Expected: PASS. `task verify-handoff` counts 44 required files.

- [ ] **Step 9: Commit**

```bash
cargo fmt --all
git add docs examples ops AGENTS.md README.md .agents scripts/verify-handoff.sh crates/lab/tests/deploy.rs
git commit -m "docs: delivery with Argo CD or Flux"
```
