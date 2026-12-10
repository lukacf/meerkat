#!/usr/bin/env bash
# Bounded TLC audit of the host's continuity witness of one attention
# weighing ledger, over the generated WorkAttentionContinuityWitnessMachine
# model: a reading is carried only on a ledger that holds every start the
# witness confirmed, every resolution the ledger committed after announcing
# it and no resolution that was never announced; the witness is unseated only
# after a mismatch (the root put back, or a resolution that reached the
# ledger unannounced) or after a kill between a resolution's announcement
# and its commit, and every reading after any other kill is carried; an
# unseated witness is seated
# again by the declared restore only; a seated witness's counts fall by the
# declared restore only; its epoch and its ledger change by an enrollment or
# the declared restore only; an enrollment leaves nothing counted; a reading
# of another ledger or across epochs writes nothing.
#
# usage: continuity_witness_audit.sh <max-steps> [--mutants] [extra tlc args...]
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's step
# bound, its invariants and its action properties, and checks them over the
# whole bounded space: one ledger (its head and one row per binding), the
# process that writes it under the witness's protocol and may be killed
# between any two steps, one older copy of the root that may be put back,
# one declared restore and one write the witness never heard of (a
# resolution or a start),
# stated by the audit module, with every value handed to the generated arms
# read from them. The audit is of the machine alone: it has no file (the
# meerkat-workgraph rows hold the unreadable, the torn and the lost witness
# and the write mechanics). It then reruns the space once per reachability
# witness of the list below, with that witness's negation as the only audit
# invariant, and requires TLC to report exactly that violation, so no
# property holds vacuously. Each witness is described where the audit module
# defines it. With --mutants it seeds the defects below, each into a copy of
# the generated model, and requires TLC to refuse each with the one property
# it names (the run checks the generated invariants and that property only).
# Each defect is described where it is seeded.
# A witness or mutant run uses one worker, so the violation TLC reports is
# the shallowest one and its trace is whole. Such a run ends as expected
# only when exactly one line of its log is, whole, `Error: Invariant <name>
# is violated.` or `Error: Action property <name> is violated.` for the
# run's own name AND TLC's exit status is neither 0 nor the cap's 3; the
# line count and the status of every such run are printed, and appended to
# the file named by CONTINUITY_WITNESS_AUDIT_STATUS when that is set.
# Every config, log and trace is kept: in the directory named by
# CONTINUITY_WITNESS_AUDIT_OUT, which must not exist yet, or else in a new
# temporary directory whose name is printed; nothing is removed at exit and
# nothing is written next to the specs. An anchor this script expects but
# cannot find fails the run. Each TLC run is held to the canonical lane's
# per-run cap (`TLC_RUN_CAP_SECS`, default 900 s, see
# ../meerkat_machine/tlc_run_cap.sh); a run that hits it fails closed as TLC
# INCOMPLETE (exit 3).
set -euo pipefail

usage="usage: continuity_witness_audit.sh <max-steps> [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
if [[ "${1:-}" == "--mutants" ]]; then
  run_mutants=true
  shift
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 12 )); then
  echo "error: max-steps must be an integer >= 12 (the deepest witness takes 11 machine steps, the deepest mutant 12)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
status_file="${CONTINUITY_WITNESS_AUDIT_STATUS:-}"
work_dir="${CONTINUITY_WITNESS_AUDIT_OUT:-}"
if [[ -n "${work_dir}" ]]; then
  if [[ -e "${work_dir}" ]]; then
    echo "error: the output directory ${work_dir} exists; a kept result is never overwritten" >&2
    exit 2
  fi
  mkdir -p "${work_dir}"
else
  work_dir="$(mktemp -d "${TMPDIR:-/tmp}/continuity-witness-audit.XXXXXX")"
fi
echo "continuity witness audit: every config, log and trace is kept in ${work_dir}"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
# Nothing is removed at exit.
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi' EXIT

# The audit composes these generated arms and names these generated
# variables; each arm must be defined exactly once.
MODEL="${spec_dir}/model.tla" python3 - <<'PY'
import os
text = open(os.environ["MODEL"]).read()
arms = [
    "EnrollNew", "EnrollOverACutCreation",
    "ReseatWhereNoWitnessWas", "ReseatASeatedWitness", "ReseatAnUnseatedWitness",
    "SettleStartRolledForward", "SettleStartRolledBack", "SettleStartLeft",
    "SettleStartNothingPending", "SettleStartAnotherEpoch", "SettleStartAnotherLedger",
    "SettleStartNotSeatedAbsent", "SettleStartNotSeatedUnseated",
    "ObserveCountsTheLedger", "ObserveUnseatsOnAStartLeftPending",
    "ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks",
    "ObserveUnseatsOnAResolutionNeverAnnounced",
    "ObserveUnseatsOnStartsTheLedgerLacks", "ObserveUnseatsOnAStartNeverCounted",
    "ObserveAnotherEpoch", "ObserveAnotherLedger",
    "ObserveUnseated", "ObserveAbsent",
    "IntendStartAnnounced", "IntendStartPutBack",
    "StartCommittedCounted", "StartCommittedAlreadyCounted",
    "StartNotCommittedWithdrawn", "StartNotCommittedNothingToWithdraw",
    "IntendResolutionAnnounced", "IntendResolutionPutBack",
    "ResolutionCommittedCounted", "ResolutionCommittedRefusedAsNeverAnnounced",
    "ResolutionCommittedAlreadyCounted",
    "ResolutionNotCommittedWithdrawn", "ResolutionNotCommittedNothingToWithdraw",
    "witness_at_zero",
]
for arm in arms:
    count = text.count("\n" + arm + "(")
    assert count == 1, f"expected one {arm} definition in model.tla, found {count}"
declared = [line for line in text.split("\n") if line.startswith("VARIABLES ")]
assert len(declared) == 1, "VARIABLES line not found in model.tla"
variables = sorted(name.strip() for name in declared[0][len("VARIABLES "):].split(","))
expected = sorted(["phase", "model_step_count", "store_identity", "epoch", "starts",
                   "resolutions", "resolutions_intended", "pending_start",
                   "pending_start_count"])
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
  AuditACarriedReadingIsOfTheWitnesssOwnLedger
  AuditCarriedLedgerHoldsEveryConfirmedStart
  AuditCarriedLedgerHoldsEveryAnnouncedResolution
  AuditCarriedLedgerHoldsNoResolutionNeverAnnounced
  AuditUnseatedOnlyByAMismatchOrACutResolution
  AuditAReadingApartIsFinalUntilADeclaredRestore
  AuditAReadingAfterAKillAloneIsCarried
)
audit_action_properties=(
  AuditUnseatedLeavesOnlyByADeclaredRestore
  AuditCountsFallOnlyByADeclaredRestore
  AuditEpochAndLedgerMoveOnlyByASeat
  AuditAnEnrollmentLeavesNothingCounted
  AuditAReadingAcrossEpochsOrLedgersWritesNothing
)

# usage: write_cfg <file> <only>
# <only> is "" (every audit property), one audit property (that property
# alone), or "NotAuditWitness<name>" (that witness's negation alone). The
# generated invariants are checked in every run.
write_cfg() {
  local cfg="$1" only="$2"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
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
cp "${spec_dir}/model.tla" "${spec_dir}/continuity_witness_audit.tla" "${model_dir}/"

# usage: run_tlc <name> <cfg> <dir> <workers> [extra tlc args...]; leaves
# the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2" dir="$3" workers="$4"
  shift 4
  tlc_status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files next to the specs.
  tlc_run_capped continuity_witness_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" "${dir}/continuity_witness_audit.tla" || tlc_status=$?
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

# usage: expect_violation <name> <"Invariant X" or "Action property X">;
# judges the run just made: exactly one whole line names the violation, and
# TLC's exit status is neither 0 nor the cap's 3
expect_violation() {
  local name="$1" expected="$2"
  local log="${work_dir}/${name}.log" line count
  line="Error: ${expected} is violated."
  count="$(grep -cxF -- "${line}" "${log}" || true)"
  record "${name}" "${count} line(s) '${line}'" "${tlc_status}"
  if [[ "${count}" != "1" || "${tlc_status}" == "0" || "${tlc_status}" == "3" ]]; then
    cat "${log}"
    echo "error: run ${name} did not end as expected: wanted exactly one line '${line}' (found ${count}) and an exit status that is neither 0 nor 3 (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
}

safety_cfg="${work_dir}/safety.cfg"
write_cfg "${safety_cfg}" ""
run_tlc safety "${safety_cfg}" "${model_dir}" "${safety_workers}" \
  "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
cat "${work_dir}/safety.log"
record safety "$(grep -cF -- "Model checking completed. No error has been found." "${work_dir}/safety.log" || true) line(s) 'Model checking completed. No error has been found.'" "${tlc_status}"
if [[ "${tlc_status}" != "0" ]] \
  || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
  echo "error: continuity witness audit failed (tlc exit ${tlc_status}, bound ${max_steps})" >&2
  exit 1
fi

for witness in StartRolledForwardAfterAKill StartRolledBackAfterAKill \
  UnconfirmedStartPutBackIsCarried PutBackOfAConfirmedStartUnseats \
  PutBackBehindAPendingStartUnseats PutBackOfAnAnnouncedResolutionUnseats \
  ResolutionCutBeforeItsCommitUnseats ResolutionCountedAfterAKill \
  UnannouncedResolutionUnseats UnannouncedResolutionUnderACutAnnouncementIsCarried \
  UnannouncedResolutionPutBackIsCarried UnannouncedStartUnseats \
  PutBackToTheCountsOfAnUnseatedWitnessIsNotCarried \
  UnannouncedStartUnderACutAnnouncementIsCarried \
  PutBackToTheSameCountsIsCarried DeclaredRestoreOfAnUnseatedWitness \
  CarriedAfterADeclaredRestore EpochsApartAreNotCarried CutCreationIsEnrolledOver \
  ALevelLedgerOfAnotherIdentityIsNotCarried \
  CreationOverACountedWitnessIsRefused; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "NotAuditWitness${witness}"
  # One worker: TLC explores breadth first in order and prints the whole
  # trace of the shallowest state that reaches the witness.
  run_tlc "witness-${witness}" "${cfg}" "${model_dir}" 1 \
    "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/witness-${witness}.log"
  expect_violation "witness-${witness}" "Invariant NotAuditWitness${witness}"
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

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

def replace_arm_line(arm, line, new):
    """Replace the one line of the arm that is, whole, the given line."""
    global model
    found = arm_block(arm)
    lines = found.group(0).split("\n")
    hits = [index for index, text in enumerate(lines) if text == line]
    assert len(hits) == 1, f"expected one line {line!r} in {arm}, found {len(hits)}"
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

def write_instead_of_keeping(arm, writes):
    """Make the arm write the variables its frame leaves unchanged: (variable, value) pairs."""
    frame, variables = frame_variables(arm)
    written = [variable for variable, _ in writes]
    for variable in written:
        assert variable in variables, f"the frame of {arm} does not hold {variable}: {variables}"
    kept = ", ".join(name for name in variables if name not in written)
    lines = ["    /\\ " + variable + chr(39) + " = " + value for variable, value in writes]
    replace_arm_line(arm, frame, "\n".join(lines) + "\n    /\\ UNCHANGED << " + kept + " >>")

STAYS_SEATED = "    /\\ phase" + chr(39) + " = \"Seated\""
BECOMES_UNSEATED = "    /\\ phase" + chr(39) + " = \"Unseated\""
'

  # usage: mutate <name> <property> <expected violation>; reads a python
  # edit on stdin (run after the prelude above) that rewrites the copied
  # generated model in place, then checks the one property and requires TLC
  # to report the expected violation.
  mutate() {
    local name="$1" property="$2" expected="$3"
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
    write_cfg "${cfg}" "${property}"
    # One worker: the violation reported is the shallowest one.
    run_tlc "mutant-${name}" "${cfg}" "${dir}" 1 \
      "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
    expect_violation "mutant-${name}" "${expected}"
    echo "mutant ${name} refused: ${expected}"
  }

  # A reading that counts a ledger of another identity whose epoch and
  # counts are level with the witness's: it names a ledger that is not the
  # witness's own.
  mutate observe_counts_another_ledger AuditACarriedReadingIsOfTheWitnesssOwnLedger \
    "Invariant AuditACarriedReadingIsOfTheWitnesssOwnLedger" <<'PY'
replace_arm_line("ObserveCountsTheLedger", "    /\\ (store_identity = ledger_identity)", "    /\\ TRUE")
PY

  # A reading that follows the ledger down: a ledger that counts fewer
  # starts than the witness is taken, and the witness's count lowered to it.
  mutate observe_follows_the_ledger_down AuditCarriedLedgerHoldsEveryConfirmedStart \
    "Invariant AuditCarriedLedgerHoldsEveryConfirmedStart" <<'PY'
replace_arm_line("ObserveUnseatsOnStartsTheLedgerLacks", BECOMES_UNSEATED, STAYS_SEATED)
write_instead_of_keeping("ObserveUnseatsOnStartsTheLedgerLacks", [("starts", "ledger_starts")])
PY

  # A reading that leaves the witness seated on a ledger that counts a
  # start it never counted: the witness as it was before such a ledger was
  # a mismatch. It reads behind, and level again when the root is put back
  # to its own counts.
  mutate observe_stays_seated_behind_in_starts AuditAReadingApartIsFinalUntilADeclaredRestore \
    "Invariant AuditAReadingApartIsFinalUntilADeclaredRestore" <<'PY'
replace_arm_line("ObserveUnseatsOnAStartNeverCounted", BECOMES_UNSEATED, STAYS_SEATED)
PY

  # A reading that takes the count of a ledger that holds fewer resolutions
  # than the witness announced, and stays seated.
  mutate observe_follows_the_ledger_down_in_resolutions AuditCountsFallOnlyByADeclaredRestore \
    "Action property AuditCountsFallOnlyByADeclaredRestore" <<'PY'
replace_arm_line(
    "ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks", BECOMES_UNSEATED, STAYS_SEATED
)
write_instead_of_keeping(
    "ObserveUnseatsOnAnAnnouncedResolutionTheLedgerLacks", [("resolutions", "ledger_resolutions")]
)
PY

  # A reading that counts a ledger below what the witness announced.
  mutate observe_counts_below_the_announcement AuditCarriedLedgerHoldsEveryAnnouncedResolution \
    "Invariant AuditCarriedLedgerHoldsEveryAnnouncedResolution" <<'PY'
replace_arm_line(
    "ObserveCountsTheLedger",
    "    /\\ (resolutions_intended = ledger_resolutions)",
    "    /\\ (ledger_resolutions <= resolutions_intended)",
)
PY

  # A reading that takes the count of a ledger that holds a resolution the
  # witness never heard announced, and stays seated: the arm as it was
  # before such a ledger was a mismatch.
  mutate observe_takes_a_resolution_never_announced AuditCarriedLedgerHoldsNoResolutionNeverAnnounced \
    "Invariant AuditCarriedLedgerHoldsNoResolutionNeverAnnounced" <<'PY'
replace_arm_line("ObserveUnseatsOnAResolutionNeverAnnounced", BECOMES_UNSEATED, STAYS_SEATED)
write_instead_of_keeping(
    "ObserveUnseatsOnAResolutionNeverAnnounced",
    [("resolutions", "ledger_resolutions"), ("resolutions_intended", "ledger_resolutions")],
)
PY

  # An announcement that is not kept: the witness holds no trace of the
  # resolution the ledger is about to commit.
  mutate announcement_not_kept AuditCarriedLedgerHoldsEveryAnnouncedResolution \
    "Invariant AuditCarriedLedgerHoldsEveryAnnouncedResolution" <<'PY'
replace_arm_line(
    "IntendResolutionAnnounced",
    "    /\\ resolutions_intended" + chr(39) + " = ledger_resolutions_after",
    "    /\\ resolutions_intended" + chr(39) + " = resolutions_intended",
)
PY

  # An unseated witness that a reading seats again.
  mutate unseated_seated_by_a_reading AuditUnseatedLeavesOnlyByADeclaredRestore \
    "Action property AuditUnseatedLeavesOnlyByADeclaredRestore" <<'PY'
replace_arm_line("ObserveUnseated", BECOMES_UNSEATED, STAYS_SEATED)
PY

  # An enrollment over a witness that counts something.
  mutate enrollment_over_a_counted_witness AuditAnEnrollmentLeavesNothingCounted \
    "Action property AuditAnEnrollmentLeavesNothingCounted" <<'PY'
replace_arm_line(
    "EnrollOverACutCreation",
    "    /\\ witness_at_zero(epoch, starts, resolutions_intended, pending_start_count)",
    "    /\\ TRUE",
)
PY

  # A start rolled back by unseating the witness: a kill before the
  # ledger's commit closes the store.
  mutate roll_back_unseats AuditUnseatedOnlyByAMismatchOrACutResolution \
    "Invariant AuditUnseatedOnlyByAMismatchOrACutResolution" <<'PY'
replace_arm_line("SettleStartRolledBack", STAYS_SEATED, BECOMES_UNSEATED)
PY

  # A record read as the pending start only while the starts are level: the
  # kill between the two commits is never rolled forward.
  mutate roll_forward_wants_the_starts_level AuditAReadingAfterAKillAloneIsCarried \
    "Invariant AuditAReadingAfterAKillAloneIsCarried" <<'PY'
replace_definition(
    "pending_start_is_recorded",
    "(IF (row_known = TRUE) THEN ((row_starts = arg_pending_start_count) /\\ (arg_starts = ledger_starts)) ELSE FALSE)",
)
PY

  # A reading that takes the ledger's epoch.
  mutate observe_adopts_another_epoch AuditEpochAndLedgerMoveOnlyByASeat \
    "Action property AuditEpochAndLedgerMoveOnlyByASeat" <<'PY'
write_instead_of_keeping("ObserveAnotherEpoch", [("epoch", "ledger_epoch")])
PY

  # A pending start rolled back against a ledger of another epoch.
  mutate roll_back_across_epochs AuditAReadingAcrossEpochsOrLedgersWritesNothing \
    "Action property AuditAReadingAcrossEpochsOrLedgersWritesNothing" <<'PY'
replace_arm_line("SettleStartRolledBack", "    /\\ (epoch = ledger_epoch)", "    /\\ TRUE")
PY
fi

echo "continuity witness audit passed (bound ${max_steps})"
