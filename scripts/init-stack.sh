#!/usr/bin/env bash
set -euo pipefail

# Promotes a chosen stack to the repository root, optionally selects a minimal
# service starter (--mode minimal), and prunes unused stacks/forges cleanly.
#
# Usage:
#   ./scripts/init-stack.sh <go|rust|dotnet|python|typescript> [--forge azdo|github|both] [--mode reference|minimal]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TARGET_STACK=""
FORGE="both"
MODE="reference"

usage() {
  cat <<'EOF'
Usage: init-stack.sh <go|rust|dotnet|python|typescript> [--forge azdo|github|both] [--mode reference|minimal]
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --forge)
      if [[ $# -lt 2 ]]; then
        echo "Error: --forge requires a value (azdo|github|both)." >&2
        usage
        exit 1
      fi
      FORGE="$2"
      shift 2
      ;;
    --mode)
      if [[ $# -lt 2 ]]; then
        echo "Error: --mode requires a value (reference|minimal)." >&2
        usage
        exit 1
      fi
      MODE="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "Error: Unknown option '$1'." >&2
      usage
      exit 1
      ;;
    *)
      if [[ -n "${TARGET_STACK}" ]]; then
        echo "Error: Unexpected extra argument '$1'." >&2
        usage
        exit 1
      fi
      TARGET_STACK="$1"
      shift
      ;;
  esac
done

if [[ -z "${TARGET_STACK}" ]]; then
  usage >&2
  exit 1
fi

case "${TARGET_STACK}" in
  go) MANIFEST_KEY="go.mod" ;;
  rust) MANIFEST_KEY="Cargo.toml" ;;
  dotnet) MANIFEST_KEY="WebhookIngestor.sln" ;;
  python) MANIFEST_KEY="pyproject.toml" ;;
  typescript) MANIFEST_KEY="package.json" ;;
  *)
    echo "Error: Unsupported stack '${TARGET_STACK}'. Supported stacks: go, rust, dotnet, python, typescript." >&2
    exit 1
    ;;
esac

case "${FORGE}" in
  azdo|github|both) ;;
  *)
    echo "Error: Unsupported forge '${FORGE}'. Supported values: azdo, github, both." >&2
    exit 1
    ;;
esac

case "${MODE}" in
  reference|minimal) ;;
  *)
    echo "Error: Unsupported mode '${MODE}'. Supported values: reference, minimal." >&2
    exit 1
    ;;
esac

if [[ -f "${REPO_ROOT}/Taskfile.stack.yml" ]]; then
  echo "Error: Repository root already contains Taskfile.stack.yml." >&2
  exit 1
fi

if [[ "${MODE}" == "minimal" && -d "${REPO_ROOT}/templates/minimal/${TARGET_STACK}" ]]; then
  STACK_SRC="${REPO_ROOT}/templates/minimal/${TARGET_STACK}"
else
  STACK_SRC="${REPO_ROOT}/stacks/${TARGET_STACK}"
fi

if [[ ! -d "${STACK_SRC}" ]]; then
  echo "Error: Source stack directory '${STACK_SRC}' does not exist (has init-stack already been run?)." >&2
  exit 1
fi

echo "Promoting stack '${TARGET_STACK}' (mode=${MODE}, forge=${FORGE}) from ${STACK_SRC#"${REPO_ROOT}/"} to repository root..."

# Copy chosen stack files to repo root
cp -R "${STACK_SRC}/." "${REPO_ROOT}/"

# Remove unused stacks and templates directories cleanly
rm -rf "${REPO_ROOT}/stacks" "${REPO_ROOT}/templates"

# Prune unused CI/CD forge if requested
if [[ "${FORGE}" == "azdo" ]]; then
  rm -rf "${REPO_ROOT}/.github" "${REPO_ROOT}/scripts/apply-gh-rulesets.sh"
elif [[ "${FORGE}" == "github" ]]; then
  rm -rf "${REPO_ROOT}/azure-pipelines.yml" "${REPO_ROOT}/.azuredevops" "${REPO_ROOT}/scripts/apply-azdo-policies.sh"
fi

# Update ops/docker-compose.yml build context to point at repo root Dockerfile
if [[ -f "${REPO_ROOT}/ops/docker-compose.yml" ]]; then
  python3 - "${REPO_ROOT}/ops/docker-compose.yml" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
text = p.read_text(encoding="utf-8")
text = text.replace("context: ../stacks/go", "context: ..")
p.write_text(text, encoding="utf-8")
PY
fi

# Update azure-pipelines.yml default STACK variable and Cache@2 manifest key paths
if [[ -f "${REPO_ROOT}/azure-pipelines.yml" ]]; then
  python3 - "${REPO_ROOT}/azure-pipelines.yml" "${TARGET_STACK}" "${MANIFEST_KEY}" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
stack_name = sys.argv[2]
manifest_key = sys.argv[3]
text = p.read_text(encoding="utf-8")
text = text.replace("STACK: go", f"STACK: {stack_name}", 1)
text = text.replace("stacks/go/go.mod | stacks/rust/Cargo.toml", manifest_key)
p.write_text(text, encoding="utf-8")
PY
fi

# Update GitHub Actions CI & Release default STACK variable and Dependabot directories
for wf in "${REPO_ROOT}/.github/workflows/ci.yml" "${REPO_ROOT}/.github/workflows/release.yml"; do
  if [[ -f "${wf}" ]]; then
    python3 - "${wf}" "${TARGET_STACK}" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
stack_name = sys.argv[2]
text = p.read_text(encoding="utf-8")
text = text.replace("STACK: go", f"STACK: {stack_name}", 1)
p.write_text(text, encoding="utf-8")
PY
  fi
done

if [[ -f "${REPO_ROOT}/.github/dependabot.yml" ]]; then
  python3 - "${REPO_ROOT}/.github/dependabot.yml" "${TARGET_STACK}" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
stack_name = sys.argv[2]
eco_map = {
    "go": "gomod",
    "rust": "cargo",
    "dotnet": "nuget",
    "python": "pip",
    "typescript": "npm",
}
eco = eco_map[stack_name]
content = f"""version: 2
updates:
  - package-ecosystem: github-actions
    directory: /
    schedule:
      interval: weekly
  - package-ecosystem: {eco}
    directory: /
    schedule:
      interval: weekly
  - package-ecosystem: docker
    directory: /
    schedule:
      interval: weekly
"""
p.write_text(content, encoding="utf-8")
PY
fi

echo "Stack '${TARGET_STACK}' (mode=${MODE}, forge=${FORGE}) promoted cleanly. Run 'task verify-handoff && task ci' to verify."
