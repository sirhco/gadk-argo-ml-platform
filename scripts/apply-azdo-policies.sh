#!/usr/bin/env bash
set -euo pipefail

# Applies Azure DevOps branch policies defined in .azuredevops/branch-policies.json
# to refs/heads/main using the Azure DevOps CLI extension (`az repos policy`).
#
# Usage:
#   ./scripts/apply-azdo-policies.sh --org https://dev.azure.com/contoso --project Platform --repo production-blueprint --build-def-id 42 [--dry-run]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
POLICY_FILE="${REPO_ROOT}/.azuredevops/branch-policies.json"

ORG=""
PROJECT=""
REPO=""
BUILD_DEF_ID=""
DRY_RUN=false

usage() {
  cat <<'EOF'
Usage: apply-azdo-policies.sh --org <org-url> --project <project> --repo <repo-name> --build-def-id <id> [--dry-run]
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --org) ORG="$2"; shift 2 ;;
    --project) PROJECT="$2"; shift 2 ;;
    --repo) REPO="$2"; shift 2 ;;
    --build-def-id) BUILD_DEF_ID="$2"; shift 2 ;;
    --dry-run) DRY_RUN=true; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage; exit 1 ;;
  esac
done

if [[ -z "${ORG}" || -z "${PROJECT}" || -z "${REPO}" || -z "${BUILD_DEF_ID}" ]]; then
  echo "Error: --org, --project, --repo, and --build-def-id are required." >&2
  usage
  exit 1
fi

if [[ ! -f "${POLICY_FILE}" ]]; then
  echo "Error: Policy file not found at ${POLICY_FILE}" >&2
  exit 1
fi

command -v jq >/dev/null 2>&1 || { echo "Error: jq is required." >&2; exit 1; }

BRANCH="$(jq -r '.branch' "${POLICY_FILE}")"
MIN_REVIEWERS="$(jq -r '.policies.minimumReviewers.minimumApproverCount' "${POLICY_FILE}")"
RESET_ON_PUSH="$(jq -r '.policies.minimumReviewers.resetOnSourcePush' "${POLICY_FILE}")"
BUILD_DISPLAY="$(jq -r '.policies.buildValidation.displayName' "${POLICY_FILE}")"
VALID_DURATION="$(jq -r '.policies.buildValidation.validDurationMinutes' "${POLICY_FILE}")"

run_az() {
  if [[ "${DRY_RUN}" == "true" ]]; then
    echo "[dry-run] az $*"
  else
    az "$@"
  fi
}

if [[ "${DRY_RUN}" != "true" ]]; then
  command -v az >/dev/null 2>&1 || { echo "Error: Azure CLI (az) is required." >&2; exit 1; }
  REPO_ID="$(az repos show --org "${ORG}" --project "${PROJECT}" --repository "${REPO}" --query id -o tsv)"
else
  REPO_ID="dry-run-repo-id"
fi

echo "Applying Azure DevOps branch policies from ${POLICY_FILE} to ${BRANCH} (${REPO})..."

run_az repos policy approver-count create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true \
  --minimum-approver-count "${MIN_REVIEWERS}" \
  --creator-vote-counts false \
  --allow-downvotes false \
  --reset-on-source-push "${RESET_ON_PUSH}"

run_az repos policy comment-required create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true

run_az repos policy work-item-linking create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true

run_az repos policy build create \
  --org "${ORG}" \
  --project "${PROJECT}" \
  --repository-id "${REPO_ID}" \
  --branch "${BRANCH}" \
  --blocking true \
  --enabled true \
  --build-definition-id "${BUILD_DEF_ID}" \
  --display-name "${BUILD_DISPLAY}" \
  --valid-duration "${VALID_DURATION}" \
  --queue-on-source-update-only true \
  --manual-queue-only false

echo "Azure DevOps branch policies applied cleanly."
