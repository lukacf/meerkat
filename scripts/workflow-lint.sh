#!/usr/bin/env bash
# Lint the GitHub Actions workflow files with the pinned actionlint release
# (scripts/install-actionlint.sh):
#
#   scripts/workflow-lint.sh [FILE...]
#
# Without arguments: every workflow under .github/workflows. Through them the
# linter reads each local action a workflow uses (its metadata, and the
# `with:` of every step that uses it), so a local action under .github/actions
# that no workflow uses is a finding here: nothing would have read it. With
# arguments: those files, paths from the repository root, read as workflows
# with the same options and configuration (scripts/test-workflow-lint.sh runs
# the fixtures this way).
#
# What fails: an expression that names a context its key does not have (the
# `runner` context in a job-level `env`, say, for which GitHub refuses the
# whole file), an unknown key, a `needs` on a job that does not exist, an
# input a local action or a reusable workflow does not declare, a
# configuration variable .github/actionlint.yaml does not list (a change that
# reads a new `vars.` name adds it to that list), and the linter's other
# checks. A finding that is not a defect gets an ignore in that file, with
# its reason.
#
# What is not read: the steps inside a composite action (the linter checks an
# action's metadata and inputs only), and the `run:` scripts. The shellcheck
# and pyflakes integrations are switched off, so the result does not depend on
# what the machine has on PATH.
#
# The binary: $ACTIONLINT when set, else the one the installer puts in its
# default directory, else `actionlint` on PATH. It must report the pinned
# version. With another version, or with none, nothing is checked and the
# exit status is 2: the check never passes unrun.
#
# Exit status: 0 no finding; 1 findings; 2 the check did not run.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/.." && pwd)"
installer="${script_dir}/install-actionlint.sh"
config=".github/actionlint.yaml"

refuse() {
  echo "workflow-lint: $1" >&2
  echo "workflow-lint: the workflow files were NOT checked" >&2
  exit 2
}

version="$(sed -n 's/^ACTIONLINT_VERSION="\(.*\)"$/\1/p' "${installer}")"
if [[ -z "${version}" ]]; then
  refuse "scripts/install-actionlint.sh pins no ACTIONLINT_VERSION on a line of its own"
fi
install_hint="scripts/install-actionlint.sh installs the pinned release; ACTIONLINT names another binary of that version"

if [[ -n "${ACTIONLINT:-}" ]]; then
  bin="$(command -v -- "${ACTIONLINT}" 2> /dev/null)" || refuse "ACTIONLINT=${ACTIONLINT} is not an executable"
else
  # Where the installer puts the binary; empty when it has no default
  # directory here (neither XDG_CACHE_HOME nor HOME is set).
  default_bin="$(bash "${installer}" --print-path 2> /dev/null)" || default_bin=""
  if [[ -n "${default_bin}" && -x "${default_bin}" ]]; then
    bin="${default_bin}"
  elif bin="$(command -v actionlint 2> /dev/null)"; then
    :
  else
    looked_at="${default_bin}"
    if [[ -z "${looked_at}" ]]; then looked_at="the installer's directory"; fi
    refuse "actionlint ${version} is not installed (not at ${looked_at}, not on PATH). ${install_hint}"
  fi
fi

reported="$("${bin}" -version 2> /dev/null)" || refuse "${bin} -version failed. ${install_hint}"
reported="${reported%%$'\n'*}"
if [[ "${reported}" != "${version}" ]]; then
  refuse "${bin} is actionlint ${reported}, not the pinned ${version}. ${install_hint}"
fi

cd "${repo_root}"
if [[ ! -f "${config}" ]]; then
  refuse "${config} is missing"
fi

status=0
"${bin}" -no-color -shellcheck= -pyflakes= -config-file "${config}" "$@" || status=$?
case "${status}" in
  0 | 1) ;;
  *) refuse "${bin} exited ${status}: it did not lint (a file or the configuration could not be read, or an option is unknown to it)" ;;
esac

if [[ $# -gt 0 ]]; then
  exit "${status}"
fi

# The whole tree: a local action is read only through a workflow that uses
# it.
workflows=0
for workflow in .github/workflows/*.yml .github/workflows/*.yaml; do
  if [[ -f "${workflow}" ]]; then workflows=$((workflows + 1)); fi
done
actions=0
if [[ -d .github/actions ]]; then
  while IFS= read -r metadata; do
    actions=$((actions + 1))
    action="${metadata%/*}"
    # shellcheck disable=SC2016  # the $ is a character of the class, not an expansion
    escaped="$(printf '%s' "${action}" | sed 's/[][\\.*^$()+?{}|]/\\&/g')"
    if ! grep -rqE "^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+\./${escaped}/?[[:space:]]*(#.*)?$" .github/workflows; then
      echo "${metadata}: no workflow under .github/workflows uses this local action, so the linter read neither its metadata nor a step that passes it inputs"
      status=1
    fi
  done < <(find .github/actions -type f \( -name action.yml -o -name action.yaml \) | LC_ALL=C sort)
fi

if [[ "${status}" -ne 0 ]]; then
  echo "workflow-lint: the findings above fail the check (actionlint ${version}); one that is not a defect gets an ignore in ${config}, with its reason" >&2
  exit 1
fi
echo "workflow-lint: ${workflows} workflow files and the ${actions} local actions they use pass actionlint ${version}"
