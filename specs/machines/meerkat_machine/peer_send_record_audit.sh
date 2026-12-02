#!/usr/bin/env bash
# Bounded TLC audit of the record a session keeps of its own peer sends: the
# addressee and the sent-at time of each send, the last state its addressee
# reported for it, and the two generations the record is kept in.
#
# usage: peer_send_record_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives each TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), gives the audit its ids, two
# peers, one session and one run, adds its three invariants, its six action
# properties and its step bound, and checks them over two bounded spaces:
#
#   rules        the generated model as it is (generation size 256), one id,
#                every state a peer can report and two sent-at times.
#   generations  a copy of the generated model in which the generation size
#                is 2, five ids recorded in order, two reported states: the
#                second generation and both rollovers are reached by steps.
#
# The copy is derived here: the ten arms of the two recording families name
# the generation size only in the comparison
# `256 > Cardinality(DOMAIN peer_send_addressees_a)` (and `_b`), six times
# each arm, 30 times each generation; the runner replaces exactly those and
# fails when the counts differ or an arm names 256 anywhere else.
#
# It then reruns each space once per reachability witness of that space, with
# the witness's negation as an extra invariant, and requires TLC to report
# exactly that violation, so the properties are not vacuous. With --mutants
# it then seeds eight defects into the copy (an observation that walks an end
# back, an observation taken from any peer, a record that looks at one
# generation only, a rollover that leaves the emptied generation's states
# standing, a record that empties the other generation without a rollover,
# a rollover that empties the generation it leaves,
# an observation that writes its state for every id of its generation, an
# observation that leaves its phase) and requires TLC to refuse
# each with the property or invariant it breaks. An anchor this script
# expects but cannot find fails the run. Each TLC run is held to the
# canonical lane's per-run cap (`TLC_RUN_CAP_SECS`, default 900 s, see
# tlc_run_cap.sh); a run that hits it fails closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: peer_send_record_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 8 )); then
  echo "error: max-steps must be an integer >= 8 (the longest witness is 8 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/peer-send-record-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

replace_exact_line() {
  local from="$1" to="$2" file="$3"
  local count
  count="$(grep -cxF -- "${from}" "${file}" || true)"
  if [[ "${count}" != "1" ]]; then
    echo "error: expected exactly one line '${from}' in ${ci_cfg}, found ${count}" >&2
    exit 1
  fi
  FROM="${from}" TO="${to}" awk '$0 == ENVIRON["FROM"] { print ENVIRON["TO"]; next } { print }' \
    "${file}" > "${file}.next"
  mv "${file}.next" "${file}"
}

# usage: write_cfg <file> <rules|generations> <extra invariant lines>
write_cfg() {
  local cfg="$1" space="$2" extra="$3"
  local corr_count generation_size states sent_ats
  case "${space}" in
    rules)
      corr_count=1
      generation_size=256
      states='{"Queued", "Running", "Finished", "RunFailed", "EndedWithoutRun", "EndedUnfinished", "Superseded", "Coalesced", "OutcomeUnknown"}'
      sent_ats='{0, 1}'
      ;;
    generations)
      corr_count=5
      generation_size=2
      states='{"Queued", "Finished"}'
      sent_ats='{1}'
      ;;
    *)
      echo "error: unknown space '${space}'" >&2
      exit 2
      ;;
  esac
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  PeerCorrelationIdValues = {}" \
    '  PeerCorrelationIdValues = {"corr_1", "corr_2", "corr_3", "corr_4", "corr_5"}' "${cfg}"
  replace_exact_line "  PeerIdValues = {}" '  PeerIdValues = {"peer_1", "peer_2"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}
  AuditCorrCount = ${corr_count}
  AuditGenerationSize = ${generation_size}
  AuditStates = ${states}
  AuditSentAts = ${sent_ats}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES
  AuditStateOnlyFromAddressee
  AuditEndNotWalkedBack
  AuditRecordStable
  AuditDroppedOnlyByRollover
  AuditObservationWritesItsId
  AuditPhaseKept
INVARIANTS
  AuditOneGeneration
  AuditGenerationsWellFormed
  AuditGenerationBound${extra}" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# The generated model's initial predicate needs a deep JVM stack on both the
# launcher (JDK_JAVA_OPTIONS) and the VM (JAVA_TOOL_OPTIONS); respect an
# explicit caller policy.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
workers="${TLC_WORKERS:-auto}"
# shellcheck source=tlc_run_cap.sh
source "${spec_dir}/tlc_run_cap.sh"

# The copy of the generated model whose generation size is 2, with this
# audit's module beside it (TLC reads both from the directory it runs in).
scaled_dir="${work_dir}/generation-size-2"
mkdir -p "${scaled_dir}"
cp "${spec_dir}/model.tla" "${spec_dir}/peer_send_record_audit.tla" "${scaled_dir}/"
MODEL="${scaled_dir}/model.tla" python3 - <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
for generation in ("a", "b"):
    old = f"(256 > Cardinality(DOMAIN peer_send_addressees_{generation}))"
    count = text.count(old)
    assert count == 30, f"expected 30 comparisons with generation {generation}'s size, found {count}"
    text = text.replace(old, f"(2 > Cardinality(DOMAIN peer_send_addressees_{generation}))")
# The ten recording arms name the generation size nowhere else.
arms = re.findall(
    r"^PeerSendRecordedRecording(?:A|B)(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n",
    text,
    re.S | re.M,
)
assert len(arms) == 10, f"expected 10 recording arms, found {len(arms)}"
for arm in arms:
    body = "\n".join(line for line in arm.splitlines() if "UnchangedFrame_" not in line)
    assert "256" not in body, f"{arm.splitlines()[0]} still names 256"
    assert body.count("(2 > Cardinality(") == 6, f"{arm.splitlines()[0]} does not compare six times"
open(path, "w").write(text)
PY

# usage: run_tlc <dir> <name> <cfg> [extra tlc args...]; runs in <dir> (every
# path it is given is absolute) and leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local dir="$1" name="$2" cfg="$3"
  shift 3
  local status=0
  cd "${dir}"
  # Witness runs end in a violation by design: -noGenerateSpecTE keeps TLC
  # from writing trace-exploration files into the spec directory.
  tlc_run_capped peer_send_record_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" peer_send_record_audit.tla || status=$?
  return "${status}"
}

dir_of() {
  case "$1" in
    rules) printf '%s\n' "${spec_dir}" ;;
    generations) printf '%s\n' "${scaled_dir}" ;;
  esac
}

for space in rules generations; do
  cfg="${work_dir}/safety-${space}.cfg"
  write_cfg "${cfg}" "${space}" ""
  status=0
  run_tlc "$(dir_of "${space}")" "safety-${space}" "${cfg}" "$@" || status=$?
  cat "${work_dir}/safety-${space}.log"
  if [[ "${status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety-${space}.log"; then
    echo "error: peer send record audit failed in the ${space} space (tlc exit ${status}, bound ${max_steps})" >&2
    exit 1
  fi
done

# usage: witnesses <space> <witness names...>
witnesses() {
  local space="$1"
  shift
  local witness
  for witness in "$@"; do
    local cfg="${work_dir}/witness-${space}-${witness}.cfg"
    write_cfg "${cfg}" "${space}" "
  NotAuditWitness${witness}"
    local status=0
    run_tlc "$(dir_of "${space}")" "witness-${space}-${witness}" "${cfg}" "${tlc_args[@]}" || status=$?
    local log="${work_dir}/witness-${space}-${witness}.log"
    if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${log}"; then
      cat "${log}"
      echo "error: witness ${witness} is not reachable in the ${space} space at bound ${max_steps} (tlc exit ${status})" >&2
      exit 1
    fi
    local depth
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "witness ${witness} (${space}) reached in ${depth} states"
  done
}

tlc_args=("$@")
witnesses rules EndKept EndReplaced QueuedAfterRunning OtherPeerRefused SecondRecordRefused \
  RecordedAIdle RecordedAAttached RecordedARunning \
  ObservedAIdle ObservedAAttached ObservedARunning
witnesses generations BothRollovers RecordedAgain \
  RecordedBIdle RecordedBAttached RecordedBRunning \
  ObservedBIdle ObservedBAttached ObservedBRunning

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <expected violation regex>; reads a python edit on
  # stdin that rewrites the copy's model.tla in place and must find each
  # anchor it names. Every mutant is seeded into the generation-size-2 copy
  # and checked over the generations space.
  mutate() {
    local name="$1" expected="$2"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${scaled_dir}/model.tla" "${scaled_dir}/peer_send_record_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" generations ""
    local status=0
    run_tlc "${dir}" "mutant-${name}" "${cfg}" "${tlc_args[@]}" || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -qE "${expected}" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by '${expected}' (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused: ${expected}"
  }

  mutate end_walked_back "property AuditEndNotWalkedBack is violated" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
guard = re.compile(r'^    /\\ \(IF \(\(state # "Queued"\) /\\ \(state # "Running"\)\) THEN TRUE ELSE .*\n', re.M)
pattern = re.compile(
    r"^PeerSendStateObservedIn(?:A|B)(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n",
    re.S | re.M,
)
hits = 0
def drop(block):
    global hits
    body = block.group(0)
    assert len(guard.findall(body)) == 1, f"end guard not found once in {body.splitlines()[0]}"
    hits += 1
    return guard.sub("    /\\\\ TRUE\n", body)
text = pattern.sub(drop, text)
assert hits == 10, f"expected 10 observation arms, found {hits}"
open(path, "w").write(text)
PY

  mutate state_from_any_peer "property AuditStateOnlyFromAddressee is violated" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
hits = 0
for generation in ("A", "B"):
    equality = f"((peer_send_addressees_{generation.lower()})[corr_id] = responder)"
    pattern = re.compile(
        r"^PeerSendStateObservedIn" + generation + r"(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n",
        re.S | re.M,
    )
    def drop(block):
        global hits
        body = block.group(0)
        assert body.count(equality) == 1, f"responder equality not found once in {body.splitlines()[0]}"
        hits += 1
        return body.replace(equality, "TRUE")
    text = pattern.sub(drop, text)
assert hits == 10, f"expected 10 observation arms, found {hits}"
open(path, "w").write(text)
PY

  mutate record_looks_at_one_generation "Invariant AuditOneGeneration is violated" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
in_a = "~((corr_id \\in DOMAIN peer_send_addressees_a))"
in_b = "~((corr_id \\in DOMAIN peer_send_addressees_b))"
guard = f"    /\\ ({in_a} /\\ {in_b})\n"
hits = 0
for generation, kept in (("A", f"    /\\ ({in_a} /\\ TRUE)\n"), ("B", f"    /\\ (TRUE /\\ {in_b})\n")):
    pattern = re.compile(
        r"^PeerSendRecordedRecording" + generation + r"(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n",
        re.S | re.M,
    )
    def drop(block):
        global hits
        body = block.group(0)
        assert body.count(guard) == 1, f"not-recorded guard not found once in {body.splitlines()[0]}"
        hits += 1
        return body.replace(guard, kept)
    text = pattern.sub(drop, text)
assert hits == 10, f"expected 10 record arms, found {hits}"
open(path, "w").write(text)
PY

  mutate rollover_keeps_emptied_states "Invariant AuditGenerationsWellFormed is violated" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
for emptied, full in (("a", "b"), ("b", "a")):
    old = (f"peer_send_last_states_{emptied}' = IF (2 > Cardinality(DOMAIN peer_send_addressees_{full})) "
           f"THEN peer_send_last_states_{emptied} ELSE [x \\in {{}} |-> None]")
    count = text.count(old)
    assert count == 5, f"expected 5 rollovers that empty generation {emptied}'s states, found {count}"
    text = text.replace(old, f"peer_send_last_states_{emptied}' = peer_send_last_states_{emptied}")
open(path, "w").write(text)
PY

  mutate record_empties_other_generation "property AuditDroppedOnlyByRollover is violated" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
# A record into generation A that has room empties generation B: ids leave
# the record in a step that is no rollover. All three maps of B are emptied,
# so the generation stays well formed and only the retention rule breaks.
room = "(2 > Cardinality(DOMAIN peer_send_addressees_a))"
empty = "[x \\in {} |-> None]"
for kept in ("peer_send_addressees_b", "peer_send_sent_at_ms_b", "peer_send_last_states_b"):
    old = f"{kept}' = IF {room} THEN {kept} ELSE"
    count = text.count(old)
    assert count == 5, f"expected 5 records that keep {kept} while generation A has room, found {count}"
    text = text.replace(old, f"{kept}' = IF {room} THEN {empty} ELSE")
open(path, "w").write(text)
PY

  mutate rollover_empties_the_generation_it_leaves "property AuditDroppedOnlyByRollover is violated" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
# The rollover from generation A to B empties A as well: the ids of the
# generation the step leaves are dropped, which only the generation that
# becomes the recording one may be.
room = "(2 > Cardinality(DOMAIN peer_send_addressees_a))"
empty = "[x \\in {} |-> None]"
for kept, value in (("peer_send_addressees_a", "addressee"), ("peer_send_sent_at_ms_a", "sent_at_ms")):
    old = f"{kept}' = IF {room} THEN MapSet({kept}, corr_id, {value}) ELSE {kept}\n"
    count = text.count(old)
    assert count == 5, f"expected 5 rollovers that keep {kept}, found {count}"
    text = text.replace(old, f"{kept}' = IF {room} THEN MapSet({kept}, corr_id, {value}) ELSE {empty}\n")
open(path, "w").write(text)
PY

  mutate observation_writes_every_id "property AuditObservationWritesItsId is violated" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
old = "peer_send_last_states_a' = MapSet(peer_send_last_states_a, corr_id, state)"
count = text.count(old)
assert count == 5, f"expected 5 observations that write one id's state in generation A, found {count}"
text = text.replace(old, "peer_send_last_states_a' = [x \\in DOMAIN peer_send_addressees_a |-> state]")
open(path, "w").write(text)
PY

  mutate observation_leaves_its_phase "property AuditPhaseKept is violated" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
pattern = re.compile(r"^PeerSendStateObservedInAAttached\(.*?\n\n", re.S | re.M)
kept = "    /\\ phase' = \"Attached\"\n"
hits = 0
def move(block):
    global hits
    body = block.group(0)
    assert body.count(kept) == 1, f"kept phase not found once in {body.splitlines()[0]}"
    hits += 1
    return body.replace(kept, "    /\\ phase' = \"Idle\"\n")
text = pattern.sub(move, text)
assert hits == 1, f"expected 1 arm, found {hits}"
open(path, "w").write(text)
PY
fi
echo "peer send record audit passed at model_step_count <= ${max_steps}"
