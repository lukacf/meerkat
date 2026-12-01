#!/usr/bin/env bash
# Bounded TLC audit of the decision whether an owed attention turn may start,
# over the generated WorkAttentionLifecycleMachine model: a record begins by
# one input only, baselined (an Active binding only) or unresolved; a start
# commits only while the host has opted in, only while the host's
# continuity witness carries the ledger (a completion, a withdrawal and a
# reconciliation are taken only then too), only on a trusted record, only
# while the record's claim stands (never beside another owner's claim), only
# once per offered count, only from Active, only when a turn is owed and
# only for the item's current revision, and keeps the claim it was made
# under; a record at Started is started again by nothing, takes no claim
# bind and leaves Started only by the completion of that very start or by a
# reconciliation; an unresolved record leaves only by a reconciliation; a
# reconciliation needs the host's grant, the item's revision as its fence
# and the count of the attempt it names; nothing is written on a record
# that is not trusted; a mark reopens nothing at an unchanged revision;
# exactly one classification verdict holds for every observation under
# every reading of the witness; a completion never moves the count; asked
# whether an attempt may be handed over again, exactly one verdict holds,
# and "hand over again" only for the standing attempt while its claim
# stands, for its recorded target and on a stated de-duplication; no arm
# takes a start whose depth in a chain of turns that answer each other's
# writes, as the store hands it in, is past the exchange limit, and that
# guard refuses no other start.
#
# usage: attention_turn_start_audit.sh <max-steps> [--mutants]
#          [--part quiet|space|witnesses|mutants] [extra tlc args...]
#
# With no --part it makes the quiet-world run (every audit property one
# machine step past the bound inside the quiet world), then the whole-space
# run at the bound, then the witness runs and, with --mutants, the seeded
# defects, in that order. --part quiet makes only the quiet-world run,
# --part space only the whole-space run, --part witnesses only the witness
# runs and --part mutants only the seeded defects, so the four can be made
# side by side; every run is made by exactly one of the four parts. The
# quiet-world run takes seconds; the whole-space run does not fit the
# canonical lane's per-run cap and is a run made by hand. The runner counts
# the runs it makes: the quiet and the space part each make exactly one,
# and the last line says the count of every invocation.
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's step
# bound, its invariant and its action properties, and checks them over the
# whole bounded space: one item (its claim, its lease, its revision), a
# clock that only moves forward, the host's switch and a ledger (its epoch,
# the record's row), stated by the audit module, with every observation
# handed to the generated arms read from them. The audit is of the machine
# alone: it has no store and no reopen (the meerkat-workgraph rows hold
# those). It then reruns the space once per reachability witness of the
# list below, with that witness's negation as the only audit invariant, and
# requires TLC to report exactly that violation, so no property holds
# vacuously. Each witness is described where the audit module defines it.
# With --mutants it seeds the defects below, each into a copy of the
# generated model, and requires TLC to refuse each with the one property it
# names (the run checks the generated invariants and that property only).
# Each defect is described where it is seeded. The least bound is 6. One
# witness lies one machine step deeper than the rest; that run is made at
# the given bound plus one, and the whole-space run stays at the given
# bound. One family of arms (the withdrawal under the marker in a binding
# that is not Active) is first taken at that deeper step, so the
# whole-space run never steps through it: the quiet-world space run, at
# the bound plus one with every audit property and invariant, does.
# A witness or mutant run uses one worker, so the violation TLC reports is
# the shallowest one and its trace is whole (for a run listed in
# narrow_runs: the shallowest in the quiet world, see there). Such a run
# ends as expected
# only when exactly one line of its log is, whole, `Error: Invariant <name>
# is violated.` or `Error: Action property <name> is violated.` for the
# run's own name AND TLC's exit status is neither 0 nor the cap's 3; the
# line count and the status of every such run are printed, and appended to
# the file named by ATTENTION_TURN_START_AUDIT_STATUS when that is set.
# Every config, log and trace is kept: in the directory named by
# ATTENTION_TURN_START_AUDIT_OUT, which must not exist yet, or else in a
# new temporary directory whose name is printed; nothing is removed at
# exit. An
# anchor this script expects but cannot find fails the run. Each TLC run is
# held to the canonical lane's per-run cap (`TLC_RUN_CAP_SECS`, default
# 900 s, see ../meerkat_machine/tlc_run_cap.sh); a run that hits it fails
# closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: attention_turn_start_audit.sh <max-steps> [--mutants] [--part quiet|space|witnesses|mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
part=""
if [[ "${1:-}" == "--part" ]]; then
  part="${2:-}"
  case "${part}" in
    quiet|space|witnesses) ;;
    mutants) run_mutants=true ;;
    *)
      echo "error: --part needs quiet, space, witnesses or mutants, got '${part}'" >&2
      exit 2
      ;;
  esac
  shift 2
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 6 )); then
  echo "error: max-steps must be an integer >= 6 (the deepest witness run at the given bound takes 6 machine steps)" >&2
  exit 2
fi
# One witness lies one machine step deeper than the rest (a later start
# withdrawn while its binding is paused). It runs at the given bound plus
# one; the whole-space run stays at the bound.
deep_steps=$(( max_steps + 1 ))
deep_witnesses=" StartWithdrawnWhilePausedIsPutBackWithoutItsMark "
# The runs whose violation lies eight states or more from the initial state
# and comes after an incomplete end are made in the quiet world the audit
# module states (AuditQuietWorld: the clock stands, the ledger's epoch and
# row stay, the target never claims the item, the switch stays on, no
# first record is unresolved, the binding is never superseded). A
# constraint only takes behaviors away, so a witness found and a seeded
# defect refused under it are found and refused in the whole space; with
# one worker and without it the deepest of these runs took longer than the
# per-run cap.
narrow_runs=" witness-StartOverABaselineUnderTheMarker witness-WithdrawnStartIsPutBackWithItsMark witness-WithdrawnStartIsPutBackWithoutItsMark witness-NeverStagedEndIsPutBackWithItsMark witness-SecondIncompleteEndClearsItsOwnMark witness-KeptMarkOwesOneTurn witness-AcknowledgmentDeferredBesideALaterStart witness-NamedWriteDuringTheLaterStartIsKeptByItsCompletion witness-StartWithdrawnWhilePausedIsPutBackWithoutItsMark mutant-start_under_the_marker_clears_its_mark mutant-kept_mark_owes_a_second_turn mutant-acknowledgment_beside_an_outstanding_start mutant-withdrawal_without_its_claim_keeps_the_mark mutant-never_staged_end_without_its_claim_keeps_the_mark mutant-withdrawal_puts_the_mark_back_without_asking_the_claim mutant-withdrawal_under_the_marker_leaves_never_weighed mutant-second_incomplete_end_keeps_its_own_mark witness-PausedEndedRecordTakesAnothersMark witness-PausedRecordUnderTheMarkerTakesAnothersMark mutant-unnamed_mark_on_a_paused_ended_record mutant-mark_naming_the_target_on_a_paused_ended_record mutant-unnamed_mark_on_a_paused_record_under_the_marker mutant-mark_naming_the_target_on_a_paused_record_under_the_marker mutant-start_past_the_exchange_limit_after_an_incomplete_end mutant-start_past_the_exchange_limit_while_the_marker_stands "
# usage: narrow_cfg <run name> <cfg>; adds the quiet world to the
# constraints of a run listed in narrow_runs
narrow_cfg() {
  if [[ "${narrow_runs}" == *" $1 "* ]]; then
    replace_exact_line "  AuditStateConstraint" "  AuditStateConstraint
  AuditQuietWorld" "$2"
  fi
}

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
status_file="${ATTENTION_TURN_START_AUDIT_STATUS:-}"
work_dir="${ATTENTION_TURN_START_AUDIT_OUT:-}"
if [[ -n "${work_dir}" ]]; then
  if [[ -e "${work_dir}" ]]; then
    echo "error: the output directory ${work_dir} exists; a kept result is never overwritten" >&2
    exit 2
  fi
  mkdir -p "${work_dir}"
else
  work_dir="$(mktemp -d "${TMPDIR:-/tmp}/attention-turn-start-audit.XXXXXX")"
fi
echo "attention turn start audit: every config, log and trace is kept in ${work_dir}"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
# Nothing is removed at exit.
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi' EXIT

# The audit composes these generated arms and names these generated
# variables; each arm must be defined exactly once.
MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os
text = open(os.environ["MODEL"]).read()
arms = [
    "ClassifyWeighingOptedOut", "ClassifyWeighingContinuityNotCarried",
    "ClassifyWeighingNoRecord", "ClassifyWeighingUntrusted", "ClassifyWeighingUnresolved",
    "ClassifyWeighingClaimLost", "ClassifyWeighingClaimChanged",
    "ClassifyWeighingNeverWeighed", "ClassifyWeighingStartedBehind",
    "ClassifyWeighingStartedCurrent", "ClassifyWeighingBehind", "ClassifyWeighingCurrent",
    "ClassifyWeighingNotActivePaused", "ClassifyWeighingNotActiveSuperseded",
    "ClassifyWeighingNotActiveStopped",
    "InitializeWeighingAtCreation", "InitializeWeighingOwed",
    "InitializeWeighingUnresolvedOverOwedWork", "InitializeWeighingUnresolved",
    "InitializeWeighingUnresolvedNotActivePaused",
    "InitializeWeighingUnresolvedNotActiveSuperseded",
    "InitializeWeighingUnresolvedNotActiveStopped",
    "ReconcileWeighingActive", "ReconcileWeighingPaused", "ReconcileWeighingSuperseded",
    "ReconcileWeighingStopped",
    "MarkUnweighedClaimed", "MarkUnweighedUnclaimed", "BindClaimActive", "TurnStartFirst",
    "WeighPursuerWriteBaselinedActive", "WeighPursuerWriteBaselinedPaused",
    "WeighPursuerWriteWeighedActive", "WeighPursuerWriteWeighedPaused",
    "TurnCompletedActive", "TurnCompletedPaused", "TurnCompletedSuperseded",
    "TurnCompletedStopped", "WithdrawTurnStartActive", "WithdrawTurnStartPaused",
    "WithdrawTurnStartSuperseded", "WithdrawTurnStartStopped",
    "PauseActive", "ResumePaused", "SupersedeActive",
    "ObserveContinuityCarriedActive", "ObserveContinuityCarriedPaused",
    "ObserveContinuityCarriedSuperseded", "ObserveContinuityCarriedStopped",
    "ObserveContinuityNotCarriedActive", "ObserveContinuityNotCarriedPaused",
    "ObserveContinuityNotCarriedSuperseded", "ObserveContinuityNotCarriedStopped",
    "ClassifyAttemptOptedOut", "ClassifyAttemptContinuityNotCarried",
    "ClassifyAttemptUntrusted", "ClassifyAttemptNotTheStandingStart",
    "ClassifyAttemptClaimLost", "ClassifyAttemptAnotherTarget",
    "ClassifyAttemptDoNotResubmit", "ClassifyAttemptHandOverAgain",
    "ClassifyAttemptNotActivePaused", "ClassifyAttemptNotActiveSuperseded",
    "ClassifyAttemptNotActiveStopped",
    "TurnEndedIncomplete", "TurnEndedNeverStaged",
    "MarkAnothersWriteWhileStarted", "MarkAnothersWriteAfterIncompleteEnd",
    "ClassifyWeighingEndedIncomplete", "ClassifyWeighingOwedAfterIncompleteEnd",
    "TurnStartAfterIncompleteEnd", "ClassifyAttemptEndedIncomplete",
    "ReconcileAcknowledgingIncompleteEndActive", "ReconcileAcknowledgingIncompleteEndPaused",
    "ReconcileAcknowledgingIncompleteEndSuperseded",
    "ReconcileAcknowledgingIncompleteEndStopped",
    "AcknowledgeIncompleteEndActive", "AcknowledgeIncompleteEndPaused",
    "AcknowledgeIncompleteEndSuperseded", "AcknowledgeIncompleteEndStopped",
    "TurnCompletedKeepingAnothersMarkActive", "TurnCompletedKeepingAnothersMarkPaused",
    "TurnCompletedKeepingAnothersMarkSuperseded", "TurnCompletedKeepingAnothersMarkStopped",
    "MarkAnothersWriteWhileTheMarkerStands",
    "ClassifyWeighingClosedWhileTheMarkerStands", "ClassifyWeighingOwedWhileTheMarkerStands",
    "TurnStartWhileTheMarkerStands",
    "WithdrawTurnStartRestoringTheMark", "WithdrawTurnStartUnderTheMarker",
    "WithdrawTurnStartUnderTheMarkerNotActivePaused",
    "WithdrawTurnStartUnderTheMarkerNotActiveSuperseded",
    "WithdrawTurnStartUnderTheMarkerNotActiveStopped",
    "TurnEndedNeverStagedRestoringTheMark", "TurnEndedNeverStagedUnderTheMarker",
    "TurnEndedIncompleteOverItsOwnMark",
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive",
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkPaused",
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkSuperseded",
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkStopped",
    "AcknowledgeIncompleteEndKeepingAnothersMarkActive",
    "AcknowledgeIncompleteEndKeepingAnothersMarkPaused",
    "AcknowledgeIncompleteEndKeepingAnothersMarkSuperseded",
    "AcknowledgeIncompleteEndKeepingAnothersMarkStopped",
    "AcknowledgeIncompleteEndAwaitsTheLaterStartActive",
    "AcknowledgeIncompleteEndAwaitsTheLaterStartPaused",
    "AcknowledgeIncompleteEndAwaitsTheLaterStartSuperseded",
    "AcknowledgeIncompleteEndAwaitsTheLaterStartStopped",
    "WeighPursuerWriteStartedActive", "WeighPursuerWriteStartedPaused",
    "TurnCompletedOverItsOwnWritesActive", "TurnCompletedOverItsOwnWritesPaused",
    "TurnCompletedOverItsOwnWritesSuperseded", "TurnCompletedOverItsOwnWritesStopped",
    "TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive",
    "TurnCompletedOverItsOwnWritesKeepingAnothersMarkPaused",
    "TurnCompletedOverItsOwnWritesKeepingAnothersMarkSuperseded",
    "TurnCompletedOverItsOwnWritesKeepingAnothersMarkStopped",
    "MarkAnothersWriteWhileStartedPaused", "MarkAnothersWriteAfterIncompleteEndPaused",
    "MarkAnothersWriteWhileTheMarkerStandsPaused",
]
for arm in arms:
    count = text.count("\n" + arm + "(")
    assert count == 1, f"expected one {arm} definition in model.tla, found {count}"
declared = [line for line in text.split("\n") if line.startswith("VARIABLES ")]
assert len(declared) == 1, "VARIABLES line not found in model.tla"
variables = sorted(name.strip() for name in declared[0][len("VARIABLES "):].split(","))
expected = sorted(["phase", "model_step_count", "revision", "paused_until_utc_ms",
                   "superseded_by_binding_key", "terminal_at_utc_ms", "weighing_record",
                   "weighed_item_revision", "bound_claimed_at_utc_ms", "weighing_starts",
                   "started_claimed_at_utc_ms", "incomplete_end_starts",
                   "marked_item_revision", "started_over_record",
                   "started_over_item_revision", "own_writes_through_item_revision"])
assert variables == expected, f"the audit names the generated variables {expected}, model.tla declares {variables}"
PY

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

audit_invariants=(
  AuditVerdictExactlyOne
  AuditContinuityAnswersTheComparison
  AuditAttemptVerdictExactlyOne
  AuditHandOverAgainOnlyForTheStandingAttempt
  AuditBindOnlyWhileContinuityIsCarried
  AuditBoundaryReconciliationNeverTakesAStandingStart
  AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit
  AuditCreationBaselinesOnlyWhenItOwesNothing
  AuditUnstatedReplacementOfOwedWorkIsUnresolved
  AuditAnEndedStartTakesNoOtherEnd
  AuditNothingStartsUnderTheMarkerWithoutANamedMark
  AuditUnderTheMarkerReadsOwedOnlyForANamedMark
  AuditAStandingMarkIsANamedOne
  AuditAcknowledgmentIsDeferredOnlyBesideAStart
  AuditNoUnweighedMarkUnderTheMarker
  AuditNoPursuerWriteOverAMark
  AuditNoStartPastTheExchangeLimit
  AuditTheExchangeGuardRefusesNothingElse
)
audit_action_properties=(
  AuditStartOnlyWhileTheClaimStands
  AuditNoStartBesideAnotherOwnersClaim
  AuditNoStartWhileOptedOut
  AuditStartOnlyWhileContinuityIsCarried
  AuditResolutionOnlyWhileContinuityIsCarried
  AuditOneStartPerOfferedCount
  AuditNoStartWhenNotActive
  AuditCompletionNeverMovesTheCount
  AuditCompletionOnlyOfTheStartedRevision
  AuditCompletionOnlyOfItsOwnStart
  AuditCompletionWeighsFromItsStartToTheItem
  AuditACompletionWeighsOnlyWhatTheStoreRecorded
  AuditOwnWritesAreAChainFromTheStart
  AuditPursuerWriteMovesTheRecordOneRevision
  AuditStartOnlyWhenOwed
  AuditStartOnlyForTheCurrentProjection
  AuditStartedLeavesOnlyByItsEndOrAReconciliation
  AuditWithdrawalOnlyOfItsOwnStart
  AuditNoSecondStartAtARevision
  AuditNoMarkAtAnUnchangedRevision
  AuditOnlyAStartWritesItsClaim
  AuditStartedRecordTakesNoBind
  AuditFirstRecordIsBaselinedOrUnresolved
  AuditFirstRecordOffActiveIsUnresolved
  AuditMarkNeverBringsARecordIntoBeing
  AuditUnresolvedLeavesOnlyByAReconciliation
  AuditNothingWrittenOnAnUntrustedRecord
  AuditReconciliationOnlyOfAnOpenOrUncarriedRecord
  AuditReconciliationOnlyWhenGranted
  AuditReconciliationOnlyAtTheItemRevision
  AuditReconciliationOnlyOfTheNamedAttempt
  AuditEndOnlyOfTheStandingStart
  AuditEndOnlyOnAReceiptThatNamesTheStart
  AuditAnyStageAttemptLeavesEffectsUnknown
  AuditAnEndThatStagedNothingLeavesWhatAWithdrawalLeaves
  AuditEndedIncompleteLeavesOnlyByAStartOrAReconciliation
  AuditNoStartAtTheRevisionOfAnEndedStart
  AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment
  AuditAMarkOfAnothersWriteKeepsTheRecord
  AuditNoStartUnderTheMarkerWithoutANamedMark
  AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver
  AuditAStartThatStartedNothingPutsTheRecordBack
  AuditAnAcknowledgmentKeepsAMarkedWriteOwed
  AuditACompletionKeepsAMarkPastItsStart
)

# usage: write_cfg <file> <only> [<steps>]
# <only> is "" (every audit property), one audit property (that property
# alone), or "NotAuditWitness<name>" (that witness's negation alone). The
# generated invariants are checked in every run.
write_cfg() {
  local cfg="$1" only="$2" steps="${3:-${max_steps}}"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${steps}" "${cfg}"
  local properties="" listed="" name
  if [[ -z "${only}" ]]; then
    for name in "${audit_action_properties[@]}"; do
      properties+="${properties:+
}  ${name}"
    done
    for name in "${audit_invariants[@]}"; do
      listed+="${listed:+
}  ${name}"
    done
  elif [[ " ${audit_action_properties[*]} " == *" ${only} "* ]]; then
    properties="  ${only}"
  elif [[ " ${audit_invariants[*]} " == *" ${only} "* || "${only}" == NotAuditWitness* ]]; then
    listed="  ${only}"
  else
    echo "error: unknown audit property ${only}" >&2
    exit 1
  fi
  local invariants_line="INVARIANTS"
  if [[ -n "${listed}" ]]; then
    invariants_line+="
${listed}"
  fi
  if [[ -n "${properties}" ]]; then
    replace_exact_line "INVARIANTS" "PROPERTIES
${properties}
${invariants_line}" "${cfg}"
  else
    replace_exact_line "INVARIANTS" "${invariants_line}" "${cfg}"
  fi
  replace_exact_line "  CiStateConstraint" "  AuditStateConstraint" "${cfg}"
  printf 'CHECK_DEADLOCK FALSE\n' >> "${cfg}"
}

# Respect an explicit caller stack and GC policy on both JVM layers.
if [[ " ${JAVA_TOOL_OPTIONS:-} " != *" -Xss"* ]]; then
  export JAVA_TOOL_OPTIONS="-Xss512m -XX:+UseParallelGC${JAVA_TOOL_OPTIONS:+ ${JAVA_TOOL_OPTIONS}}"
fi
if [[ " ${JDK_JAVA_OPTIONS:-} " != *" -Xss"* ]]; then
  export JDK_JAVA_OPTIONS="-Xss512m${JDK_JAVA_OPTIONS:+ ${JDK_JAVA_OPTIONS}}"
fi
safety_workers="${TLC_WORKERS:-auto}"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "${spec_dir}/../meerkat_machine/tlc_run_cap.sh"

# The scratch spec directory: the generated model and this audit.
model_dir="${work_dir}/specs"
mkdir -p "${model_dir}"
cp "${spec_dir}/model.tla" "${spec_dir}/attention_turn_start_audit.tla" "${model_dir}/"

# usage: run_tlc <name> <cfg> <dir> <workers> [extra tlc args...]; leaves
# the log at ${work_dir}/<name>.log
runs_made=0
run_tlc() {
  local name="$1" cfg="$2" dir="$3" workers="$4"
  shift 4
  tlc_status=0
  runs_made=$(( runs_made + 1 ))
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files next to the specs.
  tlc_run_capped attention_turn_start_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" "${dir}/attention_turn_start_audit.tla" || tlc_status=$?
}

extra_tlc_args=("$@")

# usage: record <name> <what was found> <exit status>; prints the run's
# result and appends it to the status file when one is named
record() {
  local text="run $1 | $2 | exit $3"
  echo "${text}"
  if [[ -n "${status_file}" ]]; then
    echo "${text}" >> "${status_file}"
  fi
}

# usage: expect_violation <name> <"Invariant X" or "Action property X"> [initial];
# judges the run just made: exactly one whole line names the violation, and
# TLC's exit status is neither 0 nor the cap's 3. With `initial` the
# violation is expected in the initial state, for which TLC has a wording of
# its own.
expect_violation() {
  local name="$1" expected="$2" where="${3:-}"
  local log="${work_dir}/${name}.log" line count
  line="Error: ${expected} is violated."
  if [[ "${where}" == "initial" ]]; then
    line="Error: ${expected} is violated by the initial state:"
  fi
  count="$(grep -cxF -- "${line}" "${log}" || true)"
  record "${name}" "${count} line(s) '${line}'" "${tlc_status}"
  if [[ "${count}" != "1" || "${tlc_status}" == "0" || "${tlc_status}" == "3" ]]; then
    cat "${log}"
    echo "error: run ${name} did not end as expected: wanted exactly one line '${line}' (found ${count}) and an exit status that is neither 0 nor 3 (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
}

if [[ -z "${part}" || "${part}" == "quiet" ]]; then
# First, because it is quick: every audit property and invariant one machine
# step past the bound, in the quiet world. The withdrawal under the marker
# off Active is first taken at that step; this run steps through it.
quiet_cfg="${work_dir}/safety-quiet.cfg"
write_cfg "${quiet_cfg}" "" "${deep_steps}"
replace_exact_line "  AuditStateConstraint" "  AuditStateConstraint
  AuditQuietWorld" "${quiet_cfg}"
run_tlc safety-quiet "${quiet_cfg}" "${model_dir}" "${safety_workers}" \
  "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
cat "${work_dir}/safety-quiet.log"
record safety-quiet "$(grep -cF -- "Model checking completed. No error has been found." "${work_dir}/safety-quiet.log" || true) line(s) 'Model checking completed. No error has been found.'" "${tlc_status}"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety-quiet.log"; then
  echo "error: attention turn start audit failed in the quiet world (tlc exit ${tlc_status}, bound ${deep_steps})" >&2
  exit 1
fi
fi

if [[ -z "${part}" || "${part}" == "space" ]]; then
safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
run_tlc safety "${safety_cfg}" "${model_dir}" "${safety_workers}" \
  "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
cat "${work_dir}/safety.log"
record safety "$(grep -cF -- "Model checking completed. No error has been found." "${work_dir}/safety.log" || true) line(s) 'Model checking completed. No error has been found.'" "${tlc_status}"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: attention turn start audit failed (tlc exit ${tlc_status}, bound ${max_steps})" >&2
  exit 1
fi
fi

for witness in StartUnderALiveClaim LapsedLeaseReadAsClaimLost ReleasedClaimReadAsClaimLost \
  ClaimUnderAnotherKeyReadAsClaimLost NoStartBesideAnotherOwnersClaim \
  NoStartOnTheTargetsLapsedClaim OptedOutStartsNothing CompletionWhileOptedOut \
  CompletionWhilePaused WithdrawnStartIsOwedAgain \
  PassedCountStartsNothing UnclaimedStartStandsUnbound \
  SecondStartUnderTheNextCount StartOutstandingStartsNothing \
  StartedUnderANewClaimReadAsStarted MarkAtAnUnchangedRevisionRefused \
  MarkAfterTheItemMovedAccepted LateCompletionCompletesNothing \
  MissingRecordTakesNoMarkAndNoStart UnresolvedStartsNothing \
  FirstRecordOfASupersededBindingIsUnresolved OlderEpochReadAsUntrusted \
  RowAheadOfItsItemReadAsUntrusted ReconciliationNeedsGrantFenceAndAttempt \
  UncarriedRecordReconciled RowOfAnotherBindingTakesNoReconciliation \
  ReconciledAttemptStartsNothing \
  StartAfterAReconciliationUnderTheNextCount \
  ReconciledUnresolvedRecordStartsOnceTheItemMoved SupersededRecordReconciled \
  ContinuityNotCarriedStartsNothing OptedOutIsAnsweredBeforeContinuity \
  StartedAttemptAndItsFourAnswers PausedAttemptIsNotHandedOverAgain \
  AttemptBesideALostClaim UncarriedLedgerTakesNoCompletion \
  AttemptOfATargetThatClaimedAfterItsStart StandingStartIsReconciledOnlyByName \
  StartOfAnotherEpochIsBehindTheBoundary BindOnlyUnderTheCarriedReading \
  CompletionWeighsThroughTheTurnsOwnWrite \
  PursuerWriteMovesOneRevisionAtATime StartedRecordTakesItsOwnWriteOnlyInAChain \
  StartedRecordTakesNoOwnWritePastAnothersMark \
  ACompletionKeepsAnothersMarkWithNoMarker ACompletionOverItsOwnWritesKeepsAnothersMark \
  PausedStartedRecordTakesAnothersMark PausedEndedRecordTakesAnothersMark \
  PausedRecordUnderTheMarkerTakesAnothersMark \
  CreationByAnotherStartsWithNoSecondWrite \
  ReplacementOfABindingBehindItsItemByWhoMadeIt \
  EndedIncompleteStartsNothing EndThatStagedNothingIsOwedAgain \
  StartAfterAnIncompleteEndUnderTheNextCount MarkerStaysThroughTheLaterCompletion \
  OrdinaryReconciliationKeepsTheMarker AcknowledgmentBaselinesAndClearsTheMarker \
  AcknowledgmentOfAnEndTheRecordMovedOnFrom EndedStartIsNeverHandedOverAgain \
  MarkWhileStartedKeepsTheStart \
  ReconciledUnderTheMarkerIsClosedForAnUnnamedWrite StartOverABaselineUnderTheMarker \
  WithdrawnStartIsPutBackWithItsMark WithdrawnStartIsPutBackWithoutItsMark \
  NeverStagedEndIsPutBackWithItsMark SecondIncompleteEndClearsItsOwnMark \
  AcknowledgmentKeepsANamedMark KeptMarkOwesOneTurn \
  AcknowledgmentDeferredBesideALaterStart \
  NamedWriteDuringTheLaterStartIsKeptByItsCompletion \
  LastLinkOfAChainStarts \
  StartWithdrawnWhilePausedIsPutBackWithoutItsMark; do
  if [[ -n "${part}" && "${part}" != "witnesses" ]]; then
    break
  fi
  cfg="${work_dir}/witness-${witness}.cfg"
  witness_steps="${max_steps}"
  if [[ "${deep_witnesses}" == *" ${witness} "* ]]; then
    witness_steps="${deep_steps}"
  fi
  write_cfg "${cfg}" "NotAuditWitness${witness}" "${witness_steps}"
  narrow_cfg "witness-${witness}" "${cfg}"
  # One worker: TLC explores breadth first in order and prints the whole
  # trace of the shallowest state that reaches the witness.
  run_tlc "witness-${witness}" "${cfg}" "${model_dir}" 1 \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/witness-${witness}.log"
  expect_violation "witness-${witness}" "Invariant NotAuditWitness${witness}"
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" && ( -z "${part}" || "${part}" == "mutants" ) ]]; then
  # Shared by every mutant edit: each helper rewrites the copied generated
  # model in place and requires exactly one match.
  mutate_prelude='
import os, re
model_path = os.environ["MODEL"]
model = open(model_path).read()

def arm_block(arm):
    found = re.compile(r"^" + re.escape(arm) + r"\(.*?\n\n", re.S | re.M).search(model)
    assert found, f"{arm} not found"
    return found

def replace_arm_line(arm, needle, new, whole_line=False):
    """Replace the one line of the arm that contains (or equals) needle."""
    global model
    found = arm_block(arm)
    lines = found.group(0).split("\n")
    if whole_line:
        hits = [index for index, line in enumerate(lines) if line == needle]
    else:
        hits = [index for index, line in enumerate(lines) if needle in line]
    assert len(hits) == 1, f"expected one line with {needle!r} in {arm}, found {len(hits)}"
    lines[hits[0]] = new
    model = model[: found.start()] + "\n".join(lines) + model[found.end():]

def replace_definition(name, new):
    """Replace the one single-line definition that starts with name and an open parenthesis."""
    global model
    lines = model.split("\n")
    hits = [index for index, line in enumerate(lines)
            if line.startswith(name + "(") and " == " in line]
    assert len(hits) == 1, f"expected one definition of {name}, found {len(hits)}"
    head = lines[hits[0]].split(" == ", 1)[0]
    lines[hits[0]] = head + " == " + new
    model = "\n".join(lines)

def frame_variables(arm):
    """The variables the one named UNCHANGED frame of the arm leaves unchanged, and its line."""
    found = arm_block(arm)
    frames = [line for line in found.group(0).split("\n")
              if re.fullmatch(r"    /\\ UnchangedFrame_[0-9a-f]+", line)]
    assert len(frames) == 1, f"expected one named frame in {arm}, found {len(frames)}"
    name = frames[0].split()[-1]
    definitions = [line for line in model.split("\n") if line.startswith(name + " == UNCHANGED << ")]
    assert len(definitions) == 1, f"expected one definition of {name}, found {len(definitions)}"
    inner = definitions[0].split("<<", 1)[1].rsplit(">>", 1)[0]
    return frames[0], [variable.strip() for variable in inner.split(",")]

# The generated lines, whole, of the owed guard of the start arm and of the
# guard of the mark arms on a baselined or weighed record, and the clause
# both end in.
OWED_GUARD = "    /\\ (IF (weighing_record = \"NeverWeighed\") THEN TRUE ELSE ((IF (weighing_record = \"Baselined\") THEN TRUE ELSE (weighing_record = \"Weighed\")) /\\ (item_revision > weighed_item_revision)))"
MARK_FOLLOWS_THE_ITEM = "    /\\ (IF ((weighing_record # \"Baselined\") /\\ (weighing_record # \"Weighed\")) THEN TRUE ELSE (item_revision > weighed_item_revision))"
BEHIND = "(item_revision > weighed_item_revision)"
AT_OR_BEHIND = "(item_revision >= weighed_item_revision)"
'

  # usage: mutate <name> <property> <expected violation> [initial]; reads a python
  # edit on stdin (run after the prelude above) that rewrites the copied
  # generated model in place, then checks the one property and requires TLC
  # to report the expected violation.
  mutate() {
    local name="$1" property="$2" expected="$3" where="${4:-}"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${model_dir}"/*.tla "${dir}/"
    {
      printf '%s\n' "${mutate_prelude}"
      cat
      printf '%s\n' 'open(model_path, "w").write(model)'
    } | MODEL="${dir}/model.tla" python3 -
    if cmp -s "${model_dir}/model.tla" "${dir}/model.tla"; then
      echo "error: mutant ${name} left the generated model unchanged" >&2
      exit 1
    fi
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${property}" "${mutant_steps:-${max_steps}}"
    narrow_cfg "mutant-${name}" "${cfg}"
    # One worker: the violation reported is the shallowest one.
    run_tlc "mutant-${name}" "${cfg}" "${dir}" 1 \
      "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
    expect_violation "mutant-${name}" "${expected}" "${where}"
    echo "mutant ${name} refused: ${expected}"
  }

  mutate start_without_claim_guard AuditStartOnlyWhileTheClaimStands \
    "Action property AuditStartOnlyWhileTheClaimStands" <<'PY'
replace_arm_line("TurnStartFirst", "attention_claim_stands(", "    /\\ TRUE")
PY

  mutate liveness_ignores_lease AuditStartOnlyWhileTheClaimStands \
    "Action property AuditStartOnlyWhileTheClaimStands" <<'PY'
replace_definition("attention_claim_live", "(claimed_at_utc_ms > 0)")
PY

  # The helper as it was before a never-bound record's claim stood only
  # while nobody holds the item: a start beside another owner's claim.
  mutate start_beside_another_owner AuditNoStartBesideAnotherOwnersClaim \
    "Action property AuditNoStartBesideAnotherOwnersClaim" <<'PY'
LIVE = "attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)"
replace_definition(
    "attention_claim_stands",
    "(IF ((bound_at_utc_ms = 0) /\\ (" + LIVE + " = FALSE)) THEN TRUE ELSE ((bound_at_utc_ms # 0) /\\ "
    + LIVE + " /\\ (bound_at_utc_ms = claimed_at_utc_ms)))",
)
PY

  mutate start_without_offer_guard AuditOneStartPerOfferedCount \
    "Action property AuditOneStartPerOfferedCount" <<'PY'
replace_arm_line("TurnStartFirst", "weighing_starts = offered_starts", "    /\\ TRUE")
PY

  mutate two_verdicts_at_once AuditVerdictExactlyOne \
    "Invariant AuditVerdictExactlyOne" <<'PY'
replace_arm_line("ClassifyWeighingNoRecord", 'weighing_record = "NoRecord"', "    /\\ TRUE")
PY

  mutate start_without_active_guard AuditNoStartWhenNotActive \
    "Action property AuditNoStartWhenNotActive" <<'PY'
replace_arm_line("TurnStartFirst", '    /\\ phase = "Active"', "    /\\ TRUE", whole_line=True)
PY

  mutate completion_raises_count AuditCompletionNeverMovesTheCount \
    "Action property AuditCompletionNeverMovesTheCount" <<'PY'
frame, variables = frame_variables("TurnCompletedActive")
assert "weighing_starts" in variables, f"the completion's frame does not hold the count: {variables}"
kept = ", ".join(variable for variable in variables if variable != "weighing_starts")
replace_arm_line(
    "TurnCompletedActive",
    frame,
    "    /\\ weighing_starts' = weighing_starts + 1\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  mutate completion_without_revision_guard AuditCompletionOnlyOfTheStartedRevision \
    "Action property AuditCompletionOnlyOfTheStartedRevision" <<'PY'
replace_arm_line("TurnCompletedActive", "weighed_item_revision = item_revision", "    /\\ TRUE")
PY

  # A completion that takes its caller's word for how far the turn wrote
  # (the record is weighed at the value the caller passes), and a
  # completion of a turn whose own writes the store recorded that weighs
  # the record at its start all the same.
  mutate completion_weighs_what_its_caller_says AuditACompletionWeighsOnlyWhatTheStoreRecorded \
    "Action property AuditACompletionWeighsOnlyWhatTheStoreRecorded" <<'PY'
replace_arm_line(
    "TurnCompletedActive",
    "    /\\ weighed_item_revision' = item_revision",
    "    /\\ weighed_item_revision' = weighed_through_item_revision",
    whole_line=True,
)
PY
  mutate completion_drops_the_turns_own_writes AuditACompletionWeighsOnlyWhatTheStoreRecorded \
    "Action property AuditACompletionWeighsOnlyWhatTheStoreRecorded" <<'PY'
replace_arm_line(
    "TurnCompletedOverItsOwnWritesActive",
    "    /\\ weighed_item_revision' = own_writes_through_item_revision",
    "    /\\ weighed_item_revision' = item_revision",
    whole_line=True,
)
PY
  # The completions that keep another's mark, clearing it all the same.
  for pair in keeping_completion:TurnCompletedKeepingAnothersMarkActive \
    keeping_completion_over_own_writes:TurnCompletedOverItsOwnWritesKeepingAnothersMarkActive; do
    export AUDIT_DEFECT_ARM="${pair##*:}"
    mutate "${pair%%:*}_clears_the_mark" AuditACompletionKeepsAMarkPastItsStart \
      "Action property AuditACompletionKeepsAMarkPastItsStart" <<'PY'
arm = os.environ["AUDIT_DEFECT_ARM"]
frame, variables = frame_variables(arm)
assert "marked_item_revision" in variables, f"the arm's frame does not hold the mark: {variables}"
kept = ", ".join(variable for variable in variables if variable != "marked_item_revision")
replace_arm_line(
    arm,
    frame,
    "    /\\ marked_item_revision' = 0\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY
  done

  # The write of the binding's own target on a record that stands at a
  # revision: one that passes over a revision, one that weighs past the
  # item, and one taken on any record (a started one, a marked one, none).
  # usage: pursuer_write_defect <name> <the conjunct's generated line>
  pursuer_write_defect() {
    local name="$1"
    export AUDIT_DEFECT_LINE="$2"
    mutate "${name}" AuditPursuerWriteMovesTheRecordOneRevision \
      "Action property AuditPursuerWriteMovesTheRecordOneRevision" <<'PY'
replace_arm_line(
    "WeighPursuerWriteBaselinedActive", os.environ["AUDIT_DEFECT_LINE"], "    /\\ TRUE", whole_line=True
)
PY
  }
  pursuer_write_defect pursuer_write_over_a_broken_chain \
    '    /\ (written_item_revision = (weighed_item_revision + 1))'
  pursuer_write_past_the_item_line='    /\ (written_item_revision <= item_revision)'
  pursuer_write_defect pursuer_write_past_the_item "${pursuer_write_past_the_item_line}"
  # Taken by the arm of a record that stands at a revision on a started
  # record as well: the weighed revision of a started record is then moved
  # under its turn.
  mutate pursuer_write_on_a_started_record AuditPursuerWriteMovesTheRecordOneRevision \
    "Action property AuditPursuerWriteMovesTheRecordOneRevision" <<'PY'
replace_arm_line(
    "WeighPursuerWriteBaselinedActive",
    '    /\\ (weighing_record = "Baselined")',
    '    /\\ (weighing_record = "Baselined" \\/ weighing_record = "Started")',
    whole_line=True,
)
PY

  # The write of the binding's own target on a started record: one that
  # is taken past the next revision of the chain (any revision past the
  # started one), and one past the item.
  # usage: own_write_defect <name> <the conjunct's generated line> <its replacement>
  own_write_defect() {
    local name="$1"
    export AUDIT_DEFECT_LINE="$2" AUDIT_DEFECT_NEW="$3"
    mutate "${name}" AuditOwnWritesAreAChainFromTheStart \
      "Action property AuditOwnWritesAreAChainFromTheStart" <<'PY'
replace_arm_line(
    "WeighPursuerWriteStartedActive",
    os.environ["AUDIT_DEFECT_LINE"],
    os.environ["AUDIT_DEFECT_NEW"],
    whole_line=True,
)
PY
  }
  own_write_defect own_write_over_a_broken_chain \
    '    /\ (IF ((own_writes_through_item_revision = 0) /\ (written_item_revision = (weighed_item_revision + 1))) THEN TRUE ELSE ((own_writes_through_item_revision # 0) /\ (written_item_revision = (own_writes_through_item_revision + 1))))' \
    '    /\ (written_item_revision > weighed_item_revision)'
  own_write_defect own_write_past_the_item "${pursuer_write_past_the_item_line}" '    /\ TRUE'
  # One taken although a write by another is marked past the started
  # revision: the state itself is refused, before the step.
  mutate own_write_past_anothers_mark AuditNoPursuerWriteOverAMark \
    "Invariant AuditNoPursuerWriteOverAMark" <<'PY'
replace_arm_line(
    "WeighPursuerWriteStartedActive",
    "    /\\ (marked_item_revision <= weighed_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A completion taken whatever count it was offered under: the completion
  # of an earlier start, arriving late, completes the outstanding one.
  mutate completion_of_an_earlier_start AuditCompletionOnlyOfItsOwnStart \
    "Action property AuditCompletionOnlyOfItsOwnStart" <<'PY'
replace_arm_line(
    "TurnCompletedActive", "    /\\ (weighing_starts = (offered_starts + 1))", "    /\\ TRUE", whole_line=True
)
PY

  # The owed guard as the catalog had it before a started record was never
  # owed: a second start at the same revision under the current count.
  mutate start_accepts_a_started_record AuditNoSecondStartAtARevision \
    "Action property AuditNoSecondStartAtARevision" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    OWED_GUARD,
    "    /\\ (IF (weighing_record = \"Started\") THEN TRUE ELSE " + OWED_GUARD[len("    /\\ "):] + ")",
    whole_line=True,
)
PY

  # A record started and behind the item taken as owed: a start for a newer
  # revision while one is outstanding.
  mutate start_accepts_a_started_record_behind AuditStartOnlyWhenOwed \
    "Action property AuditStartOnlyWhenOwed" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    OWED_GUARD,
    "    /\\ (IF ((weighing_record = \"Started\") /\\ (item_revision > weighed_item_revision)) THEN TRUE ELSE "
    + OWED_GUARD[len("    /\\ "):] + ")",
    whole_line=True,
)
PY

  # No owed guard at all: the shallowest violation is a start with no record.
  mutate start_without_owed_guard AuditStartOnlyWhenOwed \
    "Action property AuditStartOnlyWhenOwed" <<'PY'
replace_arm_line("TurnStartFirst", OWED_GUARD, "    /\\ TRUE", whole_line=True)
PY

  # A record weighed at the item's revision taken as owed.
  mutate start_accepts_an_up_to_date_record AuditStartOnlyWhenOwed \
    "Action property AuditStartOnlyWhenOwed" <<'PY'
assert OWED_GUARD.count(BEHIND) == 1
replace_arm_line("TurnStartFirst", OWED_GUARD, OWED_GUARD.replace(BEHIND, AT_OR_BEHIND), whole_line=True)
PY

  mutate start_without_projection_guard AuditStartOnlyForTheCurrentProjection \
    "Action property AuditStartOnlyForTheCurrentProjection" <<'PY'
replace_arm_line(
    "TurnStartFirst", "    /\\ (projected_item_revision = item_revision)", "    /\\ TRUE", whole_line=True
)
PY

  # A start while the host has not opted in.
  mutate start_while_opted_out AuditNoStartWhileOptedOut \
    "Action property AuditNoStartWhileOptedOut" <<'PY'
replace_arm_line(
    "TurnStartFirst", "    /\\ (turn_starts_enabled = TRUE)", "    /\\ TRUE", whole_line=True
)
PY

  # A start that does not ask whether continuity is carried.
  CONTINUITY_GUARD='    /\ (continuity_carried = TRUE)'
  export CONTINUITY_GUARD
  mutate start_without_continuity AuditStartOnlyWhileContinuityIsCarried \
    "Action property AuditStartOnlyWhileContinuityIsCarried" <<'PY'
replace_arm_line("TurnStartFirst", os.environ["CONTINUITY_GUARD"], "    /\\ TRUE", whole_line=True)
PY

  # Every conjunct of the comparison, one defect each: continuity called
  # carried by a witness that names no ledger, is of another epoch, or
  # differs in one of the two counts.
  # usage: continuity_defect <name> <the comparison without one conjunct>
  continuity_defect() {
    local name="$1"
    export AUDIT_DEFECT_DEFINITION="$2"
    mutate "${name}" AuditStartOnlyWhileContinuityIsCarried \
      "Action property AuditStartOnlyWhileContinuityIsCarried" <<'PY'
replace_definition("attention_continuity_carried", os.environ["AUDIT_DEFECT_DEFINITION"])
PY
  }
  continuity_defect continuity_of_a_witness_that_names_nothing \
    '((witness_epoch = ledger_epoch) /\ (witness_starts = ledger_starts) /\ (witness_resolutions = ledger_resolutions))'
  continuity_defect continuity_across_epochs \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_starts = ledger_starts) /\ (witness_resolutions = ledger_resolutions)) ELSE FALSE)'
  continuity_defect continuity_with_starts_apart \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_resolutions = ledger_resolutions)) ELSE FALSE)'
  continuity_defect continuity_with_resolutions_apart \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts = ledger_starts)) ELSE FALSE)'

  # A classification that answers from the record while continuity is not
  # carried: two verdicts hold at once.
  mutate classification_without_continuity AuditVerdictExactlyOne \
    "Invariant AuditVerdictExactlyOne" <<'PY'
replace_arm_line(
    "ClassifyWeighingNeverWeighed", os.environ["CONTINUITY_GUARD"], "    /\\ TRUE", whole_line=True
)
PY

  # Every trust conjunct of every writing arm, one defect each: the arm
  # without the conjunct writes on a record the ledger's evidence does not
  # carry. "Not ahead of its item" has no defect on the start and the two
  # marks: it is implied there (see the audit module's head).
  # usage: trust_defect <name> <arm> <the conjunct's generated line>
  trust_defect() {
    local name="$1" arm="$2" line="$3"
    export AUDIT_DEFECT_ARM="${arm}" AUDIT_DEFECT_LINE="${line}"
    mutate "${name}" AuditNothingWrittenOnAnUntrustedRecord \
      "Action property AuditNothingWrittenOnAnUntrustedRecord" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"], os.environ["AUDIT_DEFECT_LINE"], "    /\\ TRUE", whole_line=True
)
PY
  }
  epoch_line='    /\ (record_epoch = ledger_epoch)'
  names_line='    /\ (record_names_binding = TRUE)'
  ahead_line='    /\ (weighed_item_revision <= item_revision)'
  ahead_line_of_the_completion='    /\ (weighed_item_revision <= observed_item_revision)'
  # The reconciliation asks one trust conjunct only, the row's binding: a
  # record of another epoch or ahead of its item is what it is for.
  for pair in start:TurnStartFirst claimed_mark:MarkUnweighedClaimed \
    unclaimed_mark:MarkUnweighedUnclaimed bind:BindClaimActive \
    completion:TurnCompletedActive withdrawal:WithdrawTurnStartActive \
    pursuer_write:WeighPursuerWriteBaselinedActive \
    own_write:WeighPursuerWriteStartedActive \
    completion_over_own_writes:TurnCompletedOverItsOwnWritesActive; do
    trust_defect "${pair%%:*}_on_a_row_of_another_epoch" "${pair##*:}" "${epoch_line}"
    trust_defect "${pair%%:*}_on_a_row_of_another_binding" "${pair##*:}" "${names_line}"
  done
  trust_defect reconciliation_on_a_row_of_another_binding ReconcileWeighingActive "${names_line}"
  trust_defect bind_on_a_record_ahead_of_its_item BindClaimActive "${ahead_line}"
  # A completion no longer takes a bound from its caller, so its own "not
  # ahead of the item" conjunct is what refuses a started record whose item
  # reads behind it. The write of the binding's own target has no such
  # conjunct on either kind of record: it is taken only for a revision past
  # the record's and not past the item, which implies it. The completion of
  # a turn whose own writes the store recorded asks in addition that the
  # last of them is not past the item; no defect drops that conjunct, since
  # in this module's world an item is read older only under a record that
  # stands at its revision, and a record with an own write recorded never
  # does: the meerkat-workgraph rows hold that refusal.
  trust_defect completion_on_a_record_ahead_of_its_item TurnCompletedActive \
    "${ahead_line_of_the_completion}"
  trust_defect withdrawal_on_a_record_ahead_of_its_item WithdrawTurnStartActive \
    "${ahead_line_of_the_completion}"

  # The two withdrawal defects edit the Active arm.
  mutate withdrawal_of_another_start AuditWithdrawalOnlyOfItsOwnStart \
    "Action property AuditWithdrawalOnlyOfItsOwnStart" <<'PY'
replace_arm_line(
    "WithdrawTurnStartActive",
    "    /\\ (weighing_starts = (offered_starts + 1))",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate withdrawal_at_another_revision AuditWithdrawalOnlyOfItsOwnStart \
    "Action property AuditWithdrawalOnlyOfItsOwnStart" <<'PY'
replace_arm_line(
    "WithdrawTurnStartActive",
    "    /\\ (weighed_item_revision = item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A start that leaves the claim member of the start as it was.
  mutate start_does_not_keep_its_claim AuditOnlyAStartWritesItsClaim \
    "Action property AuditOnlyAStartWritesItsClaim" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    "    /\\ started_claimed_at_utc_ms' = bound_claimed_at_utc_ms",
    "    /\\ started_claimed_at_utc_ms' = started_claimed_at_utc_ms",
    whole_line=True,
)
PY

  # A claim bind taken on a started record: the record would follow a new
  # claim while its start is outstanding.
  mutate bind_on_a_started_record AuditStartedRecordTakesNoBind \
    "Action property AuditStartedRecordTakesNoBind" <<'PY'
replace_arm_line(
    "BindClaimActive", "    /\\ (weighing_record # \"Started\")", "    /\\ TRUE", whole_line=True
)
PY

  # The four mark defects edit the unclaimed arm, the one enabled in the
  # audit's first states (no claim is live there).
  mutate mark_on_a_started_record AuditStartedLeavesOnlyByItsEndOrAReconciliation \
    "Action property AuditStartedLeavesOnlyByItsEndOrAReconciliation" <<'PY'
replace_arm_line(
    "MarkUnweighedUnclaimed", "    /\\ (weighing_record # \"Started\")", "    /\\ TRUE", whole_line=True
)
PY

  mutate mark_at_an_unchanged_revision AuditNoMarkAtAnUnchangedRevision \
    "Action property AuditNoMarkAtAnUnchangedRevision" <<'PY'
assert MARK_FOLLOWS_THE_ITEM.count(BEHIND) == 1
replace_arm_line(
    "MarkUnweighedUnclaimed",
    MARK_FOLLOWS_THE_ITEM,
    MARK_FOLLOWS_THE_ITEM.replace(BEHIND, AT_OR_BEHIND),
    whole_line=True,
)
PY

  # The attempt classification. "Hand over again" for another target, and
  # with no de-duplication stated.
  mutate hand_over_again_to_another_target AuditHandOverAgainOnlyForTheStandingAttempt \
    "Invariant AuditHandOverAgainOnlyForTheStandingAttempt" <<'PY'
replace_arm_line("ClassifyAttemptHandOverAgain", "handover_target_is_recorded = TRUE", "    /\\ TRUE")
PY
  mutate hand_over_again_with_no_deduplication_stated AuditHandOverAgainOnlyForTheStandingAttempt \
    "Invariant AuditHandOverAgainOnlyForTheStandingAttempt" <<'PY'
replace_arm_line("ClassifyAttemptHandOverAgain", 'deduplication = "DurableForTheTarget"', "    /\\ TRUE")
PY

  # Every other conjunct of "hand over again", one defect each: answered
  # off Active, while the host has not opted in, while continuity is not
  # carried, on a record of another epoch, on another binding's row, on a
  # record ahead of its item, on a record that is not started, and at
  # another count.
  # usage: hand_over_defect <name> <the conjunct's generated line>
  hand_over_defect() {
    local name="$1"
    export AUDIT_DEFECT_LINE="$2"
    mutate "${name}" AuditHandOverAgainOnlyForTheStandingAttempt \
      "Invariant AuditHandOverAgainOnlyForTheStandingAttempt" <<'PY'
replace_arm_line(
    "ClassifyAttemptHandOverAgain", os.environ["AUDIT_DEFECT_LINE"], "    /\\ TRUE", whole_line=True
)
PY
  }
  hand_over_defect hand_over_again_off_active '    /\ phase = "Active"'
  hand_over_defect hand_over_again_while_opted_out '    /\ (turn_starts_enabled = TRUE)'
  hand_over_defect hand_over_again_without_continuity "${CONTINUITY_GUARD}"
  hand_over_defect hand_over_again_across_epochs "${epoch_line}"
  hand_over_defect hand_over_again_on_another_bindings_row "${names_line}"
  hand_over_defect hand_over_again_ahead_of_its_item "${ahead_line}"
  hand_over_defect hand_over_again_on_a_record_not_started \
    '    /\ (weighing_record = "Started")'
  hand_over_defect hand_over_again_at_another_count \
    '    /\ (weighing_starts = attempt_starts)'

  hand_over_defect hand_over_again_beside_a_lost_claim \
    '    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)'

  # A bind on a ledger the witness does not carry.
  mutate bind_without_continuity AuditBindOnlyWhileContinuityIsCarried \
    "Invariant AuditBindOnlyWhileContinuityIsCarried" <<'PY'
replace_arm_line(
    "BindClaimActive", os.environ["CONTINUITY_GUARD"], "    /\\ TRUE", whole_line=True
)
PY

  # A reconciliation behind the boundary that takes a standing start.
  mutate reconciliation_behind_the_boundary_of_a_standing_start \
    AuditBoundaryReconciliationNeverTakesAStandingStart \
    "Invariant AuditBoundaryReconciliationNeverTakesAStandingStart" <<'PY'
replace_arm_line("ReconcileWeighingActive", '(IF (scope = "NamedRecord")', "    /\\ TRUE")
PY

  # A resolution on a ledger the witness does not carry, one defect for
  # each: a completion, a withdrawal and a reconciliation that do not ask
  # whether continuity is carried.
  # usage: resolution_defect <name> <arm>
  resolution_defect() {
    local name="$1"
    export AUDIT_DEFECT_ARM="$2"
    mutate "${name}" AuditResolutionOnlyWhileContinuityIsCarried \
      "Action property AuditResolutionOnlyWhileContinuityIsCarried" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"], os.environ["CONTINUITY_GUARD"], "    /\\ TRUE", whole_line=True
)
PY
  }
  resolution_defect completion_without_continuity TurnCompletedActive
  resolution_defect withdrawal_without_continuity WithdrawTurnStartActive
  resolution_defect reconciliation_without_continuity ReconcileWeighingActive

  # An attempt classification that answers "not this attempt" for an
  # opted-out host whatever the host's switch says: two verdicts hold at
  # once.
  mutate attempt_always_not_this_attempt AuditAttemptVerdictExactlyOne \
    "Invariant AuditAttemptVerdictExactlyOne" <<'PY'
replace_arm_line(
    "ClassifyAttemptOptedOut", "    /\\ (turn_starts_enabled = FALSE)", "    /\\ TRUE", whole_line=True
)
PY

  # A mark that brings a record into being, seeded into each arm. The
  # claimed arm's mark binds the claim, which no first record does. The
  # unclaimed mark on "no record" lands in the same state as the first
  # record of a creation that owes its turn (the audit draws who made the
  # binding freely); the property that names the mark's own step tells
  # them apart.
  mutate mark_on_no_record AuditFirstRecordIsBaselinedOrUnresolved \
    "Action property AuditFirstRecordIsBaselinedOrUnresolved" <<'PY'
replace_arm_line(
    "MarkUnweighedClaimed", "    /\\ (weighing_record # \"NoRecord\")", "    /\\ TRUE", whole_line=True
)
PY
  mutate unclaimed_mark_on_no_record AuditMarkNeverBringsARecordIntoBeing \
    "Action property AuditMarkNeverBringsARecordIntoBeing" <<'PY'
replace_arm_line(
    "MarkUnweighedUnclaimed", "    /\\ (weighing_record # \"NoRecord\")", "    /\\ TRUE", whole_line=True
)
PY

  # A mark that takes an unresolved record back to never weighed.
  mutate unresolved_takes_a_mark AuditUnresolvedLeavesOnlyByAReconciliation \
    "Action property AuditUnresolvedLeavesOnlyByAReconciliation" <<'PY'
replace_arm_line(
    "MarkUnweighedUnclaimed", "    /\\ (weighing_record # \"Unresolved\")", "    /\\ TRUE", whole_line=True
)
PY

  # A creation that owes a turn although the binding's own target made
  # it, one that owes a turn in a mode that does not pursue, and one that
  # is baselined although another than the target made a pursuing binding.
  # Each shows in the initial state: the first record is enabled there.
  mutate creation_by_the_target_owes_a_turn \
    AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit \
    "Invariant AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit" initial <<'PY'
replace_arm_line(
    "InitializeWeighingOwed", '    /\\ (creator = "AnotherThanTheTarget")', "    /\\ TRUE", whole_line=True
)
PY
  mutate creation_in_another_mode_owes_a_turn \
    AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit \
    "Invariant AuditCreationOwesOnlyForAnotherThanTheTargetInPursuit" initial <<'PY'
replace_arm_line(
    "InitializeWeighingOwed", '    /\\ (mode = "Pursue")', "    /\\ TRUE", whole_line=True
)
PY
  mutate creation_by_another_is_baselined \
    AuditCreationBaselinesOnlyWhenItOwesNothing \
    "Invariant AuditCreationBaselinesOnlyWhenItOwesNothing" initial <<'PY'
replace_arm_line(
    "InitializeWeighingAtCreation", '(IF (creator # "AnotherThanTheTarget")', "    /\\ TRUE"
)
PY

  # A replacement whose maker is not stated that begins unresolved over
  # nothing owed, one that is baselined over owed work, and a replacement
  # of a known maker that takes the unresolved first record (each shows in
  # the initial state). An unresolved first record off Active is no defect:
  # off Active every first record is unresolved.
  mutate unstated_replacement_unresolved_over_nothing_owed \
    AuditUnstatedReplacementOfOwedWorkIsUnresolved \
    "Invariant AuditUnstatedReplacementOfOwedWorkIsUnresolved" initial <<'PY'
replace_arm_line(
    "InitializeWeighingUnresolvedOverOwedWork", "attention_replaced_turn_owed(", "    /\\ TRUE"
)
PY
  mutate unstated_replacement_is_baselined_over_owed_work \
    AuditCreationBaselinesOnlyWhenItOwesNothing \
    "Invariant AuditCreationBaselinesOnlyWhenItOwesNothing" initial <<'PY'
replace_arm_line(
    "InitializeWeighingAtCreation", "attention_replaced_turn_owed(", "    /\\ TRUE"
)
PY
  mutate known_maker_takes_the_unresolved_replacement \
    AuditUnstatedReplacementOfOwedWorkIsUnresolved \
    "Invariant AuditUnstatedReplacementOfOwedWorkIsUnresolved" initial <<'PY'
replace_arm_line(
    "InitializeWeighingUnresolvedOverOwedWork", '    /\\ (creator = "NotStated")', "    /\\ TRUE", whole_line=True
)
PY

  # An owed first record for a binding that is not Active.
  mutate owed_first_record_off_active AuditFirstRecordOffActiveIsUnresolved \
    "Action property AuditFirstRecordOffActiveIsUnresolved" <<'PY'
replace_arm_line(
    "InitializeWeighingOwed", '    /\\ phase = "Active"', "    /\\ TRUE", whole_line=True
)
PY

  # A baselined first record for a binding that is not Active.
  mutate baselined_first_record_off_active AuditFirstRecordOffActiveIsUnresolved \
    "Action property AuditFirstRecordOffActiveIsUnresolved" <<'PY'
replace_arm_line(
    "InitializeWeighingAtCreation", '    /\\ phase = "Active"', "    /\\ TRUE", whole_line=True
)
PY

  # The four reconciliation defects edit the Active arm.
  mutate reconciliation_without_a_grant AuditReconciliationOnlyWhenGranted \
    "Action property AuditReconciliationOnlyWhenGranted" <<'PY'
replace_arm_line(
    "ReconcileWeighingActive", '    /\\ (grant = "HostOperator")', "    /\\ TRUE", whole_line=True
)
PY

  mutate reconciliation_without_the_item_fence AuditReconciliationOnlyAtTheItemRevision \
    "Action property AuditReconciliationOnlyAtTheItemRevision" <<'PY'
replace_arm_line(
    "ReconcileWeighingActive",
    "    /\\ (fenced_item_revision = item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate reconciliation_of_another_attempt AuditReconciliationOnlyOfTheNamedAttempt \
    "Action property AuditReconciliationOnlyOfTheNamedAttempt" <<'PY'
replace_arm_line(
    "ReconcileWeighingActive",
    "    /\\ (weighing_starts = offered_starts)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A reconciliation of a record the ledger's evidence carries that is
  # neither started nor unresolved.
  mutate reconciliation_of_any_record AuditReconciliationOnlyOfAnOpenOrUncarriedRecord \
    "Action property AuditReconciliationOnlyOfAnOpenOrUncarriedRecord" <<'PY'
replace_arm_line("ReconcileWeighingActive", 'weighing_record = "Started"', "    /\\ TRUE")
PY

  # --- A start whose run ended without completing ---

  # The end taken with one of its guards dropped, one defect each: on a
  # record that is not started, for another revision, for another start,
  # in a binding that is not Active.
  mutate end_of_a_record_that_is_not_started AuditEndOnlyOfTheStandingStart \
    "Action property AuditEndOnlyOfTheStandingStart" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete", '    /\\ (weighing_record = "Started")', "    /\\ TRUE", whole_line=True
)
PY

  mutate end_of_another_revision AuditEndOnlyOfTheStandingStart \
    "Action property AuditEndOnlyOfTheStandingStart" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    "    /\\ (weighed_item_revision = item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate end_of_another_start AuditEndOnlyOfTheStandingStart \
    "Action property AuditEndOnlyOfTheStandingStart" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    "    /\\ (weighing_starts = (offered_starts + 1))",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate end_in_a_binding_that_is_not_active AuditEndOnlyOfTheStandingStart \
    "Action property AuditEndOnlyOfTheStandingStart" <<'PY'
replace_arm_line("TurnEndedIncomplete", '    /\\ phase = "Active"', "    /\\ TRUE", whole_line=True)
PY

  # The end taken without the receipt's positive word: from a receipt that
  # does not name the start, and from a run that did not end without
  # completing.
  mutate end_without_a_receipt_that_names_the_start AuditEndOnlyOnAReceiptThatNamesTheStart \
    "Action property AuditEndOnlyOnAReceiptThatNamesTheStart" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    "    /\\ (receipt_names_the_start = TRUE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate end_of_a_run_that_did_not_end_incomplete AuditEndOnlyOnAReceiptThatNamesTheStart \
    "Action property AuditEndOnlyOnAReceiptThatNamesTheStart" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    '    /\\ (terminal = "EndedWithoutCompleting")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # The split on the stage count, each way: an end with effects unknown
  # taken though nothing was staged, and an end read as "started nothing"
  # though a request was staged.
  mutate effects_unknown_though_nothing_was_staged \
    AuditAnEndThatStagedNothingLeavesWhatAWithdrawalLeaves \
    "Action property AuditAnEndThatStagedNothingLeavesWhatAWithdrawalLeaves" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete", "    /\\ (stage_attempts # 0)", "    /\\ TRUE", whole_line=True
)
PY

  mutate started_nothing_though_a_request_was_staged AuditAnyStageAttemptLeavesEffectsUnknown \
    "Action property AuditAnyStageAttemptLeavesEffectsUnknown" <<'PY'
replace_arm_line(
    "TurnEndedNeverStaged", "    /\\ (stage_attempts = 0)", "    /\\ TRUE", whole_line=True
)
PY

  # The end with effects unknown leaving another state than its own:
  # weighed (as if the run had completed) and baselined (as if nothing were
  # owed and nothing unknown).
  mutate incomplete_end_leaves_the_record_weighed AuditAnyStageAttemptLeavesEffectsUnknown \
    "Action property AuditAnyStageAttemptLeavesEffectsUnknown" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    "    /\\ weighing_record' = \"EndedIncomplete\"",
    "    /\\ weighing_record' = \"Weighed\"",
    whole_line=True,
)
PY

  mutate incomplete_end_leaves_the_record_baselined AuditAnyStageAttemptLeavesEffectsUnknown \
    "Action property AuditAnyStageAttemptLeavesEffectsUnknown" <<'PY'
replace_arm_line(
    "TurnEndedIncomplete",
    "    /\\ weighing_record' = \"EndedIncomplete\"",
    "    /\\ weighing_record' = \"Baselined\"",
    whole_line=True,
)
PY

  # The end is a resolution: taken only while continuity is carried, and
  # only on a record the ledger's evidence carries.
  resolution_defect incomplete_end_without_continuity TurnEndedIncomplete
  resolution_defect end_that_staged_nothing_without_continuity TurnEndedNeverStaged
  trust_defect incomplete_end_on_a_row_of_another_epoch TurnEndedIncomplete "${epoch_line}"
  trust_defect incomplete_end_on_a_row_of_another_binding TurnEndedIncomplete "${names_line}"
  trust_defect incomplete_end_on_a_record_ahead_of_its_item TurnEndedIncomplete \
    "${ahead_line_of_the_completion}"

  # A start after an incomplete end with no write marked as another's: it
  # is a start nobody owed, and it can be made at the ended start's own
  # revision.
  mutate start_after_an_incomplete_end_without_anothers_mark AuditStartOnlyWhenOwed \
    "Action property AuditStartOnlyWhenOwed" <<'PY'
replace_arm_line(
    "TurnStartAfterIncompleteEnd",
    "    /\\ (weighed_item_revision < marked_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate start_at_the_revision_of_an_ended_start AuditNoStartAtTheRevisionOfAnEndedStart \
    "Action property AuditNoStartAtTheRevisionOfAnEndedStart" <<'PY'
replace_arm_line(
    "TurnStartAfterIncompleteEnd",
    "    /\\ (weighed_item_revision < marked_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A mark that does not say who wrote, taken on an ended record and on a
  # started one: a turn is then owed, or starts, for a write nobody
  # attributed.
  mutate mark_with_no_attribution_after_an_incomplete_end \
    AuditNothingStartsUnderTheMarkerWithoutANamedMark \
    "Invariant AuditNothingStartsUnderTheMarkerWithoutANamedMark" <<'PY'
replace_arm_line(
    "MarkAnothersWriteAfterIncompleteEnd",
    '    /\\ (written_by = "AnotherThanAPursuer")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate mark_with_no_attribution_while_started \
    AuditUnderTheMarkerReadsOwedOnlyForANamedMark \
    "Invariant AuditUnderTheMarkerReadsOwedOnlyForANamedMark" <<'PY'
replace_arm_line(
    "MarkAnothersWriteWhileStarted",
    '    /\\ (written_by = "AnotherThanAPursuer")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # An unweighed mark that takes an ended record back to never weighed. An
  # ended record always carries the marker, so the arm refuses it twice: by
  # the record's value and by the marker. The defect takes out both (without
  # the marker's conjunct alone the mark is still refused there, and
  # unweighed_mark_under_the_marker below is that defect).
  mutate unweighed_mark_reopens_an_ended_record \
    AuditEndedIncompleteLeavesOnlyByAStartOrAReconciliation \
    "Action property AuditEndedIncompleteLeavesOnlyByAStartOrAReconciliation" <<'PY'
replace_arm_line(
    "MarkUnweighedUnclaimed",
    '    /\\ (weighing_record # "EndedIncomplete")',
    "    /\\ TRUE",
    whole_line=True,
)
replace_arm_line(
    "MarkUnweighedUnclaimed",
    "    /\\ (incomplete_end_starts = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A completion that takes the ended start.
  mutate completion_of_an_ended_start AuditAnEndedStartTakesNoOtherEnd \
    "Invariant AuditAnEndedStartTakesNoOtherEnd" <<'PY'
replace_arm_line(
    "TurnCompletedActive", '    /\\ (weighing_record = "Started")', "    /\\ TRUE", whole_line=True
)
PY

  # Both verdicts of an ended record at once.
  mutate two_verdicts_of_an_ended_record AuditVerdictExactlyOne \
    "Invariant AuditVerdictExactlyOne" <<'PY'
replace_arm_line(
    "ClassifyWeighingEndedIncomplete",
    "    /\\ (marked_item_revision <= weighed_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # The marker cleared by anything but its acknowledgment: by the later
  # start's completion, and by an ordinary reconciliation.
  mutate marker_cleared_by_a_completion AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment \
    "Action property AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment" <<'PY'
frame, variables = frame_variables("TurnCompletedActive")
assert "incomplete_end_starts" in variables, f"the completion's frame does not hold the marker: {variables}"
kept = ", ".join(variable for variable in variables if variable != "incomplete_end_starts")
replace_arm_line(
    "TurnCompletedActive",
    frame,
    "    /\\ incomplete_end_starts' = 0\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  mutate marker_cleared_by_an_ordinary_reconciliation \
    AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment \
    "Action property AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment" <<'PY'
frame, variables = frame_variables("ReconcileWeighingActive")
assert "incomplete_end_starts" in variables, f"the reconciliation's frame does not hold the marker: {variables}"
kept = ", ".join(variable for variable in variables if variable != "incomplete_end_starts")
replace_arm_line(
    "ReconcileWeighingActive",
    frame,
    "    /\\ incomplete_end_starts' = 0\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  # The acknowledgment with one of its guards dropped: without the
  # operator's own word, for another start than the marker's, without the
  # host's grant, and on a row of another epoch.
  mutate acknowledgment_without_the_operators_word \
    AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment \
    "Action property AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment" <<'PY'
replace_arm_line(
    "AcknowledgeIncompleteEndActive",
    "    /\\ (acknowledges_incomplete_end = TRUE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate acknowledgment_of_another_start AuditReconciliationOnlyOfTheNamedAttempt \
    "Action property AuditReconciliationOnlyOfTheNamedAttempt" <<'PY'
replace_arm_line(
    "AcknowledgeIncompleteEndActive",
    "    /\\ (incomplete_end_starts = offered_starts)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate acknowledgment_without_a_grant AuditReconciliationOnlyWhenGranted \
    "Action property AuditReconciliationOnlyWhenGranted" <<'PY'
replace_arm_line(
    "ReconcileAcknowledgingIncompleteEndActive",
    '    /\\ (grant = "HostOperator")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate acknowledgment_on_a_row_of_another_epoch \
    AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment \
    "Action property AuditMarkerChangesOnlyByItsEndOrItsAcknowledgment" <<'PY'
replace_arm_line(
    "AcknowledgeIncompleteEndActive",
    "    /\\ (record_epoch = ledger_epoch)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # --- While an incomplete end stands unacknowledged ---

  # A mark that names nobody, or names the binding's own target, stored on
  # a record that stands at a revision under the marker (and so standing
  # through an acknowledgment): the machine's mark is then no mark the
  # audit kept.
  mutate unnamed_mark_under_the_marker AuditAStandingMarkIsANamedOne \
    "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    "MarkAnothersWriteWhileTheMarkerStands",
    '    /\\ (written_by = "AnotherThanAPursuer")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate mark_naming_the_target_under_the_marker AuditAStandingMarkIsANamedOne \
    "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    "MarkAnothersWriteWhileTheMarkerStands",
    "    /\\ (writer_is_the_bindings_target = FALSE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate mark_naming_the_target_after_an_incomplete_end AuditAStandingMarkIsANamedOne \
    "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    "MarkAnothersWriteAfterIncompleteEnd",
    "    /\\ (writer_is_the_bindings_target = FALSE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate mark_naming_the_target_while_started AuditAStandingMarkIsANamedOne \
    "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    "MarkAnothersWriteWhileStarted",
    "    /\\ (writer_is_the_bindings_target = FALSE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # The same two defects on each arm that takes the mark on a PAUSED
  # binding: a mark that names nobody, and a mark that names the binding's
  # own target, stored all the same.
  for pair in started_record:MarkAnothersWriteWhileStartedPaused \
    ended_record:MarkAnothersWriteAfterIncompleteEndPaused \
    record_under_the_marker:MarkAnothersWriteWhileTheMarkerStandsPaused; do
    export AUDIT_DEFECT_ARM="${pair##*:}"
    mutate "unnamed_mark_on_a_paused_${pair%%:*}" AuditAStandingMarkIsANamedOne \
      "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"],
    '    /\\ (written_by = "AnotherThanAPursuer")',
    "    /\\ TRUE",
    whole_line=True,
)
PY
    mutate "mark_naming_the_target_on_a_paused_${pair%%:*}" AuditAStandingMarkIsANamedOne \
      "Invariant AuditAStandingMarkIsANamedOne" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"],
    "    /\\ (writer_is_the_bindings_target = FALSE)",
    "    /\\ TRUE",
    whole_line=True,
)
PY
  done

  # The ordinary verdict, the first start, the unweighed mark and a
  # pursuer's write taken under the marker.
  mutate behind_verdict_under_the_marker AuditUnderTheMarkerReadsOwedOnlyForANamedMark \
    "Invariant AuditUnderTheMarkerReadsOwedOnlyForANamedMark" <<'PY'
replace_arm_line(
    "ClassifyWeighingBehind",
    "    /\\ (incomplete_end_starts = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # The first start's arm taken under the marker starts a turn for a write
  # nobody is named for; the started record remembers nothing it was made
  # over, which the generated invariant refuses first.
  mutate first_start_under_the_marker AuditNoStartUnderTheMarkerWithoutANamedMark \
    "Invariant a_start_under_the_marker_remembers_what_it_was_made_over" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    "    /\\ (incomplete_end_starts = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate unweighed_mark_under_the_marker AuditNoUnweighedMarkUnderTheMarker \
    "Invariant AuditNoUnweighedMarkUnderTheMarker" <<'PY'
replace_arm_line(
    "MarkUnweighedUnclaimed",
    "    /\\ (incomplete_end_starts = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  mutate pursuer_write_over_a_marked_record AuditNoPursuerWriteOverAMark \
    "Invariant AuditNoPursuerWriteOverAMark" <<'PY'
replace_arm_line(
    "WeighPursuerWriteBaselinedActive",
    "    /\\ (marked_item_revision = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A start made under the marker for no marked write.
  mutate start_over_a_baseline_without_a_mark AuditNoStartUnderTheMarkerWithoutANamedMark \
    "Action property AuditNoStartUnderTheMarkerWithoutANamedMark" <<'PY'
replace_arm_line(
    "TurnStartWhileTheMarkerStands",
    "    /\\ (weighed_item_revision < marked_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A start made under the marker that clears the mark it was made for:
  # its withdrawal could then put nothing back.
  mutate start_under_the_marker_clears_its_mark \
    AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver \
    "Action property AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver" <<'PY'
frame, variables = frame_variables("TurnStartAfterIncompleteEnd")
assert "marked_item_revision" in variables, f"the start's frame does not hold the mark: {variables}"
kept = ", ".join(variable for variable in variables if variable != "marked_item_revision")
replace_arm_line(
    "TurnStartAfterIncompleteEnd",
    frame,
    "    /\\ marked_item_revision' = 0\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  # A mark kept by an acknowledgment that owes two turns: the first start
  # does not clear it. The generated invariant refuses the started record
  # that still carries it.
  mutate kept_mark_owes_a_second_turn AuditAStartClearsItsMarkOrRemembersWhatItWasMadeOver \
    "Invariant anothers_write_is_marked_only_past_a_start" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    "    /\\ marked_item_revision' = 0",
    "    /\\ marked_item_revision' = marked_item_revision",
    whole_line=True,
)
PY

  # A mark kept by an acknowledgment that owes no turn: the acknowledgment
  # taken over a marked write settles the record at the item's revision
  # and drops the mark, as it does when nothing is marked.
  mutate acknowledgment_drops_a_marked_write AuditAnAcknowledgmentKeepsAMarkedWriteOwed \
    "Action property AuditAnAcknowledgmentKeepsAMarkedWriteOwed" <<'PY'
frame, variables = frame_variables("ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive")
for member in ("weighed_item_revision", "marked_item_revision"):
    assert member in variables, f"the acknowledgment's frame does not hold {member}: {variables}"
kept = ", ".join(
    variable for variable in variables
    if variable not in ("weighed_item_revision", "marked_item_revision")
)
replace_arm_line(
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive",
    frame,
    "    /\\ weighed_item_revision' = item_revision\n    /\\ marked_item_revision' = 0\n"
    "    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  # The same acknowledgment settling at the item's revision while it keeps
  # the mark: a mark at or before the baseline, which the generated
  # invariant refuses.
  mutate acknowledgment_settles_past_a_kept_mark AuditAnAcknowledgmentKeepsAMarkedWriteOwed \
    "Invariant anothers_write_is_marked_only_past_a_start" <<'PY'
frame, variables = frame_variables("ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive")
assert "weighed_item_revision" in variables, f"the acknowledgment's frame does not hold the revision: {variables}"
kept = ", ".join(variable for variable in variables if variable != "weighed_item_revision")
replace_arm_line(
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMarkActive",
    frame,
    "    /\\ weighed_item_revision' = item_revision\n    /\\ UNCHANGED << " + kept + " >>",
    whole_line=True,
)
PY

  # The acknowledgment taken beside an outstanding start: the marker is
  # cleared under a start that still remembers what it was made over.
  mutate acknowledgment_beside_an_outstanding_start AuditAnAcknowledgmentKeepsAMarkedWriteOwed \
    "Invariant only_a_start_under_the_marker_remembers_what_it_was_made_over" <<'PY'
replace_arm_line(
    "AcknowledgeIncompleteEndKeepingAnothersMarkActive",
    '    /\\ (weighing_record # "Started")',
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # The put-back with the mark where the proof cannot be shown: the claim
  # the start was made under no longer stands.
  mutate withdrawal_without_its_claim_keeps_the_mark \
    AuditAStartThatStartedNothingPutsTheRecordBack \
    "Action property AuditAStartThatStartedNothingPutsTheRecordBack" <<'PY'
replace_arm_line(
    "WithdrawTurnStartUnderTheMarker",
    "    /\\ marked_item_revision' = 0",
    "    /\\ marked_item_revision' = marked_item_revision",
    whole_line=True,
)
PY

  mutate never_staged_end_without_its_claim_keeps_the_mark \
    AuditAStartThatStartedNothingPutsTheRecordBack \
    "Action property AuditAStartThatStartedNothingPutsTheRecordBack" <<'PY'
replace_arm_line(
    "TurnEndedNeverStagedUnderTheMarker",
    "    /\\ marked_item_revision' = 0",
    "    /\\ marked_item_revision' = marked_item_revision",
    whole_line=True,
)
PY

  # The put-back with the mark without asking the claim at all.
  mutate withdrawal_puts_the_mark_back_without_asking_the_claim \
    AuditAStartThatStartedNothingPutsTheRecordBack \
    "Action property AuditAStartThatStartedNothingPutsTheRecordBack" <<'PY'
replace_arm_line(
    "WithdrawTurnStartRestoringTheMark",
    "attention_claim_stands(",
    "    /\\ TRUE",
)
PY

  # A withdrawal under the marker that leaves the record never weighed, as
  # the ordinary withdrawal does: the generated invariant refuses what it
  # leaves behind.
  mutate withdrawal_under_the_marker_leaves_never_weighed \
    AuditAStartThatStartedNothingPutsTheRecordBack \
    "Invariant only_a_start_under_the_marker_remembers_what_it_was_made_over" <<'PY'
replace_arm_line(
    "WithdrawTurnStartActive",
    "    /\\ (incomplete_end_starts = 0)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A second incomplete end that keeps the mark its start was made for.
  mutate second_incomplete_end_keeps_its_own_mark AuditAnyStageAttemptLeavesEffectsUnknown \
    "Invariant anothers_write_is_marked_only_past_a_start" <<'PY'
replace_arm_line(
    "TurnEndedIncompleteOverItsOwnMark",
    "    /\\ marked_item_revision' = 0",
    "    /\\ marked_item_revision' = marked_item_revision",
    whole_line=True,
)
PY

  # A completion that clears a mark of another's write past the revision
  # its turn was started at: of a turn the store recorded no own write of,
  # and of one it did.
  mutate completion_clears_a_mark_past_its_start AuditACompletionKeepsAMarkPastItsStart \
    "Action property AuditACompletionKeepsAMarkPastItsStart" <<'PY'
replace_arm_line(
    "TurnCompletedActive",
    "    /\\ (marked_item_revision <= weighed_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY
  mutate completion_over_own_writes_clears_a_mark_past_its_start \
    AuditACompletionKeepsAMarkPastItsStart \
    "Action property AuditACompletionKeepsAMarkPastItsStart" <<'PY'
replace_arm_line(
    "TurnCompletedOverItsOwnWritesActive",
    "    /\\ (marked_item_revision <= weighed_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # A mark of another's write taken at a revision the store recorded as the
  # started turn's own: the generated invariant refuses what it leaves.
  mutate mark_at_a_revision_the_turn_itself_wrote AuditAMarkOfAnothersWriteKeepsTheRecord \
    "Invariant anothers_mark_past_a_start_is_past_the_turns_own_writes" <<'PY'
replace_arm_line(
    "MarkAnothersWriteWhileStarted",
    "    /\\ (item_revision > own_writes_through_item_revision)",
    "    /\\ TRUE",
    whole_line=True,
)
PY

  # An end of a start that keeps what the store recorded of the turn's own
  # writes: a withdrawal, and an end with effects unknown. The generated
  # invariant refuses what each leaves.
  for pair in withdrawal:WithdrawTurnStartActive incomplete_end:TurnEndedIncomplete; do
    export AUDIT_DEFECT_ARM="${pair##*:}"
    mutate "${pair%%:*}_keeps_the_turns_own_writes" AuditOwnWritesAreAChainFromTheStart \
      "Invariant own_writes_are_recorded_only_past_a_standing_start" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"],
    "    /\\ own_writes_through_item_revision' = 0",
    "    /\\ own_writes_through_item_revision' = own_writes_through_item_revision",
    whole_line=True,
)
PY
  done
  # The exchange limit: a start arm that takes a start past the limit (its
  # guard dropped, in each of the three start arms), the first arm with
  # the limit one too high, and the first arm with the limit one too low,
  # which refuses the last link of a chain.
  for pair in first:TurnStartFirst after_an_incomplete_end:TurnStartAfterIncompleteEnd \
    while_the_marker_stands:TurnStartWhileTheMarkerStands; do
    export AUDIT_DEFECT_ARM="${pair##*:}"
    mutate "start_past_the_exchange_limit_${pair%%:*}" AuditNoStartPastTheExchangeLimit \
      "Invariant AuditNoStartPastTheExchangeLimit" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"],
    "    /\\ (exchange_depth <= 4)",
    "    /\\ TRUE",
    whole_line=True,
)
PY
  done

  mutate exchange_limit_one_too_high AuditNoStartPastTheExchangeLimit \
    "Invariant AuditNoStartPastTheExchangeLimit" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    "    /\\ (exchange_depth <= 4)",
    "    /\\ (exchange_depth <= 5)",
    whole_line=True,
)
PY

  mutate exchange_limit_one_too_low AuditTheExchangeGuardRefusesNothingElse \
    "Invariant AuditTheExchangeGuardRefusesNothingElse" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    "    /\\ (exchange_depth <= 4)",
    "    /\\ (exchange_depth <= 3)",
    whole_line=True,
)
PY
fi
# The runner's own check of its parts: the quiet and the space part make
# exactly one run each, and no part makes none.
if [[ "${part}" == "quiet" || "${part}" == "space" ]] && (( runs_made != 1 )); then
  echo "error: part ${part} made ${runs_made} runs, expected exactly 1" >&2
  exit 1
fi
if (( runs_made == 0 )); then
  echo "error: no run was made" >&2
  exit 1
fi
echo "attention turn start audit${part:+ (part ${part})} passed at model_step_count <= ${max_steps}: ${runs_made} run(s)"
