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
# use. One workflow of the tree is still started by that event and does not
# start: `blocked_event_known` below names it, the lint reports it as a note,
# and the exception fails once that workflow no longer names the event.
# Should a policy ever allow the event for a workflow file, that file is
# named the same way, with the policy.
#
# These checks read lines, not YAML. Each reads one spelling of what it
# checks, and reports what a workflow is otherwise written with there as a
# finding, never as a pass:
# - an event of `on:` is a plain name, as a key, a sequence item or the
#   scalar, or a name inside a flow collection (`[unread-on]`: a YAML escape,
#   an alias, an anchor, a tag, a merge key, a block scalar, or no top-level
#   `on:` in that form in the file's first YAML document);
# - a line of the configuration is a plain key or a plain list item
#   (`[unread-config]`: a quoted or escaped key would spell `paths` past the
#   check above);
# - a step's `uses` is `uses: <target>` on one line (`[unread-uses]`: flow
#   style, a quoted key, the value on the next line or as a block scalar, an
#   anchor, an alias or a tag before the value). The lines of a block
#   scalar, a script say, are text and hold no step.
# A line reader does not close this for a file written to be misread. It
# does not see a `uses` key spelled with a YAML escape, written as a complex
# key (`? uses`) or behind an anchor, a tag or an alias, nor a value that
# goes on over the next line: such a step is read as none, or with the first
# line of its value. And it takes a line that only looks like the top-level
# `on:`, inside a quoted scalar that runs over lines, for that key.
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
# Exit status: 0 no finding; 1 findings, each printed as
# `path:line:column: message [rule]`; 2 the check did not run.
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

# report FILE LINE COLUMN TEXT: one finding of this script's own checks, in
# the linter's form.
report() {
  echo "$1:$2:$3: $4"
  status=1
}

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

# unquoted TEXT: sets `plain` to TEXT without the one pair of quotes around
# it, if it has one.
plain=""
unquoted() {
  plain="$1"
  case "${plain}" in
    \"*\")
      plain="${plain#\"}"
      plain="${plain%\"}"
      ;;
    \'*\')
      plain="${plain#\'}"
      plain="${plain%\'}"
      ;;
  esac
}

# The configuration is a plain key or a plain list item on each line, and may
# hold no ignore (see the header): the words `paths` and `ignore` outside a
# comment are a finding each.
report_config() {
  local line prefix number=0
  local key_pattern="^[[:space:]]*[A-Za-z][A-Za-z0-9_-]*:([[:space:]]+(\[\]|null|~))?\$"
  local item_pattern="^[[:space:]]*-[[:space:]]+[A-Za-z0-9_][A-Za-z0-9_.-]*\$"
  local entry_pattern="^(.*[^A-Za-z0-9_-])?(paths|ignore)([^A-Za-z0-9_-].*)?\$"
  # shellcheck disable=SC2094  # report prints the file's name, it does not write the file
  while IFS= read -r line || [[ -n "${line}" ]]; do
    number=$((number + 1))
    uncommented "${line%$'\r'}"
    bare="${bare%"${bare##*[![:space:]]}"}"
    if [[ -z "${bare}" ]]; then continue; fi
    if ! [[ "${bare}" =~ ${key_pattern} || "${bare}" =~ ${item_pattern} ]]; then
      report "${config}" "${number}" 1 "a line of the configuration this check does not read: its keys and list items are plain words [unread-config]"
    fi
    if [[ "${bare}" =~ ${entry_pattern} ]]; then
      prefix="${BASH_REMATCH[1]-}"
      report "${config}" "${number}" "$((${#prefix} + 1))" "the configuration may not hold \`${BASH_REMATCH[2]}\`: the lint ignores no finding, so each is settled in the workflow file it names [no-ignore]"
    fi
  done < "${config}"
}
report_config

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

# The event GitHub starts no workflow for here, and the one workflow of the
# tree that is known to be started by it (see the header). The second line
# is read by scripts/test-install-actionlint.sh: it stays one assignment.
blocked_event="pull_request_target"
blocked_event_known=".github/workflows/renovate-bazel-lock.yml"
blocked_reason="starts no workflow here: GitHub blocks it by default in a public repository with no Actions policy that allows it, so each run ends as a startup failure with no job"
unread_on="\`on:\` is written in a form this check does not read: each event is a plain name [unread-on]"
known_names_event=false

# report_events FILE: the events of FILE's top-level `on:`. One finding for
# each place that names the blocked event, however YAML writes a plain name
# there: the key of a mapping, an item of a sequence, the scalar itself, or
# a name inside a flow collection, which may start on the key's line or on
# the line after it. One finding for each event that is no plain name, and
# for a file with no top-level `on:` in that form: the reader cannot tell
# what such a spelling names. The name anywhere else in the file (a comment,
# an input, a condition, a script) is not an event.
report_events() {
  local file="$1" line text name lead prefix value entry number=0 indent=0 top=-1 child=-1 open=0 state=before
  local keyed=false names_blocked=false
  local key_pattern="^(\"on\"|'on'|on)[[:space:]]*:(.*)\$"
  local name_pattern="^(.*[^A-Za-z0-9_])?${blocked_event}([^A-Za-z0-9_].*)?\$"
  local event_pattern="^[a-z_]+\$"
  # An anchor, an alias or a tag at the start of a token of a flow collection.
  local special_pattern="(^|[][{},:[:space:]])[&*!][A-Za-z!]"
  blocked_at() {
    names_blocked=true
    if [[ "${file}" != "${blocked_event_known}" ]]; then
      report "${file}" "${number}" "$1" "event \"${blocked_event}\" ${blocked_reason} [blocked-event]"
    fi
  }
  # event_at TEXT COLUMN: TEXT is one event, as a key, an item or the scalar.
  event_at() {
    unquoted "$1"
    if ! [[ "${plain}" =~ ${event_pattern} ]]; then
      report "${file}" "${number}" "$2" "${unread_on}"
    elif [[ "${plain}" == "${blocked_event}" ]]; then
      blocked_at "$2"
    fi
  }
  # flow_text TEXT COLUMN: TEXT, which starts after COLUMN characters of the
  # line, is (part of) a flow collection. Reports the event's name in it,
  # and what the reader cannot read there, and counts the collections it
  # leaves open.
  flow_text() {
    uncommented "$1"
    lead="${bare%%[![:space:]]*}"
    if [[ "${bare}" == *\\* || "${bare}" =~ ${special_pattern} ]]; then
      report "${file}" "${number}" "$(($2 + ${#lead} + 1))" "${unread_on}"
    fi
    if [[ "${bare}" =~ ${name_pattern} ]]; then
      prefix="${BASH_REMATCH[1]-}"
      blocked_at "$(($2 + ${#prefix} + 1))"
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
        # Only the first YAML document of the file is the workflow: a marker
        # after its first line ends the search. The indentation of the
        # document's top-level keys is that of its first one.
        if [[ "${line}" == "---" || "${line}" == "--- "* || "${line}" == "..." || "${line}" == "%"* ]]; then
          if ((top < 0)); then continue; fi
          break
        fi
        if ((top < 0)); then top="${indent}"; fi
        if ((indent != top)) || ! [[ "${text}" =~ ${key_pattern} ]]; then continue; fi
        keyed=true
        value="${BASH_REMATCH[2]}"
        uncommented "${value}"
        entry="${bare#"${bare%%[![:space:]]*}"}"
        entry="${entry%"${entry##*[![:space:]]}"}"
        if [[ -z "${entry}" ]]; then
          state=block
          continue
        fi
        if [[ "${entry}" == "["* || "${entry}" == "{"* ]]; then
          # A flow collection on the key's own line, which may go on over
          # the next lines until its brackets close.
          flow_text "${value}" "$((${#line} - ${#value}))"
          if ((open <= 0)); then break; fi
          state=flow
          continue
        fi
        # The scalar itself.
        lead="${bare%%[![:space:]]*}"
        event_at "${entry}" "$((${#line} - ${#value} + ${#lead} + 1))"
        break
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
        entry="${bare%"${bare##*[![:space:]]}"}"
        if [[ "${entry}" == "-" || "${entry}" == -[[:space:]]* ]]; then
          # An item of a sequence.
          name="${entry#-}"
          name="${name#"${name%%[![:space:]]*}"}"
          event_at "${name}" "$((indent + ${#entry} - ${#name} + 1))"
        else
          # A key of a mapping, or the scalar on the line after `on:`.
          name="${entry%%:*}"
          name="${name%"${name##*[![:space:]]}"}"
          event_at "${name}" "$((indent + 1))"
        fi
        ;;
    esac
  done < "${file}"
  if [[ "${keyed}" == false ]]; then
    report "${file}" 1 1 "${unread_on}"
  fi
  if [[ "${file}" == "${blocked_event_known}" ]]; then
    if [[ "${names_blocked}" == true ]]; then
      known_names_event=true
    else
      report "${file}" 1 1 "this workflow no longer names \"${blocked_event}\": remove its exception from scripts/workflow-lint.sh [blocked-event]"
    fi
  fi
}

# report_uses FILE: the `uses` of FILE's steps and jobs. One finding for each
# `uses:` of a local path that, with the tooling checkout prefix removed,
# holds no action metadata and is no workflow file: the linter skips a step
# whose action it cannot find, so nothing else would say so. One finding for
# each `uses` that is not `uses: <target>` on one line: this reader, and the
# rewrite for the linter above, read that form only. The lines of a block
# scalar are text.
report_uses() {
  local file="$1" line text body rest value path number=0 indent=0 column=0 dash=-1 scalar=-1
  local scalar_pattern="^([^[:space:]].*:[[:space:]]+)?[|>][-+0-9]*\$"
  local plain_pattern="^uses:[[:space:]]+(.+)\$"
  local key_pattern="^[\"']?uses[\"']?[[:space:]]*:"
  local flow_pattern="[{,][[:space:]]*[\"']?uses[\"']?[[:space:]]*:"
  local unread="this \`uses\` is not written as \`uses: <target>\` on one line, the only form this check reads [unread-uses]"
  # shellcheck disable=SC2094  # report prints the file's name, it does not write the file
  while IFS= read -r line || [[ -n "${line}" ]]; do
    number=$((number + 1))
    line="${line%$'\r'}"
    text="${line#"${line%%[![:space:]]*}"}"
    indent=$((${#line} - ${#text}))
    if ((scalar >= 0)); then
      # A block scalar goes on while its lines are blank or indented beyond
      # the key that opened it.
      if [[ -z "${text}" ]] || ((indent > scalar)); then continue; fi
      scalar=-1
    fi
    if [[ -z "${text}" || "${text}" == "#"* ]]; then continue; fi
    uncommented "${text}"
    body="${bare%"${bare##*[![:space:]]}"}"
    column="${indent}"
    dash=-1
    # The key of a mapping that is an item of a sequence sits after the dash.
    while [[ "${body}" == "-" || "${body}" == -[[:space:]]* ]]; do
      dash="${column}"
      rest="${body#-}"
      rest="${rest#"${rest%%[![:space:]]*}"}"
      column=$((column + ${#body} - ${#rest}))
      body="${rest}"
    done
    if [[ "${body}" =~ ${scalar_pattern} ]]; then
      # The text of a block scalar is indented beyond the key it is the
      # value of. One that is itself an item of a sequence has its text
      # beyond the dash, and one that stands alone on its line has it at
      # that line's own indentation or beyond.
      if [[ -n "${BASH_REMATCH[1]-}" ]]; then
        scalar="${column}"
      elif ((dash >= 0)); then
        scalar="${dash}"
      else
        scalar=$((column - 1))
      fi
    fi
    if [[ "${body}" =~ ${plain_pattern} ]]; then
      value="${BASH_REMATCH[1]}"
      column=$((column + ${#body} - ${#value} + 1))
      case "${value}" in
        "|"* | ">"* | "&"* | "*"* | "!"* | "{"* | "["*)
          report "${file}" "${number}" "$((indent + 1))" "${unread}"
          continue
          ;;
      esac
      unquoted "${value}"
      if [[ "${plain}" != ./* ]]; then continue; fi
      path="${plain#./}"
      path="${path#.release-tooling/}"
      path="${path%/}"
      if [[ -z "${path}" ]]; then path="."; fi
      if [[ -f "${path}/action.yml" || -f "${path}/action.yaml" ]]; then continue; fi
      if [[ -f "${path}" && ("${path}" == *.yml || "${path}" == *.yaml) ]]; then continue; fi
      report "${file}" "${number}" "${column}" "\"${plain}\" is no local action or workflow of this tree: the linter skips such a step, its inputs included [missing-local-target]"
    elif [[ "${body}" =~ ${key_pattern} || "${body}" =~ ${flow_pattern} ]]; then
      report "${file}" "${number}" "$((indent + 1))" "${unread}"
    fi
  done < "${file}"
}

for file in ${files[@]+"${files[@]}"}; do
  if [[ -f "${file}" ]]; then
    report_events "${file}"
    report_uses "${file}"
  fi
done
if [[ "${known_names_event}" == true ]]; then
  echo "workflow-lint: ${blocked_event_known} is started by \"${blocked_event}\", which starts no workflow here: the one known exception, named in scripts/workflow-lint.sh" >&2
fi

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
      report "${metadata}" 1 1 "no workflow under .github/workflows uses this local action, so the linter read neither its metadata nor a step that passes it inputs [unused-local-action]"
    fi
  done < <(find .github/actions -type f \( -name action.yml -o -name action.yaml \) | LC_ALL=C sort)
fi

if [[ "${status}" -ne 0 ]]; then
  echo "workflow-lint: the findings above fail the check (actionlint ${version}); the lint ignores none, so each is settled in the file it names" >&2
  exit 1
fi
echo "workflow-lint: ${workflows} workflow files and the ${actions} local actions they use pass actionlint ${version}"
