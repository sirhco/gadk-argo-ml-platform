#!/usr/bin/env bash
set -euo pipefail

# Applies the GitHub repository branch ruleset defined in .github/ruleset.json
# to refs/heads/main using the GitHub CLI (`gh api`).
#
# Usage:
#   ./scripts/apply-gh-rulesets.sh --repo owner/production-blueprint [--dry-run]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
RULESET_FILE="${REPO_ROOT}/.github/ruleset.json"

REPO=""
DRY_RUN=false

usage() {
  cat <<'EOF'
Usage: apply-gh-rulesets.sh --repo <owner/repo> [--dry-run]
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo)
      if [[ $# -lt 2 ]]; then
        echo "Error: --repo requires a value." >&2
        usage
        exit 1
      fi
      REPO="$2"
      shift 2
      ;;
    --dry-run) DRY_RUN=true; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage; exit 1 ;;
  esac
done

if [[ -z "${REPO}" ]]; then
  echo "Error: --repo <owner/repo> is required." >&2
  usage
  exit 1
fi

if [[ ! -f "${RULESET_FILE}" ]]; then
  echo "Error: Ruleset file not found at ${RULESET_FILE}" >&2
  exit 1
fi

command -v jq >/dev/null 2>&1 || { echo "Error: jq is required." >&2; exit 1; }
jq empty "${RULESET_FILE}"

RULESET_NAME="$(jq -r '.name' "${RULESET_FILE}")"

if [[ "${DRY_RUN}" == "true" ]]; then
  echo "[dry-run] Would POST ${RULESET_FILE} (${RULESET_NAME}) to repos/${REPO}/rulesets:"
  echo "[dry-run] gh api --method POST -H 'Accept: application/vnd.github+json' repos/${REPO}/rulesets --input ${RULESET_FILE}"
  exit 0
fi

command -v gh >/dev/null 2>&1 || { echo "Error: GitHub CLI (gh) is required." >&2; exit 1; }

echo "Applying GitHub ruleset '${RULESET_NAME}' from ${RULESET_FILE} to ${REPO}..."
gh api \
  --method POST \
  -H "Accept: application/vnd.github+json" \
  "repos/${REPO}/rulesets" \
  --input "${RULESET_FILE}"

echo "GitHub branch ruleset applied cleanly."
