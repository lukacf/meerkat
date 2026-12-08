#!/usr/bin/env bash
# Lint the GitHub Actions workflow files with the pinned actionlint release
# (scripts/install-actionlint.sh):
#
#   scripts/workflow-lint.sh [FILE...]
#
# Without arguments: every workflow under .github/workflows. With arguments:
# those files, paths from the repository root, read as workflows with the
# same options and configuration (scripts/test-workflow-lint.sh runs the
# fixtures this way).
#
# What the linter fails: an expression that names a context its key does not
# have (the `runner` context in a job-level `env`, say, for which GitHub
# refuses the whole file), an unknown key, a `needs` on a job that does not
# exist, an input a local action or a reusable workflow does not declare, a
# configuration variable .github/actionlint.yaml does not list (a change that
# reads a new `vars.` name adds it to that list), and its other checks.
# Through a workflow the linter reads each local action the workflow uses:
# the action's metadata, and the `with:` of every step that uses it.
#
# The linter passes over what it cannot find, without a word. Four checks of
# this script's own close that:
# - A step that uses a local action through the release tooling checkout
#   (`uses: ./.release-tooling/<path>`, a second checkout of this repository
#   that release.yml's jobs make) names a directory the tree does not hold,
#   so the linter would skip the step, its `with:` included. A file with
#   such a step is given to the linter on stdin with that prefix removed:
#   the action the linter then reads is this tree's own.
# - A `uses:` of a local path that (after that prefix) holds no action
#   metadata and is no workflow file is a finding: the linter skips such a
#   step the same way.
# - A local action under .github/actions that no workflow uses is a finding:
#   nothing would have read it.
# - The configuration may hold no `paths` and no `ignore`: the lint ignores
#   no finding, and each is settled in the workflow file it names. An ignore
#   for .github/workflows would pass a defect there while the fixtures,
#   which sit elsewhere, still failed.
#
# One more check is this script's own, since the linter has no rule for it: a
# workflow whose top-level `on:` names the `pull_request_target` event. In a
# public repository GitHub blocks that event by default (since 2 December
# 2026) unless an Actions policy of the repository or its owner allows it;
# this repository has none, so such a workflow ends every run as a startup
# failure with no job and no stated reason. `pull_request` is the event to
# use. Should a policy ever allow the event for a workflow file, this check
# needs an exception for that file, named with the policy.
#
# What is not read: the steps inside a composite action (the linter checks an
# action's metadata and inputs only); the `run:` scripts (the shellcheck and
# pyflakes integrations are switched off, so the result does not depend on
# what the machine has on PATH); the inputs of an action from another
# repository (the linter knows those by release tag, and every such action
# here is pinned by commit); and whether a `secrets.` name exists.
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

# The files to read: the ones named, or every workflow of the tree.
files=()
if [[ $# -gt 0 ]]; then
  files=("$@")
else
  for workflow in .github/workflows/*.yml .github/workflows/*.yaml; do
    if [[ -f "${workflow}" ]]; then files+=("${workflow}"); fi
  done
fi

# uncommented TEXT: sets `bare` to TEXT without its YAML comment (a `#` at
# the start or after white space, outside quotes) and `depth` to the flow
# collections TEXT opens less the ones it closes.
bare=""
depth=0
uncommented() {
  local text="$1" char quote="" previous=" " i
  bare=""
  depth=0
  for ((i = 0; i < ${#text}; i++)); do
    char="${text:i:1}"
    if [[ -n "${quote}" ]]; then
      if [[ "${char}" == "${quote}" ]]; then quote=""; fi
    elif [[ "${char}" == '"' || "${char}" == "'" ]]; then
      quote="${char}"
    elif [[ "${char}" == "#" && ("${previous}" == " " || "${previous}" == $'\t') ]]; then
      return 0
    elif [[ "${char}" == "[" || "${char}" == "{" ]]; then
      depth=$((depth + 1))
    elif [[ "${char}" == "]" || "${char}" == "}" ]]; then
      depth=$((depth - 1))
    fi
    bare+="${char}"
    previous="${char}"
  done
}

# The configuration may hold no ignore (see the header): the words `paths`
# and `ignore` outside a comment are a finding each.
report_ignores() {
  local line prefix number=0
  local entry_pattern="^(.*[^A-Za-z0-9_-])?(paths|ignore)([^A-Za-z0-9_-].*)?\$"
  while IFS= read -r line || [[ -n "${line}" ]]; do
    number=$((number + 1))
    uncommented "${line%$'\r'}"
    if [[ "${bare}" =~ ${entry_pattern} ]]; then
      prefix="${BASH_REMATCH[1]-}"
      echo "${config}:${number}:$((${#prefix} + 1)): the configuration may not hold \`${BASH_REMATCH[2]}\`: the lint ignores no finding, so each is settled in the workflow file it names [no-ignore]"
      status=1
    fi
  done < "${config}"
}
report_ignores

# The linter. A file with a step that uses a local action through the tooling
# checkout goes to it on stdin, under its own name and with the prefix
# removed from each such `uses:`; the others go by name. With no file at all
# the linter looks at the tree itself.
through_tooling="^([[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+[\"']?)\./\.release-tooling/"
lint() {
  "${bin}" -no-color -shellcheck= -pyflakes= -config-file "${config}" "$@"
}
# linted STATUS: what the linter's exit status means for this run.
linted() {
  case "$1" in
    0) ;;
    1) status=1 ;;
    *) refuse "${bin} exited $1: it did not lint (a file or the configuration could not be read, or an option is unknown to it)" ;;
  esac
}
by_name=()
on_stdin=()
for file in ${files[@]+"${files[@]}"}; do
  if [[ -f "${file}" ]] && grep -qE "${through_tooling}" "${file}"; then
    on_stdin+=("${file}")
  else
    by_name+=("${file}")
  fi
done
if [[ ${#by_name[@]} -gt 0 || ${#on_stdin[@]} -eq 0 ]]; then
  linter_status=0
  lint ${by_name[@]+"${by_name[@]}"} || linter_status=$?
  linted "${linter_status}"
fi
for file in ${on_stdin[@]+"${on_stdin[@]}"}; do
  linter_status=0
  lint -stdin-filename "${file}" - < <(sed -E "s#${through_tooling}#\\1./#" "${file}") || linter_status=$?
  linted "${linter_status}"
done

# The event GitHub starts no workflow for here (see the header).
blocked_event="pull_request_target"
blocked_reason="starts no workflow here: GitHub blocks it by default in a public repository with no Actions policy that allows it, so each run ends as a startup failure with no job"

# report_blocked_event FILE: one line, in the linter's form, for each place
# where FILE's top-level `on:` names the blocked event, however YAML writes
# it there: the key of a mapping, an item of a sequence, the scalar itself,
# or a name inside a flow collection, which may start on the key's line or
# on the line after it. The name anywhere else in the file (a comment, an
# input, a condition, a script) is not an event.
report_blocked_event() {
  local file="$1" line text name prefix value number=0 indent=0 top=-1 child=-1 open=0 state=before
  local key_pattern="^(\"on\"|'on'|on)[[:space:]]*:(.*)\$"
  local name_pattern="^(.*[^A-Za-z0-9_])?${blocked_event}([^A-Za-z0-9_].*)?\$"
  found_at() {
    echo "${file}:${number}:$1: event \"${blocked_event}\" ${blocked_reason} [blocked-event]"
    status=1
  }
  # flow_text TEXT COLUMN: TEXT, which starts after COLUMN characters of the
  # line, is a scalar or (part of) a flow collection. Reports the event's
  # name in it and counts the collections it leaves open.
  flow_text() {
    uncommented "$1"
    if [[ "${bare}" =~ ${name_pattern} ]]; then
      prefix="${BASH_REMATCH[1]-}"
      found_at "$(($2 + ${#prefix} + 1))"
    fi
    open=$((open + depth))
  }
  while IFS= read -r line || [[ -n "${line}" ]]; do
    number=$((number + 1))
    line="${line%$'\r'}"
    text="${line#"${line%%[![:space:]]*}"}"
    if [[ -z "${text}" || "${text}" == "#"* ]]; then continue; fi
    indent=$((${#line} - ${#text}))
    case "${state}" in
      before)
        # The indentation of the document's top-level keys is that of its
        # first one.
        if [[ "${text}" == "---" || "${text}" == "--- "* || "${text}" == "%"* ]]; then continue; fi
        if ((top < 0)); then top="${indent}"; fi
        if ((indent != top)) || ! [[ "${text}" =~ ${key_pattern} ]]; then continue; fi
        value="${BASH_REMATCH[2]}"
        uncommented "${value}"
        if [[ -z "${bare//[[:space:]]/}" ]]; then
          state=block
          continue
        fi
        # A value on the key's own line: a scalar or a flow collection, which
        # may go on over the next lines until its brackets close.
        flow_text "${value}" "$((${#line} - ${#value}))"
        if ((open <= 0)); then break; fi
        state=flow
        ;;
      flow)
        flow_text "${line}" 0
        if ((open <= 0)); then break; fi
        ;;
      block)
        # The block ends at the next top-level key. A sequence may sit at
        # its key's own indentation.
        if ((indent < top)); then break; fi
        if ((indent == top)) && [[ "${text}" != "-" && "${text}" != -[[:space:]]* ]]; then break; fi
        if ((child < 0)); then
          child="${indent}"
          # The value may also be a flow collection that starts on the line
          # after the key.
          if [[ "${text}" == "["* || "${text}" == "{"* ]]; then
            flow_text "${line}" 0
            if ((open <= 0)); then break; fi
            state=flow
            continue
          fi
        fi
        if ((indent != child)); then continue; fi
        uncommented "${text}"
        name="${bare}"
        if [[ "${name}" == "-" || "${name}" == -[[:space:]]* ]]; then
          name="${name#-}"
          name="${name#"${name%%[![:space:]]*}"}"
        fi
        prefix="${bare%"${name}"}"
        name="${name%%:*}"
        name="${name%"${name##*[![:space:]]}"}"
        case "${name}" in
          \"*\")
            name="${name#\"}"
            name="${name%\"}"
            ;;
          \'*\')
            name="${name#\'}"
            name="${name%\'}"
            ;;
        esac
        if [[ "${name}" == "${blocked_event}" ]]; then found_at "$((indent + ${#prefix} + 1))"; fi
        ;;
    esac
  done < "${file}"
}

# report_missing_targets FILE: one line, in the linter's form, for each
# `uses:` of a local path in FILE that, with the tooling checkout prefix
# removed, holds no action metadata and is no workflow file. The linter
# skips a step whose action it cannot find, so nothing else would say so.
report_missing_targets() {
  local file="$1" line value path column number=0
  local uses_pattern="^([[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+)(.*)\$"
  while IFS= read -r line || [[ -n "${line}" ]]; do
    number=$((number + 1))
    line="${line%$'\r'}"
    if ! [[ "${line}" =~ ${uses_pattern} ]]; then continue; fi
    column=$((${#BASH_REMATCH[1]} + 1))
    uncommented "${BASH_REMATCH[3]}"
    value="${bare%"${bare##*[![:space:]]}"}"
    case "${value}" in
      \"*\")
        value="${value#\"}"
        value="${value%\"}"
        ;;
      \'*\')
        value="${value#\'}"
        value="${value%\'}"
        ;;
    esac
    if [[ "${value}" != ./* ]]; then continue; fi
    path="${value#./}"
    path="${path#.release-tooling/}"
    path="${path%/}"
    if [[ -z "${path}" ]]; then path="."; fi
    if [[ -f "${path}/action.yml" || -f "${path}/action.yaml" ]]; then continue; fi
    if [[ -f "${path}" && ("${path}" == *.yml || "${path}" == *.yaml) ]]; then continue; fi
    echo "${file}:${number}:${column}: \"${value}\" is no local action or workflow of this tree: the linter skips such a step, its inputs included [missing-local-target]"
    status=1
  done < "${file}"
}

for file in ${files[@]+"${files[@]}"}; do
  if [[ -f "${file}" ]]; then
    report_blocked_event "${file}"
    report_missing_targets "${file}"
  fi
done

if [[ $# -gt 0 ]]; then
  exit "${status}"
fi

# The whole tree: a local action is read only through a workflow that uses
# it, directly or through the tooling checkout.
workflows="${#files[@]}"
actions=0
if [[ -d .github/actions ]]; then
  while IFS= read -r metadata; do
    actions=$((actions + 1))
    action="${metadata%/*}"
    # shellcheck disable=SC2016  # the $ is a character of the class, not an expansion
    escaped="$(printf '%s' "${action}" | sed 's/[][\\.*^$()+?{}|]/\\&/g')"
    if ! grep -rqE "^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+[\"']?\./(\.release-tooling/)?${escaped}/?[\"']?[[:space:]]*(#.*)?$" .github/workflows; then
      echo "${metadata}: no workflow under .github/workflows uses this local action, so the linter read neither its metadata nor a step that passes it inputs"
      status=1
    fi
  done < <(find .github/actions -type f \( -name action.yml -o -name action.yaml \) | LC_ALL=C sort)
fi

if [[ "${status}" -ne 0 ]]; then
  echo "workflow-lint: the findings above fail the check (actionlint ${version}); the lint ignores none, so each is settled in the file it names" >&2
  exit 1
fi
echo "workflow-lint: ${workflows} workflow files and the ${actions} local actions they use pass actionlint ${version}"
