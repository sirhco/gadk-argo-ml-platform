#!/usr/bin/env bash
set -euo pipefail

# Vendor-grade engineering-to-operations handoff readiness gate.
# Validates required files, active CI/CD forge(s) (Azure DevOps and/or GitHub Actions),
# ADRs, fuzz regression seeds, zero unresolved placeholders,
# ops/alerts.yaml -> docs/RUNBOOK.md#<anchor> resolution, Taskfile.yml / Taskfile.stack.yml
# uniform target contracts, and (in --strict mode) that all HANDOFF_ACCEPTANCE.md checkboxes are checked.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
STRICT=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --strict) STRICT=true; shift ;;
    -h|--help)
      echo "Usage: $0 [--strict]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

FAILURES=0

pass() {
  echo "[PASS] $1"
}

fail() {
  echo "[FAIL] $1" >&2
  FAILURES=$((FAILURES + 1))
}

cd "${REPO_ROOT}"

# 1. Verify required core forge-agnostic files and ADRs exist
REQUIRED_FILES=(
  "README.md"
  "AGENTS.md"
  "SECURITY.md"
  "LICENSE"
  "Taskfile.yml"
  "mise.toml"
  ".devcontainer/devcontainer.json"
  "api/openapi.yaml"
  "docs/ARCHITECTURE.md"
  "docs/DATA_CONTRACTS.md"
  "docs/RUNBOOK.md"
  "docs/HANDOFF_ACCEPTANCE.md"
  "docs/adr/0001-idempotency-model.md"
  "docs/adr/0002-ai-service-guardrails.md"
  "ops/alerts.yaml"
  "ops/dashboard.json"
  "ops/docker-compose.yml"
  "ops/otel-collector-config.yaml"
  "scripts/init-stack.sh"
  "scripts/smoke-test.sh"
  "scripts/verify-handoff.sh"
)

MISSING_FILES=0
for f in "${REQUIRED_FILES[@]}"; do
  if [[ ! -f "${f}" ]]; then
    fail "Missing required handoff file: ${f}"
    MISSING_FILES=$((MISSING_FILES + 1))
  fi
done
if [[ "${MISSING_FILES}" -eq 0 ]]; then
  pass "All ${#REQUIRED_FILES[@]} required core repository, ADR, and ops files exist"
fi

# 1b. Forge-aware CI/CD & governance verification (requires Azure DevOps, GitHub Actions, or both)
HAS_AZDO=false
HAS_GITHUB=false
JSON_FILES=("ops/dashboard.json" ".devcontainer/devcontainer.json")

if [[ -f "azure-pipelines.yml" ]]; then
  HAS_AZDO=true
  AZDO_FILES=(
    ".azuredevops/pull_request_template.md"
    ".azuredevops/branch-policies.json"
    "scripts/apply-azdo-policies.sh"
  )
  AZDO_MISSING=0
  for f in "${AZDO_FILES[@]}"; do
    if [[ ! -f "${f}" ]]; then
      fail "Missing Azure DevOps governance file: ${f}"
      AZDO_MISSING=$((AZDO_MISSING + 1))
    fi
  done
  if [[ "${AZDO_MISSING}" -eq 0 ]]; then
    pass "Azure DevOps CI/CD and branch governance files verified"
  fi
  JSON_FILES+=(".azuredevops/branch-policies.json")
fi

if [[ -f ".github/workflows/ci.yml" ]]; then
  HAS_GITHUB=true
  GH_FILES=(
    ".github/workflows/release.yml"
    ".github/copilot-instructions.md"
    ".github/pull_request_template.md"
    ".github/CODEOWNERS"
    ".github/dependabot.yml"
    ".github/ruleset.json"
    "scripts/apply-gh-rulesets.sh"
  )
  GH_MISSING=0
  for f in "${GH_FILES[@]}"; do
    if [[ ! -f "${f}" ]]; then
      fail "Missing GitHub governance file: ${f}"
      GH_MISSING=$((GH_MISSING + 1))
    fi
  done
  if [[ "${GH_MISSING}" -eq 0 ]]; then
    pass "GitHub Actions CI/CD and branch ruleset governance files verified"
  fi
  JSON_FILES+=(".github/ruleset.json")
fi

if [[ "${HAS_AZDO}" == "false" && "${HAS_GITHUB}" == "false" ]]; then
  fail "No CI/CD pipeline found (expected azure-pipelines.yml and/or .github/workflows/ci.yml)"
fi

# 2. Verify all scripts under scripts/*.sh are executable
NON_EXEC=0
for s in scripts/*.sh; do
  if [[ ! -x "${s}" ]]; then
    fail "Script is not executable: ${s}"
    NON_EXEC=$((NON_EXEC + 1))
  fi
done
if [[ "${NON_EXEC}" -eq 0 ]]; then
  pass "All scripts/*.sh files have executable permissions"
fi

# 3. Verify fuzz regression seeds exist under testdata/fuzz/
SEED_COUNT="$(find . -path '*/testdata/fuzz/*' -type f ! -path './.git/*' ! -path './.orchestration/*' ! -path './.worktrees/*' | wc -l | tr -d ' ')"
if [[ "${SEED_COUNT}" -lt 1 ]]; then
  fail "No regression fuzz seeds found under any testdata/fuzz/ directory"
else
  pass "Found ${SEED_COUNT} fuzz regression seed file(s) under testdata/fuzz/"
fi

# 4. Verify zero unresolved placeholders in docs, configs, and source files (portable macOS/Linux)
if python3 - <<'PY'
import pathlib, re, sys

pattern = re.compile(r"\b(" + "TO" + "DO|" + "TB" + "D|" + "FIX" + "ME" + r")\b|<YOUR_[A-Z0-9_]+>")
excluded_dirs = {".git", ".orchestration", ".worktrees", "orchestration", "target", "bin", "reports", "node_modules", "__pycache__"}
excluded_files = {"verify-handoff.sh"}

hits = []
root = pathlib.Path(".")
for path in sorted(root.rglob("*")):
    if not path.is_file():
        continue
    if any(part in excluded_dirs for part in path.parts):
        continue
    if path.name in excluded_files:
        continue
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    for lineno, line in enumerate(text.splitlines(), 1):
        if pattern.search(line):
            hits.append(f"{path}:{lineno}:{line}")

if hits:
    print("Unresolved placeholders detected:", file=sys.stderr)
    for h in hits:
        print(h, file=sys.stderr)
    sys.exit(1)
PY
then
  pass "Zero unresolved placeholders across docs, configs, and source files"
else
  fail "Unresolved placeholders detected in docs, configs, or source files"
fi

# 5. Verify every docs/RUNBOOK.md#<anchor> referenced in ops/alerts.yaml resolves to a real heading in docs/RUNBOOK.md
if python3 - <<'PY'
import pathlib, re, sys

alerts_text = pathlib.Path("ops/alerts.yaml").read_text(encoding="utf-8")
runbook_text = pathlib.Path("docs/RUNBOOK.md").read_text(encoding="utf-8")

def slugify(heading: str) -> str:
    s = heading.strip().lower()
    s = re.sub(r"[^a-z0-9\s-]", "", s)
    s = re.sub(r"\s+", "-", s)
    return s

headings = set()
for line in runbook_text.splitlines():
    m = re.match(r"^#{1,6}\s+(.+)$", line)
    if m:
        headings.add(slugify(m.group(1)))

refs = re.findall(r"docs/RUNBOOK\.md#([a-z0-9-]+)", alerts_text)
if not refs:
    print("No docs/RUNBOOK.md#<anchor> references found in ops/alerts.yaml", file=sys.stderr)
    sys.exit(1)

missing = [r for r in refs if r not in headings]
if missing:
    print(f"Broken runbook anchors in ops/alerts.yaml: {missing} (available: {sorted(headings)})", file=sys.stderr)
    sys.exit(1)

print(f"Verified {len(refs)} runbook anchor reference(s) in ops/alerts.yaml")
PY
then
  pass "All ops/alerts.yaml runbook_url anchors resolve to headings in docs/RUNBOOK.md"
else
  fail "One or more ops/alerts.yaml runbook_url anchors failed validation"
fi

# 6. Verify uniform Taskfile.yml and Taskfile.stack.yml contracts
if python3 - <<'PY'
import pathlib, re, sys

required_stack_targets = [
    "setup", "fmt", "lint", "test:unit", "test:integration",
    "test:race", "fuzz", "sec", "build", "ci",
]
required_root_targets = required_stack_targets + ["verify-handoff", "init-stack"]

def extract_targets(path: pathlib.Path) -> set[str]:
    targets = set()
    in_tasks = False
    for line in path.read_text(encoding="utf-8").splitlines():
        if re.match(r"^tasks:\s*$", line):
            in_tasks = True
            continue
        if in_tasks:
            if line and not line.startswith(" ") and not line.startswith("#"):
                break
            m = re.match(r"^  ([a-zA-Z0-9:_-]+):\s*$", line)
            if m:
                targets.add(m.group(1))
    return targets

root_targets = extract_targets(pathlib.Path("Taskfile.yml"))
missing_root = [t for t in required_root_targets if t not in root_targets]
if missing_root:
    print(f"Taskfile.yml missing required targets: {missing_root}", file=sys.stderr)
    sys.exit(1)

stack_files = []
if pathlib.Path("Taskfile.stack.yml").is_file():
    stack_files.append(pathlib.Path("Taskfile.stack.yml"))
else:
    if pathlib.Path("stacks").is_dir():
        stack_files.extend(sorted(pathlib.Path("stacks").glob("*/Taskfile.stack.yml")))
    if pathlib.Path("templates/minimal").is_dir():
        stack_files.extend(sorted(pathlib.Path("templates/minimal").glob("*/Taskfile.stack.yml")))

if not stack_files:
    print("No Taskfile.stack.yml found at root or under stacks/*/", file=sys.stderr)
    sys.exit(1)

for sf in stack_files:
    st = extract_targets(sf)
    missing = [t for t in required_stack_targets if t not in st]
    if missing:
        print(f"{sf} missing required stack targets: {missing}", file=sys.stderr)
        sys.exit(1)

print(f"Verified Taskfile.yml and {len(stack_files)} Taskfile.stack.yml file(s)")
PY
then
  pass "Taskfile.yml and all Taskfile.stack.yml contracts satisfied"
else
  fail "Taskfile target contract check failed"
fi

# 6b. Verify shared agent skills under .agents/skills/*/SKILL.md have valid frontmatter
if python3 - <<'PY'
import pathlib, re, sys

skills = sorted(pathlib.Path(".agents/skills").glob("*/SKILL.md"))
if not skills:
    print("No shared agent skills found under .agents/skills/*/SKILL.md", file=sys.stderr)
    sys.exit(1)

for skill in skills:
    text = skill.read_text(encoding="utf-8")
    m = re.match(r"^---\n(.*?)\n---\n", text, flags=re.DOTALL)
    if not m:
        print(f"{skill} missing YAML frontmatter", file=sys.stderr)
        sys.exit(1)
    fm = m.group(1)
    if not re.search(r"^name:\s*\S+", fm, flags=re.MULTILINE) or not re.search(r"^description:\s*\S+", fm, flags=re.MULTILINE):
        print(f"{skill} frontmatter must define non-empty name and description", file=sys.stderr)
        sys.exit(1)

print(f"Verified {len(skills)} shared agent skill(s) under .agents/skills/")
PY
then
  pass "Shared agent skills (.agents/skills/*/SKILL.md) verified"
else
  fail "Shared agent skills validation failed"
fi

# 7. Verify active JSON configs parse cleanly
if jq empty "${JSON_FILES[@]}" >/dev/null 2>&1; then
  pass "All active JSON configs (${JSON_FILES[*]}) are valid JSON"
else
  fail "JSON syntax validation failed for one of: ${JSON_FILES[*]}"
fi

# 8. In --strict mode, verify all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked
if [[ "${STRICT}" == "true" ]]; then
  if [[ ! -f docs/HANDOFF_ACCEPTANCE.md ]]; then
    fail "--strict mode: docs/HANDOFF_ACCEPTANCE.md is missing"
  else
    UNCHECKED="$(grep -nE '(\[[[:space:]]\])' docs/HANDOFF_ACCEPTANCE.md || true)"
    if [[ -n "${UNCHECKED}" ]]; then
      fail "--strict mode: unchecked items remain in docs/HANDOFF_ACCEPTANCE.md:"
      echo "${UNCHECKED}" >&2
    else
      pass "--strict mode: all checkboxes in docs/HANDOFF_ACCEPTANCE.md are checked"
    fi
  fi
fi

if [[ "${FAILURES}" -gt 0 ]]; then
  echo "Handoff verification FAILED with ${FAILURES} error(s)." >&2
  exit 1
fi

echo "Handoff verification PASSED."
