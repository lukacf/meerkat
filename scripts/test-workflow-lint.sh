#!/usr/bin/env bash
# Negative controls for the workflow lint (scripts/workflow-lint.sh), so that
# the check cannot turn into one that passes everything: the lint command
# itself, with the options and the configuration it lints the tree with, runs
# on each fixture under scripts/tests/fixtures/workflow-lint.
# - Each defect fixture must end with exit 1 (findings), report exactly one
#   finding, and that finding must be the one its header names. Exit 2 (the
#   check did not run) is a failure of this test, never a pass.
# - The control fixture, which holds every broken construct in its valid
#   form, must pass.
# - Every fixture in the directory has a case here, and every case a fixture.
# The fixtures sit outside .github/workflows, so GitHub never reads them.
# This test needs the pinned actionlint, as the lint does
# (scripts/install-actionlint.sh); without it the test fails and says so.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LINT="${REPO_ROOT}/scripts/workflow-lint.sh"
FIXTURES="scripts/tests/fixtures/workflow-lint"
CONTROL="clean.yml"
# <fixture>|<text its one finding must contain>
CASES=(
  'runner-context-in-job-env.yml|context "runner" is not allowed here'
  'unknown-job-key.yml|unexpected key "timeout_minutes" for "job" section'
  'needs-missing-job.yml|job "publish" needs job "verify" which does not exist'
  'local-action-unknown-input.yml|input "componet" is not defined in action "Fixture action"'
  'reusable-workflow-unknown-input.yml|input "mod" is not defined in "./scripts/tests/fixtures/workflow-lint/support/reusable-workflow.yml" reusable workflow'
  'unlisted-configuration-variable.yml|undefined configuration variable "meerkat_no_such_variable"'
  'pull-request-target-event.yml|event "pull_request_target" starts no workflow here'
  'local-action-missing.yml|is no local action of this tree'
  'local-action-missing-flow-style.yml|is no local action of this tree'
  'local-action-missing-escaped-key.yml|is no local action of this tree'
  'tooling-checkout-unknown-input.yml|input "componet" is not defined in action "Fixture action"'
  'tooling-checkout-flow-style.yml|through the tooling checkout in a form the lint does not rewrite'
  'tooling-checkout-reusable-workflow.yml|could not read reusable workflow file'
  'reusable-workflow-missing.yml|could not read reusable workflow file'
  'uses-holds-an-expression.yml|may hold no expression'
)

cd "${REPO_ROOT}"
if [[ ! -f "${LINT}" ]]; then
  echo "test-workflow-lint: scripts/workflow-lint.sh does not exist" >&2
  exit 1
fi
failures=0
fail() {
  printf 'FAIL %s\n' "$1" >&2
  shift
  if [[ $# -gt 0 ]]; then printf '%s\n' "$@" | sed 's/^/    /' >&2; fi
  failures=$((failures + 1))
}
pass() { printf 'PASS %s\n' "$1"; }

output=""
status=0
run_lint() {
  status=0
  output="$("${LINT}" "${FIXTURES}/$1" 2>&1)" || status=$?
}

# The control first: when the lint cannot run at all (no pinned binary), say
# that once, in the lint's own words, and stop.
run_lint "${CONTROL}"
if [[ "${status}" -eq 2 ]]; then
  printf '%s\n' "${output}" >&2
  echo "test-workflow-lint: the lint did not run, so its fixtures were not judged" >&2
  exit 2
fi
if [[ "${status}" -eq 0 ]]; then
  pass "${CONTROL}: the control passes"
else
  fail "${CONTROL}: the control must pass (exit ${status})" "${output}"
fi

named=("${CONTROL}")
for entry in "${CASES[@]}"; do
  fixture="${entry%%|*}"
  expected="${entry#*|}"
  named+=("${fixture}")
  if [[ ! -f "${FIXTURES}/${fixture}" ]]; then
    fail "${fixture}: the fixture does not exist"
    continue
  fi
  run_lint "${fixture}"
  if [[ "${status}" -ne 1 ]]; then
    fail "${fixture}: the lint must fail with exit 1 (findings), not exit ${status}" "${output}"
    continue
  fi
  findings="$(printf '%s\n' "${output}" | grep -E "^${FIXTURES}/${fixture}:[0-9]+:[0-9]+: " || true)"
  count="$(printf '%s' "${findings}" | grep -c . || true)"
  if [[ "${count}" -ne 1 ]]; then
    fail "${fixture}: the lint must report exactly one finding, not ${count}" "${output}"
    continue
  fi
  if [[ "${findings}" != *"${expected}"* ]]; then
    fail "${fixture}: the finding must contain: ${expected}" "${findings}"
    continue
  fi
  pass "${fixture}: fails with its one finding (${expected})"
done

# No fixture without a case: a fixture the lint is never run on pins nothing.
while IFS= read -r path; do
  name="${path##*/}"
  known=false
  for candidate in "${named[@]}"; do
    if [[ "${candidate}" == "${name}" ]]; then known=true; fi
  done
  if [[ "${known}" == true ]]; then
    pass "${name}: has a case"
  else
    fail "${name}: a fixture with no case in scripts/test-workflow-lint.sh"
  fi
done < <(find "${FIXTURES}" -maxdepth 1 -type f \( -name '*.yml' -o -name '*.yaml' \) | LC_ALL=C sort)

# The fixtures above are linted as named files. What the jobs run is the lint
# over the tree, so that command is tried too, on a copy of this tree's
# workflow files and local actions:
# - with one defect fixture among the workflows it must fail and name that
#   file;
# - with a local action no workflow uses it must fail and name the action,
#   although a workflow names that action in a line of a script: what counts
#   as a use is what the linter read.
# (Whether the copy passes without them is the lint's own verdict on the tree,
# which `make workflow-lint` prints next.)
TREE_COPY="$(mktemp -d "${TMPDIR:-/tmp}/workflow-lint-tree.XXXXXX")"
trap 'rm -rf "${TREE_COPY}"' EXIT
mkdir -p "${TREE_COPY}/scripts"
cp -R .github "${TREE_COPY}/.github"
cp scripts/workflow-lint.sh scripts/install-actionlint.sh "${TREE_COPY}/scripts/"
git -C "${TREE_COPY}" init --quiet
lint_copy() {
  status=0
  output="$(cd / && bash "${TREE_COPY}/scripts/workflow-lint.sh" 2>&1)" || status=$?
}

cp "${FIXTURES}/runner-context-in-job-env.yml" "${TREE_COPY}/.github/workflows/planted-defect.yml"
lint_copy
planted="$(printf '%s\n' "${output}" | grep -E '^\.github/workflows/planted-defect\.yml:[0-9]+:[0-9]+: ' || true)"
if [[ "${status}" -eq 1 && "${planted}" == *'context "runner" is not allowed here'* ]]; then
  pass "the lint over a tree fails on a defect among its workflows and names the file"
else
  fail "the lint over a tree with a defect among its workflows must fail with exit 1 and name the file (exit ${status})" "${output}"
fi
rm "${TREE_COPY}/.github/workflows/planted-defect.yml"

mkdir -p "${TREE_COPY}/.github/actions/planted-unused"
cp "${FIXTURES}/support/one-input-action/action.yml" "${TREE_COPY}/.github/actions/planted-unused/action.yml"
cat > "${TREE_COPY}/.github/workflows/planted-script.yml" <<'EOF'
name: Planted script
on:
  workflow_dispatch: {}
jobs:
  print:
    runs-on: ubuntu-24.04
    steps:
      - name: Print a step
        run: |
          cat <<'YAML'
          - uses: ./.github/actions/planted-unused
          YAML
EOF
lint_copy
unused="$(printf '%s\n' "${output}" | grep -E '^\.github/actions/planted-unused/action\.yml:1:1: .*\[unused-local-action\]$' || true)"
if [[ "${status}" -eq 1 && -n "${unused}" ]]; then
  pass "the lint over a tree fails on a local action that only a line of a script names, and names the action"
else
  fail "the lint over a tree with a local action that only a line of a script names must fail with exit 1 and name the action (exit ${status})" "${output}"
fi

if ((failures > 0)); then
  printf '%d workflow-lint fixture check(s) failed\n' "${failures}" >&2
  exit 1
fi
printf 'workflow-lint fixtures: the lint fails on each of its %d defects and passes the control\n' "${#CASES[@]}"
