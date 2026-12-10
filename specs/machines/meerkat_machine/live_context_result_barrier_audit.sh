#!/usr/bin/env bash
# Bounded TLC audit of the live-context result barrier: a delegation result
# is released once the bootstrap summary has settled (its ACK, or a failed
# preparation after which no summary will come), not after queued replays.
#
# usage: live_context_result_barrier_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's finite
# model values, its step bound and its deterministic-prefix constraint. It runs
# TLC once with every generated invariant (safety), then once per goal with
# that goal as an extra property, and requires TLC to report each goal
# violated: the bound provably reaches the transitions the barrier invariants
# are about, so they are not vacuously true. Nothing is hand-copied, so a DSL
# change regenerates ci.cfg and the audit follows it; an anchor this script
# expects but cannot find fails the run instead of silently narrowing the
# check.
#
# With --mutants it then seeds three defects into a copy of the generated
# model, in every AuthorizeLiveDelegationResultDelivery* arm, and requires the
# intended outcome from each:
# - tail_drain_restored re-adds the pre-#1597 tail conjuncts (no queued
#   append, no pending append for the channel) next to the settled summary.
#   The queued-replay goal must then be unreachable: TLC exhausts the bounded
#   space with no violation, so the goal run is what detects a
#   readiness/authorization mismatch.
# - acknowledgement_only restores the conjunct as generated before a failed
#   summary settled the barrier (the summary ACK alone). The failed-summary
#   goal must then be unreachable: a result behind a failed summary is never
#   released, which is the defect that left delegated answers unspoken for the
#   rest of a call.
# - summary_dropped removes the settled-summary conjunct. Safety must then
#   fail on AuditResultFollowsSummary.
set -euo pipefail

usage="usage: live_context_result_barrier_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 21 )); then
  echo "error: max-steps must be an integer >= 21 (the deepest goal needs 21 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/live-context-result-barrier-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT
audit_cfg="${work_dir}/audit.cfg"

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

cp "${ci_cfg}" "${audit_cfg}"
replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${audit_cfg}"
replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${audit_cfg}"
replace_exact_line "  AgentRuntimeIdValues = {}" '  AgentRuntimeIdValues = {"runtime_1"}' "${audit_cfg}"
replace_exact_line "  SessionLlmIdentityValues <- SessionLlmIdentityValuesCi" '  SessionLlmIdentityValues <- AuditIdentityValues' "${audit_cfg}"
replace_exact_line "  OperationIdValues = {}" '  OperationIdValues = {"operation_1"}' "${audit_cfg}"
replace_exact_line "  StringValues = {}" '  StringValues = {"", "channel_a", "profile_1", "pending_a", "owner_1", "ready_1", "activation_a", "lease_1", "digest_s", "append_boot", "append_2", "digest_1", "commit_1", "interaction_1", "turn_1", "worker_1", "result_1"}' "${audit_cfg}"
replace_exact_line "INVARIANTS" "INVARIANTS
  AuditResultFollowsSummary
  AuditRowFollowsClosedPrefix" "${audit_cfg}"
replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${audit_cfg}"
replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${audit_cfg}"
printf 'CHECK_DEADLOCK FALSE\n' >> "${audit_cfg}"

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
# Each TLC run is held to the canonical lane's per-run cap (fails closed as
# TLC INCOMPLETE, exit 3).
# shellcheck source=tlc_run_cap.sh
source "${spec_dir}/tlc_run_cap.sh"
cd "${spec_dir}"

# run_tlc <name> <cfg> [model-dir] -> leaves the log at ${work_dir}/<name>.log
# and the exit status in tlc_status. model-dir defaults to the spec directory.
run_tlc() {
  local name="$1" cfg="$2" model_dir="${3:-${spec_dir}}"
  local log="${work_dir}/${name}.log"
  tlc_status=0
  cd "${model_dir}"
  # Goal runs end in a violation by design: -noGenerateSpecTE keeps TLC from
  # writing trace-explorer specs next to the model.
  tlc_run_capped live_context_result_barrier_audit "${name}" "${log}" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE -config "${cfg}" "${extra_tlc_args[@]}" \
    live_context_result_barrier_audit.tla || tlc_status=$?
  cd "${spec_dir}"
  grep -E 'states generated|distinct states|is violated|Error:' "${log}" | sed "s/^/[${name}] /" || true
}
extra_tlc_args=("$@")

run_tlc safety "${audit_cfg}"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  cat "${work_dir}/safety.log" >&2
  echo "error: live-context result barrier audit safety run failed (tlc exit ${tlc_status}, bound ${max_steps})" >&2
  exit 1
fi

# Each goal must be reachable within the bound: TLC has to report it violated.
goal_count=0
for goal in \
  "INVARIANT AuditNeverDeliveredWithQueuedReplay" \
  "INVARIANT AuditNeverDeliveredAfterFailedSummary" \
  "INVARIANT AuditNeverForgoesFailedPrefix" \
  "INVARIANT AuditNeverDeliversRowAfterFailedSummary"; do
  kind="${goal%% *}"
  name="${goal#* }"
  goal_cfg="${work_dir}/${name}.cfg"
  cp "${audit_cfg}" "${goal_cfg}"
  printf '%s\n  %s\n' "${kind}" "${name}" >> "${goal_cfg}"
  goal_count=$((goal_count + 1))
  run_tlc "${name}" "${goal_cfg}"
  if ! grep -q "${name} is violated" "${work_dir}/${name}.log"; then
    cat "${work_dir}/${name}.log" >&2
    echo "error: live-context result barrier audit goal ${name} is not reached within bound ${max_steps}" >&2
    exit 1
  fi
done

if [[ "${run_mutants}" == "true" ]]; then
  # The settled-summary conjunct exactly as generated in every result-delivery
  # authorization arm; each mutant rewrites it.
  export SUMMARY_LINE='    /\ (IF ~((channel_id \in DOMAIN live_context_preparation_phase_by_channel)) THEN TRUE ELSE (IF ((IF (channel_id \in DOMAIN live_context_preparation_phase_by_channel) THEN Some((IF channel_id \in DOMAIN live_context_preparation_phase_by_channel THEN live_context_preparation_phase_by_channel[channel_id] ELSE "None")) ELSE None) = Some("ProviderAcknowledged")) THEN TRUE ELSE ((IF (channel_id \in DOMAIN live_context_preparation_phase_by_channel) THEN Some((IF channel_id \in DOMAIN live_context_preparation_phase_by_channel THEN live_context_preparation_phase_by_channel[channel_id] ELSE "None")) ELSE None) = Some("Failed"))))'

  # usage: mutate <name> <replacement line>; copies the spec directory's
  # modules and replaces the summary line once in each
  # AuthorizeLiveDelegationResultDelivery* arm, failing unless there are
  # exactly three arms with exactly one summary line each.
  mutate() {
    local name="$1"
    mutant_dir="${work_dir}/mutant-${name}"
    mkdir -p "${mutant_dir}"
    cp "${spec_dir}"/*.tla "${mutant_dir}/"
    MODEL="${mutant_dir}/model.tla" REPLACEMENT="$2" python3 - <<'PY'
import os, re
path = os.environ["MODEL"]
summary = os.environ["SUMMARY_LINE"]
replacement = os.environ["REPLACEMENT"]
assert replacement != summary, "a mutant must change the settled-summary conjunct"
text = open(path).read()
arms = list(re.finditer(r"^AuthorizeLiveDelegationResultDelivery\w*\(.*?\n\n", text, re.S | re.M))
assert len(arms) == 3, f"expected 3 AuthorizeLiveDelegationResultDelivery arms, found {len(arms)}"
for arm in reversed(arms):
    lines = arm.group(0).split("\n")
    hits = [i for i, line in enumerate(lines) if line == summary]
    assert len(hits) == 1, f"expected one settled-summary conjunct in {lines[0].split('(')[0]}, found {len(hits)}"
    lines[hits[0]] = replacement
    text = text[: arm.start()] + "\n".join(lines) + text[arm.end():]
open(path, "w").write(text)
PY
  }

  # usage: expect_goal_unreachable <mutant> <goal>; runs the goal against the
  # mutant just built (mutant_dir) and requires TLC to exhaust the bounded
  # space without reaching it.
  expect_goal_unreachable() {
    local mutant="$1" goal="$2"
    local name="mutant-${mutant}-${goal}"
    run_tlc "${name}" "${work_dir}/${goal}.cfg" "${mutant_dir}"
    if [[ "${tlc_status}" != "0" ]] \
      || ! grep -q "Model checking completed. No error has been found." "${work_dir}/${name}.log"; then
      cat "${work_dir}/${name}.log" >&2
      echo "error: mutant ${mutant} did not make goal ${goal} unreachable within bound ${max_steps} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    echo "mutant ${mutant}: goal ${goal} unreachable within bound ${max_steps}"
  }

  # The pre-#1597 tail conjuncts (bootstrap_and_causal_tail_are_delivered)
  # beside the settled summary.
  mutate tail_drain_restored '    /\ (IF ~((channel_id \in DOMAIN live_context_preparation_phase_by_channel)) THEN TRUE ELSE ((((IF (channel_id \in DOMAIN live_context_preparation_phase_by_channel) THEN Some((IF channel_id \in DOMAIN live_context_preparation_phase_by_channel THEN live_context_preparation_phase_by_channel[channel_id] ELSE "None")) ELSE None) = Some("ProviderAcknowledged")) \/ ((IF (channel_id \in DOMAIN live_context_preparation_phase_by_channel) THEN Some((IF channel_id \in DOMAIN live_context_preparation_phase_by_channel THEN live_context_preparation_phase_by_channel[channel_id] ELSE "None")) ELSE None) = Some("Failed"))) /\ (Cardinality(DOMAIN live_context_queued_append_by_cursor) = 0) /\ ~((channel_id \in DOMAIN live_context_pending_append_by_channel))))'
  expect_goal_unreachable tail_drain_restored AuditNeverDeliveredWithQueuedReplay

  # The conjunct as generated while only the summary ACK settled the barrier.
  mutate acknowledgement_only '    /\ (IF ~((channel_id \in DOMAIN live_context_preparation_phase_by_channel)) THEN TRUE ELSE ((IF (channel_id \in DOMAIN live_context_preparation_phase_by_channel) THEN Some((IF channel_id \in DOMAIN live_context_preparation_phase_by_channel THEN live_context_preparation_phase_by_channel[channel_id] ELSE "None")) ELSE None) = Some("ProviderAcknowledged")))'
  expect_goal_unreachable acknowledgement_only AuditNeverDeliveredAfterFailedSummary

  mutate summary_dropped "    /\\ TRUE"
  run_tlc mutant-summary_dropped "${audit_cfg}" "${mutant_dir}"
  if ! grep -q "Invariant AuditResultFollowsSummary is violated" "${work_dir}/mutant-summary_dropped.log"; then
    cat "${work_dir}/mutant-summary_dropped.log" >&2
    echo "error: mutant summary_dropped was not refused by AuditResultFollowsSummary (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  echo "mutant summary_dropped refused by AuditResultFollowsSummary"
fi
mutants_note=""
if [[ "${run_mutants}" == "true" ]]; then
  mutants_note=", 3 mutants refused"
fi
echo "live-context result barrier audit passed at model_step_count <= ${max_steps} (${goal_count} goals reached${mutants_note})"
