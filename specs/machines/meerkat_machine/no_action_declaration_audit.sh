#!/usr/bin/env bash
# Bounded TLC audit of a turn's declaration of no action: the declaration
# while the tool round waits (DeclareNoActionRecorded), the resumed run that
# goes past its model request (ResumeDeclaredNoActionToBoundary), the arms
# that are refused while a reason stands (the model is not asked again and no
# extraction starts), and where the reason is kept (beside a completed turn)
# and cleared by the arms the audit drives (a cancelled boundary, a
# cancelled run, a failed run, the binding of the next run by a prepare or
# by a retired session's drain, the start of a run's turn).
#
# usage: no_action_declaration_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's finite
# model values (two run ids, one session id), its two invariants (one over
# the audit's own history variable), its three action properties and
# its step bound, and checks them over the whole bounded space. It then
# reruns the same space once per reachability witness, with that witness's
# negation as an extra action property, and requires TLC to report exactly
# that violation, so the properties are not vacuous. With --mutants it then
# seeds eighteen defects into a copy of the generated model (the boundary, the
# resolved tool calls and the extraction each asking the model again after a
# declaration, a run start and a cancelled boundary that keep the reason, a
# resume that stays at the model request, a declaration and a resume for a
# run that is not current, a declaration at the model request, a resume that
# records another reason than its own, a round registration and a satisfied
# barrier that each drop the reason, a completion that records no run, a
# failed run that keeps the reason, a binding and a drain that keep the
# reason, each in one of its two forms at a time) and
# requires TLC to refuse each
# with the property or invariant it breaks. An anchor this script expects but cannot
# find fails the run. Each TLC run is held to the canonical lane's per-run
# cap (tlc_run_cap.sh) and fails closed as TLC INCOMPLETE.
set -euo pipefail

usage="usage: no_action_declaration_audit.sh <max-steps> [--mutants] [extra tlc args...]"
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
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/no-action-declaration-audit.XXXXXX")"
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

# usage: write_cfg <file> <extra property lines> [without-action-properties]
# With the third argument the audit's action properties are left out, so a
# run shows what the invariants alone refuse.
write_cfg() {
  local cfg="$1" extra="$2" action_properties="${3:-with-action-properties}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1", "runid_2"}' "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  if [[ "${action_properties}" == "without-action-properties" ]]; then
    replace_exact_line "INVARIANTS" "INVARIANTS
  AuditCompletedReasonNamesItsRun
  AuditReasonNamesItsDeclaringRun" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "PROPERTIES
  AuditDeclareRecordsOnlyTheReason
  AuditResumeGoesToTheBoundary
  AuditReasonEndsOnlyWithTheTurn${extra}
INVARIANTS
  AuditCompletedReasonNamesItsRun
  AuditReasonNamesItsDeclaringRun" "${cfg}"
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
  tlc_run_capped no_action_declaration_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" no_action_declaration_audit.tla || status=$?
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: no-action declaration audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in Declared Resumed DeclaredCompleted DeclaredCommitted CancelWins Replaced NextRunStarted \
  DeclaredBehindBarrier BarrierDeclaredCompleted LoopOrderCompleted LoopOrderBarrierCompleted \
  FailedInTheDeclaringRound FailedAfterCompleted RunCompletedKeeps BindingClears \
  LaterRunCompleted LaterRunFailed DrainClears DrainedRunCompleted \
  RetainingBindingClears RetainingDrainClears; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "
  NotAuditWitness${witness}"
  status=0
  run_tlc "witness-${witness}" "${cfg}" "$@" || status=$?
  log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Action property NotAuditWitness${witness} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # Shared edit helpers for the mutants: each mutant's python edit runs after
  # this prelude, rewrites the arms it names in the copied model.tla in place
  # and must find each anchor it names.
  read -r -d '' mutant_prelude <<'PY' || true
import os, re
path = os.environ["MODEL"]
text = open(path).read()

def _replace_body(arm, edit):
    global text
    found = list(re.finditer(r"^" + re.escape(arm) + r"(\([^)]*\))? ==\n.*?\n\n", text, re.S | re.M))
    assert len(found) == 1, f"expected one definition of {arm}, found {len(found)}"
    start, end = found[0].start(), found[0].end()
    text = text[:start] + edit(text[start:end]) + text[end:]

def set_var(var, value, arms):
    """Every arm assigns `value` to `var` in place of its own update."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line.startswith("    /\\ " + var + "' = ")]
        assert len(hits) == 1, f"expected one update of {var}, found {len(hits)}"
        lines[hits[0]] = "    /\\ " + var + "' = " + value
        return "\n".join(lines)
    for arm in arms:
        _replace_body(arm, edit)

def keep_var(var, arms):
    """Every arm leaves `var` as it was instead of updating it."""
    set_var(var, var, arms)

def frame_with(var, assignment, arms):
    """Every arm assigns `var`, which its frame kept; the frame keeps each other variable."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", line)]
        assert len(hits) == 1, f"expected one frame line, found {len(hits)}"
        name = lines[hits[0]].split()[-1]
        definition = re.search(r"(?m)^" + name + r" == UNCHANGED << (.*) >>$", text)
        assert definition, f"frame {name} not found"
        listed = [v.strip() for v in definition.group(1).split(",")]
        kept = [v for v in listed if v != var]
        assert len(kept) + 1 == len(listed), f"{var} is not in frame {name}"
        lines[hits[0]] = ("    /\\ " + var + "' = " + assignment + "\n"
                          "    /\\ UNCHANGED << " + ", ".join(kept) + " >>")
        return "\n".join(lines)
    for arm in arms:
        _replace_body(arm, edit)

def drop_guard(needle, arms):
    """Delete the one guard line of every arm that contains `needle`."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if line.startswith("    /\\ ") and "'" not in line and needle in line]
        assert len(hits) == 1, f"expected one guard with {needle!r}, found {len(hits)}"
        del lines[hits[0]]
        return "\n".join(lines)
    for arm in arms:
        _replace_body(arm, edit)

def save():
    open(path, "w").write(text)
PY

  # usage: mutate <name> <expected refusal regex> <python edit> [extra tlc args...]
  # mutant_action_properties=without-action-properties (set by the caller
  # for one mutant) leaves the audit's action properties out of that run.
  mutant_action_properties="with-action-properties"
  mutate() {
    local name="$1" refusal="$2" edit="$3"
    shift 3
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/model.tla "${spec_dir}"/no_action_declaration_audit.tla "${dir}/"
    printf '%s\n%s\nsave()\n' "${mutant_prelude}" "${edit}" | MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "" "${mutant_action_properties}"
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -qE "${refusal}" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by '${refusal}' (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused by $(grep -oE "${refusal}" "${log}" | head -1)"
  }

  # A reason standing where the model is asked breaks the generated
  # invariant: it is the audit's refusal for every defect of that kind.
  asks_the_model="Error: Invariant no_action_reason_stands_only_at_a_round_end is violated"

  # The boundary continues to the model after a declaration: a turn that said
  # it has nothing to do would ask the model again.
  mutate boundary_asks_the_model_again "${asks_the_model}" \
    'drop_guard("turn_no_action_reason = None", ["BoundaryContinueToCalling"])' "$@"
  # The resolved tool calls go back to the model after a declaration.
  mutate resolved_calls_ask_the_model_again "${asks_the_model}" \
    'drop_guard("turn_no_action_reason = None", ["ToolCallsResolvedToCalling"])' "$@"
  # The extraction starts after a declaration: its first step is a model
  # request.
  mutate extraction_after_a_declaration "${asks_the_model}" \
    'drop_guard("turn_no_action_reason = None", ["EnterExtraction"])' "$@"
  # A run start that keeps the reason: an earlier run's declaration would
  # stand beside the next run's first model request.
  mutate run_start_keeps_the_reason \
    "Error: Invariant no_action_reason_stands_only_at_a_round_end is violated" \
    'keep_var("turn_no_action_reason", ["StartConversationRunRunning"])' "$@"
  # A cancelled boundary that keeps the reason: a cancelled run would read
  # as a declared completion.
  mutate cancelled_boundary_keeps_the_reason \
    "Error: Invariant no_action_reason_stands_only_at_a_round_end is violated" \
    'keep_var("turn_no_action_reason", ["BoundaryCompleteCancelled"])' "$@"
  # A resume that records the reason and stays at the model request.
  mutate resume_stays_at_the_model_request \
    "Error: (Invariant no_action_reason_stands_only_at_a_round_end|Action property AuditResumeGoesToTheBoundary) is violated" \
    'keep_var("turn_phase", ["ResumeDeclaredNoActionToBoundary"])' "$@"
  # A declaration without its current-run guard: a run that is not current
  # would record its reason on another run's turn. The history invariant
  # alone refuses it (the action properties are left out of this run and of
  # the next), so the refusal does not rest on the action property that
  # names the same guard.
  mutant_action_properties="without-action-properties"
  mutate declaration_for_another_run \
    "Error: Invariant AuditReasonNamesItsDeclaringRun is violated" \
    'drop_guard("current_run_id = Some(run_id)", ["DeclareNoActionRecorded"])' "$@"
  # The same guard dropped from the resume: a run that is not current would
  # take another run's turn past its model request.
  mutate resume_for_another_run \
    "Error: Invariant AuditReasonNamesItsDeclaringRun is violated" \
    'drop_guard("current_run_id = Some(run_id)", ["ResumeDeclaredNoActionToBoundary"])' "$@"
  mutant_action_properties="with-action-properties"
  # A declaration without its waiting-round guard: it would be accepted at
  # the model request, where it must be refused.
  mutate declaration_at_the_model_request \
    "Error: (Invariant no_action_reason_stands_only_at_a_round_end|Action property AuditDeclareRecordsOnlyTheReason) is violated" \
    'drop_guard("turn_phase = \"WaitingForOps\"", ["DeclareNoActionRecorded"])' "$@"
  # A resume that records another reason than the one it was given.
  mutate resume_records_another_reason \
    "Error: Action property AuditResumeGoesToTheBoundary is violated" \
    'set_var("turn_no_action_reason", "Some(\"NothingToDo\")", ["ResumeDeclaredNoActionToBoundary"])' "$@"
  # A round registration that drops the reason: a declaration made before
  # the round's operations are registered would be lost, and the turn would
  # ask the model again. No invariant sees a missing reason; the audit's
  # action property does.
  mutate round_registration_drops_the_reason \
    "Error: Action property AuditReasonEndsOnlyWithTheTurn is violated" \
    'frame_with("turn_no_action_reason", "None", ["RegisterPendingOps"])' "$@"
  # A satisfied barrier that drops the reason: a declaration made while a
  # barrier operation was out would be lost when that operation ends, and
  # the resolved tool calls would go back to the model.
  mutate satisfied_barrier_drops_the_reason \
    "Error: Action property AuditReasonEndsOnlyWithTheTurn is violated" \
    'frame_with("turn_no_action_reason", "None", ["OpsBarrierSatisfied"])' "$@"
  # A completion that records no run: a reason kept beside a completed turn
  # would name no run.
  mutate completion_records_no_run \
    "Error: Invariant AuditCompletedReasonNamesItsRun is violated" \
    'keep_var("turn_terminal_run_id", ["BoundaryCompleteCompleted"])' "$@"
  # A failed run that keeps the reason once an outcome is recorded: a run
  # that fails after its declared turn completed would leave a failed turn
  # that reads as a declared completion. The generated invariant refuses the
  # state RunFailed itself reaches.
  mutate failed_run_keeps_the_reason "${asks_the_model}" \
    'set_var("turn_no_action_reason", "IF (IF (terminal_outcome = None) THEN TRUE ELSE (terminal_outcome = Some(\"None\"))) THEN None ELSE turn_no_action_reason", ["RunFailed"])' "$@"
  # A binding that keeps the reason: the next run would be bound beside the
  # committed turn's declaration, and its own end would read as that
  # declaration's. Each of the binding's two forms is seeded alone, so each
  # form's clear is refused for itself.
  mutate binding_keeps_the_reason \
    "Error: Invariant AuditCompletedReasonNamesItsRun is violated" \
    'keep_var("turn_no_action_reason", ["PrepareAttached"])' "$@"
  mutate retaining_binding_keeps_the_reason \
    "Error: Invariant AuditCompletedReasonNamesItsRun is violated" \
    'keep_var("turn_no_action_reason", ["PrepareAttachedRetainingUnsettledCompletion"])' "$@"
  # A drain that keeps the reason: the same defect at the binding of a queued
  # run by a retired session's drain, in each of its two forms.
  mutate drain_keeps_the_reason \
    "Error: Invariant AuditCompletedReasonNamesItsRun is violated" \
    'keep_var("turn_no_action_reason", ["DrainQueuedRunRetired"])' "$@"
  mutate retaining_drain_keeps_the_reason \
    "Error: Invariant AuditCompletedReasonNamesItsRun is violated" \
    'keep_var("turn_no_action_reason", ["DrainQueuedRunRetiredRetainingUnsettledCompletion"])' "$@"
fi
echo "no-action declaration audit passed at model_step_count <= ${max_steps}"
