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
