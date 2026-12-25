#!/usr/bin/env bash
# Lists the ConfigMaps of a namespace that hold agent files no pod can need any more. With --delete,
# deletes them. Old pods read theirs until a canary ends, and a revert can need it, so neither GitOps
# tool deletes them.
set -euo pipefail

usage() {
  echo "Usage: $0 <namespace> [--delete]"
  echo "With --delete, no deploy or revert may be in progress in the namespace."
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

context=$(kubectl config current-context)
[ -n "$context" ] || { echo "there is no current context" >&2; exit 1; }
echo "context: $context, namespace: $namespace" >&2
get() { kubectl --namespace "$namespace" get "$@" --output json; }
# A failed call ends the script, so that nothing counts as unused because the cluster did not answer.
without_used() { # <names, as a JSON list>
  local sets rollouts
  sets=$(get replicasets.apps) || return 1
  rollouts=$(get rollouts.argoproj.io) || return 1
  jq --slurp --compact-output --argjson names "$1" '$names - [.[].items[].spec.template.spec.volumes[]? |
    .configMap.name?, .projected.sources[]?.configMap.name? | values]' <<<"$sets $rollouts"
}
# First the ConfigMaps: one that appears later is not looked at.
maps=$(get configmaps --selector lab/files=hashed)
names=$(jq --compact-output '[.items[].metadata.name]' <<<"$maps")
names=$(without_used "$names")
# Again, right before the deletes: a version merged since then can use one of them.
[ "$delete" != --delete ] || names=$(without_used "$names")
if [ "$names" = "[]" ]; then
  echo "nothing to delete" >&2
elif [ "$delete" = --delete ]; then
  jq --raw-output '.[]' <<<"$names" | xargs kubectl --namespace "$namespace" delete configmap
else
  jq --raw-output '.[]' <<<"$names"
fi
