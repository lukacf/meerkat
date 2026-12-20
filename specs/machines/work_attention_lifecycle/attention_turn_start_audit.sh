#!/usr/bin/env bash
# Bounded TLC audit of the decision whether an owed attention turn may start,
# over the generated WorkAttentionLifecycleMachine model: a record begins by
# one input only, baselined (an Active binding only) or unresolved; a start
# commits only while the host has opted in, only while the store is level
# with the ledger and the host's continuity witness carries the ledger (a
# completion, a withdrawal and a reconciliation are taken only then too; a
# store written past the ledger is answered by an arm of its own, which
# writes nothing), only on a trusted record, only
# while the record's claim stands (never beside another owner's claim), only
# once per offered count, only from Active, only when a turn is owed and
# only for the item's current revision, and keeps the claim it was made
# under; a record at Started is started again by nothing, takes no claim
# bind and leaves Started only by the completion of that very start or by a
# reconciliation; an unresolved record leaves only by a reconciliation; a
# reconciliation needs the host's grant, the item's revision as its fence
# and the count of the attempt it names; nothing is written on a record
# that is not trusted; a mark reopens nothing at an unchanged revision;
# a dependency release reopens only the eligible copy and changes
# no claim, binding or attempt count at that revision. A withdrawal
# restores the prior record through the contiguous own writes only
# under the matching attempt count and valid release evidence.
# Exactly one classification verdict holds for every observation under
# every reading of the witness; a completion never moves the count; asked
# whether an attempt may be handed over again, exactly one verdict holds,
# and "hand over again" only for the standing attempt while its claim
# stands, for its recorded target and on a stated de-duplication; no arm
# takes a start whose depth in a chain of turns that answer each other's
# writes, as the store hands it in, is past the exchange limit, and that
# guard refuses no other start.
#
# usage: attention_turn_start_audit.sh <max-steps> [--mutants]
#          [--part quiet|space|space-a|space-b|space-c|witnesses|witnesses-a
#                 |witnesses-b|mutants|mutants-a|mutants-b|mutants-c]
#          [extra tlc args...]
#
# With no --part it makes the quiet-world run (every audit property one
# machine step past the bound inside the quiet world), then the three
# whole-space runs at the bound, then the witness runs and, with
# --mutants, the seeded defects, in that order. --part quiet makes only
# the quiet-world run; --part space only the three whole-space runs
# (--part space-a the first, which checks every action property and three
# audit invariants; --part space-c the third, which checks five; --part
# space-b the second, which checks every other audit invariant;
# see "Three runs" in the audit module's head); --part witnesses only the
# witness runs (the state witnesses, then the step witnesses; --part
# witnesses-a those in the odd places of the two lists below taken as
# one, --part witnesses-b those in the even places); --part mutants only
# the seeded defects (--part mutants-a, mutants-b and mutants-c the
# first, the second and the third of every three in the list below).
# Every run is made by exactly one of the parts quiet, space-a, space-b,
# space-c, witnesses-a, witnesses-b, mutants-a, mutants-b and mutants-c:
# a witness runs in exactly one of its two groups and a defect in exactly
# one of its three. No part reads another's output, and the canonical
# lane runs the parts in shards of their own. The runner counts the runs
# it makes: the quiet part and each of the three whole-space parts make
# exactly one, the space part three, and the last line says the count of
# every invocation.
#
# A whole-space run explores one state per view (AuditWholeSpaceView in
# the audit module, whose head says why that loses nothing): its config
# alone names the view, and before it starts the runner reads the module's
# text and refuses a module for which the view's premise does not hold.
# The quiet-world run, the witness runs and the seeded defects run
# without the view.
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
# is violated.` (or, for a seeded defect marked `initial`, TLC's wording
# for an invariant the initial state itself violates, `Error: Invariant
# <name> is violated by the initial state:`) or `Error: Action property
# <name> is violated.` for the
# run's own name AND TLC's exit status is neither 0 nor the cap's 3; the
# line count and the status of every such run are printed, and appended to
# the file named by ATTENTION_TURN_START_AUDIT_STATUS when that is set.
# The config of such a run ends with a comment line that names the
# violation it is expected to report: TLC reads past it, and a stand-in
# for TLC (a dry run of this script, the lane's checks) answers from it.
# Every config, log and trace is kept: in the directory named by
# ATTENTION_TURN_START_AUDIT_OUT, which must not exist yet, or else in a
# new temporary directory whose name is printed; nothing is removed at
# exit. An
# anchor this script expects but cannot find fails the run. Each TLC run is
# held to the canonical lane's per-run cap (`TLC_RUN_CAP_SECS`, default
# 900 s, see ../meerkat_machine/tlc_run_cap.sh); a run that hits it fails
# closed as TLC INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: attention_turn_start_audit.sh <max-steps> [--mutants] [--part quiet|space|space-a|space-b|space-c|witnesses|witnesses-a|witnesses-b|mutants|mutants-a|mutants-b|mutants-c] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
part=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --mutants)
      run_mutants=true
      shift
      ;;
    --part)
      part="${2:-}"
      case "${part}" in
        quiet|space|space-a|space-b|space-c|witnesses|witnesses-a|witnesses-b|mutants|mutants-a|mutants-b|mutants-c) ;;
        *)
          echo "error: --part needs one of quiet, space, space-a, space-b, space-c, witnesses, witnesses-a, witnesses-b, mutants, mutants-a, mutants-b, mutants-c; got '${part}'" >&2
          exit 2
          ;;
      esac
      shift 2
      ;;
    *)
      break
      ;;
  esac
done
# A part runs alone, whatever else the command line names.
run_quiet=true
run_space=true
run_witnesses=true
# The whole-space run, the group of witnesses and the group of seeded
# defects to run: a letter, or none named (all of them).
space_run=""
witness_group=""
mutant_group=""
case "${part}" in
  quiet)
    run_space=false
    run_witnesses=false
    run_mutants=false
    ;;
  space|space-a|space-b|space-c)
    run_quiet=false
    run_witnesses=false
    run_mutants=false
    if [[ "${part}" == space-* ]]; then
      space_run="${part#space-}"
    fi
    ;;
  witnesses|witnesses-a|witnesses-b)
    run_quiet=false
    run_space=false
    run_mutants=false
    if [[ "${part}" == witnesses-* ]]; then
      witness_group="${part#witnesses-}"
    fi
    ;;
  mutants|mutants-a|mutants-b|mutants-c)
    run_quiet=false
    run_space=false
    run_witnesses=false
    run_mutants=true
    if [[ "${part}" == mutants-* ]]; then
      mutant_group="${part#mutants-}"
    fi
    ;;
esac
# usage: group_of <place> <letters>; the letter of the group a place in a
# list falls to when the list is dealt out in turn to those groups
group_of() {
  local letters="$2"
  printf '%s' "${letters:$(( ($1 - 1) % ${#letters} )):1}"
}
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
narrow_runs=" step-witness-AnothersMarkOfAnEndedRecordWhilePaused step-witness-AnothersMarkUnderTheMarkerWhilePaused witness-StartOverABaselineUnderTheMarker witness-WithdrawnStartIsPutBackWithItsMark witness-WithdrawnStartIsPutBackWithoutItsMark witness-NeverStagedEndIsPutBackWithItsMark witness-SecondIncompleteEndClearsItsOwnMark witness-KeptMarkOwesOneTurn witness-AcknowledgmentDeferredBesideALaterStart witness-NamedWriteDuringTheLaterStartIsKeptByItsCompletion witness-StartWithdrawnWhilePausedIsPutBackWithoutItsMark mutant-start_under_the_marker_clears_its_mark mutant-kept_mark_owes_a_second_turn mutant-acknowledgment_beside_an_outstanding_start mutant-withdrawal_without_its_claim_keeps_the_mark mutant-never_staged_end_without_its_claim_keeps_the_mark mutant-withdrawal_puts_the_mark_back_without_asking_the_claim mutant-withdrawal_under_the_marker_leaves_never_weighed mutant-second_incomplete_end_keeps_its_own_mark witness-PausedEndedRecordTakesAnothersMark witness-PausedRecordUnderTheMarkerTakesAnothersMark mutant-unnamed_mark_on_a_paused_ended_record mutant-mark_naming_the_target_on_a_paused_ended_record mutant-unnamed_mark_on_a_paused_record_under_the_marker mutant-mark_naming_the_target_on_a_paused_record_under_the_marker mutant-start_past_the_exchange_limit_after_an_incomplete_end mutant-start_past_the_exchange_limit_while_the_marker_stands "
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
    "RestoreReleasedDependencyActive", "RestoreReleasedDependencyPaused",
    "RestoreReleasedDependencySuperseded", "RestoreReleasedDependencyStopped",
    "ReconsiderReleasedDependency",
    "MarkUnweighedClaimed", "MarkUnweighedUnclaimed", "BindClaimActive", "TurnStartFirst",
    "WeighPursuerWriteBaselinedActive", "WeighPursuerWriteBaselinedPaused",
    "WeighPursuerWriteWeighedActive", "WeighPursuerWriteWeighedPaused",
    "TurnCompletedActive", "TurnCompletedPaused", "TurnCompletedSuperseded",
    "TurnCompletedStopped", "WithdrawTurnStartActive", "WithdrawTurnStartPaused",
    "WithdrawTurnStartSuperseded", "WithdrawTurnStartStopped",
    "PauseActive", "PausePaused", "ResumePaused", "SupersedeActive", "SupersedePaused",
    "StopActive", "StopPaused",
    "ObserveContinuityCarriedActive", "ObserveContinuityCarriedPaused",
    "ObserveContinuityCarriedSuperseded", "ObserveContinuityCarriedStopped",
    "ObserveContinuityNotCarriedActive", "ObserveContinuityNotCarriedPaused",
    "ObserveContinuityNotCarriedSuperseded", "ObserveContinuityNotCarriedStopped",
    "ObserveContinuityStoreWrittenPastActive", "ObserveContinuityStoreWrittenPastPaused",
    "ObserveContinuityStoreWrittenPastSuperseded", "ObserveContinuityStoreWrittenPastStopped",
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
# Every first-record arm asks first that there is no record: the audit
# module offers the first record, and asks which first-record arms are
# enabled, only in a state with no record ("The first record" in its
# head). The conjunct must stand in each arm's text, a flat conjunction,
# and the audit must compose every first-record arm the model defines.
import re
first_record_arms = sorted(arm for arm in arms if arm.startswith("InitializeWeighing"))
defined = sorted(set(re.findall(r"^(InitializeWeighing[A-Za-z]*)\(", text, re.M)))
assert defined == first_record_arms, f"the audit composes {first_record_arms}, model.tla defines {defined}"
for arm in first_record_arms:
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    assert body and all(line.startswith("    /\\ ") for line in body), f"{arm} is not a flat conjunction"
    assert '    /\\ (weighing_record = "NoRecord")' in body, f"{arm} does not ask that there is no record"
# A copy of an arm for a phase is offered only in that phase, the
# thirty arms that ask for a marker of an incomplete end only where
# one stands, and the four ordinary arms of the reconciliation only
# without the word that it acknowledges one ("The copies, the marker and
# the word" in the audit module's head): each on the word of the arm's
# own conjunct, which must stand in its text, a flat conjunction.
PHASED_FAMILIES = (
    "TurnCompleted",
    "TurnCompletedKeepingAnothersMark",
    "TurnCompletedOverItsOwnWrites",
    "TurnCompletedOverItsOwnWritesKeepingAnothersMark",
    "RestoreReleasedDependency",
    "WithdrawTurnStart",
    "ReconcileWeighing",
    "ReconcileAcknowledgingIncompleteEnd",
    "AcknowledgeIncompleteEnd",
    "ReconcileAcknowledgingIncompleteEndKeepingAnothersMark",
    "AcknowledgeIncompleteEndKeepingAnothersMark",
    "AcknowledgeIncompleteEndAwaitsTheLaterStart",
    "ObserveContinuityCarried",
    "ObserveContinuityNotCarried",
    "ObserveContinuityStoreWrittenPast",
)
PHASED_COPIES = [(family, copy) for family in PHASED_FAMILIES
                 for copy in ("Active", "Paused", "Superseded", "Stopped")]
PHASED_COPIES += [("WithdrawTurnStartUnderTheMarkerNotActive", copy)
                  for copy in ("Paused", "Superseded", "Stopped")]
UNDER_THE_MARKER = [family + copy for family, copy in PHASED_COPIES
                    if "Acknowledg" in family or family == "WithdrawTurnStartUnderTheMarkerNotActive"]
UNDER_THE_MARKER += ["WithdrawTurnStartRestoringTheMark", "WithdrawTurnStartUnderTheMarker",
                     "TurnEndedNeverStagedRestoringTheMark", "TurnEndedNeverStagedUnderTheMarker",
                     "TurnStartWhileTheMarkerStands", "MarkAnothersWriteWhileTheMarkerStands",
                     "MarkAnothersWriteWhileTheMarkerStandsPaused"]
WITHOUT_THE_WORD = ["ReconcileWeighing" + copy for copy in ("Active", "Paused", "Superseded", "Stopped")]
assert len(UNDER_THE_MARKER) == 30 and len(set(UNDER_THE_MARKER)) == 30
for family, copy in PHASED_COPIES:
    arm = family + copy
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    assert body and all(line.startswith("    /\\ ") for line in body), f"{arm} is not a flat conjunction"
    assert '    /\\ phase = "' + copy + '"' in body, f"{arm} does not ask that the binding is {copy}"
for arm in UNDER_THE_MARKER:
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    assert body and all(line.startswith("    /\\ ") for line in body), f"{arm} is not a flat conjunction"
    assert "    /\\ (incomplete_end_starts # 0)" in body, f"{arm} does not ask that a marker stands"
for arm in WITHOUT_THE_WORD:
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    assert "    /\\ (acknowledges_incomplete_end = FALSE)" in body, f"{arm} does not ask that the reconciliation acknowledges nothing"
# Four of the end's five arms are offered only on a started record of an
# Active binding ("The end" in the audit module's head), on the word of
# two conjuncts of each. The fifth, TurnEndedIncomplete, is offered in
# every state: a seeded defect drops each of its guards in turn.
ENDS_OF_A_STARTED_RECORD = (
    "TurnEndedNeverStaged", "TurnEndedNeverStagedRestoringTheMark",
    "TurnEndedNeverStagedUnderTheMarker", "TurnEndedIncompleteOverItsOwnMark",
)
assert sorted(ENDS_OF_A_STARTED_RECORD + ("TurnEndedIncomplete",)) == sorted(
    arm for arm in arms if arm.startswith("TurnEnded")), "the audit composes other end arms than the five"
for arm in ENDS_OF_A_STARTED_RECORD:
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    assert body and all(line.startswith("    /\\ ") for line in body), f"{arm} is not a flat conjunction"
    assert '    /\\ phase = "Active"' in body, f"{arm} does not ask that the binding is Active"
    assert '    /\\ (weighing_record = "Started")' in body, f"{arm} does not ask that the record is started"
# An arm is handed one value for an argument its text never names
# ("Arguments an arm never reads" in the audit module's head): the four
# first-record arms that name only the origin, the attempt verdict's
# arms, each asked once for every value of what it names, and the
# sixteen completion arms, none of which names how far its caller says
# the turn wrote (read in the model; a seeded defect's copy may name it
# and is then refused on the one value the audit hands).
NOT_READ_BY_A_FIRST_RECORD = {
    "InitializeWeighingUnresolved": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),
    "InitializeWeighingUnresolvedNotActivePaused": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),
    "InitializeWeighingUnresolvedNotActiveSuperseded": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),
    "InitializeWeighingUnresolvedNotActiveStopped": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),
}
NOT_READ_BY_AN_ATTEMPT_VERDICT = {
    "ClassifyAttemptOptedOut": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptContinuityNotCarried": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptUntrusted": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptNotActivePaused": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptNotActiveSuperseded": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptNotActiveStopped": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptEndedIncomplete": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),
    "ClassifyAttemptNotTheStandingStart": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][1:]),
    "ClassifyAttemptClaimLost": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][1:]),
    "ClassifyAttemptAnotherTarget": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][2:]),
    "ClassifyAttemptHandOverAgain": (["attempt_starts", "handover_target_is_recorded", "deduplication"], []),
    "ClassifyAttemptDoNotResubmit": (["attempt_starts", "handover_target_is_recorded", "deduplication"], []),
}


def reads_none(source, table):
    """Each arm of the table begins with the parameters the audit hands it
    in that order, and its text names none of the ones the audit hands it
    one value for."""
    for arm, (leading, unread) in table.items():
        head, body = source.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split(") ==\n", 1)
        parameters = [name.strip() for name in head.split(",")]
        assert parameters[:len(leading)] == leading, f"{arm} takes {parameters}, the audit hands it {leading} first"
        for name in unread:
            assert not re.search(r"\b" + name + r"\b", body), f"{arm} reads {name}, for which the audit hands it one value"


assert sorted(NOT_READ_BY_AN_ATTEMPT_VERDICT) == sorted(
    arm for arm in arms if arm.startswith("ClassifyAttempt")), "the audit composes other attempt verdicts than the twelve"
reads_none(text, NOT_READ_BY_A_FIRST_RECORD)
reads_none(text, NOT_READ_BY_AN_ATTEMPT_VERDICT)
COMPLETION_FAMILIES = ("TurnCompleted", "TurnCompletedKeepingAnothersMark",
                       "TurnCompletedOverItsOwnWrites",
                       "TurnCompletedOverItsOwnWritesKeepingAnothersMark")
COMPLETION_LEADING = ["item_revision", "offered_starts", "observed_item_revision",
                      "weighed_through_item_revision"]
NOT_READ_BY_A_COMPLETION = {
    family + copy: (COMPLETION_LEADING, COMPLETION_LEADING[3:])
    for family in COMPLETION_FAMILIES for copy in ("Active", "Paused", "Superseded", "Stopped")
}
assert sorted(NOT_READ_BY_A_COMPLETION) == sorted(
    arm for arm in arms if arm.startswith("TurnCompleted")), "the audit composes other completion arms than the sixteen"
reads_none(text, NOT_READ_BY_A_COMPLETION)
# A change in the input order must not silently change which bit or
# sequence the audit supplies to the generated arm.
reads_none(text, {"ReconsiderReleasedDependency": (
    ["expected_revision", "item_revision", "record_epoch", "ledger_epoch", "record_names_binding",
     "continuity_carried", "turn_starts_enabled", "pursues", "still_ready",
     "latest_sequence", "covered_sequence", "started_sequence"], [])})
for arm in (name for name in arms if name.startswith("RestoreReleasedDependency")):
    reads_none(text, {arm: (
        ["started_revision", "recorded_own_revision", "observed_item_revision", "starts", "prior", "captured_sequence",
         "covered_sequence", "latest_sequence", "record_epoch", "ledger_epoch",
         "record_names_binding", "continuity_carried"], [])})
    # No reachable never-weighed record carries a marker or mark. Their
    # removal cannot be detected by a run on reachable states alone.
    body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]
    for field in ("incomplete_end_starts", "marked_item_revision"):
        assert f"    /\\ ({field} = 0)" in body, f"{arm} does not refuse a nonzero {field}"
# The depth of a chain: the audit hands every start it makes, and every
# start it asks about outside the two exchange invariants and their
# witness, depth 0 ("THE EXCHANGE LIMIT" in the audit module's head).
# That is no start lost only while a start arm reads the depth in its
# one guard line and nowhere else: each of the three start arms takes
# the depth last and names it in that line alone (read in the model; a
# seeded defect's copy drops or moves that one line).
START_ARMS = ("TurnStartFirst", "TurnStartAfterIncompleteEnd", "TurnStartWhileTheMarkerStands")
assert sorted(START_ARMS) == sorted(
    arm for arm in arms if arm.startswith("TurnStart")), "the audit composes other start arms than the three"
for arm in START_ARMS:
    head, body = text.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split(") ==\n", 1)
    parameters = [name.strip() for name in head.split(",")]
    assert parameters[-1] == "exchange_depth", f"{arm} takes {parameters}, the audit hands it the depth last"
    naming = [line for line in body.split("\n") if re.search(r"\bexchange_depth\b", line)]
    assert naming == ["    /\\ (exchange_depth <= 4)"], f"{arm} reads the depth in {naming}, the audit hands it depth 0 on the word of one guard line"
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
  AuditAWitnessThatNamesNothingIsAnsweredBeforeTheStore
  AuditCarriedOnlyOnALevelStore
  AuditTheStoreObservationWritesNothing
  AuditAttemptVerdictExactlyOne
  AuditHandOverAgainOnlyForTheStandingAttempt
  AuditBindOnlyWhileContinuityIsCarried
  AuditBoundaryReconciliationNeverTakesAStandingStart
  AuditAttemptAnswerFollowsTheTable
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
  AuditDependencyRestoration
  AuditDependencyOnCopy
  AuditTheExchangeGuardRefusesNothingElse
)
# The whole space is checked in three runs. The first checks every action
# property and the three audit invariants listed here (the weighing
# verdict, the hand-over answer and its table); the third checks the five
# listed for it (the attempt verdict, the continuity answer and the three
# on the store's part of that answer); the
# second checks every other audit invariant. A name may stand on one of
# the two lists only, and must be an audit invariant.
audit_invariants_of_the_first_run=(
  AuditVerdictExactlyOne
  AuditHandOverAgainOnlyForTheStandingAttempt
  AuditAttemptAnswerFollowsTheTable
)
audit_invariants_of_the_third_run=(
  AuditAttemptVerdictExactlyOne
  AuditContinuityAnswersTheComparison
  AuditAWitnessThatNamesNothingIsAnsweredBeforeTheStore
  AuditCarriedOnlyOnALevelStore
  AuditTheStoreObservationWritesNothing
)
for name in "${audit_invariants_of_the_first_run[@]}" "${audit_invariants_of_the_third_run[@]}"; do
  if [[ " ${audit_invariants[*]} " != *" ${name} "* ]]; then
    echo "error: ${name} is not an audit invariant" >&2
    exit 1
  fi
  if [[ " ${audit_invariants_of_the_first_run[*]} " == *" ${name} "* \
    && " ${audit_invariants_of_the_third_run[*]} " == *" ${name} "* ]]; then
    echo "error: ${name} is listed for two whole-space runs" >&2
    exit 1
  fi
done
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
  AuditTerminalPhasesLatch
  AuditNoStepWritesBothTheRecordAndTheBinding
  AuditWeighedOnlyByACompletion
  AuditOffActiveOnlyAFirstRecordOrAnEndWrites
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
# <only> is "" (every audit property), "space-a" (every action property
# and the first whole-space run's audit invariants), "space-c" (the third
# run's invariants alone), "space-b" (every audit invariant of neither
# list, alone), one audit property (that property
# alone), "NotAuditWitness<name>" (that witness's negation alone, an
# invariant) or "NotAuditStepWitness<name>" (that step witness's negation
# alone, an action property). The generated invariants are checked in
# every run.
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
  elif [[ "${only}" == "space-a" ]]; then
    for name in "${audit_action_properties[@]}"; do
      properties+="${properties:+
}  ${name}"
    done
    for name in "${audit_invariants_of_the_first_run[@]}"; do
      listed+="${listed:+
}  ${name}"
    done
  elif [[ "${only}" == "space-b" ]]; then
    for name in "${audit_invariants[@]}"; do
      if [[ " ${audit_invariants_of_the_first_run[*]} ${audit_invariants_of_the_third_run[*]} " != *" ${name} "* ]]; then
        listed+="${listed:+
}  ${name}"
      fi
    done
  elif [[ "${only}" == "space-c" ]]; then
    for name in "${audit_invariants_of_the_third_run[@]}"; do
      listed+="${listed:+
}  ${name}"
    done
  elif [[ " ${audit_action_properties[*]} " == *" ${only} "* \
    || "${only}" == NotAuditStepWitness* ]]; then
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

# usage: expects <cfg> <"Invariant X" or "Action property X">; ends the config
# with the comment line that names the violation its run is expected to
# report
expects() {
  printf '\\* expected: %s\n' "$2" >> "$1"
}

# usage: expect_violation <name> <"Invariant X" or "Action property X"> [initial];
# judges the run just made: exactly one whole line names the violation, and
# TLC's exit status is neither 0 nor the cap's 3. With `initial` the
# violation is expected in the initial state, for which TLC has a wording of
# its own ("is violated by the initial state:"): either wording then counts
# as the violation, and still exactly one line may name it. (The lane-parts
# self-test runs this script with a stand-in tlc that knows one wording.)
expect_violation() {
  local name="$1" expected="$2" where="${3:-}"
  local log="${work_dir}/${name}.log" line count initial_line
  line="Error: ${expected} is violated."
  count="$(grep -cxF -- "${line}" "${log}" || true)"
  if [[ "${where}" == "initial" ]]; then
    initial_line="Error: ${expected} is violated by the initial state:"
    count="$(( count + $(grep -cxF -- "${initial_line}" "${log}" || true) ))"
    line="${line}' or '${initial_line}"
  fi
  record "${name}" "${count} line(s) '${line}'" "${tlc_status}"
  if [[ "${count}" != "1" || "${tlc_status}" == "0" || "${tlc_status}" == "3" ]]; then
    cat "${log}"
    echo "error: run ${name} did not end as expected: wanted exactly one line '${line}' (found ${count}) and an exit status that is neither 0 nor 3 (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
}

if [[ "${run_quiet}" == "true" ]]; then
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

if [[ "${run_space}" == "true" ]]; then
# The whole-space runs (not indented under their part: the lines are the
# runner's as they were).
# The view's premise, read from the module's text (the head of the module
# says what rests on it). Outside the witnesses, the variable groups, the
# initial state and the UNCHANGED frames, a variable the view leaves out
# is read only after the step (primed), but for a count a step raises by
# one or is asked to have raised; no step keeps an act's argument (every
# step that is not that act clears it); and what the view leaves out
# besides the arguments is named by the steps alone, never by a property.
AUDIT="${model_dir}/attention_turn_start_audit.tla" python3 - <<'PY'
import os
import re
import sys

text = open(os.environ["AUDIT"]).read()
body = text.split("\nEXTENDS model\n", 1)[1]
lines = [line.split("\\*", 1)[0].rstrip() for line in body.split("\n")]
start = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)(?=\(| ==)")
definitions, name = {}, None
declared, in_variables = [], False
for line in lines:
    if line.startswith("VARIABLES"):
        in_variables = True
        continue
    match = start.match(line)
    if match:
        in_variables = False
        name = match.group(1)
        definitions[name] = line[match.end():]
    elif in_variables:
        declared += re.findall(r"[a-z_]+", line)
    elif name is not None:
        definitions[name] += "\n" + line
assert declared and len(declared) == len(set(declared)), declared
# A definition's text from here on is what follows its "==".
definitions = {name: text.split("==", 1)[1] for name, text in definitions.items()}
word = r"[A-Za-z_][A-Za-z0-9_]*"
groups = {name for name, text in definitions.items()
          if re.fullmatch(r"\s*<<[\sA-Za-z0-9_,]*>>\s*", text)}


def members(names):
    """The audit variables a list of variables and variable groups names
    (a generated variable or a group of them names none)."""
    out = []
    for item in names:
        if item in declared:
            out.append(item)
        elif item in groups:
            out += members(re.findall(word, definitions[item]))
    return out


view = re.findall(word, definitions["AuditWholeSpaceView"])
assert all(item == "vars" or item in declared or item in groups for item in view), view
viewed = set(members(view))
left_out = [name for name in declared if name not in viewed]
arguments = set(members(["argumentVars"]))
assert arguments and arguments <= set(left_out), "the view keeps an argument"
# The definitions the next-state relation is made of.
steps, queue = set(), ["AuditNext"]
while queue:
    name = queue.pop()
    if name in steps:
        continue
    steps.add(name)
    queue += [item for item in re.findall(word, definitions[name]) if item in definitions]
errors = []
for name, text in definitions.items():
    witness = name.startswith("AuditWitness") or name.startswith("NotAudit")
    if not witness:
        for other in re.findall(r"\b(?:AuditWitness|NotAudit)[A-Za-z0-9_]*", text):
            errors.append(f"{name} names the witness {other}")
    if witness or name in groups or name == "AuditInit":
        continue
    frames = re.findall(r"UNCHANGED\s+<<([^>]*)>>", text) + re.findall(r"UNCHANGED\s+(" + word + ")", text)
    for frame in frames:
        for variable in sorted(arguments & set(members(re.findall(word, frame)))):
            errors.append(f"{name} keeps the argument {variable} over a step")
    text = re.sub(r"UNCHANGED\s+<<[^>]*>>", " ", text)
    text = re.sub(r"UNCHANGED\s+" + word, " ", text)
    text = re.sub(r"\b([a-z_]+)' = \1 \+ 1\b", " ", text)
    text = re.sub(r"\b([a-z_]+)' # \1\b", " ", text)
    for variable in left_out:
        if re.search(r"\b" + variable + r"\b(?!')", text):
            errors.append(f"{name} reads {variable}, which the view leaves out")
        elif variable not in arguments and name not in steps and re.search(r"\b" + variable + r"\b", text):
            errors.append(f"{name} is no step and reads {variable}', which a step may leave as it was")
if errors:
    sys.exit("error: the whole-space view does not hold for this module:\n  " + "\n  ".join(errors))
print(f"the whole-space view leaves out {len(left_out)} of {len(declared)} audit variables: "
      + ", ".join(left_out))
PY
for run in a b c; do
  if [[ -n "${space_run}" && "${space_run}" != "${run}" ]]; then
    continue
  fi
  safety_cfg="${work_dir}/safety-${run}.cfg"
  write_cfg "${safety_cfg}" "space-${run}"
  printf 'VIEW AuditWholeSpaceView\n' >> "${safety_cfg}"
  run_tlc "safety-${run}" "${safety_cfg}" "${model_dir}" "${safety_workers}" \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  cat "${work_dir}/safety-${run}.log"
  record "safety-${run}" "$(grep -cF -- "Model checking completed. No error has been found." "${work_dir}/safety-${run}.log" || true) line(s) 'Model checking completed. No error has been found.'" "${tlc_status}"
  if [[ "${tlc_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety-${run}.log"; then
    echo "error: attention turn start audit failed in whole-space run ${run} (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
done
fi

if [[ "${run_witnesses}" == "true" ]]; then
# The witness runs (not indented under their part either). A witness
# belongs to one of two groups by its place in the two lists below taken
# as one: the first, third, fifth ... to a, the others to b. --part
# witnesses-a and --part witnesses-b each run one group and pass over the
# other's witnesses.
witness_number=0
witnesses_run=0
# usage: witness_is_passed_over; counts the next witness and says whether
# this run passes over it
witness_is_passed_over() {
  witness_number=$(( witness_number + 1 ))
  if [[ -n "${witness_group}" && "${witness_group}" != "$(group_of "${witness_number}" ab)" ]]; then
    return 0
  fi
  witnesses_run=$(( witnesses_run + 1 ))
  return 1
}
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
  ContinuityNotCarriedStartsNothing AStoreNeverSeenStartsNothing \
  AStoreWrittenPastStartsNothing OptedOutIsAnsweredBeforeContinuity \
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
  OutstandingTurnWhilePaused OutstandingTurnWhileSuperseded OutstandingTurnWhileStopped \
  OwedTurnWhilePausedStartsNothing OwedTurnWhileSupersededStartsNothing \
  OwedTurnWhileStoppedStartsNothing OptedOutWithNoLedger \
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
  DependencyReopensBaseline DependencyReopensWeighed \
  DependencyRestoresAfterWithdrawal DependencyRestoresAfterNoStage \
  StartWithdrawnWhilePausedIsPutBackWithoutItsMark; do
  if witness_is_passed_over; then
    continue
  fi
  cfg="${work_dir}/witness-${witness}.cfg"
  witness_steps="${max_steps}"
  if [[ "${deep_witnesses}" == *" ${witness} "* ]]; then
    witness_steps="${deep_steps}"
  fi
  write_cfg "${cfg}" "NotAuditWitness${witness}" "${witness_steps}"
  narrow_cfg "witness-${witness}" "${cfg}"
  expects "${cfg}" "Invariant NotAuditWitness${witness}"
  # One worker: TLC explores breadth first in order and prints the whole
  # trace of the shallowest state that reaches the witness.
  run_tlc "witness-${witness}" "${cfg}" "${model_dir}" 1 \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/witness-${witness}.log"
  expect_violation "witness-${witness}" "Invariant NotAuditWitness${witness}"
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

# The step witnesses: each is an action property that says its step is
# never taken, checked alone, and TLC must refute it. The trace ends in the
# step: the first record, the completion, the withdrawal, the
# reconciliation and the two acknowledgments that keep no mark taken
# while the binding is paused, replaced and stopped,
# the lifecycle steps into and inside those phases, the write of the
# binding's own target taken by each of that arm's six copies, and the
# mark of another's write taken in a paused binding by each of its three
# arms there (the two after an incomplete end in the quiet world, see
# narrow_runs).
for witness in FirstRecordWhilePaused FirstRecordWhileSuperseded FirstRecordWhileStopped \
  CompletionWhilePaused CompletionWhileSuperseded CompletionWhileStopped \
  WithdrawalWhilePaused WithdrawalWhileSuperseded WithdrawalWhileStopped \
  ReconciliationWhilePaused ReconciliationWhileSuperseded ReconciliationWhileStopped \
  AcknowledgmentOfAnEndedRecordWhilePaused AcknowledgmentOfAnEndedRecordWhileSuperseded \
  AcknowledgmentOfAnEndedRecordWhileStopped AcknowledgmentOfAPastEndWhilePaused \
  AcknowledgmentOfAPastEndWhileSuperseded AcknowledgmentOfAPastEndWhileStopped \
  PauseOfAPausedBinding ReplacementOfAPausedBinding StopOfAnActiveBinding \
  StopOfAPausedBinding \
  PursuerWriteOfABaselinedRecord PursuerWriteOfAWeighedRecord \
  PursuerWriteOfABaselinedRecordWhilePaused PursuerWriteOfAWeighedRecordWhilePaused \
  OwnWriteOfAStartedRecord OwnWriteOfAStartedRecordWhilePaused \
  AnothersMarkOfAStartedRecordWhilePaused AnothersMarkOfAnEndedRecordWhilePaused \
  AnothersMarkUnderTheMarkerWhilePaused; do
  if witness_is_passed_over; then
    continue
  fi
  cfg="${work_dir}/step-witness-${witness}.cfg"
  write_cfg "${cfg}" "NotAuditStepWitness${witness}"
  narrow_cfg "step-witness-${witness}" "${cfg}"
  expects "${cfg}" "Action property NotAuditStepWitness${witness}"
  # One worker: the trace is whole and ends in the shallowest such step.
  run_tlc "step-witness-${witness}" "${cfg}" "${model_dir}" 1 \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/step-witness-${witness}.log"
  expect_violation "step-witness-${witness}" "Action property NotAuditStepWitness${witness}"
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "step witness ${witness} taken after ${depth} states"
done
echo "witnesses reached: ${witnesses_run} of the ${witness_number} in the two lists"
if (( witnesses_run == 0 )); then
  echo "error: no witness was run" >&2
  exit 1
fi
fi

if [[ "${run_mutants}" == "true" ]]; then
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

def write_instead_of_keeping(arm, variable, expression):
    """Make the arm write variable (to expression) where its one named frame kept it."""
    frame, variables = frame_variables(arm)
    assert variable in variables, f"the frame of {arm} does not keep {variable}: {variables}"
    kept = ", ".join(name for name in variables if name != variable)
    replace_arm_line(
        arm,
        frame,
        "    /\\ " + variable + chr(39) + " = " + expression + "\n    /\\ UNCHANGED << " + kept + " >>",
        whole_line=True,
    )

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
  # A seeded defect belongs to one of three groups by its place in this
  # file: the first, fourth, seventh ... to a, the second, fifth ... to b,
  # the third, sixth ... to c. --part mutants-a, mutants-b and mutants-c
  # each run one group and pass over the others' defects.
  mutant_number=0
  mutants_run=0
  mutate() {
    local name="$1" property="$2" expected="$3" where="${4:-}"
    mutant_number=$(( mutant_number + 1 ))
    if [[ -n "${mutant_group}" && "${mutant_group}" != "$(group_of "${mutant_number}" abc)" ]]; then
      return 0
    fi
    mutants_run=$(( mutants_run + 1 ))
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${model_dir}"/*.tla "${dir}/"
    {
      printf '%s\n' "${mutate_prelude}"
      cat
      printf '%s\n' 'open(model_path, "w").write(model)'
      # The audit asks the first record only where there is no record, on
      # the word of each first-record arm's own conjunct: a seeded defect
      # that removed that conjunct could not be refused by TLC, so the
      # runner refuses it here.
      printf '%s\n' \
        'for arm in sorted(set(re.findall(r"^(InitializeWeighing[A-Za-z]*)\(", model, re.M))):' \
        '    body = model.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]' \
        '    assert "    /\\ (weighing_record = \"NoRecord\")" in body, f"a seeded defect may not remove the no-record conjunct of {arm}: the audit asks the first record only where there is no record"' \
        '# Nor may one remove the phase conjunct of a per-phase copy, the marker' \
        '# conjunct of an arm that asks for a marker or the conjunct by which an' \
        '# ordinary reconciliation acknowledges nothing: the audit offers a copy' \
        '# only in its phase, those arms only where a marker stands and the' \
        '# ordinary reconciliation only without the word.' \
        'PHASED_COPIES = [(family, copy) for family in ("TurnCompleted", "TurnCompletedKeepingAnothersMark", "TurnCompletedOverItsOwnWrites", "TurnCompletedOverItsOwnWritesKeepingAnothersMark", "WithdrawTurnStart", "RestoreReleasedDependency", "ReconcileWeighing", "ReconcileAcknowledgingIncompleteEnd", "AcknowledgeIncompleteEnd", "ReconcileAcknowledgingIncompleteEndKeepingAnothersMark", "AcknowledgeIncompleteEndKeepingAnothersMark", "AcknowledgeIncompleteEndAwaitsTheLaterStart", "ObserveContinuityCarried", "ObserveContinuityNotCarried", "ObserveContinuityStoreWrittenPast") for copy in ("Active", "Paused", "Superseded", "Stopped")]' \
        'PHASED_COPIES += [("WithdrawTurnStartUnderTheMarkerNotActive", copy) for copy in ("Paused", "Superseded", "Stopped")]' \
        'UNDER_THE_MARKER = [family + copy for family, copy in PHASED_COPIES' \
        '                    if "Acknowledg" in family or family == "WithdrawTurnStartUnderTheMarkerNotActive"]' \
        'UNDER_THE_MARKER += ["WithdrawTurnStartRestoringTheMark", "WithdrawTurnStartUnderTheMarker",' \
        '                     "TurnEndedNeverStagedRestoringTheMark", "TurnEndedNeverStagedUnderTheMarker",' \
        '                     "TurnStartWhileTheMarkerStands", "MarkAnothersWriteWhileTheMarkerStands",' \
        '                     "MarkAnothersWriteWhileTheMarkerStandsPaused"]' \
        'WITHOUT_THE_WORD = ["ReconcileWeighing" + copy for copy in ("Active", "Paused", "Superseded", "Stopped")]' \
        'for family, copy in PHASED_COPIES:' \
        '    body = model.split("\n" + family + copy + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]' \
        '    assert "    /\\ phase = \"" + copy + "\"" in body, f"a seeded defect may not remove the phase conjunct of {family}{copy}"' \
        'for arm in UNDER_THE_MARKER:' \
        '    body = model.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]' \
        '    assert "    /\\ (incomplete_end_starts # 0)" in body, f"a seeded defect may not remove the marker conjunct of {arm}"' \
        'for arm in WITHOUT_THE_WORD:' \
        '    body = model.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]' \
        '    assert "    /\\ (acknowledges_incomplete_end = FALSE)" in body, f"a seeded defect may not remove the conjunct by which {arm} acknowledges nothing"' \
        '# Nor the two conjuncts on whose word four of the end arms are offered' \
        '# only on a started record of an Active binding.' \
        'for arm in ("TurnEndedNeverStaged", "TurnEndedNeverStagedRestoringTheMark", "TurnEndedNeverStagedUnderTheMarker", "TurnEndedIncompleteOverItsOwnMark"):' \
        '    body = model.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split("\n")[1:]' \
        '    assert "    /\\ phase = \"Active\"" in body, f"a seeded defect may not remove the phase conjunct of {arm}"' \
        '    assert "    /\\ (weighing_record = \"Started\")" in body, f"a seeded defect may not remove the started conjunct of {arm}"' \
        '# Nor may one make an arm read an argument the audit hands it one value' \
        '# for: a first-record arm that names only the origin, in every copy; an' \
        '# attempt verdict, in the copy the attempt verdict invariant is checked on.' \
        'NOT_READ_BY_A_FIRST_RECORD = {' \
        '    "InitializeWeighingUnresolved": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),' \
        '    "InitializeWeighingUnresolvedNotActivePaused": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),' \
        '    "InitializeWeighingUnresolvedNotActiveSuperseded": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),' \
        '    "InitializeWeighingUnresolvedNotActiveStopped": (["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"], ["origin", "item_revision", "creator", "mode", "replaced_record", "replaced_weighed_item_revision"][2:]),' \
        '}' \
        'NOT_READ_BY_AN_ATTEMPT_VERDICT = {' \
        '    "ClassifyAttemptOptedOut": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptContinuityNotCarried": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptUntrusted": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptNotActivePaused": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptNotActiveSuperseded": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptNotActiveStopped": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptEndedIncomplete": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"]),' \
        '    "ClassifyAttemptNotTheStandingStart": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][1:]),' \
        '    "ClassifyAttemptClaimLost": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][1:]),' \
        '    "ClassifyAttemptAnotherTarget": (["attempt_starts", "handover_target_is_recorded", "deduplication"], ["attempt_starts", "handover_target_is_recorded", "deduplication"][2:]),' \
        '    "ClassifyAttemptHandOverAgain": (["attempt_starts", "handover_target_is_recorded", "deduplication"], []),' \
        '    "ClassifyAttemptDoNotResubmit": (["attempt_starts", "handover_target_is_recorded", "deduplication"], []),' \
        '}' \
        '' \
        '' \
        'def reads_none(source, table):' \
        '    """Each arm of the table begins with the parameters the audit hands it' \
        '    in that order, and its text names none of the ones the audit hands it' \
        '    one value for."""' \
        '    for arm, (leading, unread) in table.items():' \
        '        head, body = source.split("\n" + arm + "(", 1)[1].split("\n\n", 1)[0].split(") ==\n", 1)' \
        '        parameters = [name.strip() for name in head.split(",")]' \
        '        assert parameters[:len(leading)] == leading, f"{arm} takes {parameters}, the audit hands it {leading} first"' \
        '        for name in unread:' \
        '            assert not re.search(r"\b" + name + r"\b", body), f"{arm} reads {name}, for which the audit hands it one value"' \
        '' \
        '' \
        'reads_none(model, NOT_READ_BY_A_FIRST_RECORD)' \
        'if os.environ["AUDIT_CHECKED_PROPERTY"] == "AuditAttemptVerdictExactlyOne":' \
        '    reads_none(model, NOT_READ_BY_AN_ATTEMPT_VERDICT)'
    } | MODEL="${dir}/model.tla" AUDIT_CHECKED_PROPERTY="${property}" python3 -
    if cmp -s "${model_dir}/model.tla" "${dir}/model.tla"; then
      echo "error: mutant ${name} left the generated model unchanged" >&2
      exit 1
    fi
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${property}" "${mutant_steps:-${max_steps}}"
    narrow_cfg "mutant-${name}" "${cfg}"
    expects "${cfg}" "${expected}"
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

  # ---- The arms of a binding that is not Active, and the lifecycle arms.
  # The copies of an arm for Paused, Superseded and Stopped come from one
  # catalog arm each, so a wrong copy is the generator's defect: every such
  # copy the audit composes takes at least one defect here, and so does
  # every lifecycle arm of a paused binding.
  #
  # usage: arm_defect <name> <"Action property"|"Invariant"> <property> <arm>
  #        <the generated line> [<the line in its place, default "/\ TRUE">]
  arm_defect() {
    local name="$1" kind="$2" property="$3"
    export AUDIT_DEFECT_ARM="$4" AUDIT_DEFECT_LINE="$5"
    export AUDIT_DEFECT_INSTEAD="${6:-    /\\ TRUE}"
    mutate "${name}" "${property}" "${kind} ${property}" <<'PY'
replace_arm_line(
    os.environ["AUDIT_DEFECT_ARM"], os.environ["AUDIT_DEFECT_LINE"],
    os.environ["AUDIT_DEFECT_INSTEAD"], whole_line=True,
)
PY
  }
  lower() {
    printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
  }
  count_line_of_an_end='    /\ (weighing_starts = (offered_starts + 1))'
  revision_line_of_an_end='    /\ (weighed_item_revision = item_revision)'
  started_line='    /\ (weighing_record = "Started")'
  grant_line='    /\ (grant = "HostOperator")'
  fence_line='    /\ (fenced_item_revision = item_revision)'
  attempt_line_of_a_reconciliation='    /\ (weighing_starts = offered_starts)'
  open_or_uncarried_line='    /\ (IF (weighing_record = "Started") THEN TRUE ELSE (IF (weighing_record = "Unresolved") THEN TRUE ELSE (IF (weighing_record = "EndedIncomplete") THEN TRUE ELSE (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (item_revision < weighed_item_revision)))))'
  boundary_line='    /\ (IF (scope = "NamedRecord") THEN TRUE ELSE (IF ((weighing_record # "Started") /\ (weighing_record # "EndedIncomplete")) THEN TRUE ELSE (record_epoch # ledger_epoch)))'
  carried_line_of_the_answer='    /\ attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions)'
  not_carried_line_of_the_answer='    /\ (attention_continuity_carried(witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts, witness_resolutions, ledger_resolutions) = FALSE)'
  store_not_level_line_of_the_answer='    /\ (attention_store_level(ledger_store_seen, store_sequence) = FALSE)'

  # One defect at least in each phase's copy of the first record, the
  # completion, the withdrawal, the reconciliation and the three continuity
  # answers: a baselined first record and one that owes a turn (only an
  # Active binding's creation owes one), an end taken whatever count it was
  # offered under, a reconciliation with no grant, a reconciliation behind
  # the boundary that takes a standing start, and an answer given whatever
  # the comparison says (for the store's answer: on a level store too).
  for phase in Paused Superseded Stopped; do
    while_phase="while_$(lower "${phase}")"
    arm_defect "first_record_baselined_${while_phase}" "Action property" \
      AuditFirstRecordOffActiveIsUnresolved "InitializeWeighingUnresolvedNotActive${phase}" \
      "    /\\ weighing_record' = \"Unresolved\"" "    /\\ weighing_record' = \"Baselined\""
    arm_defect "first_record_owes_a_turn_${while_phase}" "Action property" \
      AuditFirstRecordOffActiveIsUnresolved "InitializeWeighingUnresolvedNotActive${phase}" \
      "    /\\ weighing_record' = \"Unresolved\"" "    /\\ weighing_record' = \"NeverWeighed\""
    arm_defect "completion_of_an_earlier_start_${while_phase}" "Action property" \
      AuditCompletionOnlyOfItsOwnStart "TurnCompleted${phase}" "${count_line_of_an_end}"
    arm_defect "withdrawal_of_another_start_${while_phase}" "Action property" \
      AuditWithdrawalOnlyOfItsOwnStart "WithdrawTurnStart${phase}" "${count_line_of_an_end}"
    arm_defect "reconciliation_without_a_grant_${while_phase}" "Action property" \
      AuditReconciliationOnlyWhenGranted "ReconcileWeighing${phase}" "${grant_line}"
    arm_defect "reconciliation_behind_the_boundary_of_a_standing_start_${while_phase}" \
      Invariant AuditBoundaryReconciliationNeverTakesAStandingStart \
      "ReconcileWeighing${phase}" "${boundary_line}"
    arm_defect "continuity_called_carried_${while_phase}" Invariant \
      AuditContinuityAnswersTheComparison "ObserveContinuityCarried${phase}" \
      "${carried_line_of_the_answer}"
    arm_defect "continuity_called_not_carried_${while_phase}" Invariant \
      AuditContinuityAnswersTheComparison "ObserveContinuityNotCarried${phase}" \
      "${not_carried_line_of_the_answer}"
    arm_defect "store_called_written_past_${while_phase}" Invariant \
      AuditContinuityAnswersTheComparison "ObserveContinuityStoreWrittenPast${phase}" \
      "${store_not_level_line_of_the_answer}"
  done

  # The copies of the two acknowledgments that keep no mark, each taken
  # with no grant: the one of an ended record, and the one of an end the
  # record has moved on from.
  for phase in Paused Superseded Stopped; do
    while_phase="while_$(lower "${phase}")"
    arm_defect "acknowledging_reconciliation_without_a_grant_${while_phase}" "Action property" \
      AuditReconciliationOnlyWhenGranted "ReconcileAcknowledgingIncompleteEnd${phase}" \
      "${grant_line}"
    arm_defect "acknowledgment_of_a_past_end_without_a_grant_${while_phase}" "Action property" \
      AuditReconciliationOnlyWhenGranted "AcknowledgeIncompleteEnd${phase}" "${grant_line}"
  done

  # The other guards of an end, each in one copy: the completion's revision,
  # the withdrawal's revision, a withdrawal of a record that is not started,
  # the reconciliation's fence, attempt and open-or-uncarried guards, and a
  # completion, a withdrawal and a reconciliation that do not ask whether
  # continuity is carried.
  arm_defect completion_without_revision_guard_while_superseded "Action property" \
    AuditCompletionOnlyOfTheStartedRevision TurnCompletedSuperseded "${revision_line_of_an_end}"
  arm_defect withdrawal_at_another_revision_while_stopped "Action property" \
    AuditWithdrawalOnlyOfItsOwnStart WithdrawTurnStartStopped "${revision_line_of_an_end}"
  arm_defect withdrawal_of_a_record_not_started_while_superseded "Action property" \
    AuditWithdrawalOnlyOfItsOwnStart WithdrawTurnStartSuperseded "${started_line}"
  arm_defect reconciliation_without_the_item_fence_while_stopped "Action property" \
    AuditReconciliationOnlyAtTheItemRevision ReconcileWeighingStopped "${fence_line}"
  arm_defect reconciliation_of_another_attempt_while_paused "Action property" \
    AuditReconciliationOnlyOfTheNamedAttempt ReconcileWeighingPaused \
    "${attempt_line_of_a_reconciliation}"
  arm_defect reconciliation_of_any_record_while_superseded "Action property" \
    AuditReconciliationOnlyOfAnOpenOrUncarriedRecord ReconcileWeighingSuperseded \
    "${open_or_uncarried_line}"
  arm_defect completion_without_continuity_while_stopped "Action property" \
    AuditResolutionOnlyWhileContinuityIsCarried TurnCompletedStopped "${CONTINUITY_GUARD}"
  arm_defect withdrawal_without_continuity_while_superseded "Action property" \
    AuditResolutionOnlyWhileContinuityIsCarried WithdrawTurnStartSuperseded "${CONTINUITY_GUARD}"
  arm_defect reconciliation_without_continuity_while_paused "Action property" \
    AuditResolutionOnlyWhileContinuityIsCarried ReconcileWeighingPaused "${CONTINUITY_GUARD}"

  # A completion of a record that is not started: of a reconciled record, on
  # an Active binding and on a stopped one.
  arm_defect completion_of_a_record_not_started "Action property" \
    AuditWeighedOnlyByACompletion TurnCompletedActive "${started_line}"
  arm_defect completion_of_a_record_not_started_while_stopped "Action property" \
    AuditWeighedOnlyByACompletion TurnCompletedStopped "${started_line}"

  # A trust conjunct dropped in a copy: the write is taken on a record the
  # ledger's evidence does not carry.
  arm_defect completion_on_a_row_of_another_binding_while_stopped "Action property" \
    AuditNothingWrittenOnAnUntrustedRecord TurnCompletedStopped "${names_line}"
  arm_defect withdrawal_on_a_row_of_another_epoch_while_superseded "Action property" \
    AuditNothingWrittenOnAnUntrustedRecord WithdrawTurnStartSuperseded "${epoch_line}"
  # (No copy drops a completion's "not ahead of its item": the completion's
  # own two bounds refuse that record, see above.)
  arm_defect completion_on_a_row_of_another_epoch_while_paused "Action property" \
    AuditNothingWrittenOnAnUntrustedRecord TurnCompletedPaused "${epoch_line}"
  arm_defect reconciliation_on_a_row_of_another_binding_while_stopped "Action property" \
    AuditNothingWrittenOnAnUntrustedRecord ReconcileWeighingStopped "${names_line}"

  # The pursuer's write in the three copies the defects above do not edit
  # (a weighed record of an Active binding, and a baselined and a weighed
  # record of a paused one): in each a write that passes over a revision, a
  # write past the item and a write on a row of another epoch and of
  # another binding; and each paused copy also taken in a phase that takes
  # no pursuer's write (a replaced binding, a stopped one).
  for copy in weighed_record:WeighedActive \
    baselined_record_while_paused:BaselinedPaused \
    weighed_record_while_paused:WeighedPaused; do
    arm="WeighPursuerWrite${copy##*:}"
    arm_defect "pursuer_write_over_a_broken_chain_on_a_${copy%%:*}" "Action property" \
      AuditPursuerWriteMovesTheRecordOneRevision "${arm}" \
      '    /\ (written_item_revision = (weighed_item_revision + 1))'
    arm_defect "pursuer_write_past_the_item_on_a_${copy%%:*}" "Action property" \
      AuditPursuerWriteMovesTheRecordOneRevision "${arm}" \
      "${pursuer_write_past_the_item_line}"
    trust_defect "pursuer_write_on_a_row_of_another_epoch_on_a_${copy%%:*}" "${arm}" \
      "${epoch_line}"
    trust_defect "pursuer_write_on_a_row_of_another_binding_on_a_${copy%%:*}" "${arm}" \
      "${names_line}"
  done
  # usage: pursuer_write_in_another_phase <name> <property> <arm> <phase>
  pursuer_write_in_another_phase() {
    local name="$1" property="$2"
    export AUDIT_DEFECT_ARM="$3" AUDIT_DEFECT_PHASE="$4"
    mutate "${name}" "${property}" "Action property ${property}" <<'PY'
arm = os.environ["AUDIT_DEFECT_ARM"]
replace_arm_line(
    arm,
    '    /\\ phase = "Paused"',
    '    /\\ (phase = "Paused" \\/ phase = "' + os.environ["AUDIT_DEFECT_PHASE"] + '")',
    whole_line=True,
)
replace_arm_line(arm, "    /\\ phase' = \"Paused\"", "    /\\ phase' = phase", whole_line=True)
PY
  }
  pursuer_write_in_another_phase pursuer_write_on_a_baselined_record_while_superseded \
    AuditOffActiveOnlyAFirstRecordOrAnEndWrites WeighPursuerWriteBaselinedPaused Superseded
  pursuer_write_in_another_phase pursuer_write_on_a_weighed_record_while_stopped \
    AuditPursuerWriteMovesTheRecordOneRevision WeighPursuerWriteWeighedPaused Stopped
  # The paused copy of that write on a started record, taken in a replaced
  # binding as well.
  pursuer_write_in_another_phase own_write_on_a_started_record_while_superseded \
    AuditOffActiveOnlyAFirstRecordOrAnEndWrites WeighPursuerWriteStartedPaused Superseded
  # The mark of another's write on a started record of a paused binding,
  # taken in a replaced binding as well (the same edit of the arm's phase).
  pursuer_write_in_another_phase anothers_mark_on_a_started_record_while_superseded \
    AuditOffActiveOnlyAFirstRecordOrAnEndWrites MarkAnothersWriteWhileStartedPaused Superseded

  # A "not active" verdict arm that answers in another phase than its own:
  # that phase has two verdicts and its own has none. One for each copy of
  # the weighing classification and of the attempt classification.
  for pair in Paused:Superseded Superseded:Stopped Stopped:Paused; do
    own="${pair%%:*}"
    other="${pair##*:}"
    arm_defect "weighing_verdict_of_$(lower "${own}")_answered_while_$(lower "${other}")" \
      Invariant AuditVerdictExactlyOne "ClassifyWeighingNotActive${own}" \
      "    /\\ phase = \"${own}\"" "    /\\ phase = \"${other}\""
    arm_defect "attempt_verdict_of_$(lower "${own}")_answered_while_$(lower "${other}")" \
      Invariant AuditAttemptVerdictExactlyOne "ClassifyAttemptNotActive${own}" \
      "    /\\ phase = \"${own}\"" "    /\\ phase = \"${other}\""
  done

  # A lifecycle arm of a paused binding that also writes the record.
  # usage: lifecycle_defect <name> <property> <arm> <variable> <expression>
  lifecycle_defect() {
    local name="$1" property="$2"
    export AUDIT_DEFECT_ARM="$3" AUDIT_DEFECT_VARIABLE="$4" AUDIT_DEFECT_EXPRESSION="$5"
    mutate "${name}" "${property}" "Action property ${property}" <<'PY'
write_instead_of_keeping(
    os.environ["AUDIT_DEFECT_ARM"], os.environ["AUDIT_DEFECT_VARIABLE"],
    os.environ["AUDIT_DEFECT_EXPRESSION"],
)
PY
  }
  # A stop and a second pause that end the outstanding turn as its
  # completion would: the record's own properties cannot tell that step
  # from a completion; that it also moved the binding is what refuses it.
  completes_the_turn='(IF (weighing_record = "Started") THEN "Weighed" ELSE weighing_record)'
  lifecycle_defect stop_of_a_paused_binding_completes_its_turn \
    AuditNoStepWritesBothTheRecordAndTheBinding StopPaused weighing_record \
    "${completes_the_turn}"
  lifecycle_defect pause_of_a_paused_binding_completes_its_turn \
    AuditNoStepWritesBothTheRecordAndTheBinding PausePaused weighing_record \
    "${completes_the_turn}"
  # A resume that takes a started record to baselined, and a replacement
  # that takes an unresolved one there: neither is a reconciliation.
  lifecycle_defect resume_reconciles_a_started_record \
    AuditStartedLeavesOnlyByItsEndOrAReconciliation ResumePaused weighing_record \
    '(IF (weighing_record = "Started") THEN "Baselined" ELSE weighing_record)'
  lifecycle_defect replacement_of_a_paused_binding_resolves_its_record \
    AuditUnresolvedLeavesOnlyByAReconciliation SupersedePaused weighing_record \
    '(IF (weighing_record = "Unresolved") THEN "Baselined" ELSE weighing_record)'

  # A stopped binding resumed (the resume also taken from Stopped, the end
  # time cleared with it), and a replaced binding stopped by its completion.
  mutate stopped_binding_resumed AuditTerminalPhasesLatch \
    "Action property AuditTerminalPhasesLatch" <<'PY'
replace_arm_line(
    "ResumePaused",
    '    /\\ phase = "Paused"',
    '    /\\ (phase = "Paused" \\/ phase = "Stopped")',
    whole_line=True,
)
write_instead_of_keeping("ResumePaused", "terminal_at_utc_ms", "None")
PY
  arm_defect replaced_binding_stopped_by_its_completion "Action property" \
    AuditTerminalPhasesLatch TurnCompletedSuperseded \
    "    /\\ phase' = \"Superseded\"" "    /\\ phase' = \"Stopped\""

  # A start accepted on a binding that is not Active, once per phase: the
  # start arm also taken there, the binding left in its phase.
  for phase in Paused Superseded Stopped; do
    export AUDIT_DEFECT_PHASE="${phase}"
    mutate "start_accepted_while_$(lower "${phase}")" AuditNoStartWhenNotActive \
      "Action property AuditNoStartWhenNotActive" <<'PY'
replace_arm_line(
    "TurnStartFirst",
    '    /\\ phase = "Active"',
    '    /\\ (phase = "Active" \\/ phase = "' + os.environ["AUDIT_DEFECT_PHASE"] + '")',
    whole_line=True,
)
replace_arm_line(
    "TurnStartFirst", "    /\\ phase' = \"Active\"", "    /\\ phase' = phase", whole_line=True
)
PY
  done

  # A mark and a claim bind accepted on a paused binding.
  for pair in mark:MarkUnweighedUnclaimed bind:BindClaimActive; do
    export AUDIT_DEFECT_ARM="${pair##*:}"
    mutate "${pair%%:*}_while_paused" AuditOffActiveOnlyAFirstRecordOrAnEndWrites \
      "Action property AuditOffActiveOnlyAFirstRecordOrAnEndWrites" <<'PY'
arm = os.environ["AUDIT_DEFECT_ARM"]
replace_arm_line(
    arm, '    /\\ phase = "Active"', '    /\\ (phase = "Active" \\/ phase = "Paused")', whole_line=True
)
replace_arm_line(arm, "    /\\ phase' = \"Active\"", "    /\\ phase' = phase", whole_line=True)
PY
  done

  # Opted out: answered with the switch on (two verdicts), and answered only
  # when the row names the binding (with the switch off and a row that
  # names another, no verdict: opted out must ask for no ledger).
  arm_defect opted_out_answered_with_the_switch_on Invariant AuditVerdictExactlyOne \
    ClassifyWeighingOptedOut '    /\ (turn_starts_enabled = FALSE)'
  arm_defect opted_out_asks_for_the_rows_binding Invariant AuditVerdictExactlyOne \
    ClassifyWeighingOptedOut '    /\ (turn_starts_enabled = FALSE)' \
    '    /\ (turn_starts_enabled = FALSE)
    /\ (record_names_binding = TRUE)'

  # The attempt classification's other arms. Two answers exchanged with
  # exactly one verdict kept ("another target" for the recorded target with
  # no de-duplication stated, "do not resubmit" for another target): only
  # the table refuses it.
  mutate another_target_and_do_not_resubmit_exchanged AuditAttemptAnswerFollowsTheTable \
    "Invariant AuditAttemptAnswerFollowsTheTable" <<'PY'
replace_arm_line(
    "ClassifyAttemptAnotherTarget",
    "    /\\ (handover_target_is_recorded = FALSE)",
    "    /\\ (handover_target_is_recorded = TRUE)\n    /\\ (deduplication = \"NotStated\")",
    whole_line=True,
)
replace_arm_line(
    "ClassifyAttemptDoNotResubmit",
    "    /\\ (handover_target_is_recorded = TRUE)",
    "    /\\ (handover_target_is_recorded = FALSE)",
    whole_line=True,
)
replace_arm_line(
    "ClassifyAttemptDoNotResubmit", "    /\\ (deduplication = \"NotStated\")", "    /\\ TRUE", whole_line=True
)
PY
  # One guard dropped in each arm that had no defect: a second verdict.
  claim_not_lost_line='    /\ attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere)'
  arm_defect claim_lost_answered_while_the_claim_is_not_lost Invariant \
    AuditAttemptVerdictExactlyOne ClassifyAttemptClaimLost \
    '    /\ (attention_claim_not_lost(bound_claimed_at_utc_ms, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere) = FALSE)'
  arm_defect do_not_resubmit_beside_a_lost_claim Invariant AuditAttemptVerdictExactlyOne \
    ClassifyAttemptDoNotResubmit "${claim_not_lost_line}"
  arm_defect do_not_resubmit_at_another_count Invariant AuditAttemptVerdictExactlyOne \
    ClassifyAttemptDoNotResubmit '    /\ (weighing_starts = attempt_starts)'
  arm_defect another_target_on_a_record_not_started Invariant AuditAttemptVerdictExactlyOne \
    ClassifyAttemptAnotherTarget "${started_line}"
  arm_defect not_the_standing_start_for_the_standing_start Invariant \
    AuditAttemptVerdictExactlyOne ClassifyAttemptNotTheStandingStart \
    '    /\ (IF (weighing_record # "Started") THEN TRUE ELSE (weighing_starts # attempt_starts))'
  arm_defect attempt_untrusted_on_a_trusted_record Invariant AuditAttemptVerdictExactlyOne \
    ClassifyAttemptUntrusted \
    '    /\ (IF (record_epoch # ledger_epoch) THEN TRUE ELSE (IF (record_names_binding = FALSE) THEN TRUE ELSE (item_revision < weighed_item_revision)))'
  arm_defect attempt_continuity_not_carried_while_carried Invariant \
    AuditAttemptVerdictExactlyOne ClassifyAttemptContinuityNotCarried \
    '    /\ (continuity_carried = FALSE)'

  # The comparison closed in one direction only, once per count and
  # direction: continuity called carried while the witness announces a
  # start or a resolution the ledger does not hold (the bracket around a
  # write: what was announced and is not held must end closed), and while
  # the ledger holds one the witness was never told of.
  continuity_defect continuity_with_an_announced_start_the_ledger_does_not_hold \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts >= ledger_starts) /\ (witness_resolutions = ledger_resolutions)) ELSE FALSE)'
  continuity_defect continuity_with_an_announced_resolution_the_ledger_does_not_hold \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts = ledger_starts) /\ (witness_resolutions >= ledger_resolutions)) ELSE FALSE)'
  continuity_defect continuity_with_a_start_the_witness_was_not_told_of \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts <= ledger_starts) /\ (witness_resolutions = ledger_resolutions)) ELSE FALSE)'
  continuity_defect continuity_with_a_resolution_the_witness_was_not_told_of \
    '(IF (witness_names_ledger = TRUE) THEN ((witness_epoch = ledger_epoch) /\ (witness_starts = ledger_starts) /\ (witness_resolutions <= ledger_resolutions)) ELSE FALSE)'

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

  # The store's event sequence, one defect for each guard of the two arms
  # of an Active binding that ask whether the store is level with the
  # ledger, and one for the comparison itself. Each but the first shows in
  # the initial state: the answers are asked there, of an Active binding.
  STORE_LEVEL_GUARD='    /\ attention_store_level(ledger_store_seen, store_sequence)'
  WITNESS_CARRIES_GUARD="${carried_line_of_the_answer}"
  export STORE_LEVEL_GUARD WITNESS_CARRIES_GUARD
  export STORE_NOT_LEVEL_GUARD="${store_not_level_line_of_the_answer}"
  # Carried answered without asking the store: a start is taken on a ledger
  # the store was written past.
  mutate carried_without_a_level_store AuditStartOnlyWhileContinuityIsCarried \
    "Action property AuditStartOnlyWhileContinuityIsCarried" <<'PY'
replace_arm_line(
    "ObserveContinuityCarriedActive", os.environ["STORE_LEVEL_GUARD"], "    /\\ TRUE", whole_line=True
)
PY
  # "The store was written past the ledger" answered without asking the
  # witness: two answers for a witness that names nothing beside a store
  # written past.
  mutate store_written_past_without_the_witness \
    AuditAWitnessThatNamesNothingIsAnsweredBeforeTheStore \
    "Invariant AuditAWitnessThatNamesNothingIsAnsweredBeforeTheStore" initial <<'PY'
replace_arm_line(
    "ObserveContinuityStoreWrittenPastActive", os.environ["WITNESS_CARRIES_GUARD"], "    /\\ TRUE",
    whole_line=True,
)
PY
  # "The store was written past the ledger" answered on a level store too:
  # two answers for the carried reading.
  mutate store_written_past_on_a_level_store AuditContinuityAnswersTheComparison \
    "Invariant AuditContinuityAnswersTheComparison" initial <<'PY'
replace_arm_line(
    "ObserveContinuityStoreWrittenPastActive", os.environ["STORE_NOT_LEVEL_GUARD"], "    /\\ TRUE",
    whole_line=True,
)
PY
  # A ledger head that never recorded how far it has seen the store taken as
  # level: carried is answered where no value was ever compared.
  mutate no_value_taken_as_level AuditCarriedOnlyOnALevelStore \
    "Invariant AuditCarriedOnlyOnALevelStore" initial <<'PY'
replace_definition(
    "attention_store_level",
    "((ledger_store_seen = None) \\/ (ledger_store_seen = Some(store_sequence)))",
)
PY
  # The observation of a store written past the ledger that pauses the
  # binding: it writes.
  mutate store_observation_moves_the_phase AuditTheStoreObservationWritesNothing \
    "Invariant AuditTheStoreObservationWritesNothing" initial <<'PY'
replace_arm_line(
    "ObserveContinuityStoreWrittenPastActive", "    /\\ phase' = \"Active\"",
    "    /\\ phase' = \"Paused\"", whole_line=True,
)
PY
  # Delete one dependency guard at a time. The ordinary mark cannot
  # explain any of these failures, since the observation is on a copy.
  for pair in \
    'phase:phase = "Active"' \
    'revision:revision = expected_revision' \
    'epoch:record_epoch = ledger_epoch' \
    'binding:record_names_binding = TRUE' \
    'continuity:continuity_carried = TRUE' \
    'switch:turn_starts_enabled = TRUE' \
    'mode:pursues = TRUE' \
    'ready:still_ready = TRUE' \
    'fresh:latest_sequence > covered_sequence' \
    'outstanding:started_sequence = 0' \
    'settled:weighing_record = "Weighed"' \
    'item:weighed_item_revision = item_revision' \
    'marker:incomplete_end_starts = 0' \
    'mark:marked_item_revision = 0'; do
    export DEPENDENCY_GUARD="${pair#*:}"
    mutate "dependency_without_${pair%%:*}" AuditDependencyOnCopy \
      "Invariant AuditDependencyOnCopy" <<'PYTHON'
replace_arm_line("ReconsiderReleasedDependency", os.environ["DEPENDENCY_GUARD"], "    /\\ TRUE")
PYTHON
  done
  # Missing or strictly adjacent closes only, a duplicate accepted, a
  # later close misread as permission to overlap an outstanding start.
  for pair in \
    'never:FALSE' \
    'adjacent_only:latest_sequence = covered_sequence + 1' \
    'duplicate:latest_sequence >= covered_sequence' \
    'regression:latest_sequence # covered_sequence'; do
    export DEPENDENCY_COMPARISON="${pair#*:}"
    mutate "dependency_${pair%%:*}" AuditDependencyOnCopy \
      "Invariant AuditDependencyOnCopy" <<'PYTHON'
replace_arm_line("ReconsiderReleasedDependency", "latest_sequence > covered_sequence",
                 "    /\\ (" + os.environ["DEPENDENCY_COMPARISON"] + ")")
PYTHON
  done
  mutate dependency_overlaps_prior_start AuditDependencyOnCopy \
    "Invariant AuditDependencyOnCopy" <<'PYTHON'
replace_arm_line("ReconsiderReleasedDependency", "started_sequence = 0",
                 "    /\\ (started_sequence # latest_sequence)")
PYTHON
  mutate dependency_keeps_revision AuditDependencyOnCopy \
    "Invariant AuditDependencyOnCopy" <<'PYTHON'
replace_arm_line("ReconsiderReleasedDependency", "weighed_item_revision' = 0",
                 "    /\\ weighed_item_revision' = item_revision")
PYTHON
  mutate dependency_spends_count AuditDependencyOnCopy \
    "Invariant AuditDependencyOnCopy" <<'PYTHON'
write_instead_of_keeping("ReconsiderReleasedDependency", "weighing_starts", "weighing_starts + 1")
PYTHON
  # The second arm must put back the actual prior record, at the
  # last proved revision, without erasing a later write or the spent count.
  for pair in \
    'continuity:continuity_carried = TRUE' \
    'withdrawal:weighing_record = "NeverWeighed"' \
    'prior:prior = "Weighed"' \
    'revision:started_revision > 0' \
    'item:started_revision <= observed_item_revision' \
    'own_start:recorded_own_revision > started_revision' \
    'own_item:recorded_own_revision <= observed_item_revision' \
    'coverage:captured_sequence > covered_sequence' \
    'capture:captured_sequence <= latest_sequence'; do
    export DEPENDENCY_GUARD="${pair#*:}"
    mutate "dependency_restore_without_${pair%%:*}" AuditDependencyRestoration \
      "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", os.environ["DEPENDENCY_GUARD"], "    /\\ TRUE")
PYTHON
  done
  mutate dependency_restore_other_attempt AuditDependencyRestoration \
    "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", "weighing_starts = starts", "    /\\ (starts > 0)")
PYTHON
  mutate dependency_restore_zero_attempt AuditDependencyRestoration \
    "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", "starts > 0", "    /\\ (weighing_starts = starts)")
PYTHON
  mutate dependency_restore_hides_later_write AuditDependencyRestoration \
    "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", "weighed_item_revision' =",
                 "    /\\ weighed_item_revision' = observed_item_revision")
PYTHON
  mutate dependency_restore_drops_own_writes AuditDependencyRestoration \
    "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", "weighed_item_revision' =",
                 "    /\\ weighed_item_revision' = started_revision")
PYTHON
  mutate dependency_restore_always_baselines AuditDependencyRestoration \
    "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line("RestoreReleasedDependencyActive", "weighing_record' = prior",
                 "    /\\ weighing_record' = \"Baselined\"")
PYTHON
  for phase in Active Paused Superseded Stopped; do
    export RESTORE_ARM="RestoreReleasedDependency${phase}"
    for pair in 'epoch:record_epoch = ledger_epoch' 'binding:record_names_binding = TRUE'; do
      export DEPENDENCY_GUARD="${pair#*:}"
      mutate "dependency_restore_without_${pair%%:*}_$(lower "${phase}")" AuditDependencyRestoration \
        "Invariant AuditDependencyRestoration" <<'PYTHON'
replace_arm_line(os.environ["RESTORE_ARM"], os.environ["DEPENDENCY_GUARD"], "    /\\ TRUE")
PYTHON
    done
    mutate "dependency_restore_unspends_count_$(lower "${phase}")" AuditDependencyRestoration \
      "Invariant AuditDependencyRestoration" <<'PYTHON'
write_instead_of_keeping(os.environ["RESTORE_ARM"], "weighing_starts", "weighing_starts - 1")
PYTHON
  done
  echo "seeded defects refused: ${mutants_run} of the ${mutant_number} in the list"
  if (( mutants_run == 0 )); then
    echo "error: no seeded defect was run" >&2
    exit 1
  fi
fi
# The runner's own check of its parts: the quiet part and each of the three
# whole-space parts make exactly one run, the space part three, and no
# invocation makes none.
expected_runs=""
case "${part}" in
  quiet|space-a|space-b|space-c) expected_runs=1 ;;
  space) expected_runs=3 ;;
esac
if [[ -n "${expected_runs}" ]] && (( runs_made != expected_runs )); then
  echo "error: part ${part} made ${runs_made} runs, expected exactly ${expected_runs}" >&2
  exit 1
fi
if (( runs_made == 0 )); then
  echo "error: no run was made" >&2
  exit 1
fi
echo "attention turn start audit${part:+ (part ${part})} passed at model_step_count <= ${max_steps}: ${runs_made} run(s)"
