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


def series(revision, ok, bad=0, buckets=None, values=lambda n: f"{n}x20", pod="a"):
    label = f'revision="ns.bot.{revision}",instance="{pod}"'
    out = [(f'agent_runs_total{{{label},outcome="ok"}}', values(ok))]
    if bad:
        out.append((f'agent_runs_total{{{label},outcome="error"}}', values(bad)))
    for le, share in buckets or []:
        name = f'agent_run_duration_seconds_bucket{{{label},le="{le}"}}'
        out.append((name, values(round((ok + bad) * share))))
    return out


def new(ok, bad=0, buckets=None, pod="a"):
    """New pods have had their runs for a while."""
    return series("NEW", ok, bad, buckets, pod=pod)


def old(ok, bad=0, buckets=None, pod="a", start=0, end=20):
    """Old pods have this many more every minute, from one minute to another. The checks are at 15."""
    values = lambda n: f"0x{start} {n}+{n}x{end - start - 1} {n * (end - start)}x20"
    return series("OLD", ok, bad, buckets, values, pod)


# The 95th percentile is 0.95, and for the other two 1.45 and 1.40 times that, or 1.55 and 1.47.
fast = [("1", 1), ("1.5", 1), ("+Inf", 1)]
just_ok = [("1", 0), ("1.4", 1), ("+Inf", 1)]
too_slow = [("1", 0), ("1.5", 1), ("+Inf", 1)]
# The 95th percentile is 0.99, but the 99th is 4; and 4.8.
few_slow = [("1", 0.96), ("5", 1), ("+Inf", 1)]
all_slow = [("1", 0), ("5", 1), ("+Inf", 1)]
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
    # Only the last 10 minutes of the old pods count, and all of them.
    ("6 % bad, old pods bad long ago", new(94, 6) + old(10) + old(0, 50, None, "b", 0, 4), 100, 1, 0),
    ("6 % bad, old pods bad 5 minutes ago", new(94, 6) + old(10) + old(0, 9, None, "b", 7, 10), 100, 0, 0),
    ("9 % bad, old 10 %, once more runs", new(91, 9) + old(9, 1) + old(9000, 0, None, "b", 0, 4), 100, 0, 0),
    ("much slower, old pods slow long ago", new(100, 0, too_slow) + old(10, 0, fast) + old(50, 0, too_slow, "b", 0, 4), 100, 0, 1),
    ("much slower, old pods slow 5 minutes ago", new(100, 0, too_slow) + old(10, 0, fast) + old(50, 0, too_slow, "b", 7, 10), 100, 0, 0),
    # Several pods count as one.
    ("4 % bad in one of two pods", new(50) + new(46, 4, None, "b") + old(10), 100, 0, 0),
    ("6 % bad in two pods", new(47, 3) + new(47, 3, None, "b") + old(10), 100, 1, 0),
    ("10 % bad, old 4 % in one of two pods", new(90, 10) + old(60, 4) + old(40, 0, None, "b"), 100, 1, 0),
    ("6 % bad, old 4 % in two pods", new(94, 6) + old(60, 2) + old(40, 2, None, "b"), 100, 0, 0),
    ("one of two pods much slower", new(60, 0, fast) + new(40, 0, too_slow, "b") + old(100, 0, fast), 100, 0, 1),
    ("much slower, like one of two old pods", new(100, 0, too_slow) + old(60, 0, fast) + old(40, 0, too_slow, "b"), 100, 0, 0),
    # The slowest 4 % do not count.
    ("4 % much slower", new(100, 0, few_slow) + old(100, 0, fast), 100, 0, 0),
    ("much slower, old 4 % too", new(100, 0, all_slow) + old(100, 0, few_slow), 100, 0, 1),
]
# promtool prints the expression of a failed test, but not the name of its case.
tests = [
    {
        "name": name,
        "interval": "1m",
        "input_series": [{"series": s, "values": v} for s, v in data],
        "promql_expr_test": [
            {"expr": f"# case: {name}\n{q}", "eval_time": "15m", "exp_samples": [{"labels": "{}", "value": want}]}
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
