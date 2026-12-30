#!/usr/bin/env bash
# Contract test for the two scripts the live gate's row jobs decide by.
# scripts/catalog-rows-changed: which catalog rows a change adds, changes or
# removes, what a renamed or a deleted row gives, which rows state `realtime`,
# and which rows a live request can answer for. The gate reads its row list
# off this script, so it must name exactly those rows and must fail, never
# answer "none", on a table it cannot read. scripts/catalog-rows-verdict:
# what one run over those rows proved, GREEN only when every row of the list
# was sent once and passed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
script="${ROOT}/scripts/catalog-rows-changed"
work="$(mktemp -d "${TMPDIR:-/tmp}/catalog-rows-selftest.XXXXXX")"
trap 'rm -rf "$work"' EXIT
repo="${work}/repo"
table="crates/meerkat-models/src/capabilities"
mkdir -p "$repo/$table" "$repo/docs"

fail() { echo "catalog_rows_changed_selftest: $*" >&2; exit 1; }
g() { git -C "$repo" -c user.name=Meerkat -c user.email=meerkat@example.invalid "$@"; }

# write_openai <alpha's name> <beta's name> <ladder> <ttls> <order>
#   [extra row's id] [extra row's realtime member] [beta's realtime member]
# Beta also holds a member whose name starts with the word: it is not the
# row's own `realtime` member.
write_openai() {
  local alpha_name="$1" beta_name="$2" ladder="$3" ttls="$4" order="$5" extra="${6:-}"
  local extra_realtime="${7:-realtime: false,}" beta_realtime="${8:-realtime: false,}"
  local alpha beta
  alpha="    // A comment above the row.
    ModelCapabilities {
        id: \"alpha\",
        provider: Provider::OpenAI,
        display_name: \"${alpha_name}\",
        effort_levels: LADDER,
        params: Some(PARAMS),
        realtime: false,
    },"
  beta="    ModelCapabilities {
        id: \"beta\",
        provider: Provider::OpenAI,
        display_name: \"${beta_name}\",
        effort_levels: &[],
        params: None,
        realtime_supports_explicit_commit: true,
        ${beta_realtime}
    },"
  {
    printf '%s\n' '//! Rows of one provider.' 'use model::{EffortLevel, ModelCapabilities, Params, Ttl};' ''
    printf '%s\n' '/// The ladder two rows could share.' "const LADDER: &[EffortLevel] = &[${ladder}];"
    printf '%s\n' 'const PARAMS: Params = Params { ttls: TTLS };' "const TTLS: &[Ttl] =" "    &[${ttls}];" ''
    printf '%s\n' 'pub const CAPABILITIES: &[ModelCapabilities] = &['
    if [[ "$order" == alpha-first ]]; then
      printf '%s\n' "$alpha" "$beta"
    else
      printf '%s\n' "$beta" "$alpha"
    fi
    if [[ -n "$extra" ]]; then
      printf '%s\n' "    ModelCapabilities {" "        id: \"${extra}\"," "        provider: Provider::OpenAI," \
        "        display_name: \"Extra\"," "        effort_levels: LADDER," "        params: None," \
        "        ${extra_realtime}" "    },"
    fi
    printf '%s\n' '];'
  } > "$repo/$table/openai.rs"
}

# write_gemini <gamma's name>
write_gemini() {
  printf '%s\n' 'use model::ModelCapabilities;' '' 'pub const CAPABILITIES: &[ModelCapabilities] = &[' \
    '    ModelCapabilities {' '        id: "gamma",' '        provider: Provider::Gemini,' \
    "        display_name: \"$1\"," '        effort_levels: &[],' '        params: None,' \
    '        realtime: false,' '    },' '];' \
    > "$repo/$table/gemini.rs"
}

# edit_openai <sed program>: one edit of the checked-out table file, which
# must change it.
edit_openai() {
  sed -e "$1" "$repo/$table/openai.rs" > "$work/openai.rs"
  ! cmp -s "$work/openai.rs" "$repo/$table/openai.rs" || fail "the edit '$1' left the file unchanged"
  mv "$work/openai.rs" "$repo/$table/openai.rs"
}

# The module file names the type in a signature, in a function that returns
# it and in a pattern: none of those is a row.
printf '%s\n' 'mod gemini;' 'mod openai;' '' \
  "pub fn capabilities_for(id: &str) -> Option<&'static ModelCapabilities> {" '    None' '}' '' \
  'fn blank() -> ModelCapabilities {' '    unreachable!()' '}' '' \
  'fn name(row: &ModelCapabilities) -> &str {' '    let ModelCapabilities { id, .. } = row;' '    id' '}' \
  > "$repo/$table/mod.rs"

base_names=("Alpha // not a comment" "Beta {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short" alpha-first)
g init -q -b main
write_openai "${base_names[@]}"
write_gemini "Gamma"
echo "doc" > "$repo/docs/guide.md"
g add -A && g commit -qm base
base="$(g rev-parse HEAD)"

# answer <from> [mode and its provider]: the script's stdout for the
# checked-out head against `from`, in $got, and its exit status in $status.
answer() {
  local from="$1"
  shift
  set +e
  got="$(cd "$repo" && "$script" "$@" "$from" HEAD 2>"$work/stderr")"
  status=$?
  set -e
}
# changed <name> <expected output> [from]: the rows that differ between
# `from` (the base commit unless given) and the checked-out head.
changed() {
  local name="$1" expected="$2" from="${3:-$base}"
  answer "$from"
  [[ "$status" -eq 0 ]] || fail "${name}: exit ${status}: $(cat "$work/stderr")"
  [[ "$got" == "$expected" ]] || fail "${name}: expected '${expected}', got '${got}'"
}
# gate <name> <expected plan> <expected list> [from]: what the live gate, with
# a key of the first provider only, does with those rows.
gate() {
  local name="$1" plan="$2" list="$3" from="${4:-$base}"
  answer "$from" --plan openai
  [[ "$status" -eq 0 ]] || fail "${name}: --plan exit ${status}: $(cat "$work/stderr")"
  [[ "$got" == "$plan" ]] || fail "${name}: --plan expected '${plan}', got '${got}'"
  answer "$from" --to-send openai
  [[ "$status" -eq 0 ]] || fail "${name}: --to-send exit ${status}: $(cat "$work/stderr")"
  [[ "$got" == "$list" ]] || fail "${name}: --to-send expected '${list}', got '${got}'"
}
# unreadable <name>: the script fails closed for the checked-out head, in
# every mode: exit 2, and no row named.
unreadable() {
  local name="$1" mode
  for mode in "" "--plan openai" "--to-send openai"; do
    # shellcheck disable=SC2086
    answer "$base" $mode
    [[ "$status" -eq 2 ]] || fail "${name} (${mode:-rows}): expected exit 2, got ${status} with '${got}'"
    [[ -z "$got" ]] || fail "${name} (${mode:-rows}): an unreadable table still named rows: ${got}"
  done
}
branch() { g checkout -q "${2:-$base}" && g checkout -qb "$1"; }
commit() { g add -A && g commit -qm "$1"; }

branch docs-only
echo "more" >> "$repo/docs/guide.md"; commit docs
changed "a change outside the table" ""
gate "a change outside the table" "" ""

branch added
write_openai "${base_names[@]}" delta; commit added
added="$(g rev-parse HEAD)"
changed "an added row" "openai delta added realtime=false"
gate "an added row" "send openai delta added realtime=false" "openai:delta"

branch member
write_openai "Alpha // not a comment" "Beta 2 {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short" alpha-first; commit member
changed "a changed member names its row alone" "openai beta changed realtime=false"
gate "a changed member names its row alone" "send openai beta changed realtime=false" "openai:beta"

branch in-string
write_openai "Alpha // still not a comment" "Beta {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short" alpha-first; commit string
changed "text after // inside a string is the row's text" "openai alpha changed realtime=false"

branch ladder
write_openai "Alpha // not a comment" "Beta {" "EffortLevel::Low, EffortLevel::High, EffortLevel::Max" "Ttl::Short" alpha-first; commit ladder
changed "a changed constant changes the row that names it, and no other" "openai alpha changed realtime=false"
gate "a changed constant changes the row that names it, and no other" "send openai alpha changed realtime=false" "openai:alpha"

branch through-constant
write_openai "Alpha // not a comment" "Beta {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short, Ttl::Long" alpha-first; commit ttls
changed "a constant named through another constant" "openai alpha changed realtime=false"

branch comments
write_openai "${base_names[@]}"
sed -e 's|// A comment above the row.|// Another comment above the row, with a brace { in it.|' \
  -e 's|        realtime: false,|        realtime: false, // a trailing comment that says realtime: true|' \
  -e 's|^const LADDER|/* a block comment */ const LADDER|' \
  "$repo/$table/openai.rs" > "$work/openai.rs" && mv "$work/openai.rs" "$repo/$table/openai.rs"
! cmp -s <(g show "$base:$table/openai.rs") "$repo/$table/openai.rs" || fail "the comment edit left the file unchanged"
commit comments
changed "comments are no part of a row" ""
gate "comments are no part of a row" "" ""

branch moved
write_openai "Alpha // not a comment" "Beta {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short" beta-first; commit moved
changed "a row that only moved" ""

# A row is known by its provider and id: a renamed row is one removed row and
# one added row, and the gate sends the row under its new name.
branch renamed
edit_openai 's|id: "beta"|id: "beta-2"|'; commit renamed
changed "a renamed row" $'openai beta removed realtime=false\nopenai beta-2 added realtime=false'
gate "a renamed row" $'no-proof openai beta removed realtime=false\nsend openai beta-2 added realtime=false' "openai:beta-2"

# A deleted row is one removed row, and nothing of it is left to send.
branch removed
printf '%s\n' 'use model::ModelCapabilities;' '' 'pub const CAPABILITIES: &[ModelCapabilities] = &[];' > "$repo/$table/gemini.rs"
commit removed
changed "a removed row" "gemini gamma removed realtime=false"
gate "a removed row" "no-proof gemini gamma removed realtime=false" ""

branch removed-own "$added"
write_openai "${base_names[@]}"; commit removed-own
changed "a removed row of the gate's own provider" "openai delta removed realtime=false" "$added"
gate "a removed row of the gate's own provider" "no-proof openai delta removed realtime=false" "" "$added"

# The gate holds a key of one provider: a row of another has no proof.
branch other-provider
write_gemini "Gamma 2"; commit gemini
changed "a row of another provider" "gemini gamma changed realtime=false"
gate "a row of another provider" "no-proof gemini gamma changed realtime=false" ""

branch two
write_openai "Alpha // not a comment" "Beta 2 {" "EffortLevel::Low, EffortLevel::High" "Ttl::Short" alpha-first delta
write_gemini "Gamma 2"; commit two
changed "several rows, sorted by provider and id" \
  $'gemini gamma changed realtime=false\nopenai beta changed realtime=false\nopenai delta added realtime=false'
gate "several rows, sorted by provider and id" \
  $'no-proof gemini gamma changed realtime=false\nsend openai beta changed realtime=false\nsend openai delta added realtime=false' \
  "openai:beta,openai:delta"

# A row that states `realtime: true` is named with that fact and never sent:
# a row that turns realtime, an added one, a changed one and a removed one.
# A row that stops being realtime is sent.
branch turned-realtime
write_openai "${base_names[@]}" "" "" "realtime: true,"; commit turned
changed "a row that turns realtime" "openai beta changed realtime=true"
gate "a row that turns realtime" "no-proof openai beta changed realtime=true" ""

branch realtime-added
write_openai "${base_names[@]}" live "realtime: true,"; commit live
live_base="$(g rev-parse HEAD)"
changed "an added realtime row" "openai live added realtime=true"
gate "an added realtime row" "no-proof openai live added realtime=true" ""

branch realtime-changed "$live_base"
edit_openai 's|display_name: "Extra"|display_name: "Extra 2"|'; commit live-changed
changed "a changed realtime row" "openai live changed realtime=true" "$live_base"
gate "a changed realtime row" "no-proof openai live changed realtime=true" "" "$live_base"

branch realtime-dropped "$live_base"
write_openai "${base_names[@]}" live; commit live-dropped
changed "a row that stops being realtime" "openai live changed realtime=false" "$live_base"
gate "a row that stops being realtime" "send openai live changed realtime=false" "openai:live" "$live_base"

branch realtime-removed "$live_base"
write_openai "${base_names[@]}"; commit live-removed
changed "a removed realtime row carries the base's fact" "openai live removed realtime=true" "$live_base"
gate "a removed realtime row carries the base's fact" "no-proof openai live removed realtime=true" "" "$live_base"

# The change is read against the merge base: a row main changed after the
# branch point is not the branch's.
branch later-main
write_gemini "Gamma on main"; commit later
later="$(g rev-parse HEAD)"
g checkout -q added
changed "a row that main changed after the branch point" "openai delta added realtime=false" "$later"
gate "a row that main changed after the branch point" "send openai delta added realtime=false" "openai:delta" "$later"

# Every doubt is an error, never "no row changed" and never "nothing to send".
branch no-id
edit_openai 's|        id: "beta",||'; commit no-id
unreadable "a row without an id"

branch no-provider
edit_openai '/id: "beta"/{n;d;}'; commit no-provider
unreadable "a row without a provider"

branch unclosed
printf '%s\n' 'pub const CAPABILITIES: &[ModelCapabilities] = &[' '    ModelCapabilities {' '        id: "gamma",' \
  > "$repo/$table/gemini.rs"
commit unclosed
unreadable "a row that is not closed"

branch twice
write_openai "${base_names[@]}" alpha; commit twice
unreadable "an id that stands twice for one provider"

# The row's own `realtime` member, exactly once and as a literal: a member
# whose name only starts with the word, the words inside a string and a named
# constant are not that fact.
branch no-realtime
write_openai "${base_names[@]}" "" "" "vision: false,"; commit no-realtime
unreadable "a row that does not state realtime"

branch realtime-twice
write_openai "${base_names[@]}" "" "" "realtime: false, realtime: true,"; commit realtime-twice
unreadable "a row that states realtime twice"

branch realtime-named
write_openai "${base_names[@]}" "" "" "realtime: LIVE,"; commit realtime-named
unreadable "a row whose realtime member is no literal"

branch realtime-in-string
write_openai "${base_names[@]}" "" "" 'note: "realtime: true",'; commit realtime-in-string
unreadable "a row that states realtime only inside a string"

# A model id that a line or the comma list cannot carry.
branch id-space
edit_openai 's|id: "beta"|id: "beta two"|'; commit id-space
unreadable "a model id with a space"

branch id-comma
edit_openai 's|id: "beta"|id: "beta,alpha"|'; commit id-comma
unreadable "a model id with a comma"

branch no-table
g rm -rq "$table"; commit no-table
unreadable "a head without the table"

# A provider with no row at the head is an error: a misspelt one must not
# read as "nothing to send".
g checkout -q added
for mode in --plan --to-send; do
  for provider in opnai anthropic "open ai" ""; do
    answer "$base" "$mode" "$provider"
    [[ "$status" -eq 2 && -z "$got" ]] \
      || fail "${mode} '${provider}': expected exit 2 and no row, got ${status} with '${got}'"
  done
done

# Usage: an unknown revision, a missing argument and an unknown option.
usage_error() {
  local name="$1" status
  shift
  set +e
  (cd "$repo" && "$script" "$@" >"$work/stdout" 2>/dev/null); status=$?
  set -e
  [[ "$status" -eq 2 ]] || fail "${name} did not fail closed (exit ${status})"
  [[ ! -s "$work/stdout" ]] || fail "${name} still named rows: $(cat "$work/stdout")"
}
usage_error "an unknown revision" deadbeefdeadbeef HEAD
usage_error "a missing argument" "$base"
usage_error "--plan without a head" --plan openai "$base"
usage_error "--to-send without a provider" --to-send "$base" HEAD
usage_error "an unknown option" --send openai "$base" HEAD
usage_error "--list of an unknown revision" --list deadbeefdeadbeef

# The listing of one revision.
g checkout -q "$base"
listed="$(cd "$repo" && "$script" --list HEAD)"
[[ "$listed" == $'gemini gamma realtime=false\nopenai alpha realtime=false\nopenai beta realtime=false' ]] \
  || fail "--list: got '${listed}'"

# This checkout's own table: every row literal of every file is read, each of
# the three providers has rows, every row states its realtime fact and the
# rows read as realtime are the ones whose literal says so. A head compared
# with itself differs in no row.
if git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
  listed="$(cd "$ROOT" && "$script" --list HEAD)" || fail "--list failed on this checkout's table"
  # count <pattern>: the lines of this checkout's table files that match.
  count() { { git -C "$ROOT" grep -h -c -E "$1" HEAD -- "$table" || true; } | awk '{ sum += $1 } END { print sum + 0 }'; }
  literals="$(count '^[[:space:]]*ModelCapabilities \{')"
  [[ "$(wc -l <<<"$listed")" -eq "$literals" && "$literals" -gt 0 ]] \
    || fail "--list read $(wc -l <<<"$listed") rows of this checkout, its files hold ${literals} row literals"
  for provider in anthropic gemini openai; do
    grep -q "^${provider} " <<<"$listed" || fail "--list read no ${provider} row of this checkout"
  done
  realtime_rows="$(grep -c ' realtime=true$' <<<"$listed" || true)"
  realtime_literals="$(count '^[[:space:]]*realtime: true,')"
  [[ "$realtime_rows" -eq "$realtime_literals" && "$realtime_rows" -gt 0 ]] \
    || fail "--list read ${realtime_rows} realtime rows of this checkout, its files hold ${realtime_literals}"
  ! grep -q -v -E ' realtime=(true|false)$' <<<"$listed" || fail "--list left a row of this checkout without its realtime fact"
  for mode in "" "--plan openai" "--to-send openai"; do
    # shellcheck disable=SC2086
    same="$(cd "$ROOT" && "$script" $mode HEAD HEAD)" || fail "this checkout's head against itself failed (${mode:-rows})"
    [[ -z "$same" ]] || fail "this checkout's head against itself differs (${mode:-rows}): ${same}"
  done
else
  echo "catalog_rows_changed_selftest: ${ROOT} is no git checkout; the rows on this checkout's table did not run" >&2
fi

# scripts/catalog-rows-verdict: what one run of the gate's row job proved,
# read off the lines the per-model lane prints for the rows it was given.
# GREEN only when the run exited 0 and every row of the list was sent once
# and passed. Anything else is RED, and a run that sent nothing is never
# green.
verdict="${ROOT}/scripts/catalog-rows-verdict"
# proved <name> <GREEN|RED> <rows> <the run's exit status> [log line]...
proved() {
  local name="$1" colour="$2" rows="$3" run_status="$4" status expected=1
  shift 4
  [[ "$colour" == RED ]] || expected=0
  printf '%s\n' "$@" > "$work/rows.log"
  set +e
  "$verdict" "$rows" "$work/rows.log" "$run_status" > "$work/verdict.txt" 2>&1
  status=$?
  set -e
  [[ "$status" -eq "$expected" ]] || fail "${name}: expected ${colour}, got exit ${status}: $(cat "$work/verdict.txt")"
  [[ "$(grep -c -E '^(GREEN|RED) - ' "$work/verdict.txt")" -eq 1 ]] \
    || fail "${name}: the verdict is not said once: $(cat "$work/verdict.txt")"
  grep -q "^${colour} - " "$work/verdict.txt" || fail "${name}: exit ${status} without a ${colour} verdict: $(cat "$work/verdict.txt")"
}
alpha_passed="SENT model=alpha provider=openai result=passed"
beta_passed="SENT model=beta-2 provider=openai result=passed"

proved "one row sent and passed" GREEN openai:alpha 0 \
  "-- chat_roundtrip model=alpha provider=openai" "$alpha_passed" "ROWS named=1 sent=1"
proved "two rows sent and passed" GREEN openai:alpha,openai:beta-2 0 "$alpha_passed" "$beta_passed"
proved "a line that ends in a carriage return" GREEN openai:alpha 0 "${alpha_passed}"$'\r'
grep -q -x -F "GREEN openai:alpha sent once and passed" "$work/verdict.txt" || fail "the verdict does not name the row it proved"

proved "a row that failed" RED openai:alpha,openai:beta-2 101 \
  "$alpha_passed" "SENT model=beta-2 provider=openai result=failed"
grep -q "^RED   openai:beta-2 sent and did not pass" "$work/verdict.txt" || fail "the verdict does not name the row that failed"
grep -q "^GREEN openai:alpha " "$work/verdict.txt" || fail "the verdict does not name the row that passed beside a failed one"
proved "a row that could not be sent" RED openai:alpha 101 "NOT SENT model=alpha provider=openai reason=missing_api_key"
proved "a realtime row in the list" RED openai:alpha,openai:beta-2 0 \
  "$alpha_passed" "NOT SENT model=beta-2 provider=openai reason=realtime"
proved "a row with no line: the run was cut" RED openai:alpha,openai:beta-2 0 "$alpha_passed"
proved "nothing sent at all" RED openai:alpha 0
proved "the lane ran without its row list" RED openai:alpha 0 "-- chat_roundtrip model=alpha provider=openai"
proved "a passed line with more on it" RED openai:alpha 0 "${alpha_passed} (second request)"
proved "a row sent twice" RED openai:alpha 0 "$alpha_passed" "$alpha_passed"
proved "a row that failed, then passed" RED openai:alpha 0 "SENT model=alpha provider=openai result=failed" "$alpha_passed"
proved "a row outside the list was sent" RED openai:alpha 0 "$alpha_passed" "$beta_passed"
proved "a row of the same id under another provider" RED openai:alpha 0 "SENT model=alpha provider=gemini result=passed"
proved "every row passed and the run failed" RED openai:alpha 101 "$alpha_passed"
proved "every row passed and the run left no exit status" RED openai:alpha "not recorded" "$alpha_passed"
proved "every row passed and the exit status is empty" RED openai:alpha "" "$alpha_passed"
# An empty or malformed list never means every row.
for listed in "" " " "alpha" "openai:" ":alpha" "openai:alpha," "openai:alpha,openai:alpha" "openai:alpha, openai:beta-2"; do
  proved "the list '${listed}'" RED "$listed" 0 "$alpha_passed"
done
# A run that left no log.
set +e
"$verdict" openai:alpha "$work/no-such-log" 0 > "$work/verdict.txt" 2>&1; status=$?
set -e
[[ "$status" -eq 1 ]] && grep -q "^RED - " "$work/verdict.txt" || fail "a run that left no log was not RED (exit ${status})"
# Usage: three arguments, no fewer and no more.
verdict_usage() {
  local status
  set +e
  "$verdict" "$@" > "$work/verdict.txt" 2>/dev/null; status=$?
  set -e
  [[ "$status" -eq 2 && ! -s "$work/verdict.txt" ]] \
    || fail "the verdict with $# arguments gave exit ${status} and '$(cat "$work/verdict.txt")'"
}
verdict_usage
verdict_usage openai:alpha
verdict_usage openai:alpha "$work/rows.log"
verdict_usage openai:alpha "$work/rows.log" 0 more

echo "catalog rows changed selftest: ok"
