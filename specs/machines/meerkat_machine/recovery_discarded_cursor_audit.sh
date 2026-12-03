#!/usr/bin/env bash
# Bounded TLC audit of the record a registration keeps of the inputs its
# input recovery discarded while the stored cursor of the run it marked
# resumable still names them (recovery_discarded_cursor_inputs, written by
# RecordRecoveryDiscardedCursorInput in the Initializing, Idle and Attached
# phases).
#
# usage: recovery_discarded_cursor_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), gives the audit two inputs,
# two runs and one session, adds its four action properties and its step
# bound, and checks them over the whole bounded space. Before that it counts
# the arms of the generated model that write the record and fails when they
# are not exactly the three record arms. It then reruns the same space once
# per reachability witness, with that witness's negation as an extra
# invariant, and requires TLC to report exactly that violation, so the
# properties are not vacuous. With --mutants it then seeds eight defects into
# a copy of the generated model (a record without the mark, in each of the
# three phases; a record of a tracked input, in Idle and in Attached; a
# record that leaves its phase; a record that adds nothing; a record that
# replaces the record) and requires TLC to refuse each with the property it
# breaks. A mutant run uses one worker, so the violation TLC reports is the
# shallowest one. An anchor this script expects but cannot find fails the
# run. Each TLC run is held to the canonical lane's per-run cap
# (`TLC_RUN_CAP_SECS`, default 900 s, see tlc_run_cap.sh); a run that hits it
# fails closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: recovery_discarded_cursor_audit.sh <max-steps> [--mutants] [extra tlc args...]"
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
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/recovery-discarded-cursor-audit.XXXXXX")"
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

# usage: write_cfg <file> <extra invariant lines>
write_cfg() {
  local cfg="$1" extra="$2"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  InputIdValues = {}" '  InputIdValues = {"input_1", "input_2"}' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1", "runid_2"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "  StringValues = {}" '  StringValues = {"input_1", "input_2"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES
  AuditRecordOnlyForTheMarkedRunAndAnUntrackedInput
  AuditRecordKeepsItsPhaseAndItsRun
  AuditRecordAddsItsInput
  AuditRecordOnlyGrows
INVARIANTS${extra}" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# The record's writers: exactly the three record arms, each with the one
# update line the mutants below name.
MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os, re
text = open(os.environ["MODEL"]).read()
update = "    /\\ recovery_discarded_cursor_inputs' = (recovery_discarded_cursor_inputs \\cup {input_id})\n"
writers = text.count("recovery_discarded_cursor_inputs' =")
assert writers == 3, f"expected 3 writes of the record in the generated model, found {writers}"
for phase in ("Initializing", "Idle", "Attached"):
    arm = "RecordRecoveryDiscardedCursorInput" + phase
    found = re.compile(r"^" + arm + r"\(.*?\n\n", re.S | re.M).search(text)
    assert found, f"{arm} not found"
    assert found.group(0).count(update) == 1, f"{arm} does not write the record once"
PY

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
  tlc_run_capped recovery_discarded_cursor_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" recovery_discarded_cursor_audit.tla || status=$?
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: recovery discarded cursor audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in FiredInitializing FiredIdle FiredAttached RepeatedRecord TwoOnRecord \
  OtherRunRefused UnmarkedRefused TrackedRefusedIdle TrackedRefusedAttached \
  KeptAcrossResume RecordedThenTracked; do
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
  # Shared by every mutant edit: edit_arms rewrites, in each named record arm
  # of the generated model, the one line that equals `old`, and fails when an
  # arm does not hold it exactly once.
  mutate_prelude='
import os, re
path = os.environ["MODEL"]
text = open(path).read()

MARK = "    /\\ (resumable_run_id = Some(run_id))"
UNTRACKED = "    /\\ ~((input_id \\in DOMAIN input_phases))"
UPDATE = "    /\\ recovery_discarded_cursor_inputs'"'"' = (recovery_discarded_cursor_inputs \\cup {input_id})"
ALL = ("Initializing", "Idle", "Attached")

def edit_arms(phases, old, new):
    global text
    for phase in phases:
        arm = "RecordRecoveryDiscardedCursorInput" + phase
        found = re.compile(r"^" + arm + r"\(.*?\n\n", re.S | re.M).search(text)
        assert found, f"{arm} not found"
        lines = found.group(0).split("\n")
        hits = [index for index, line in enumerate(lines) if line == old]
        assert len(hits) == 1, f"expected one line {old!r} in {arm}, found {len(hits)}"
        lines[hits[0]] = new
        text = text[: found.start()] + "\n".join(lines) + text[found.end():]
'

  # usage: mutate <name> <expected violation regex> [extra tlc args...]; reads
  # a python edit on stdin (run after the prelude above) that rewrites the
  # copy's model.tla in place through edit_arms.
  mutate() {
    local name="$1" expected="$2"
    shift 2
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    { printf '%s\n' "${mutate_prelude}"; cat; printf '%s\n' 'open(path, "w").write(text)'; } \
      | MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" ""
    local status=0
    # One worker: TLC explores breadth first in order, so it reports the
    # shallowest violation, the one each mutant names.
    local workers=1
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -qE "${expected}" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by '${expected}' (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused: ${expected}"
  }

  guards="property AuditRecordOnlyForTheMarkedRunAndAnUntrackedInput is violated"

  # A record is taken with no run marked, or for a run other than the marked
  # one: once per phase, so each arm's own guard is the one that refuses.
  mutate record_without_the_mark_initializing "${guards}" "$@" <<'PY'
edit_arms(("Initializing",), MARK, "    /\\ TRUE")
PY
  mutate record_without_the_mark_idle "${guards}" "$@" <<'PY'
edit_arms(("Idle",), MARK, "    /\\ TRUE")
PY
  mutate record_without_the_mark_attached "${guards}" "$@" <<'PY'
edit_arms(("Attached",), MARK, "    /\\ TRUE")
PY

  # A record is taken for an input the machine tracks. Not seeded into the
  # Initializing arm: the machine tracks no input in that phase, so no run
  # could tell that arm's guard from TRUE.
  mutate record_of_a_tracked_input_idle "${guards}" "$@" <<'PY'
edit_arms(("Idle",), UNTRACKED, "    /\\ TRUE")
PY
  mutate record_of_a_tracked_input_attached "${guards}" "$@" <<'PY'
edit_arms(("Attached",), UNTRACKED, "    /\\ TRUE")
PY

  # The Attached arm lands in Idle (the transition is declared once for its
  # three phases and each generated arm keeps its own).
  mutate record_leaves_its_phase "property AuditRecordKeepsItsPhaseAndItsRun is violated" "$@" <<'PY'
edit_arms(("Attached",), "    /\\ phase' = \"Attached\"", "    /\\ phase' = \"Idle\"")
PY

  mutate record_adds_nothing "property AuditRecordAddsItsInput is violated" "$@" <<'PY'
edit_arms(ALL, UPDATE, "    /\\ recovery_discarded_cursor_inputs' = recovery_discarded_cursor_inputs")
PY

  mutate record_replaces_the_record "property AuditRecordOnlyGrows is violated" "$@" <<'PY'
edit_arms(ALL, UPDATE, "    /\\ recovery_discarded_cursor_inputs' = {input_id}")
PY
fi
echo "recovery discarded cursor audit passed at model_step_count <= ${max_steps}"
