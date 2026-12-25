#!/usr/bin/env bash
set -euo pipefail

# Checks that the repository can be handed to another team: required files, GitHub governance,
# parser seeds, no unresolved placeholders, runbook anchors, tasks and agent skills. With
# --strict, every checkbox in docs/HANDOFF_ACCEPTANCE.md must also be checked.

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

# Without these the checks below would fail with misleading messages.
for tool in python3 jq; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "${tool} is not on the PATH. Run 'mise install' and activate mise in this shell." >&2
    exit 1
  fi
done

# 1. Verify required files exist
REQUIRED_FILES=(
  "README.md"
  "AGENTS.md"
  "SECURITY.md"
  "LICENSE"
  "Cargo.toml"
  "Dockerfile"
  "examples/team/models.yaml"
  "examples/team/cluster.yaml"
  "examples/team/deploy/staging/environment.yaml"
  "deploy/experiments/kustomization.yaml"
  "Cargo.lock"
  "Taskfile.yml"
  "mise.toml"
  ".devcontainer/devcontainer.json"
  "api/openapi.yaml"
  "docs/ARCHITECTURE.md"
  "docs/CLUSTER.md"
  "docs/DATA_CONTRACTS.md"
  "docs/DELIVERY.md"
  "docs/RUNBOOK.md"
  "docs/HANDOFF_ACCEPTANCE.md"
  "docs/adr/0002-ai-service-guardrails.md"
  "docs/adr/0003-config-first-agents.md"
  "docs/adr/0004-four-stages.md"
  "docs/adr/0005-argo-cd-or-flux.md"
  "ops/alerts.yaml"
  "ops/dashboard.json"
  "ops/docker-compose.yml"
  "ops/otel-collector-config.yaml"
  ".github/workflows/ci.yml"
  ".github/workflows/release.yml"
  ".github/copilot-instructions.md"
  ".github/pull_request_template.md"
  ".github/CODEOWNERS"
  ".github/dependabot.yml"
  ".github/ruleset.json"
  "scripts/apply-gh-rulesets.sh"
  "scripts/clean-old-files.sh"
  "scripts/cluster-test.sh"
  "scripts/delivery-test.sh"
  "scripts/image-test.sh"
  "scripts/query-test.sh"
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
  pass "All ${#REQUIRED_FILES[@]} required files exist"
fi

JSON_FILES=("ops/dashboard.json" ".devcontainer/devcontainer.json" ".github/ruleset.json")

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
excluded_dirs = {".git", ".orchestration", ".worktrees", ".lab", "orchestration", "target"}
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

# 6. Verify Taskfile.yml has every task that CI, the docs and the skills use
if python3 - <<'PY'
import pathlib, re, sys

required = [
    "setup", "fmt", "lint", "test:unit", "test:integration",
    "test:race", "test:cluster", "test:delivery", "fuzz", "sec", "build", "ci", "verify-handoff", "smoke",
]
text = pathlib.Path("Taskfile.yml").read_text(encoding="utf-8")
tasks = text.split("\ntasks:\n", 1)[-1]
found = set(re.findall(r"^  ([a-zA-Z0-9:_-]+):\s*$", tasks, flags=re.MULTILINE))
missing = [t for t in required if t not in found]
if missing:
    print(f"Taskfile.yml is missing: {missing}", file=sys.stderr)
    sys.exit(1)
PY
then
  pass "Taskfile.yml has every required task"
else
  fail "Taskfile.yml check failed"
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

# 6c. The image must be built with the Rust version that the checks use
if python3 - <<'PY'
import pathlib, re, sys

def version(path, pattern):
    found = re.findall(pattern, pathlib.Path(path).read_text(encoding="utf-8"), flags=re.MULTILINE)
    if len(found) != 1:
        print(f"{path}: expected one Rust version, found {found}", file=sys.stderr)
        sys.exit(1)
    return found[0]

mise = version("mise.toml", r'^rust\s*=.*?"(\d+\.\d+\.\d+)"')
image = version("Dockerfile", r"^FROM\s+(?:\S+/)?rust:(\d+\.\d+\.\d+)[-@\s]")
if mise != image:
    print(f"Rust is {mise} in mise.toml but {image} in the Dockerfile", file=sys.stderr)
    sys.exit(1)
PY
then
  pass "mise.toml and the Dockerfile have the same Rust version"
else
  fail "The Rust versions in mise.toml and the Dockerfile must match"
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
