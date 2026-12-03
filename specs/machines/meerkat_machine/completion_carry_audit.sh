#!/usr/bin/env bash
# Bounded TLC audit of the carry of job ends: the applied cursor, the carried
# cursor and the run that carries, with the told-through classification, the
# carry, the commit that takes and the outstanding-carry classification.
#
# usage: completion_carry_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then gives the audit two runs
# and one session, adds its four invariants, its eight action properties and
# its step bound, and checks them over the whole bounded space. It then
# reruns the same space once per reachability witness, with that witness's
# negation as an extra invariant, and requires TLC to report exactly that
# violation, so the invariants are not vacuous. With --mutants it then seeds
# nine defects into a copy of the generated model (swapped commit arms, a
# carry that lowers the carried cursor, a commit that lowers the applied
# cursor, a commit that keeps the carry open, a take-over that keeps the
# earlier carrier, swapped classification arms, a same-run carry that answers
# for any run, swapped outstanding-carry arms, an owed answer that takes the
# end) and requires TLC to refuse each with the one property or
# invariant it is seeded to break, checked alone beside the generated
# invariants. An anchor this script expects but cannot find fails the run.
# Each TLC run is held to the canonical lane's per-run cap
# (`TLC_RUN_CAP_SECS`, default 900 s, see tlc_run_cap.sh); a run that hits it
# fails closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: completion_carry_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 6 )); then
  echo "error: max-steps must be an integer >= 6 (the longest witness is 6 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/completion-carry-audit.XXXXXX")"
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

audit_properties="  AuditClassificationExact
  AuditAppliedRisesOnlyByTakeAdvanceOrRecovery
  AuditCursorsNeverFall
  AuditCarryTakesNothing
  AuditCommitClosesTheCarry
  AuditOtherRunsCommitMovesNothing
  AuditCarrierChangesOnlyByItsArms
  AuditOutstandingAnswerMovesNothing"
audit_invariants="  AuditOneArmAnswers
  AuditUntakenEndIsListedToEveryOtherRun
  AuditCarrierListsEachEndOnce
  AuditOwedExactlyWhileAnEndIsCarriedAndNotTaken"

# usage: write_cfg <file> <extra invariant lines> [property|invariant <name>]
# With the last two arguments the config holds, of the audit's own
# properties and invariants, only the named one (a mutant is checked against
# the one it is seeded to break); the generated invariants always stay.
write_cfg() {
  local cfg="$1" extra="$2" focus_kind="${3:-}" focus_name="${4:-}"
  local properties="${audit_properties}" invariants="${audit_invariants}"
  case "${focus_kind}" in
    "") ;;
    property)
      properties="  ${focus_name}"
      invariants=""
      ;;
    invariant)
      properties=""
      invariants="  ${focus_name}"
      ;;
    *)
      echo "error: unknown focus kind '${focus_kind}'" >&2
      exit 2
      ;;
  esac
  if [[ -n "${focus_kind}" ]] \
    && ! grep -qxF -- "  ${focus_name}" <<<"${audit_properties}
${audit_invariants}"; then
    echo "error: '${focus_name}' is not one of the audit's properties or invariants" >&2
    exit 2
  fi
  local property_block=""
  if [[ -n "${properties}" ]]; then
    property_block="PROPERTIES
${properties}
"
  fi
  local invariant_block="INVARIANTS"
  if [[ -n "${invariants}" ]]; then
    invariant_block="INVARIANTS
${invariants}"
  fi
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1", "runid_2"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  replace_exact_line "INVARIANTS" "${property_block}${invariant_block}${extra}" "${cfg}"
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
cd "${spec_dir}"

# usage: run_tlc <name> <cfg> [extra tlc args...]; runs in the current
# directory and leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2"
  shift 2
  local status=0
  # Witness runs end in a violation by design: -noGenerateSpecTE keeps TLC
  # from writing trace-exploration files into the spec directory.
  tlc_run_capped completion_carry_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" completion_carry_audit.tla || status=$?
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: completion carry audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in Took TookOver ToldAgain OtherCommit AdvancedPast Owed OwedThenTaken; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "
  NotAuditWitness${witness}"
  status=0
  run_tlc "witness-${witness}" "${cfg}" "$@" || status=$?
  log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <property|invariant> <audit name>; reads a python
  # edit on stdin that rewrites model.tla in place and must find each anchor
  # it names. The mutant is checked against the one property or invariant it
  # is seeded to break, and TLC must report exactly that one violated.
  mutate() {
    local name="$1" kind="$2" broken="$3"
    shift 3
    local expected
    case "${kind}" in
      property) expected="property ${broken} is violated" ;;
      invariant) expected="Invariant ${broken} is violated" ;;
      *)
        echo "error: unknown kind '${kind}' for mutant ${name}" >&2
        exit 2
        ;;
    esac
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "" "${kind}" "${broken}"
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -qF -- "${expected}" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by '${expected}' (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused: ${expected} (tlc exit ${status})"
  }

  # Swapped commit arms: the commit of a run that does not carry takes, and
  # the commit of the run that carries moves nothing.
  mutate commit_arms_swapped property AuditAppliedRisesOnlyByTakeAdvanceOrRecovery "$@" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
eq = "    /\\ (completion_agent_carried_run = Some(run_id))\n"
ne = "    /\\ (completion_agent_carried_run # Some(run_id))\n"
def swap(prefix, old, new, expected):
    global text
    pattern = re.compile(r"^" + prefix + r"(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n", re.S | re.M)
    hits = 0
    def edit(block):
        nonlocal hits
        body = block.group(0)
        assert body.count(old) == 1, f"guard not found once in {body.splitlines()[0]}"
        hits += 1
        return body.replace(old, new)
    text = pattern.sub(edit, text)
    assert hits == expected, f"expected {expected} {prefix} arms, found {hits}"
swap("CommitAgentCarriedCompletionsCarried", eq, "__NE__", 5)
swap("CommitAgentCarriedCompletionsNothingCarried", ne, eq, 5)
text = text.replace("__NE__", ne)
open(path, "w").write(text)
PY

  # A carry that lowers the carried cursor: it stores its sequence whatever
  # the cursor holds.
  mutate carry_lowers_the_carried_cursor property AuditCursorsNeverFall "$@" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
old = ("completion_agent_carried_cursor' = IF (completion_agent_carried_cursor < cursor) "
       "THEN cursor ELSE completion_agent_carried_cursor")
count = text.count(old)
assert count == 10, f"expected 10 carry updates, found {count}"
text = text.replace(old, "completion_agent_carried_cursor' = cursor")
open(path, "w").write(text)
PY

  # A commit that lowers the applied cursor: it stores the carried cursor
  # whatever the applied cursor holds.
  mutate commit_lowers_the_applied_cursor property AuditAppliedRisesOnlyByTakeAdvanceOrRecovery "$@" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
old = ("completion_agent_applied_cursor' = IF (completion_agent_applied_cursor < "
       "completion_agent_carried_cursor) THEN completion_agent_carried_cursor ELSE "
       "completion_agent_applied_cursor")
count = text.count(old)
assert count == 5, f"expected 5 taking updates, found {count}"
text = text.replace(old, "completion_agent_applied_cursor' = completion_agent_carried_cursor")
open(path, "w").write(text)
PY

  # A commit that keeps the carry open: the run still carries after its
  # commit.
  mutate commit_keeps_the_carry_open property AuditCommitClosesTheCarry "$@" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
old = "    /\\ completion_agent_carried_run' = None\n"
count = text.count(old)
assert count == 5, f"expected 5 closing updates, found {count}"
text = text.replace(old, "    /\\ completion_agent_carried_run' = completion_agent_carried_run\n")
open(path, "w").write(text)
PY

  # A take-over that keeps the earlier carrier: another run's carry raises
  # the carried cursor and leaves the run that carried.
  mutate take_over_keeps_the_earlier_carrier property AuditCarryTakesNothing "$@" <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
old = "    /\\ completion_agent_carried_run' = Some(run_id)\n"
count = text.count(old)
assert count == 5, f"expected 5 take-over updates, found {count}"
text = text.replace(old, "    /\\ completion_agent_carried_run' = completion_agent_carried_run\n")
open(path, "w").write(text)
PY

  # Swapped classification arms: the carried-by-this-run arm answers for a
  # run that does not carry, and the other arm for the run that does.
  mutate classification_arms_swapped invariant AuditUntakenEndIsListedToEveryOtherRun "$@" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
eq = "    /\\ (completion_agent_carried_run = Some(run_id))\n"
ne = "    /\\ (completion_agent_carried_run # Some(run_id))\n"
def swap(prefix, old, new, expected):
    global text
    pattern = re.compile(r"^" + prefix + r"(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n", re.S | re.M)
    hits = 0
    def edit(block):
        nonlocal hits
        body = block.group(0)
        assert body.count(old) == 1, f"guard not found once in {body.splitlines()[0]}"
        hits += 1
        return body.replace(old, new)
    text = pattern.sub(edit, text)
    assert hits == expected, f"expected {expected} {prefix} arms, found {hits}"
swap("ClassifyAgentCompletionToldThroughCarriedByThisRun", eq, "__NE__", 5)
swap("ClassifyAgentCompletionToldThroughNotCarriedByThisRun", ne, eq, 5)
text = text.replace("__NE__", ne)
open(path, "w").write(text)
PY

  # A same-run carry that answers for any run: a run that does not carry
  # raises the carried cursor without becoming the run that carries.
  mutate same_run_carry_for_any_run invariant AuditOneArmAnswers "$@" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
guard = "    /\\ (completion_agent_carried_run = Some(run_id))\n"
pattern = re.compile(
    r"^CarryAgentCompletionCursorSameRun(?:Idle|Attached|Running|Retired|Stopped)\(.*?\n\n",
    re.S | re.M,
)
hits = 0
def drop(block):
    global hits
    body = block.group(0)
    assert body.count(guard) == 1, f"carrier guard not found once in {body.splitlines()[0]}"
    hits += 1
    return body.replace(guard, "    /\\ TRUE\n")
text = pattern.sub(drop, text)
assert hits == 5, f"expected 5 same-run carry arms, found {hits}"
open(path, "w").write(text)
PY

  # Swapped outstanding-carry arms: the owed arm answers while nothing is
  # carried above the applied cursor, and the settled arm while an end is.
  mutate outstanding_arms_swapped invariant AuditOwedExactlyWhileAnEndIsCarriedAndNotTaken "$@" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
owed = "    /\\ (completion_agent_carried_cursor > completion_agent_applied_cursor)\n"
settled = "    /\\ ~((completion_agent_carried_cursor > completion_agent_applied_cursor))\n"
def swap(prefix, old, new, expected):
    global text
    pattern = re.compile(r"^" + prefix + r"(?:Idle|Attached|Running|Retired|Stopped) ==.*?\n\n", re.S | re.M)
    hits = 0
    def edit(block):
        nonlocal hits
        body = block.group(0)
        assert body.count(old) == 1, f"guard not found once in {body.splitlines()[0]}"
        hits += 1
        return body.replace(old, new)
    text = pattern.sub(edit, text)
    assert hits == expected, f"expected {expected} {prefix} arms, found {hits}"
swap("ClassifyAgentCompletionCarryOutstandingOwed", owed, "__SETTLED__", 5)
swap("ClassifyAgentCompletionCarryOutstandingSettled", settled, owed, 5)
text = text.replace("__SETTLED__", settled)
open(path, "w").write(text)
PY

  # An owed answer that takes the end: the read-only question raises the
  # applied cursor to the carried cursor.
  mutate owed_answer_takes_the_end property AuditOutstandingAnswerMovesNothing "$@" <<'PY'
import os, re
path = os.environ["MODEL"]
text = open(path).read()
pattern = re.compile(
    r"^ClassifyAgentCompletionCarryOutstandingOwed(?:Idle|Attached|Running|Retired|Stopped) ==.*?\n\n",
    re.S | re.M,
)
frame_use = re.compile(r"    /\\ (UnchangedFrame_[0-9a-f]+)\n")
hits = 0
def take(block):
    global hits
    body = block.group(0)
    uses = frame_use.findall(body)
    assert len(uses) == 1, f"one unchanged frame expected in {body.splitlines()[0]}"
    definition = re.search(r"^" + uses[0] + r" == UNCHANGED << (.*?) >>$", text, re.M)
    assert definition, f"definition of {uses[0]} not found"
    members = definition.group(1).split(", ")
    assert members.count("completion_agent_applied_cursor") == 1, "the frame does not hold the applied cursor once"
    members.remove("completion_agent_applied_cursor")
    hits += 1
    replacement = (
        "    /\\ completion_agent_applied_cursor' = completion_agent_carried_cursor\n"
        "    /\\ UNCHANGED << " + ", ".join(members) + " >>\n"
    )
    return frame_use.sub(lambda _match: replacement, body)
text = pattern.sub(take, text)
assert hits == 5, f"expected 5 owed arms, found {hits}"
open(path, "w").write(text)
PY
fi
echo "completion carry audit passed at model_step_count <= ${max_steps}"
