#!/usr/bin/env bash
# Bounded TLC audit of the replay a live channel's close detaches.
#
# usage: live_close_replay_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), adds the audit's finite model
# values, its action properties, its step bound and its deterministic-prefix
# constraint, then:
#   1. checks every invariant and the audit's five action properties over the
#      audit's state space (must pass), and
#   2. proves each goal reachable: for each goal it checks the goal's
#      negation and requires TLC to report that invariant violated, and
#   3. proves each arm of BeginLiveCloseReplay and EndLiveCloseReplay fires:
#      for each Never* action property it requires TLC to report that
#      property violated.
# With --mutants it then seeds six defects, one at a time, into a copy of
# the generated model and requires the safety run to refuse each by the
# named invariant or action property:
#   begin_admits_an_unbound_channel       the begin's bound guard removed
#   end_admits_a_replay_not_running       the gone arm's running guard removed
#   end_keeps_an_outcome_while_bound      the gone arm's gone guard removed
#   end_leaves_the_replay_running         the gone arm keeps the running set
#   end_still_bound_admits_a_gone_channel the still-bound arm's bound guard
#                                         removed
#   open_keeps_the_subject                the admitted open keeps the subject
# It prints the safety run's distinct states and search depth, and each
# witness's counterexample length. An anchor this script expects but cannot
# find fails the run instead of silently narrowing the check. Each TLC run is
# held to the canonical lane's per-run cap (`TLC_RUN_CAP_SECS`, default
# 900 s, see tlc_run_cap.sh); a run that hits it fails as INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: live_close_replay_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 9 )); then
  echo "error: max-steps must be an integer >= 9 (the deterministic prefix is 3 steps; the deepest goal needs 6 more)" >&2
  exit 2
fi
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/live-close-replay-audit.XXXXXX")"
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

# $1: output cfg; $2: invariant block appended after the generated ones;
# $3: optional action properties.
derive_cfg() {
  local cfg="$1" extra_invariants="$2" properties="${3:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"session_1"}' "${cfg}"
  replace_exact_line "  AgentRuntimeIdValues = {}" '  AgentRuntimeIdValues = {"runtime_1"}' "${cfg}"
  replace_exact_line "  SessionLlmIdentityValues <- SessionLlmIdentityValuesCi" '  SessionLlmIdentityValues <- AuditIdentityValues' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"run_1"}' "${cfg}"
  replace_exact_line "  StringValues = {}" '  StringValues = {"session_1", "channel_1", "channel_2"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  if [[ -n "${extra_invariants}" ]]; then
    replace_exact_line "INVARIANTS" "INVARIANTS
${extra_invariants}" "${cfg}"
  fi
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  if [[ -n "${properties}" ]]; then
    printf 'PROPERTIES\n%s\n' "${properties}" >> "${cfg}"
  fi
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
workers="${TLC_WORKERS:-auto}"
# Each TLC run is held to the canonical lane's per-run cap (fails closed as
# TLC INCOMPLETE, exit 3).
# shellcheck source=tlc_run_cap.sh
source "${spec_dir}/tlc_run_cap.sh"
cd "${spec_dir}"

# $1: run name; $2: cfg; the rest: extra tlc args. Runs in the current
# directory, which holds the audit module and the model it extends.
run_tlc() {
  local name="$1" cfg="$2"
  local log="${work_dir}/${name}.log"
  local status=0
  local run_workers="${RUN_WORKERS:-${workers}}"
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-explorer specs next to the model.
  tlc_run_capped live_close_replay_audit "${name}" "${log}" \
    -workers "${run_workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "${@:3}" live_close_replay_audit.tla || status=$?
  grep -E 'states generated|distinct states|depth of the complete state graph|Invariant .* is violated|Temporal properties were violated|Action property .* is violated|Error:|Model checking completed' "${log}" | sed "s/^/[${name}] /"
  echo "${status}" > "${work_dir}/${name}.status"
}

audit_properties="  AuditRunningEntersOnlyWhileBound
  AuditNewOutcomeRequiresRunningReplay
  AuditOutcomeIsWrittenOnce
  AuditEndKeepsAnOutcomeOnlyForAGoneChannel
  AuditSubjectIsTheChannelAdmittedLast"

safety_cfg="${work_dir}/safety.cfg"
derive_cfg "${safety_cfg}" "" "${audit_properties}"
run_tlc safety "${safety_cfg}" "$@"
if [[ "$(cat "${work_dir}/safety.status")" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: live close replay audit safety check failed (bound ${max_steps})" >&2
  tail -40 "${work_dir}/safety.log" >&2
  exit 1
fi

# $1: log; $2: what is reported. A witness is a violation with a trace.
require_trace() {
  local log="$1" what="$2" states
  states="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  if [[ "${states}" == "0" ]]; then
    echo "error: TLC reported ${what} without a trace" >&2
    exit 1
  fi
  echo "[${what}] witness length ${states} states"
}

for goal in RunningAfterTheClose EndedClean EndedRowsUnrecorded EndedInterrupted NoneBegun \
  EarlierOutcomeStaysWithItsChannel EarlierReplayRunsBesideALaterChannel; do
  cfg="${work_dir}/goal-${goal}.cfg"
  derive_cfg "${cfg}" "  NotGoal${goal}"
  # One worker: it stops at the first violation and always prints the
  # (shortest) counterexample.
  RUN_WORKERS=1 run_tlc "goal-${goal}" "${cfg}" "$@"
  if ! grep -q "Invariant NotGoal${goal} is violated" "${work_dir}/goal-${goal}.log"; then
    echo "error: live close replay goal ${goal} is not reachable within ${max_steps} steps" >&2
    tail -40 "${work_dir}/goal-${goal}.log" >&2
    exit 1
  fi
  require_trace "${work_dir}/goal-${goal}.log" "goal-${goal}"
done
for arm in BeginAttached BeginRunning EndGoneAttached EndGoneRunning \
  EndStillBoundAttached EndStillBoundRunning; do
  cfg="${work_dir}/fires-${arm}.cfg"
  derive_cfg "${cfg}" "" "  Never${arm}"
  RUN_WORKERS=1 run_tlc "fires-${arm}" "${cfg}" "$@"
  if ! grep -q "Action property Never${arm} is violated" "${work_dir}/fires-${arm}.log"; then
    echo "error: live close replay arm ${arm} never fires within ${max_steps} steps" >&2
    tail -40 "${work_dir}/fires-${arm}.log" >&2
    exit 1
  fi
  require_trace "${work_dir}/fires-${arm}.log" "fires-${arm}"
done

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <property> <arm> <token> <replacement line>: copy the
  # specs, replace the one conjunct line of the generated <arm> that holds
  # <token>, and require the safety run to report <property> violated.
  mutate() {
    local name="$1" property="$2" arm="$3" token="$4" replacement="$5"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/model.tla "${spec_dir}"/live_close_replay_audit.tla "${dir}/"
    if ! ARM="${arm}(" TOKEN="${token}" NEW="${replacement}" awk '
        index($0, ENVIRON["ARM"]) == 1 { inside = 1 }
        inside && $0 == "" { inside = 0 }
        inside && index($0, "    /\\ ") == 1 && index($0, ENVIRON["TOKEN"]) > 0 {
          print ENVIRON["NEW"]; hits++; next
        }
        { print }
        END { exit (hits == 1 ? 0 : 1) }
      ' "${spec_dir}/model.tla" > "${dir}/model.tla"; then
      echo "error: expected exactly one conjunct with '${token}' in ${arm} of model.tla" >&2
      exit 1
    fi
    (cd "${dir}" && RUN_WORKERS=1 run_tlc "mutant-${name}" "${safety_cfg}")
    if ! grep -qE "(property|Invariant) ${property} is violated" "${work_dir}/mutant-${name}.log"; then
      cat "${work_dir}/mutant-${name}.log" >&2
      echo "error: mutant ${name} was not refused by ${property}" >&2
      exit 1
    fi
    echo "mutant ${name} refused by ${property}"
  }
  mutate begin_admits_an_unbound_channel live_close_replay_running_channel_is_bound_or_revoked \
    BeginLiveCloseReplayAttached 'live_channel_session_by_channel' '    /\ TRUE'
  # Ending a replay that never began writes an outcome immediately. An
  # outcome prevents admission of a later open, so check the write itself.
  mutate end_admits_a_replay_not_running AuditNewOutcomeRequiresRunningReplay \
    EndLiveCloseReplayChannelGoneAttached '(channel_id \in live_close_replay_running_channels)' '    /\ TRUE'
  mutate end_keeps_an_outcome_while_bound live_close_replay_outcome_is_of_a_gone_channel_whose_replay_ended \
    EndLiveCloseReplayChannelGoneAttached 'live_channel_session_by_channel' '    /\ TRUE'
  mutate end_leaves_the_replay_running live_close_replay_outcome_is_of_a_gone_channel_whose_replay_ended \
    EndLiveCloseReplayChannelGoneAttached "live_close_replay_running_channels' =" \
    "    /\\ live_close_replay_running_channels' = live_close_replay_running_channels"
  mutate end_still_bound_admits_a_gone_channel AuditEndKeepsAnOutcomeOnlyForAGoneChannel \
    EndLiveCloseReplayChannelStillBoundAttached 'live_channel_session_by_channel' '    /\ TRUE'
  mutate open_keeps_the_subject AuditSubjectIsTheChannelAdmittedLast \
    ResolveLiveOpenAdmissionAcceptedAttached "live_close_replay_subject_channel' =" \
    "    /\\ live_close_replay_subject_channel' = live_close_replay_subject_channel"
fi
echo "live close replay audit passed at model_step_count <= ${max_steps}; every goal reachable; every arm fires"
