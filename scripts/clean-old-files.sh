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
