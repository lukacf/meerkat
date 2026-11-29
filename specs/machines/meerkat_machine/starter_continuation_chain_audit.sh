#!/usr/bin/env bash
# Bounded TLC audit of the chain of job-end turns (starter_continuation_chain).
#
# usage: starter_continuation_chain_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's finite
# model values (one session, one runtime id, one run id), its six
# invariants, its nine action properties and its step bound, and checks
# them over the whole bounded space (AuditSpec), comparing states by the
# machine's variables alone (VIEW AuditMachineView; refused when the module
# reads one of its own variables unprimed outside the lines named below).
# It first requires that the
# audit names every admission arm of the generated model, so an arm added
# later cannot stay outside it. It then runs the audit's narrow space
# (AuditPathSpec, whose steps are steps of the whole space) once per
# reachability witness, with that witness's negation as an extra action
# property, and requires TLC to report exactly that violation, so the
# properties are not vacuous. With --mutants it then seeds twenty defects
# into a copy of the generated model (a turn arm without its bound guard, a
# turn arm whose bound admits one more, a turn that does not count, a turn
# admitted with an active turn boundary, a turn arm that refuses the steer
# lane, a withheld arm without its bound guard, a prompt admission that
# zeroes the chain, an ordinary continuation arm that also admits a job-end
# continuation, a reset without its origin guard, a reset without its kind
# guard, a Kept arm without its guard, a reset for an input that was not
# admitted, a reservation without its bound guard, one taken while a run is
# in flight, one that does not count, a Withheld reservation arm without
# its bound guard, a release without its guard, a release that gives
# nothing back, a release that empties the chain, a Kept release arm
# without its guard), checks each with the one audit
# property it breaks (and every generated invariant; the three defects that
# show only at the bound in the narrow space, the others in the whole
# space), and requires TLC to refuse it with that property. An anchor this
# script expects but cannot find fails the run.
# Each TLC run is held to the canonical lane's per-run cap (tlc_run_cap.sh)
# and fails closed as TLC INCOMPLETE.
set -euo pipefail

usage="usage: starter_continuation_chain_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 12 )); then
  echo "error: max-steps must be an integer >= 12 (the longest witness is 12 steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/starter-continuation-chain-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

audit_invariants="AuditChainNeverAboveTheBound
AuditChainNeverBelowZero
AuditJobEndArmsAnswerExactlyWhenDue
AuditResetArmsAnswerExactlyWhenDue
AuditReservationArmsAnswerExactlyWhenDue
AuditReleaseArmsAnswerExactlyWhenDue"
audit_properties="AuditJobEndAdmittedOnlyByItsArms
AuditChainCountsJobEndTurns
AuditJobEndTurnOnlyBelowTheBound
AuditJobEndTurnOnlyWhileNoTurnIsActive
AuditWithheldOnlyAtTheBound
AuditChainFallsOnlyByAResetOrARelease
AuditResetOnlyForAContentInputNotTheSystems
AuditReservationOnlyBelowTheBoundAndIdle
AuditReleaseGivesBackOnePlace"

# The audit's "no other arm admits a job-end continuation" covers the arms it
# names: require that it names every admission arm the generated model has.
model_arms="$(grep -oE '^ResolveAdmissionPlan[A-Za-z]+\(' "${spec_dir}/model.tla" | tr -d '(' | sort -u)"
audit_arms="$(grep -oE 'AuditAdmit\(ResolveAdmissionPlan[A-Za-z]+,' \
  "${spec_dir}/starter_continuation_chain_audit.tla" | sed -e 's/^AuditAdmit(//' -e 's/,$//' | sort -u)"
if [[ -z "${model_arms}" || "${model_arms}" != "${audit_arms}" ]]; then
  echo "error: the audit does not name exactly the generated admission arms" >&2
  diff <(printf '%s\n' "${model_arms}") <(printf '%s\n' "${audit_arms}") >&2 || true
  exit 1
fi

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

# usage: indented_lines <names, one per line>; prints each as a config line
indented_lines() {
  local name
  while IFS= read -r name; do
    [[ -n "${name}" ]] && printf '\n  %s' "${name}"
  done <<< "$1"
  return 0
}

# The whole-space run compares states by the machine's variables alone
# (AuditMachineView). That is sound only while the audit's own variables are
# read primed by what that run checks: refuse the view when the module reads
# one unprimed outside its declaration, AuditInit, the history's own updates
# and the one witness that reads the history (witness runs use no view).
unprimed_reads="$(sed -e 's/\\\*.*$//' "${spec_dir}/starter_continuation_chain_audit.tla" \
  | grep -nE "audit_(step(_active_turn|_restarts)?|bound_reached|turns_in_a_row)([^'_a-z]|\$)" \
  | grep -vE "^[0-9]+:(    audit_[_a-z]*,? *\$|auditVars == |    /\\\\ audit_[_a-z]* = (\"init\"|FALSE|0)\$)" \
  | grep -vxE "[0-9]+:          ELSE IF AuditStagedAJobEndTurn\(step\) THEN audit_turns_in_a_row \+ 1" \
  | grep -vxE "[0-9]+:          ELSE audit_turns_in_a_row\)" \
  | grep -vxE "[0-9]+:         \(audit_bound_reached \\\\/ starter_continuation_chain' = AuditChainBound\)" \
  | grep -vxE "[0-9]+:    AuditJobEndTurnStep /\\\\ audit_bound_reached /\\\\ starter_continuation_chain' = 1" || true)"
if [[ -n "${unprimed_reads}" ]]; then
  echo "error: the audit reads one of its own variables unprimed, so its whole-space view is not sound:" >&2
  printf '%s\n' "${unprimed_reads}" >&2
  exit 1
fi

# usage: write_cfg <file> <AuditSpec|AuditPathSpec> <property names> <invariant names> [view]
# (names one per line)
write_cfg() {
  local cfg="$1" spec="$2" properties="$3" invariants="$4" view="${5:-}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION ${spec}" "${cfg}"
  replace_exact_line "  SessionIdValues = {}" '  SessionIdValues = {"sessionid_1"}' "${cfg}"
  replace_exact_line "  AgentRuntimeIdValues = {}" '  AgentRuntimeIdValues = {"runtime_1"}' "${cfg}"
  replace_exact_line "  RunIdValues = {}" '  RunIdValues = {"runid_1"}' "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  replace_exact_line "INVARIANTS" "PROPERTIES$(indented_lines "${properties}")
INVARIANTS$(indented_lines "${invariants}")" "${cfg}"
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
  if [[ -n "${view}" ]]; then
    printf 'VIEW %s\n' "${view}" >> "${cfg}"
  fi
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
  tlc_run_capped starter_continuation_chain_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" starter_continuation_chain_audit.tla || status=$?
  return "${status}"
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" AuditSpec "${audit_properties}" "${audit_invariants}" AuditMachineView
safety_status=0
run_tlc safety "${safety_cfg}" "$@" || safety_status=$?
cat "${work_dir}/safety.log"
if [[ "${safety_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: starter continuation chain audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in ChainReachesTheBound ReservationReachesTheBound TurnWhileAttached WithheldAtTheBound WithheldWhileRunning \
  ResetFromTheBound ResetKeptAtTheBound TurnAfterReset \
  ReleaseFromTheBound ReleaseWhileRunning ReleaseKeptAtZero NinthTurnAfterARelease; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" AuditPathSpec "${audit_properties}
NotAuditWitness${witness}" "${audit_invariants}"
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
  # this prelude, rewrites the copied model.tla in place and must find each
  # anchor it names.
  read -r -d '' mutant_prelude <<'PY' || true
import os, re
path = os.environ["MODEL"]
text = open(path).read()
TURN = "ResolveAdmissionPlanStarterJobEndedContinuationIdle"
WITHHELD = "ResolveAdmissionPlanStarterJobEndedContinuationWithheldIdle"
RESET = "ResetStarterContinuationChainIdle"
KEPT = "ResetStarterContinuationChainKeptIdle"
RESERVE = "ReserveStarterJobEndedTurnReservedIdle"
RESERVE_WITHHELD = "ReserveStarterJobEndedTurnWithheldIdle"
RELEASE = "ReleaseStarterJobEndedTurnReleasedIdle"
RELEASE_KEPT = "ReleaseStarterJobEndedTurnKeptIdle"

def _replace_body(arm, edit):
    global text
    found = list(re.finditer(r"^" + re.escape(arm) + r"(\([^)]*\))? ==\n.*?\n\n", text, re.S | re.M))
    assert len(found) == 1, f"expected one definition of {arm}, found {len(found)}"
    start, end = found[0].start(), found[0].end()
    text = text[:start] + edit(text[start:end]) + text[end:]

def keep_var(arm, var):
    """The arm leaves `var` as it was instead of updating it."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line.startswith("    /\\ " + var + "' = ")]
        assert len(hits) == 1, f"expected one update of {var} in {arm}, found {len(hits)}"
        lines[hits[0]] = "    /\\ " + var + "' = " + var
        return "\n".join(lines)
    _replace_body(arm, edit)

def set_var(arm, var, assignment):
    # The arm assigns `var` that value instead of its own update.
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines) if line.startswith("    /\\ " + var + "' = ")]
        assert len(hits) == 1, f"expected one update of {var} in {arm}, found {len(hits)}"
        lines[hits[0]] = "    /\\ " + var + "' = " + assignment
        return "\n".join(lines)
    _replace_body(arm, edit)

def frame_with(arm, var, assignment):
    """The arm assigns `var`, which it left unchanged; its frame keeps each
    other variable."""
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", line)]
        assert len(hits) == 1, f"expected one frame line in {arm}, found {len(hits)}"
        name = lines[hits[0]].split()[-1]
        definition = re.search(r"(?m)^" + name + r" == UNCHANGED << (.*) >>$", text)
        assert definition, f"frame {name} not found"
        listed = [v.strip() for v in definition.group(1).split(",")]
        kept = [v for v in listed if v != var]
        assert len(kept) + 1 == len(listed), f"{var} is not in frame {name}"
        lines[hits[0]] = ("    /\\ " + var + "' = " + assignment + "\n"
                          "    /\\ UNCHANGED << " + ", ".join(kept) + " >>")
        return "\n".join(lines)
    _replace_body(arm, edit)

def _guard(arm, needle, rewrite):
    def edit(body):
        lines = body.split("\n")
        hits = [i for i, line in enumerate(lines)
                if line.startswith("    /\\ ") and "'" not in line and needle in line]
        assert len(hits) == 1, f"expected one guard with {needle!r} in {arm}, found {len(hits)}"
        lines[hits[0]:hits[0] + 1] = rewrite(lines[hits[0]])
        return "\n".join(lines)
    _replace_body(arm, edit)

def drop_guard(arm, needle):
    """Delete the one guard line of the arm that contains `needle`."""
    _guard(arm, needle, lambda line: [])

def replace_guard(arm, needle, replacement):
    """Put `replacement` in place of the one guard of the arm that contains `needle`."""
    _guard(arm, needle, lambda line: ["    /\\ " + replacement])

def save():
    open(path, "w").write(text)
PY

  # usage: mutate <name> <AuditSpec|AuditPathSpec> <"Invariant"|"Action property"> <audit property> <python edit> [extra tlc args...]
  # Checks the mutated model in that space with that one audit property (and
  # every generated invariant) and requires TLC to refuse it with that
  # property.
  mutate() {
    local name="$1" spec="$2" kind="$3" property="$4" edit="$5"
    shift 5
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}"/*.tla "${dir}/"
    printf '%s\n%s\nsave()\n' "${mutant_prelude}" "${edit}" | MODEL="${dir}/model.tla" python3 -
    local cfg="${work_dir}/mutant-${name}.cfg"
    if [[ "${kind}" == "Invariant" ]]; then
      write_cfg "${cfg}" "${spec}" "" "${property}"
    else
      write_cfg "${cfg}" "${spec}" "${property}" ""
    fi
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "$@") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: ${kind} ${property} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${property} (tlc exit ${status})" >&2
      exit 1
    fi
    echo "mutant ${name} refused by ${kind} ${property} (tlc exit ${status})"
  }

  # The turn arm without its bound guard: a ninth job-end turn in a row.
  mutate turn_counts_past_the_bound AuditPathSpec "Invariant" AuditChainNeverAboveTheBound \
    'drop_guard(TURN, "(starter_continuation_chain < 8)")' "$@"
  # The turn arm with a bound that admits one more: a turn at the bound.
  mutate turn_admitted_at_the_bound AuditPathSpec "Action property" AuditJobEndTurnOnlyBelowTheBound \
    'replace_guard(TURN, "(starter_continuation_chain < 8)", "(starter_continuation_chain <= 8)")' "$@"
  # A job-end turn that does not count: the chain would never reach the bound.
  mutate turn_does_not_count AuditSpec "Action property" AuditChainCountsJobEndTurns \
    'keep_var(TURN, "starter_continuation_chain")' "$@"
  # The turn arm without the active-boundary half of its guard: a second
  # content turn queued behind the turn at whose boundary the job ended.
  mutate turn_with_an_active_boundary AuditSpec "Action property" AuditJobEndTurnOnlyWhileNoTurnIsActive \
    'replace_guard(TURN, "(active_turn_boundary_available = FALSE)", "(runtime_running = FALSE)")' "$@"
  # The turn arm with a lane test: a job-end continuation asked on the steer
  # lane would be admitted by no arm below the bound.
  mutate turn_refuses_the_steer_lane AuditSpec "Invariant" AuditJobEndArmsAnswerExactlyWhenDue \
    'replace_guard(TURN, "(starter_continuation_chain < 8)", "((starter_continuation_chain < 8) /\\ (requested_lane # Some(\"Steer\")))")' "$@"
  # The withheld arm without its bound guard: a job-end continuation below
  # the bound would get no turn of its own.
  mutate withheld_below_the_bound AuditSpec "Action property" AuditWithheldOnlyAtTheBound \
    'drop_guard(WITHHELD, "(starter_continuation_chain >= 8)")' "$@"
  # A prompt admission that zeroes the chain (any prompt, the system's own
  # included, would open the chain again).
  mutate prompt_admission_zeroes_the_chain AuditSpec "Action property" AuditChainFallsOnlyByAResetOrARelease \
    'frame_with("ResolveAdmissionPlanDefaultQueueKindIdle", "starter_continuation_chain", "0")' "$@"
  # The ordinary continuation arm without its kind test: a second arm would
  # admit a job-end continuation, also below the bound with a turn active.
  mutate ordinary_continuation_arm_admits_a_job_end AuditSpec "Action property" AuditJobEndAdmittedOnlyByItsArms \
    'replace_guard("ResolveAdmissionPlanDefaultContinuationIdle", "(continuation_kind = \"Ordinary\")", "((input_kind = \"Continuation\") /\\ (requested_lane = None) /\\ (silent_intent_match = FALSE))")' "$@"
  # The reset without its origin guard: the system's own prompt (another
  # mechanism of the runtime) would open the chain again.
  mutate reset_for_the_systems_own_input AuditSpec "Action property" AuditResetOnlyForAContentInputNotTheSystems \
    'drop_guard(RESET, "(input_origin # \"System\")")' "$@"
  # The reset without its kind guard: a continuation would open the chain
  # again, so a chain of job-end turns would never reach the bound.
  mutate reset_for_any_kind AuditSpec "Action property" AuditResetOnlyForAContentInputNotTheSystems \
    'drop_guard(RESET, "(input_kind = \"Prompt\")")' "$@"
  # The Kept arm without its guard: both arms would answer a content input
  # whose origin is not the system.
  mutate reset_kept_for_every_input AuditSpec "Invariant" AuditResetArmsAnswerExactlyWhenDue \
    'drop_guard(KEPT, "(input_origin = \"System\")")' "$@"
  # The reset without its admitted guard: an input the machine never
  # admitted would open the chain again.
  mutate reset_for_an_input_never_admitted AuditSpec "Invariant" AuditResetArmsAnswerExactlyWhenDue \
    'drop_guard(RESET, "DOMAIN admission_authorized_plans")' "$@"
  # The Reserved arm without its bound guard: a ninth turn in a row, by the
  # governed starter's path.
  mutate reservation_counts_past_the_bound AuditPathSpec "Invariant" AuditChainNeverAboveTheBound \
    'drop_guard(RESERVE, "(starter_continuation_chain < 8)")' "$@"
  # The Reserved arm without its activity guard: a turn reserved behind a
  # run in flight.
  mutate reservation_while_a_run_is_in_flight AuditSpec "Action property" AuditReservationOnlyBelowTheBoundAndIdle \
    'drop_guard(RESERVE, "(runtime_running = FALSE)")' "$@"
  # A reservation that does not count: governed job-end turns would never
  # reach the bound.
  mutate reservation_does_not_count AuditSpec "Action property" AuditReservationOnlyBelowTheBoundAndIdle \
    'keep_var(RESERVE, "starter_continuation_chain")' "$@"
  # The Withheld reservation arm without its bound guard: both arms would
  # answer below the bound.
  mutate reservation_withheld_below_the_bound AuditSpec "Invariant" AuditReservationArmsAnswerExactlyWhenDue \
    'drop_guard(RESERVE_WITHHELD, "(starter_continuation_chain >= 8)")' "$@"
  # The Released arm without its guard: a release asked for a chain a prompt
  # restarted would take the chain below zero.
  mutate release_without_a_place AuditSpec "Invariant" AuditChainNeverBelowZero \
    'drop_guard(RELEASE, "(starter_continuation_chain > 0)")' "$@"
  # A release that gives nothing back: the attempt after a failed hand-over
  # would take a second place.
  mutate release_gives_nothing_back AuditSpec "Action property" AuditReleaseGivesBackOnePlace \
    'keep_var(RELEASE, "starter_continuation_chain")' "$@"
  # A release that empties the chain: one failed hand-over would open the
  # whole chain again, as only a content input may.
  mutate release_empties_the_chain AuditSpec "Action property" AuditChainFallsOnlyByAResetOrARelease \
    'set_var(RELEASE, "starter_continuation_chain", "0")' "$@"
  # The Kept release arm without its guard: both arms would answer a chain
  # above zero.
  mutate release_kept_while_holding_a_place AuditSpec "Invariant" AuditReleaseArmsAnswerExactlyWhenDue \
    'drop_guard(RELEASE_KEPT, "(starter_continuation_chain = 0)")' "$@"
fi
echo "starter continuation chain audit passed at model_step_count <= ${max_steps}"
