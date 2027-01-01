#!/usr/bin/env bash
# Bounded TLC audit of the generated DurableDecisionMachine: one durable
# decision's hold and sealed binding, its attested decision, the execution
# permit and the executed fact, expiry, withdrawal, the requester notice an
# ended decision owes, and what an executed decision owes after its
# execution (the cleanup of what it left outside the store, and its one
# reply). An approved decision expires at its deadline unless an execution
# permit is outstanding: a permit is issued only before the deadline and
# only for an approver who is still current, the executed fact settles it at
# any time, and a release at or after the deadline records the expiry.
#
# usage: durable_decision_audit.sh <max-steps> [--mutants]
#                                  [--part space|witnesses|mutants]
#                                  [extra tlc args...]
#
# --part space runs only the whole-space run, --part witnesses only the
# witness runs and --part mutants only the seeded defects; with no --part it
# runs the space, the witnesses and, with --mutants, the defects, in that
# order. No part reads another's output, and the canonical lane runs the
# three parts in three shards.
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's step
# bound and its twenty-two invariants, and checks them over the whole bounded
# space (safety) with TLC coverage: every wrapper in covered_actions below
# (one per generated arm, a per-phase arm's phases sharing one, and the
# owner's commit) must generate a successor state, and the space must keep
# at least 90% of the distinct states its first green run found, so a guard
# that silently disables arms fails. It then reruns the same space once per
# scenario witness, with that witness's negation as an extra invariant, and
# requires TLC to report exactly that violation, so no scenario holds
# vacuously:
#   - a human approval executed and its notice delivered
#     (HumanApprovalExecutedAndNoticed);
#   - an execution retried after a release (RetriedAfterRelease);
#   - an approval closed by the owner's permanent refusal (ExecutionRefused);
#   - a review escalated, then approved by the human
#     (EscalatedThenHumanApproved);
#   - a stale digest refused, then an approval (StaleDigestThenApproved);
#   - a decision at the deadline records the expiry
#     (DecideAtDeadlineExpires);
#   - a decision refused after a withdrawal (WithdrawnThenDecideRefused);
#   - a self-approval refused, then the approver's
#     (SelfApprovalThenAnotherApproves);
#   - a replayed record after the commit changes nothing
#     (CommitThenRecordReplayed);
#   - a replayed and a conflicting hold (HoldReplayedAndConflicting);
#   - a permit outstanding across the deadline settled as executed
#     (PermitAcrossDeadlineExecuted);
#   - a release after the deadline records the expiry
#     (ReleaseAfterDeadlineExpires);
#   - an authorization at the deadline refused (AuthorizeAtDeadlineRefused);
#   - a decision observed before the first presentation refused, then an
#     approval (DecidedBeforePresentationRefused);
#   - an approval observed in the same millisecond as the first presentation
#     (ApprovedAtThePresentation);
#   - an approver no longer current at the authorization: no permit, and the
#     decision ends refused (ApproverRevokedEndsRefused);
#   - an approver no longer current while a permit is outstanding: no new
#     permit, and the commit made under it settles as executed
#     (RevokedPermitSettledExecuted);
#   - a cleanup opened under the permit and settled after the execution
#     (CleanupSettledAfterExecution), and after the expiry a release at the
#     deadline records (CleanupSettledAfterExpiry);
#   - an executed decision's reply settled, then another reply refused
#     (ReplySettledThenAnotherRefused);
#   - a summary whose link served the held subject's rendering, recorded as
#     the approver's presentation, then an approval
#     (LinkedPresentationThenApproved);
#   - a decision carrying a presentation that does not count, with none
#     recorded, refused as incomplete, then an approval
#     (UncountedCarriedThenApproved);
#   - a planner seeking authorization after a release, inspecting a permit
#     after a commit and a deadline observation, delivering the notice of
#     an execution and going idle after delivery (ReleasedPlansAuthorization,
#     CommittedPlansInspectionAcrossDeadline, ExecutedPlansNotice,
#     DeliveredPlansIdle);
#   - unavailable receipts before a commit and at the deadline after one
#     (UnreadableBeforeCommit, UnreadableAfterCommitAtDeadline).
# With --mutants it seeds one defect into a copy of the generated model per
# mutant and requires TLC to refuse each with its property. TLC stops at its
# first violation and reports only the first violated invariant of a state,
# so each mutant run lists its expected invariant first:
#   - an approval without evidence, without the subject digest, without a
#     presentation, by the requester, or for another approver id
#     (AuditApprovalIsAttested);
#   - a rejection by an ineligible decider (AuditRejectionIsAttested);
#   - an execution of another request, and an execution from Open
#     (AuditExecutedOnlyFromApprovedWithHeldBinding);
#   - an approved decision that expires before its deadline
#     (AuditExpiryOnlyAtTheDeadline);
#   - an expiry while a permit is outstanding
#     (AuditApprovedExpiresOnlyWithoutPermit);
#   - a withdrawal after a decision (AuditWithdrawOnlyOpenByRequesterOrHost);
#   - an expired decision re-opened (AuditTerminalsLatch);
#   - a rejection that owes no notice (AuditNoticeOwedOnceAtTheEnd);
#   - a conflicting hold that overwrites the sealed deadline
#     (AuditSealedFieldsNeverChange);
#   - an authorization at or after the deadline
#     (AuditNoPermitAtOrAfterDeadline);
#   - a release that leaves the permit outstanding (AuditReleaseClearsPermit);
#   - a deadline observation that drops the outstanding permit, orphaning
#     the owner's commit (AuditCommittedIsSettleable);
#   - an approval and a rejection that keep the presentation check and drop
#     the order, and a refusal of a decision observed in the same
#     millisecond as the first presentation
#     (AuditDecisionFollowsPresentation);
#   - a presentation that overwrites the first presentation time with its
#     own, one to another audience recorded as the approver's, and a summary
#     whose link served another rendering counted complete
#     (AuditFirstPresentationIsTheEarliest);
#   - a presentation at 0 recorded as the first presentation
#     (first_presentation_is_a_reading, a generated invariant), and a
#     decision accepted on a carried presentation at 0
#     (AuditDecisionFollowsPresentation);
#   - a carried presentation counted whatever its audience, subject and
#     completeness (AuditDecisionFollowsPresentation);
#   - an authorization that ignores the approver's answer, a refusal for an
#     approver no longer current that drops the outstanding permit, and one
#     that keeps the decision approved
#     (AuditPermitOnlyForCurrentApprover);
#   - a cleanup opened with no permit outstanding
#     (AuditCleanupOwedUnderPermit);
#   - a cleanup settled before the decision ended, an execution record and
#     an expiry that drop an owed cleanup, and at a bound of 7 or more a
#     settled cleanup that a second settlement reopens
#     (AuditCleanupSettledAfterTheEnd);
#   - another reply that overwrites the settled one, and a reply settled
#     before the execution (AuditReplySettledOnce);
#   - missing receipt inspection, authorization with a permit outstanding,
#     delivery with no notice owed and idling with an owed notice
#     (AuditPlanMatchesDecision), and inspection that clears the permit
#     (AuditPlanIsReadOnly);
#   - an unavailable receipt that clears a permit or expires a decision,
#     absence for another operation that releases a permit
#     (AuditUnknownReceiptPreservesDecision), a disabled wait and a permit
#     issued twice (AuditOutstandingPermitBlocksRetry).
# The executor's obligations are assumed, not checked: the machine records
# that a permit is outstanding, not who holds it or whether a commit landed.
# The audit models one executor per decision (one owner drives the permit),
# that never releases or refuses a permit after its commit (it only records
# the execution), and that settles first after a restart (it reads its own
# commit record before releasing). AuditCommittedIsSettleable holds only
# under them: a release after the commit orphans it (hold, approve,
# authorize, commit, release). DecisionExecutionPermit and the settlement
# calls of DurableDecisionService state the same obligations, and
# DecisionExecutorLoop keeps them.
# An anchor this script expects but cannot find fails the run. Each TLC run is
# held to the canonical lane's per-run cap (tlc_run_cap.sh) and fails closed
# as TLC INCOMPLETE.
set -euo pipefail

usage="usage: durable_decision_audit.sh <max-steps> [--mutants] [--part space|witnesses|mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
run_mutants=false
part="all"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --mutants)
      run_mutants=true
      shift
      ;;
    --part)
      part="${2:-}"
      if [[ "${part}" != "space" && "${part}" != "witnesses" && "${part}" != "mutants" ]]; then
        echo "error: --part needs space, witnesses or mutants, got '${part}'" >&2
        exit 2
      fi
      shift 2
      ;;
    *)
      break
      ;;
  esac
done
# A part runs alone, whatever else the command line names.
run_space=true
run_witnesses=true
case "${part}" in
  space)
    run_witnesses=false
    run_mutants=false
    ;;
  witnesses)
    run_space=false
    run_mutants=false
    ;;
  mutants)
    run_space=false
    run_witnesses=false
    run_mutants=true
    ;;
esac
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 6 )); then
  echo "error: max-steps must be an integer >= 6 (the retried execution and the delivered notice need 6 machine steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/durable-decision-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

# The safety run's distinct-state floor is 90% of the whole space its first
# green run found at the lane's bound; a run at a smaller bound is not held
# to it.
default_steps=6
safety_states=81907
min_distinct_states=$(( safety_states * 9 / 10 ))

# Every wrapper must fire. TLC names an arm after the audit's wrapper, so
# each is listed by its wrapper.
covered_actions=(
  AuditHoldHuman
  AuditHoldReview
  AuditHoldRefusedWindow
  AuditHoldRefusedSelfReview
  AuditHoldReplayed
  AuditHoldConflict
  AuditPresentAtDeadline
  AuditPresentRefusedSubjectChanged
  AuditPresentRefusedIncomplete
  AuditPresentToApprover
  AuditPresentRefusedUntimed
  AuditPresentRefusedWrongApproverAudience
  AuditPresentToReviewer
  AuditPresentRefusedWrongReviewerAudience
  AuditPresentRefusedNotOpen
  AuditDecideAtDeadline
  AuditDecideRefusedReviewStage
  AuditDecideRefusedEvidenceRequired
  AuditDecideRefusedSubjectChanged
  AuditDecideRefusedNotEligible
  AuditDecideRefusedSelfApproval
  AuditDecideRefusedPresentationIncomplete
  AuditDecideRefusedDecidedBeforePresentation
  AuditDecideApproved
  AuditDecideRejected
  AuditDecideRefusedNotOpen
  AuditReviewAtDeadline
  AuditReviewRefusedHumanStage
  AuditReviewRefusedWrongReviewer
  AuditReviewRefusedEvidenceRequired
  AuditReviewRefusedSubjectChanged
  AuditReviewRefusedPresentationIncomplete
  AuditReviewAllowed
  AuditReviewDenied
  AuditReviewEscalated
  AuditReviewRefusedNotOpen
  AuditWithdrawAtDeadline
  AuditWithdrawByHost
  AuditWithdrawByRequester
  AuditWithdrawRefusedNotRequester
  AuditWithdrawRefusedNotOpen
  AuditExpireOpenDue
  AuditExpireOpenNotDue
  AuditExpireApprovedDue
  AuditExpireApprovedSettlementOwed
  AuditExpireApprovedNotDue
  AuditExpireSettled
  AuditPlanInspectReceipt
  AuditPlanSeekAuthorization
  AuditPlanDeliverNotice
  AuditPlanIdle
  AuditAuthorizeExecution
  AuditAuthorizeExecutionAtDeadline
  AuditAuthorizeExecutionRefusedSettlementOwed
  AuditAuthorizeExecutionRefusedBinding
  AuditAuthorizeExecutionRefusedNotApproved
  AuditAuthorizeExecutionRefusedApproverRevoked
  AuditAuthorizeExecutionRefusedRevokedSettlementOwed
  AuditAwaitExecutionReceipt
  AuditObservationRefusedNotAuthorized
  AuditObservationRefusedNotApproved
  AuditExecutionObservationMismatch
  AuditReleaseExecution
  AuditReleaseExecutionAtDeadline
  AuditReleaseExecutionRefusedNotAuthorized
  AuditReleaseExecutionRefusedNotApproved
  AuditRecordExecuted
  AuditRecordExecutedRefusedNotAuthorized
  AuditRecordExecutedRefusedBinding
  AuditRecordExecutedReplayed
  AuditRecordExecutedReplayRefusedBinding
  AuditRecordExecutedRefusedNotApproved
  AuditCloseRefused
  AuditCloseRefusedWithPermit
  AuditCloseRefusedAtDeadline
  AuditCloseRefusedNotApproved
  AuditSettleNoticeDelivered
  AuditSettleNoticeFailed
  AuditSettleNoticeReplayed
  AuditSettleNoticeRefused
  AuditSettleNoticeRefusedNotEnded
  AuditOweCleanup
  AuditOweCleanupReplayed
  AuditOweCleanupRefusedNotAuthorized
  AuditOweCleanupRefusedNotApproved
  AuditSettleCleanup
  AuditSettleCleanupRefusedNotOwed
  AuditSettleCleanupRefusedNotEnded
  AuditSettleReply
  AuditSettleReplyReplayed
  AuditSettleReplyRefusedOther
  AuditSettleReplyRefusedNotExecuted
  AuditCommit
)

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
  AuditTerminalsLatch
  AuditApprovalIsAttested
  AuditRejectionIsAttested
  AuditExecutedOnlyFromApprovedWithHeldBinding
  AuditExpiryOnlyAtTheDeadline
  AuditApprovedExpiresOnlyWithoutPermit
  AuditWithdrawOnlyOpenByRequesterOrHost
  AuditSealedFieldsNeverChange
  AuditNoticeOwedOnceAtTheEnd
  AuditNoPermitAtOrAfterDeadline
  AuditReleaseClearsPermit
  AuditDecisionFollowsPresentation
  AuditPermitOnlyForCurrentApprover
  AuditCommittedIsSettleable
  AuditFirstPresentationIsTheEarliest
  AuditCleanupOwedUnderPermit
  AuditCleanupSettledAfterTheEnd
  AuditReplySettledOnce
  AuditPlanMatchesDecision
  AuditPlanIsReadOnly
  AuditUnknownReceiptPreservesDecision
  AuditOutstandingPermitBlocksRetry
)

# usage: write_cfg <file> <first invariant or ""> <extra invariant lines>
# The first invariant (an audit or generated one) is listed before every
# other: TLC reports only the first violated invariant of a state.
write_cfg() {
  local cfg="$1" first="$2" extra="$3"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  local listed="" name
  if [[ -n "${first}" ]]; then
    if grep -qxF -- "  ${first}" "${cfg}"; then
      # A generated invariant moves to the front.
      FIRST="  ${first}" awk '$0 == ENVIRON["FIRST"] { next } { print }' "${cfg}" > "${cfg}.next"
      mv "${cfg}.next" "${cfg}"
    elif [[ " ${audit_invariants[*]} " != *" ${first} "* ]]; then
      echo "error: unknown first invariant ${first}" >&2
      exit 1
    fi
    listed="  ${first}"
  fi
  for name in "${audit_invariants[@]}"; do
    if [[ "${name}" != "${first}" ]]; then
      listed+="${listed:+
}  ${name}"
    fi
  done
  replace_exact_line "INVARIANTS" "INVARIANTS
${listed}${extra}" "${cfg}"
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
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "${spec_dir}/../meerkat_machine/tlc_run_cap.sh"
cd "${spec_dir}"

# usage: run_tlc <name> <cfg> [extra tlc args...]; runs in the current
# directory and leaves the log at ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2"
  shift 2
  local status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files into the spec directory.
  tlc_run_capped durable_decision_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" durable_decision_audit.tla || status=$?
  return "${status}"
}

if [[ "${run_space}" == "true" ]]; then
  safety_cfg="${work_dir}/safety.cfg"
  write_cfg "${safety_cfg}" "" ""
  safety_status=0
  run_tlc safety "${safety_cfg}" -coverage 1 "$@" || safety_status=$?
  safety_log="${work_dir}/safety.log"
  cat "${safety_log}"
  if [[ "${safety_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${safety_log}"; then
    echo "error: durable decision audit failed (tlc exit ${safety_status}, bound ${max_steps})" >&2
    exit 1
  fi

  distinct="$(sed -nE 's/^[0-9]+ states generated, ([0-9]+) distinct states found, 0 states left on queue\.$/\1/p' \
    "${safety_log}" | tail -1)"
  if [[ -z "${distinct}" ]]; then
    echo "error: the safety run reported no final distinct-state count" >&2
    exit 1
  fi
  if (( max_steps >= default_steps && distinct < min_distinct_states )); then
    echo "error: safety run: ${distinct} distinct states, below the floor ${min_distinct_states} (90% of ${safety_states})" >&2
    exit 1
  fi
  echo "safety distinct states: ${distinct} (floor ${min_distinct_states} at bound >= ${default_steps})"

  # TLC prints a coverage block every minute and one at the end; read the
  # last. An action's line is
  # `<Action line L, col C to line L, col C of module durable_decision_audit>: D:T`,
  # with D the new distinct states it found and T the successor states it
  # generated; an action that fires only into known states has D = 0, so T
  # counts.
  coverage="${work_dir}/safety-coverage.txt"
  awk '/^The coverage statistics at / { block = ""; next } { block = block $0 "\n" } END { printf "%s", block }' \
    "${safety_log}" > "${coverage}"
  for action in "${covered_actions[@]}"; do
    generated="$(awk -v head="<${action} line " '
      index($0, head) == 1 && $0 ~ / of module durable_decision_audit>: [0-9]+:[0-9]+$/ {
        split($NF, counts, ":"); total += counts[2]; found = 1
      }
      END { if (found) print total }' "${coverage}")"
    if [[ -z "${generated}" || "${generated}" == "0" ]]; then
      echo "error: safety run: ${action} never fired (coverage '${generated:-absent}')" >&2
      exit 1
    fi
    echo "covered ${action}: ${generated} successor states"
  done
fi

if [[ "${run_witnesses}" == "true" ]]; then
  for witness in HumanApprovalExecutedAndNoticed RetriedAfterRelease ExecutionRefused \
    EscalatedThenHumanApproved StaleDigestThenApproved DecideAtDeadlineExpires \
    WithdrawnThenDecideRefused SelfApprovalThenAnotherApproves CommitThenRecordReplayed \
    HoldReplayedAndConflicting PermitAcrossDeadlineExecuted ReleaseAfterDeadlineExpires \
    AuthorizeAtDeadlineRefused DecidedBeforePresentationRefused ApprovedAtThePresentation \
    ApproverRevokedEndsRefused RevokedPermitSettledExecuted CleanupSettledAfterExecution \
    CleanupSettledAfterExpiry ReplySettledThenAnotherRefused LinkedPresentationThenApproved \
    UncountedCarriedThenApproved ReleasedPlansAuthorization \
    CommittedPlansInspectionAcrossDeadline ExecutedPlansNotice DeliveredPlansIdle \
    UnreadableBeforeCommit UnreadableAfterCommitAtDeadline; do
    cfg="${work_dir}/witness-${witness}.cfg"
    write_cfg "${cfg}" "" "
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
fi

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <expected invariant> <edits file>
  # Copies the specs and applies the edits file to the copy of the generated
  # model: each edit is three lines (arm, old, new), separated by a line
  # holding only "--"; it replaces exactly one <old> by <new> in the named
  # arm's definition (old and new may span lines, written with "\n"). Then
  # it runs every invariant, the expected one first, and requires TLC to
  # report it violated.
  mutate() {
    local name="$1" violation="$2" edits="$3"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${spec_dir}/model.tla" "${spec_dir}/durable_decision_audit.tla" "${dir}/"
    MODEL="${dir}/model.tla" EDITS="${edits}" python3 - <<'PY'
import os
path = os.environ["MODEL"]
text = open(path).read()
edits = [block.strip("\n").split("\n") for block in open(os.environ["EDITS"]).read().split("\n--\n")]
assert edits, "no edits"
for edit in edits:
    assert len(edit) == 3, f"an edit is three lines (arm, old, new): {edit}"
    arm, old, new = edit[0], edit[1].replace("\\n", "\n"), edit[2].replace("\\n", "\n")
    # An arm with inputs is defined `Arm(...) ==`, one without `Arm ==`.
    heads = [head for head in ("\n" + arm + "(", "\n" + arm + " ==") if head in text]
    assert len(heads) == 1 and text.count(heads[0]) == 1, f"expected one {arm} definition, found {heads}"
    start = text.index(heads[0]) + 1
    end = text.index("\n\n", start)
    block = text[start:end]
    count = block.count(old)
    assert count == 1, f"expected one {old!r} in {arm}, found {count}"
    text = text[:start] + block.replace(old, new) + text[end:]
open(path, "w").write(text)
PY
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${violation}" ""
    local status=0
    (cd "${dir}" && run_tlc "mutant-${name}" "${cfg}" "${tlc_args[@]+"${tlc_args[@]}"}") || status=$?
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: Invariant ${violation} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${violation} (tlc exit ${status})" >&2
      exit 1
    fi
    local depth
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "mutant ${name} refused by ${violation} in ${depth} states"
  }
  tlc_args=("$@")

  # usage: frame_update <arm> <variable> <value>
  # Prints an edit that replaces the arm's one UNCHANGED frame, read from the
  # generated model so a renamed frame cannot silently weaken the mutant, by
  # an update of <variable> to <value> and the rest of the frame.
  frame_update() {
    MODEL="${spec_dir}/model.tla" ARM="$1" VARIABLE="$2" VALUE="$3" python3 - <<'PY'
import os, re
text = open(os.environ["MODEL"]).read()
arm, variable, value = os.environ["ARM"], os.environ["VARIABLE"], os.environ["VALUE"]
heads = [head for head in ("\n" + arm + "(", "\n" + arm + " ==") if head in text]
assert len(heads) == 1 and text.count(heads[0]) == 1, f"expected one {arm} definition, found {heads}"
start = text.index(heads[0]) + 1
end = text.index("\n\n", start)
frames = re.findall(r"UnchangedFrame_[0-9a-f]+", text[start:end])
assert len(frames) == 1, f"expected one frame in {arm}, found {frames}"
match = re.search(r"\n" + frames[0] + r" == UNCHANGED << (.*) >>\n", text)
assert match, f"no definition of {frames[0]}"
names = [name.strip() for name in match.group(1).split(",")]
assert variable in names, f"{variable} is not in {arm}'s frame {names}"
kept = ", ".join(name for name in names if name != variable)
print(arm)
print(f"/\\ {frames[0]}")
print(f"/\\ {variable}' = {value}\\n    /\\ UNCHANGED << {kept} >>")
PY
  }

  edits="${work_dir}/edits"

  # An approval with one attestation guard dropped: no evidence, another
  # subject digest, the requester as decider, another approver id; and no
  # presentation (the guard that the decision was observed at or after a
  # presentation, which is also its presence check).
  for mutant in "no_evidence|(arg_evidence_digest # None)" \
    "stale_subject|(digest = subject_digest)" \
    "self_approval|(decider # requester)" \
    "other_approver_id|(arg_approver_id = approver_id)"; do
    printf 'DecideApproved\n/\\ %s\n/\\ TRUE\n' "${mutant#*|}" > "${edits}"
    mutate "approve_${mutant%%|*}" AuditApprovalIsAttested "${edits}"
  done
  cat > "${edits}" <<'EOF'
DecideApproved
/\ (IF ((first_presented_to_approver_at_ms # None) /\ ((IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN first_presented_to_approver_at_ms["value"] ELSE None) <= observed_at_ms)) THEN TRUE ELSE ((counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # None) /\ ((IF "value" \in DOMAIN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) THEN counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None) <= observed_at_ms)))
/\ TRUE
EOF
  mutate approve_no_presentation AuditApprovalIsAttested "${edits}"

  cat > "${edits}" <<'EOF'
DecideRejected
/\ eligible
/\ TRUE
EOF
  mutate reject_ineligible AuditRejectionIsAttested "${edits}"

  cat > "${edits}" <<'EOF'
RecordExecuted
/\ (arg_request_digest = request_digest)
/\ TRUE
EOF
  mutate executed_another_request AuditExecutedOnlyFromApprovedWithHeldBinding "${edits}"

  cat > "${edits}" <<'EOF'
RecordExecutedRefusedNotApprovedOpen
/\ phase' = "Open"
/\ phase' = "Executed"
EOF
  mutate executed_from_open AuditExecutedOnlyFromApprovedWithHeldBinding "${edits}"

  cat > "${edits}" <<'EOF'
ExpireApprovedNotDue
/\ phase' = "Approved"
/\ phase' = "Expired"
EOF
  mutate approved_expires_early AuditExpiryOnlyAtTheDeadline "${edits}"

  cat > "${edits}" <<'EOF'
ExpireApprovedDue
/\ ~(permit_issued)
/\ TRUE
EOF
  mutate expires_with_permit AuditApprovedExpiresOnlyWithoutPermit "${edits}"

  cat > "${edits}" <<'EOF'
WithdrawRefusedNotOpenApproved
/\ phase' = "Approved"
/\ phase' = "Withdrawn"
EOF
  mutate withdraw_after_decision AuditWithdrawOnlyOpenByRequesterOrHost "${edits}"

  cat > "${edits}" <<'EOF'
ExpireSettledExpired
/\ phase' = "Expired"
/\ phase' = "Open"
EOF
  mutate expired_reopens AuditTerminalsLatch "${edits}"

  cat > "${edits}" <<'EOF'
DecideRejected
/\ notice' = owed_if_due(notice)
/\ notice' = notice
EOF
  mutate rejection_owes_nothing AuditNoticeOwedOnceAtTheEnd "${edits}"

  frame_update HoldConflictOpen deadline_at_ms arg_deadline_at_ms > "${edits}"
  mutate conflict_overwrites_deadline AuditSealedFieldsNeverChange "${edits}"

  cat > "${edits}" <<'EOF'
AuthorizeExecution
/\ (now_ms < deadline_at_ms)
/\ TRUE
EOF
  mutate authorize_at_deadline AuditNoPermitAtOrAfterDeadline "${edits}"

  cat > "${edits}" <<'EOF'
ReleaseExecution
/\ permit_issued' = FALSE
/\ permit_issued' = TRUE
EOF
  mutate release_keeps_permit AuditReleaseClearsPermit "${edits}"

  frame_update ExpireApprovedSettlementOwed permit_issued FALSE > "${edits}"
  mutate deadline_drops_permit AuditCommittedIsSettleable "${edits}"

  # A decision that keeps the presentation check and drops the order: each
  # presentation time compares as at or before any observed time.
  for arm in DecideApproved DecideRejected; do
    cat > "${edits}" <<EOF
${arm}
first_presented_to_approver_at_ms["value"] ELSE None) <= observed_at_ms)
first_presented_to_approver_at_ms["value"] ELSE None) >= 0)
--
${arm}
counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None) <= observed_at_ms)
counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest)["value"] ELSE None) >= 0)
EOF
    case "${arm}" in
      DecideApproved) name=approve_before_presentation ;;
      *) name=reject_before_presentation ;;
    esac
    mutate "${name}" AuditDecisionFollowsPresentation "${edits}"
  done

  cat > "${edits}" <<'EOF'
DecideRefusedDecidedBeforePresentation
(observed_at_ms < (IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN
(observed_at_ms <= (IF "value" \in DOMAIN first_presented_to_approver_at_ms THEN
EOF
  mutate refuse_at_the_presentation AuditDecisionFollowsPresentation "${edits}"

  cat > "${edits}" <<'EOF'
PresentToApprover
earliest_presentation(first_presented_to_approver_at_ms, Some(presented_at_ms))
Some(presented_at_ms)
EOF
  mutate first_presentation_overwritten AuditFirstPresentationIsTheEarliest "${edits}"

  # A presentation to any audience recorded as the approver's: the audit
  # reads the audience from the input, not from the arm that fired.
  cat > "${edits}" <<'EOF'
PresentToApprover
/\ (audience = approver_id)
/\ TRUE
EOF
  mutate present_to_another_audience AuditFirstPresentationIsTheEarliest "${edits}"

  # A summary whose link served another rendering, counted complete: the
  # audit reads the link's served digest from the input, never from the arm
  # that fired.
  cat > "${edits}" <<'EOF'
PresentToApprover
/\ presentation_complete(complete, link_served_digest, subject_digest)
/\ (complete \/ link_served_digest # None)
EOF
  mutate link_to_another_rendering_counted_complete AuditFirstPresentationIsTheEarliest "${edits}"

  # A presentation at 0, no reading, recorded as the first presentation.
  cat > "${edits}" <<'EOF'
PresentToApprover
/\ (presented_at_ms # 0)
/\ TRUE
EOF
  mutate present_untimed first_presentation_is_a_reading "${edits}"

  # A decision accepted on a carried presentation at 0.
  cat > "${edits}" <<'EOF'
DecideApproved
/\ (counted_carried_presentation(carried_presentation_at_ms, carried_audience, carried_digest, carried_complete, carried_link_served_digest, approver_id, subject_digest) # Some(0))
/\ TRUE
EOF
  mutate decide_carries_untimed AuditDecisionFollowsPresentation "${edits}"

  # A carried presentation counted whatever its audience, subject and
  # completeness: the audit reads the carried presentation's facts from
  # the input, never from the arm that fired.
  cat > "${edits}" <<'EOF'
counted_carried_presentation
(IF ((audience = Some(arg_approver_id)) /\ (digest = Some(arg_subject_digest)) /\ presentation_complete(complete, link_served_digest, arg_subject_digest)) THEN presented_at_ms ELSE None)
presented_at_ms
EOF
  mutate carried_counted_whatever_its_facts AuditDecisionFollowsPresentation "${edits}"

  # An authorization that ignores the host's answer for the approver.
  cat > "${edits}" <<'EOF'
AuthorizeExecution
/\ approver_current
/\ TRUE
EOF
  mutate authorize_ignores_approver AuditPermitOnlyForCurrentApprover "${edits}"

  # A refusal for an approver no longer current that drops the outstanding
  # permit, and one that keeps the decision approved.
  frame_update AuthorizeExecutionRefusedRevokedSettlementOwed permit_issued FALSE > "${edits}"
  mutate revoked_drops_permit AuditPermitOnlyForCurrentApprover "${edits}"

  cat > "${edits}" <<'EOF'
AuthorizeExecutionRefusedApproverRevoked
/\ phase' = "ExecutionRefused"
/\ phase' = "Approved"
EOF
  mutate revoked_keeps_approval AuditPermitOnlyForCurrentApprover "${edits}"

  # A cleanup opened with no permit outstanding.
  cat > "${edits}" <<'EOF'
OweCleanup
/\ permit_issued
/\ TRUE
EOF
  mutate owe_cleanup_without_permit AuditCleanupOwedUnderPermit "${edits}"

  # A cleanup settled before the decision ended, an execution record and an
  # expiry that drop an owed cleanup, and (from a bound of 7: opening,
  # ending and settling a cleanup take six steps) a settled cleanup that a
  # second settlement reopens.
  frame_update SettleCleanupRefusedNotEndedApproved cleanup '"Settled"' > "${edits}"
  mutate cleanup_settled_before_the_end AuditCleanupSettledAfterTheEnd "${edits}"

  frame_update RecordExecuted cleanup '"NotOwed"' > "${edits}"
  mutate execution_drops_cleanup AuditCleanupSettledAfterTheEnd "${edits}"

  frame_update ReleaseExecutionAtDeadline cleanup '"NotOwed"' > "${edits}"
  mutate expiry_drops_cleanup AuditCleanupSettledAfterTheEnd "${edits}"

  if (( max_steps >= 7 )); then
    frame_update SettleCleanupRefusedNotOwedExecuted cleanup \
      '(IF cleanup = "Settled" THEN "Owed" ELSE cleanup)' > "${edits}"
    mutate settled_cleanup_reopens AuditCleanupSettledAfterTheEnd "${edits}"
  fi

  # Another reply that overwrites the settled one, and a reply settled
  # before the execution.
  frame_update SettleReplyRefusedOther reply_digest 'Some(digest)' > "${edits}"
  mutate second_reply_overwrites AuditReplySettledOnce "${edits}"

  frame_update SettleReplyRefusedNotExecutedApproved reply_digest 'Some(digest)' > "${edits}"
  mutate reply_before_execution AuditReplySettledOnce "${edits}"

  # Cover both a missing choice and overlaps with the correct choice.
  cat > "${edits}" <<'EOF'
PlanInspectReceipt
/\ permit_issued
/\ FALSE
EOF
  mutate plan_skips_inspection AuditPlanMatchesDecision "${edits}"

  cat > "${edits}" <<'EOF'
PlanSeekAuthorization
/\ ~(permit_issued)
/\ TRUE
EOF
  mutate plan_authorizes_outstanding AuditPlanMatchesDecision "${edits}"

  cat > "${edits}" <<'EOF'
PlanDeliverNoticeRejected
/\ (notice = "Owed")
/\ TRUE
EOF
  mutate plan_delivers_unowed AuditPlanMatchesDecision "${edits}"

  cat > "${edits}" <<'EOF'
PlanIdleWithdrawn
/\ (notice # "Owed")
/\ TRUE
EOF
  mutate plan_idle_with_notice AuditPlanMatchesDecision "${edits}"

  frame_update PlanInspectReceipt permit_issued FALSE > "${edits}"
  mutate plan_clears_permit AuditPlanIsReadOnly "${edits}"

  frame_update AwaitExecutionReceipt permit_issued FALSE > "${edits}"
  mutate unreadable_releases_permit AuditUnknownReceiptPreservesDecision "${edits}"

  cat > "${edits}" <<'EOF'
AwaitExecutionReceipt
/\ phase' = "Approved"
/\ phase' = (IF deadline_at_ms <= now_ms THEN "Expired" ELSE "Approved")
EOF
  mutate unreadable_expires_permit AuditUnknownReceiptPreservesDecision "${edits}"

  cat > "${edits}" <<'EOF'
ReleaseExecution
/\ (arg_operation_id = operation_id)
/\ TRUE
EOF
  mutate absence_of_another_operation AuditUnknownReceiptPreservesDecision "${edits}"

  cat > "${edits}" <<'EOF'
AwaitExecutionReceipt
/\ permit_issued
/\ FALSE
EOF
  mutate unreadable_cannot_wait AuditOutstandingPermitBlocksRetry "${edits}"

  cat > "${edits}" <<'EOF'
AuthorizeExecution
/\ ~(permit_issued)
/\ TRUE
EOF
  mutate authorize_while_outstanding AuditOutstandingPermitBlocksRetry "${edits}"
fi
if [[ "${part}" == "all" ]]; then
  echo "durable decision audit passed at model_step_count <= ${max_steps}"
else
  echo "durable decision audit ${part} part passed at model_step_count <= ${max_steps}"
fi
