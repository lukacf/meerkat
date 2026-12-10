#!/usr/bin/env bash
# Bounded TLC audit of the urgent operator notice and of the acknowledgement
# of an input.
#
# usage: operator_notice_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then gives the audit three
# inputs, one run and one session, adds its invariants, its properties and
# its step bound. An anchor this script expects but cannot find fails the
# run. It checks:
#   - safety: a notice was admitted with the operator's or the system's
#     origin (AuditNoticeOrigin) and only while a prompt queued in the Queue
#     lane (AuditNoticeOffAQueuedPrompt); a notice becomes Told only in a step
#     that applies it or acknowledges it and never becomes Pending again
#     (AuditTold); an input enters the acknowledged set only while the runtime
#     serves, only when a run took it or it is a Told notice, and stays
#     acknowledged (AuditAcknowledged); no "not told" answer is given for a
#     Told notice (AuditNotToldNeverForAToldNotice); a notice's admission
#     sequence never changes, with the deferral behind the backlog, the
#     staging refusal, the rollbacks and the front token among the steps
#     (AuditNoticeKeepsItsPlace); every notice sorts before every other input
#     (AuditNoticesBeforeOrdinaryWork) and after every notice admitted before
#     it (AuditNoticesKeepSendOrder); a notice that stands in a lane stands
#     in the Queue lane (AuditNoticeKeepsTheQueueLane);
#   - witnesses (TLC must report each NotAuditWitness* invariant violated): a
#     notice is told and acknowledged; a notice is told and not acknowledged;
#     of two notices the one admitted first as a notice sorts first; an input
#     that is not a notice is acknowledged; a deferral was applied to a queued
#     notice and to an input that is not one; a staging refusal was resolved
#     for a queued notice; a told notice waits in the queue again and is
#     acknowledged; a destroyed runtime answered "closed" for an input a run
#     had taken;
#   - with --mutants, on a copy of the generated model, eight seeded defects:
#     a notice admitted whatever its origin must fail AuditNoticeOrigin; an
#     acknowledgement taken for an input no run took must fail
#     AuditAcknowledged; a recovery that re-enters a told notice as pending
#     must fail AuditTold; a recovery that drops the acknowledgement must fail
#     AuditAcknowledged; a deferral that moves a notice behind the backlog
#     and a staging refusal that does must each fail AuditNoticeKeepsItsPlace
#     or AuditNoticesBeforeOrdinaryWork (whichever TLC meets first); a "not
#     told" answer for a told notice must fail
#     AuditNotToldNeverForAToldNotice; a lane change that takes a notice must
#     fail AuditNoticeKeepsTheQueueLane.
# Each TLC run is held to the canonical lane's per-run cap
# (`TLC_RUN_CAP_SECS`, default 900 s, see tlc_run_cap.sh); a run that hits it
# fails closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: operator_notice_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 13 )); then
  echo "error: max-steps must be an integer >= 13 (the deterministic prefix is 8 steps and the told-and-acknowledged witness needs 5 more)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/operator-notice-audit.XXXXXX")"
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

safety_invariants="
  AuditNoticeOrigin
  AuditNoticesBeforeOrdinaryWork
  AuditNotToldNeverForAToldNotice
  AuditNoticeKeepsTheQueueLane"
safety_properties="
  AuditNoticeOffAQueuedPrompt
  AuditTold
  AuditAcknowledged
  AuditNoticeKeepsItsPlace
  AuditNoticesKeepSendOrder"

# usage: write_cfg <file> <invariant lines> [<property lines>]
write_cfg() {
  local cfg="$1" invariants="$2" properties="${3:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  InputIdValues = {}" '  InputIdValues = {"input_event", "input_a", "input_b"}' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "  StringValues = {}" '  StringValues = {"input_event", "input_a", "input_b"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  if [[ -n "${properties}" ]]; then
    replace_exact_line "INVARIANTS" "PROPERTIES${properties}
INVARIANTS${invariants}" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "INVARIANTS${invariants}" "${cfg}"
  fi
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
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files into the spec directory.
  tlc_run_capped operator_notice_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" operator_notice_audit.tla || status=$?
  grep -E 'states generated|distinct states|is violated|Error:' "${work_dir}/${name}.log" \
    | sed "s/^/[${name}] /" || true
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" "${safety_invariants}" "${safety_properties}"
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  cat "${work_dir}/safety.log" >&2
  echo "error: operator notice audit safety run failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

# usage: witness <name> <goal invariant>
witness() {
  local name="$1" goal="$2"
  shift 2
  local cfg="${work_dir}/${name}.cfg"
  write_cfg "${cfg}" "
  ${goal}"
  local status=0
  run_tlc "${name}" "${cfg}" "$@" || status=$?
  if ! grep -q "Error: Invariant ${goal} is violated" "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: operator notice audit witness ${name} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  local depth
  depth="$(grep -cE '^State [0-9]+:' "${work_dir}/${name}.log" || true)"
  echo "witness ${name} reached in ${depth} states"
}

witness witness-told-and-acknowledged NotAuditWitnessToldAndAcknowledged "$@"
witness witness-told-not-acknowledged NotAuditWitnessToldNotAcknowledged "$@"
witness witness-two-notices-in-send-order NotAuditWitnessTwoNoticesInSendOrder "$@"
witness witness-ordinary-input-acknowledged NotAuditWitnessOrdinaryInputAcknowledged "$@"
witness witness-notice-deferred NotAuditWitnessNoticeDeferred "$@"
witness witness-notice-refused-at-staging NotAuditWitnessNoticeRefusedAtStaging "$@"
witness witness-told-notice-waits-again-acknowledged NotAuditWitnessToldNoticeWaitsAgainAcknowledged "$@"
witness witness-closed-after-destroy NotAuditWitnessClosedAfterDestroy "$@"

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <expected violation regex> <awk program>
  #   [extra tlc args...]; the awk program rewrites a copy of model.tla and
  #   exits non-zero when an anchor it expects is missing. The safety run
  #   must then fail with the expected violation.
  mutate() {
    local name="$1" expected="$2" program="$3"
    shift 3
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    if ! awk "${program}" "${spec_dir}/model.tla" > "${dir}/model.tla"; then
      echo "error: mutant ${name}: an anchor of the generated model is missing" >&2
      exit 1
    fi
    if cmp -s "${spec_dir}/model.tla" "${dir}/model.tla"; then
      echo "error: mutant ${name} changed nothing" >&2
      exit 1
    fi
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${safety_invariants}" "${safety_properties}"
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    if ! grep -qE "Error: (Invariant|Action property) (${expected}) is violated" \
      "${work_dir}/mutant-${name}.log"; then
      cat "${work_dir}/mutant-${name}.log" >&2
      echo "error: mutant ${name} was not refused by ${expected} (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused"
  }

  # A notice admitted whatever its origin (a peer's marked prompt admitted):
  # the origin guard of every admitting arm becomes TRUE.
  mutate origin-guard-removed 'AuditNoticeOrigin' '
    /^AdmitUrgentOperatorNotice[A-Za-z]*\(/ { in_admit = 1 }
    in_admit && /^$/ { in_admit = 0 }
    in_admit && $0 == "    /\\ (IF (input_origin = \"Operator\") THEN TRUE ELSE (input_origin = \"System\"))" {
      hits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit hits == 5 ? 0 : 1 }
  ' "$@"

  # An acknowledgement taken for an input no run took (a queued input
  # acknowledged): the phase guard of every acknowledging arm becomes TRUE.
  mutate acknowledge-guard-removed 'AuditAcknowledged' '
    /^AcknowledgeInput(Idle|Attached|Running|Retired|Stopped)\(/ { in_acknowledge = 1 }
    in_acknowledge && /^$/ { in_acknowledge = 0 }
    in_acknowledge && index($0, "    /\\ (IF ((IF (input_id \\in DOMAIN input_phases)") == 1 {
      hits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit hits == 5 ? 0 : 1 }
  ' "$@"

  # A recovery that re-enters a told notice as pending, so it can be told
  # twice: every recovering arm writes Pending whatever the row carries.
  mutate recovery-forgets-told 'AuditTold' '
    /^RecoverOperatorNotice[A-Za-z]*\(/ { in_recover = 1 }
    in_recover && /^$/ { in_recover = 0 }
    in_recover && $0 == "    /\\ input_operator_notice'"'"' = MapSet(input_operator_notice, input_id, arg_phase)" {
      hits++
      print "    /\\ input_operator_notice'"'"' = MapSet(input_operator_notice, input_id, \"Pending\")"
      next
    }
    { print }
    END { exit hits == 5 ? 0 : 1 }
  ' "$@"

  # A recovery that drops the acknowledgement: every recovering arm removes
  # the id it should re-enter.
  mutate recovery-drops-acknowledgement 'AuditAcknowledged' '
    /^RecoverInputAcknowledgement[A-Za-z]*\(/ { in_recover = 1 }
    in_recover && /^$/ { in_recover = 0 }
    in_recover && $0 == "    /\\ input_acknowledged'"'"' = (input_acknowledged \\cup {input_id})" {
      hits++
      print "    /\\ input_acknowledged'"'"' = (input_acknowledged \\ {input_id})"
      next
    }
    { print }
    END { exit hits == 5 ? 0 : 1 }
  ' "$@"

  # A deferral that moves a notice behind the backlog: every arm that defers
  # a queued input gives a notice an ordinary sequence too.
  mutate deferral-moves-a-notice 'AuditNoticeKeepsItsPlace|AuditNoticesBeforeOrdinaryWork' '
    /^DeferInputBehindBacklog(Idle|Attached|Running|Retired|Stopped)\(/ { in_defer = 1 }
    in_defer && /^$/ { in_defer = 0 }
    in_defer && index($0, "    /\\ next_admission_seq'"'"' = IF ~((input_id \\in DOMAIN input_operator_notice)) THEN ") == 1 {
      hits++
      print "    /\\ next_admission_seq'"'"' = (next_admission_seq) + 1"
      next
    }
    in_defer && index($0, "    /\\ input_admission_seq'"'"' = IF ~((input_id \\in DOMAIN input_operator_notice)) THEN ") == 1 {
      hits++
      print "    /\\ input_admission_seq'"'"' = MapSet(input_admission_seq, input_id, next_admission_seq)"
      next
    }
    { print }
    END { exit hits == 10 ? 0 : 1 }
  ' "$@"

  # A staging refusal that moves a notice behind the backlog: every arm that
  # resolves a refused queued input gives a notice an ordinary sequence too.
  mutate staging-refusal-moves-a-notice 'AuditNoticeKeepsItsPlace|AuditNoticesBeforeOrdinaryWork' '
    /^ResolveUnstageableQueuedInputDeferred(Idle|Attached|Running|Retired|Stopped)\(/ { in_refusal = 1 }
    in_refusal && /^$/ { in_refusal = 0 }
    in_refusal && index($0, "    /\\ next_admission_seq'"'"' = IF ~((input_id \\in DOMAIN input_operator_notice)) THEN ") == 1 {
      hits++
      print "    /\\ next_admission_seq'"'"' = (next_admission_seq) + 1"
      next
    }
    in_refusal && index($0, "    /\\ input_admission_seq'"'"' = IF ~((input_id \\in DOMAIN input_operator_notice)) THEN ") == 1 {
      hits++
      print "    /\\ input_admission_seq'"'"' = MapSet(input_admission_seq, input_id, next_admission_seq)"
      next
    }
    { print }
    END { exit hits == 10 ? 0 : 1 }
  ' "$@"

  # A "not told" answer for a told notice: the guard that keeps the not-told
  # arm off a told notice becomes TRUE in every arm.
  mutate not-told-answers-a-told-notice 'AuditNotToldNeverForAToldNotice' '
    /^AcknowledgeInputNotTold[A-Za-z]*\(/ { in_not_told = 1 }
    in_not_told && /^$/ { in_not_told = 0 }
    in_not_told && index($0, "    /\\ ((IF (input_id \\in DOMAIN input_operator_notice) THEN Some(") == 1 {
      hits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit hits == 7 ? 0 : 1 }
  ' "$@"

  # A lane change that takes a notice: the guard that keeps every arm of
  # the lane change off a notice becomes TRUE, so a waiting notice can
  # leave the Queue lane.
  mutate lane-change-takes-a-notice 'AuditNoticeKeepsTheQueueLane' '
    /^ChangeLane(Idle|Attached|Running|Retired|Stopped)\(/ { in_change = 1 }
    in_change && /^$/ { in_change = 0 }
    in_change && $0 == "    /\\ ~((input_id \\in DOMAIN input_operator_notice))" {
      hits++
      print "    /\\ TRUE"
      next
    }
    { print }
    END { exit hits == 5 ? 0 : 1 }
  ' "$@"
fi

echo "operator notice audit passed at model_step_count <= ${max_steps} (notices only off a host origin's queued prompt; told only by an apply or an acknowledgement, and kept; acknowledged only while the runtime serves, for a taken input or a told notice, and kept; no not-told answer for a told notice; a notice's sequence unchanged by the deferral, the staging refusal, the rollbacks and the front token; notices before other inputs, in send order; a notice keeps the Queue lane; eight witnesses reached$([[ "${run_mutants}" == "true" ]] && echo '; all eight mutants refused'))"
