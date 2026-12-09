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
# The linter passes over what it cannot find, without a word: a step whose
# local action is not there is skipped, its `with:` included, and an action
# no workflow uses is never read. Its debug output does say what it looked
# up for each step. So each file goes to it alone, on stdin under its own
# name, with that output on, and this script reads it:
# - A step that uses a local action through the release tooling checkout
#   (`uses: ./.release-tooling/<path>`, a second checkout of this repository
#   that release.yml's jobs make) names a directory the tree does not hold.
#   What the linter reads has that prefix removed from each such `uses:`, so
#   the action it then reads is this tree's own. Only that spelling, on one
#   line, is rewritten: a step that takes the checkout in another one (flow
#   style, say) is looked up under `.release-tooling`, not found, and
#   reported (`[unread-uses]`). A job that calls a workflow file through
#   the prefix is not rewritten: GitHub reads such a call from the
#   repository's own tree, where no such path is, and the linter says that
#   it cannot read the file.
# - A local action the linter looked up and did not find is a finding at the
#   step that uses it (`[missing-local-target]`), once for each place and
#   path. That holds for every spelling of a step the linter looks an action
#   up for: the linter read the file as YAML, and this script reads what the
#   linter says of it, not the file's lines. It looks none up for a `uses`
#   that holds an expression (see below). (A reusable workflow that is not
#   there is the linter's own finding.)
# - A local action under .github/actions whose metadata the linter read for
#   no workflow is a finding (`[unused-local-action]`): nothing would have
#   read it. A line of a script that names the action is no use of it.
#
# The linter looks nothing up for a `uses` that holds an expression: it gives
# up on such a step without a word, and its debug output says nothing of the
# step. GitHub evaluates no expression there. So this one thing about what a
# step uses is read from the file's lines (`[uses-expression]`): `${{` in the
# value of a `uses` key, a step's or a job's, behind a plain or a quoted key.
# The key is read at the start of a line's text (after the dashes of a
# sequence and an anchor or a tag), where its value is the rest of that line
# and every line after it that is indented more than the key; and inside a
# flow collection, where its value is the quoted scalar after it on that
# line.
#
# One check on the lint itself:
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
# Two more checks read lines, not YAML, each as a closed list of forms: the
# events of `on:` and the configuration. Each reads one spelling of what it
# checks, and reports what a file is otherwise written with there as a
# finding, never as a pass:
# - an event of `on:` is a plain name, as a key, a sequence item or the
#   scalar, or a name inside a flow collection (`[unread-on]`: a YAML escape,
#   an alias, an anchor, a tag, a merge key, a block scalar, or no top-level
#   `on:` in that form in the file's first YAML document);
# - a line of the configuration is a plain key or a plain list item
#   (`[unread-config]`: a quoted or escaped key would spell `paths` past the
#   check above).
# What these readings cannot know. The reader of `on:` takes a line that
# only looks like the top-level `on:`, inside a quoted scalar that runs over
# lines, for that key. The reader of expressions in `uses` is no closed list:
# it reads the two forms named above, and an expression in a `uses` that is
# written otherwise passes unread (a key or a value written with a YAML
# escape, a complex key `? uses`, a value that is an alias of a scalar
# anchored elsewhere, a quoted value that runs on to a line indented no more
# than its key, a value in a flow collection on another line than its key).
# It also reports what is written like the key and its value without being
# one: a line of a script, another mapping's key `uses`, a comment indented
# under the key, and the rest of a line that starts with the key inside a
# flow collection. And the debug output carries the text of each local
# action the linter reads: an action whose own text imitated the linter's
# line for having read another action would make that other one count as
# used. (A line that imitated a lookup which found nothing only adds a
# finding.)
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
# exit status is 2: the check never passes unrun. The shell is Bash 4 or
# newer, since the files are read with mapfile; one without it is refused the
# same way.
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

# The workflow files are read with mapfile, which Bash has had since 4.0
# (macOS ships 3.2 as /bin/bash). Without it nothing is checked.
if ! type mapfile > /dev/null 2>&1; then
  refuse "this bash, ${BASH_VERSION:-of an unknown version}, has no mapfile: the lint needs Bash 4 or newer"
fi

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
physical_root="$(pwd -P)"
if [[ ! -f "${config}" ]]; then
  refuse "${config} is missing"
fi

status=0

# The files to read: the ones named, or every workflow of the tree. A name
# that is no file, and a tree with no workflow, leave nothing to pass.
files=()
if [[ $# -gt 0 ]]; then
  files=("$@")
else
  for workflow in .github/workflows/*.yml .github/workflows/*.yaml; do
    if [[ -f "${workflow}" ]]; then files+=("${workflow}"); fi
  done
  if [[ ${#files[@]} -eq 0 ]]; then
    refuse "no workflow file under .github/workflows"
  fi
fi
for file in "${files[@]}"; do
  if [[ ! -f "${file}" ]]; then
    refuse "${file} is not a file"
  fi
done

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

# The linter, one file to a run. Each file goes to it on stdin, under its own
# name, with the tooling checkout prefix removed from each `uses:` of an
# action (a file with no such step goes as it is), and with its debug output
# on. A `uses:` whose target is a workflow file, a job's call, keeps the
# prefix. Its findings go to stdout as they come; what it says it looked up
# is read from the debug output when the run has ended.
through_tooling="^([[:space:]]*(-[[:space:]]+)?uses:[[:space:]]+[\"']?)\./\.release-tooling/"
workflow_target="uses:[[:space:]]+[\"']?[^\"'[:space:]]*\.ya?ml[\"']?[[:space:]]*(#.*)?\$"
# The lines of the debug output this script reads: the project directory the
# linter works in, a local action it read, one it looked up and did not
# find, one it answered from its cache, and the end of its visit to a step.
project_line="verbose: Using project at "
parsed_line="[LocalActionsCache] New metadata parsed from action "
missed_line="[LocalActionsCache] No action metadata found in "
cached_line="[LocalActionsCache] Cache hit for "
step_line="[Visitor] VisitStep at line:"
read_lines="^(verbose: Using project at |\\[LocalActionsCache\\] |\\[Visitor\\] VisitStep at line:)"
# The local actions whose metadata the linter read, each as a path from the
# repository root on a line of its own.
read_actions=$'\n'

# linted STATUS DEBUG: what the linter's exit status means for this run. When
# it did not lint, what it said itself is shown, without its debug lines.
linted() {
  case "$1" in
    0) ;;
    1) status=1 ;;
    *)
      grep -v -E '^(\[[A-Za-z]+\] |verbose: |$)' <<< "$2" | tail -n 5 | sed 's/^/  /' >&2 || true
      refuse "${bin} exited $1: it did not lint (a file or the configuration could not be read, or an option is unknown to it)"
      ;;
  esac
}

# from_root PATH: sets `within` to PATH as a path from the repository root,
# and `shown` to that with `./` before it, as a step writes it. PATH is under
# the directory the linter names as its project, or under this script's own
# root, or it starts with `./` already. Any other PATH is shown as it is, and
# `within` is empty.
project=""
within=""
shown=""
from_root() {
  local root
  for root in "${project}" "${repo_root}" "${physical_root}"; do
    if [[ -n "${root}" && "$1" == "${root}/"* ]]; then
      within="${1#"${root}/"}"
      shown="./${within}"
      return 0
    fi
  done
  if [[ "$1" == ./* ]]; then
    within="${1#./}"
    shown="$1"
    return 0
  fi
  within=""
  shown="$1"
}

# missed FILE LINE COLUMN PATH: a local action the linter looked up for a step
# of FILE and did not find. One still under the tooling checkout's directory
# is a step the rewrite above did not read. The linter looks a step with an
# `id` up twice, and visits an anchored step once more for each alias of it,
# at the anchored step's place: a place and a path are reported once.
reported_misses=$'\n'
missed() {
  from_root "$4"
  if [[ "${reported_misses}" == *$'\n'"$1:$2:$3:${shown}"$'\n'* ]]; then return 0; fi
  reported_misses+="$1:$2:$3:${shown}"$'\n'
  if [[ "${within}" == .release-tooling/* ]]; then
    report "$1" "$2" "$3" "this step takes \"${shown}\" through the tooling checkout in a form the lint does not rewrite, so the linter skips the step, its inputs included: only \`uses: ./.release-tooling/<path>\` on one line is rewritten [unread-uses]"
  else
    report "$1" "$2" "$3" "this step uses \"${shown}\", which is no local action of this tree: the linter skips such a step, its inputs included [missing-local-target]"
  fi
}

# looked_up FILE: reads, from stdin, the lines of the linter's debug output
# for FILE that say what it looked up. The linter looks an action up while it
# visits the step that uses it, and names the step's place when the visit
# ends: an action it did not find, or found missing in its cache, is a
# finding at the place that follows, and at the file's first line when none
# follows. An action it read is added to `read_actions`.
#
# The linter resolves a local action against the directory it takes for the
# project, the nearest one above FILE with a .git beside .github/workflows.
# When that is not this tree, or it finds none (and then looks no local
# action up at all), what it read is not this tree's: a refusal.
looked_up() {
  local file="$1" line path rest row column
  local pending=()
  project=""
  while IFS= read -r line; do
    case "${line}" in
      "${project_line}"*)
        project="${line#"${project_line}"}"
        if [[ "${project}" != "${repo_root}" && "${project}" != "${physical_root}" ]]; then
          refuse "the linter read ${file} as a file of ${project}, not of this tree (${repo_root}): the local actions it reads are that tree's"
        fi
        ;;
      "${parsed_line}"*)
        path="${line#"${parsed_line}"}"
        from_root "${path%%: &\{*}"
        if [[ -n "${within}" ]]; then read_actions+="${within}"$'\n'; fi
        ;;
      "${missed_line}"*)
        pending+=("${line#"${missed_line}"}")
        ;;
      "${cached_line}"*": <nil>")
        path="${line#"${cached_line}"}"
        pending+=("${path%": <nil>"}")
        ;;
      "${step_line}"*)
        rest="${line#"${step_line}"}"
        row="${rest%%,*}"
        rest="${rest#*,col:}"
        column="${rest%% *}"
        if ! [[ "${row}" =~ ^[0-9]+$ && "${column}" =~ ^[0-9]+$ ]]; then
          row=1
          column=1
        fi
        for path in ${pending[@]+"${pending[@]}"}; do
          missed "${file}" "${row}" "${column}" "${path}"
        done
        pending=()
        ;;
    esac
  done
  if [[ -z "${project}" ]]; then
    refuse "the linter found no project for ${file} (it takes the nearest directory above the file with a .git beside .github/workflows), so it read no local action"
  fi
  for path in ${pending[@]+"${pending[@]}"}; do
    missed "${file}" 1 1 "${path}"
  done
}

exec 3>&1
for file in "${files[@]}"; do
  linter_status=0
  debug="$("${bin}" -debug -no-color -shellcheck= -pyflakes= -config-file "${config}" -stdin-filename "${file}" - \
    < <(sed -E "/${workflow_target}/! s#${through_tooling}#\\1./#" "${file}") 2>&1 >&3)" || linter_status=$?
  linted "${linter_status}" "${debug}"
  looked_up "${file}" < <(grep -E "${read_lines}" <<< "${debug}" || true)
done
exec 3>&-

# report_uses_expressions FILE: a `uses` that holds an expression (see the
# header). The key, plain or quoted, is read in two places:
# - at the start of a line's text, after the dashes of a sequence and an
#   anchor or a tag. Its value is the rest of the line without a comment,
#   and every line after it that is indented more than the key, whatever
#   that line holds (in a block scalar a `#` starts no comment);
# - inside a flow collection, after `{`, `[` or `,`. Its value is the quoted
#   scalar after it on that line. (A plain scalar holds no expression there:
#   the braces would end it, and the linter fails such a file as YAML.)
# One finding for each line of a value that holds `${{`.
report_uses_expressions() {
  local file="$1" line text number indent=0 under=-1 holds
  local -a lines
  local key="[\"']?uses[\"']?[[:space:]]*:"
  local double="\"([^\"\\\\]|\\\\.)*"
  local single="'([^']|'')*"
  local block_pattern="^(((-|[&!][^[:space:]]*)[[:space:]]+)*)${key}(.*)\$"
  local flow_pattern="[[{,][[:space:]]*${key}[[:space:]]*([&!][^[:space:]]*[[:space:]]+)*(${double}|${single})\\\$\\{\\{"
  # The file is read once, and only a line that holds the word, or one after
  # a key, is read further: a line can hold the key only with the word in
  # it. Read line by line and character by character, the tree's 23,600
  # workflow lines took 12 s, against half a second for the rest of the lint.
  mapfile -t lines < "${file}"
  for ((number = 1; number <= ${#lines[@]}; number++)); do
    line="${lines[number - 1]}"
    if ((under < 0)) && [[ "${line}" != *uses* ]]; then continue; fi
    text="${line#"${line%%[![:space:]]*}"}"
    if [[ -z "${text}" ]]; then continue; fi
    indent=$((${#line} - ${#text}))
    holds=false
    if ((under >= 0 && indent > under)); then
      # A line of the value of the `uses` above.
      # shellcheck disable=SC2016  # the text looked for is `${{`, not an expansion
      if [[ "${text}" == *'${{'* ]]; then holds=true; fi
    else
      under=-1
      # The comment is taken off a line that holds an expression. Without
      # one the line can be no finding, and its comment changes nothing
      # about where a key at its start stands.
      # shellcheck disable=SC2016  # as above
      if [[ "${text}" == *'${{'* ]]; then uncommented "${text}"; else bare="${text}"; fi
      if [[ "${bare}" =~ ${block_pattern} ]]; then
        under=$((indent + ${#BASH_REMATCH[1]}))
        # shellcheck disable=SC2016  # as above
        if [[ "${BASH_REMATCH[4]}" == *'${{'* ]]; then holds=true; fi
      elif [[ "${bare}" =~ ${flow_pattern} ]]; then
        holds=true
      fi
    fi
    if [[ "${holds}" == true ]]; then
      report "${file}" "${number}" "$((indent + 1))" "a \`uses\` may hold no expression: GitHub evaluates none there, and the linter looks no action up for such a step, so nothing checks it [uses-expression]"
    fi
  done
}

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

for file in "${files[@]}"; do
  report_uses_expressions "${file}"
  report_events "${file}"
done
if [[ "${known_names_event}" == true ]]; then
  echo "workflow-lint: ${blocked_event_known} is started by \"${blocked_event}\", which starts no workflow here: the one known exception, named in scripts/workflow-lint.sh" >&2
fi

if [[ $# -gt 0 ]]; then
  exit "${status}"
fi

# The whole tree: a local action is read only through a workflow that uses
# it, directly or through the tooling checkout, so one the linter read for no
# workflow has not been read at all.
workflows="${#files[@]}"
actions=0
if [[ -d .github/actions ]]; then
  while IFS= read -r metadata; do
    actions=$((actions + 1))
    action="${metadata%/*}"
    if [[ "${read_actions}" != *$'\n'"${action}"$'\n'* ]]; then
      report "${metadata}" 1 1 "no workflow under .github/workflows uses this local action, so the linter read neither its metadata nor a step that passes it inputs [unused-local-action]"
    fi
  done < <(find .github/actions -type f \( -name action.yml -o -name action.yaml \) | LC_ALL=C sort)
fi

if [[ "${status}" -ne 0 ]]; then
  echo "workflow-lint: the findings above fail the check (actionlint ${version}); the lint ignores none, so each is settled in the file it names" >&2
  exit 1
fi
echo "workflow-lint: ${workflows} workflow files and the ${actions} local actions they use pass actionlint ${version}"
