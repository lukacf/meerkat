#!/usr/bin/env bash
# Bounded TLC audit of one work order's lifecycle over the generated
# WorkOrderLifecycleMachine model: who may offer, accept, decline, withdraw,
# replace, close and sever an order, at which version and in which phase; on
# which facts an offer is admitted, an offer runs out, a holder lapses and a
# holder whose seat ended is severed; and what a read is told.
#
# usage: work_order_lifecycle_audit.sh <max-steps> [--part K/N] [--mutants] [extra tlc args...]
#
# --part K/N runs part K of N: the witnesses are cut into N parts by their
# position in the one list below, so each is in exactly one part, and part 1
# also runs the whole-space run (the canonical TLC lane runs the parts in
# shards of their own); without --part every run. The seeded defects
# (--mutants) run with the whole audit only.
#
# Derives the TLC config from the generated ci.cfg next to this script (every
# generated constant and invariant, unchanged), then adds the audit's step
# bound and its twenty-two invariants and checks them over the whole bounded
# space (safety). It then reruns the space once per reachability witness,
# with that witness's negation as an extra invariant, and requires TLC to
# report exactly that violation, so no property holds because nothing
# happens. The witnesses reach:
#   - each phase an order ends in, by each way it gets there: offered,
#     accepted, declined, withdrawn, superseded; expired at an accept, at a
#     decline, at a withdrawal and by a commit's report; closed by its holder
#     and by the other side of an exchange; handed over; lapsed at a closure
#     (which is refused), at a sever and by a commit's report; severed for
#     the offerer and for an operator the host marked; severed by the host
#     for its withdrawal of an exchange, from offered and from accepted;
#     severed by the other side, as the acceptor of a sending half, for its
#     holder's ended seat; severed across a pair, by the other side as the
#     offerer of a receiving half, for the holder's seat the host knows ended;
#     asked to be taken back by its offerer and withdrawn by the other side
#     honouring that, each before and at the offer's stated time; accepted,
#     declined and severed by the host while a request stands;
#   - each refusal: actor_required, order_not_found, not_intended_acceptor,
#     not_offerer, stale_order_version, order_state_mismatch (a wrong phase,
#     an ended order, a live holder), authority_not_live (a standing that
#     changed, and a host that cannot tell whether a seat ended),
#     authority_fence_unsupported, counterpart_decides, custody_stays_local,
#     and the host's sever of an order its exchange does not carry
#     (order_not_found) and of an order that has ended, a severed one
#     included, and the other side's sever of a half that is not accepted;
#     a second request to take an offer back (counterpart_decides), the
#     other side's withdraw of a half decided first (order_state_mismatch)
#     and of a half nobody asked to take back (not_offerer)
#     (offer_expired and
#     the mismatch of a lapsed holder's closure are the refusals of the
#     expiry and the lapse above);
#   - each input that is no input of the lifecycle (an offer to itself, an
#     offer already past its time, an offer on an existing order, an expiry
#     before the time, a lapse of a holder that holds, a hand-over to a
#     successor the holder did not offer, an offer by the other side of an
#     exchange to the other side of an exchange, a host's sever that is not
#     the host's withdrawal);
#   - each fact the machine asks for (the offerer's standing, the acceptor's
#     answers, the acceptor's standing, a counterpart offerer's standing at
#     the accept, the subject, the holder's seat end, the asker's standing,
#     the item's own preconditions);
#   - each standing a read gives beside the current one.
# With --mutants it seeds thirty-eight defects, each one line of one generated
# arm or helper in a copy of the generated model, and requires TLC to refuse
# each with the property it targets. TLC reports only the first violated
# invariant of a state, and one defect can break different properties in
# different states of the same depth, so each mutant run checks the
# generated invariants and only the one audit property its defect targets,
# listed first (three defects target a generated invariant and check no audit
# property):
#   - accept_by_another_party: AcceptAssignHeld admits any bound actor
#     (AuditAcceptedOnlyByTheAcceptor);
#   - sever_while_the_seat_stands: SeverSeatEnded fires on a seat that stands
#     (AuditSeveredOnlyOnAKnownSeatEnd);
#   - sever_where_the_host_cannot_tell: SeverSeatEnded fires where the host
#     cannot tell (AuditSeveredOnlyOnAKnownSeatEnd);
#   - write_at_a_stale_version: Withdraw ignores the version
#     (AuditMovedOnlyAtTheVersionRead);
#   - act_on_an_ended_order: Decline fires on a declined order too
#     (AuditEndedOrdersNeverMove);
#   - operator_act_without_the_mark: SeverSeatEnded admits any bound actor
#     (AuditEndedOnlyByTheOffererOrAMarkedPrincipal);
#   - mark_counts_on_any_actor: is_operator ignores the actor's kind
#     (AuditEndedOnlyByTheOffererOrAMarkedPrincipal);
#   - mark_counts_for_a_party: is_operator ignores the actor's relation, so
#     a marked acceptor ends the order it holds
#     (AuditEndedOnlyByTheOffererOrAMarkedPrincipal);
#   - lapse_of_a_holder_that_holds: SeverLapsedClaimEnded ignores the hold
#     (AuditLapsedOnlyWhereTheHolderLostTheSubject);
#   - close_by_a_holder_that_lost_the_subject: CloseHeldCompleted ignores
#     the hold
#     (AuditClosedOnlyByAHolderThatHolds);
#   - hand_over_to_another_successor: HandOver ignores who offered the
#     successor (AuditHandedOverOnlyToTheHoldersSuccessor);
#   - decision_at_the_stated_instant: offer_stands holds at the stated
#     instant (AuditNoDecisionAtOrAfterTheStatedTime);
#   - expiry_before_the_stated_time: ExpireDue ignores the clock
#     (AuditExpiredOnlyAtOrAfterTheStatedTime);
#   - accept_without_the_acceptors_standing: AcceptAssignHeld ignores the
#     acceptor's standing (AuditMovedOnlyOnThePinnedAnswer);
#   - offer_by_an_offerer_that_lost_its_seat: OfferToPrincipal ignores the
#     offerer's standing (AuditOfferedOnlyByABoundOffererThatStands);
#   - offer_to_a_member_without_its_apply: OfferToAppliedMember admits any
#     answer about the apply (AuditOfferedOnlyOnTheAcceptorsAnswers);
#   - close_on_a_standing_that_was_not_asked: CloseHeldCompleted fires while the
#     holder's standing was not asked (AuditMovedOnlyOnFactsThatWereAsked);
#   - offer_before_the_offerers_own_checks: OfferToPrincipal fires while
#     the offerer's own checks were not asked
#     (AuditMovedOnlyOnFactsThatWereAsked);
#   - accept_before_the_items_own_preconditions: AcceptAssignUnheld fires
#     while the item's own preconditions were not asked
#     (AuditMovedOnlyOnFactsThatWereAsked);
#   - close_before_the_items_own_preconditions: CloseUnheldCompleted fires
#     while the item's own preconditions were not asked
#     (AuditMovedOnlyOnFactsThatWereAsked);
#   - transfer_from_the_other_side_of_an_exchange: AcceptTransferHeld admits
#     an offerer on the other side
#     (AuditTransferAcceptedOnlyInThisGraph);
#   - withdraw_of_an_offer_the_other_side_decides: Withdraw ignores the
#     acceptor's kind (generated invariant
#     counterpart_offer_ends_only_by_its_decision);
#   - sever_of_a_holder_without_a_seat: SeverSeatEnded admits a holder that
#     is no member (generated invariant
#     severed_holder_had_a_seat_or_the_order_is_a_half);
#   - release_asked_across_a_pair: SeverSeatEnded, which releases the
#     holder's claim, serves the other side asking as the order's offerer
#     (AuditTheOtherSideSeversTheOrderAlone);
#   - order_only_sever_in_the_holders_graph: SeverSeatEndedAcross, which ends
#     the order alone, serves an offerer of the holder's own graph
#     (AuditTheOtherSideSeversTheOrderAlone);
#   - host_sever_with_a_party_bound: HostSeverOffered ignores the bound actor
#     (AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf);
#   - host_sever_for_another_cause: HostSeverAccepted ignores the cause
#     (AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf);
#   - host_sever_of_an_order_of_another_exchange: HostSeverOffered ignores
#     whether the withdrawn exchange carries the order
#     (AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf);
#   - host_sever_of_an_order_of_this_graph_alone: HostSeverAccepted admits
#     an order with no party on the other side
#     (AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf);
#   - host_sever_of_an_ended_order: HostSeverOffered fires on a declined
#     order too (AuditEndedOrdersNeverMove);
#   - sever_by_an_acceptor_of_this_graph: SeverMirrored admits an acceptor
#     that is not on the other side of an exchange
#     (AuditEndedOnlyByTheOffererOrAMarkedPrincipal);
#   - offer_with_no_party_of_this_graph: OfferToCounterpart admits an
#     offerer on the other side of an exchange (generated invariant
#     an_order_has_a_party_of_this_graph);
#   - take_back_of_an_order_decided_here: WithdrawRequestedAcross admits an
#     acceptor of this graph
#     (AuditARequestIsTheOfferersOnceAtTheVersionRead);
#   - a_second_request: WithdrawRequestedAcross fires where a request stands
#     (AuditARequestIsTheOfferersOnceAtTheVersionRead);
#   - a_request_at_a_stale_version: WithdrawRequestedAcross ignores the
#     version (AuditMovedOnlyAtTheVersionRead);
#   - a_request_that_ends_the_offer: WithdrawRequestedAcross ends the order
#     withdrawn (AuditAnOfferToTheOtherSideEndsOnlyThere);
#   - honour_without_a_request: WithdrawHonoured fires where nobody asked
#     (AuditMovedOnlyByItsParty);
#   - honour_forgets_the_request: WithdrawHonoured clears the request
#     (AuditARequestIsNeverTakenAway).
# An anchor this script expects but cannot find fails the run. Each TLC run
# is held to the canonical lane's per-run cap (tlc_run_cap.sh) and fails
# closed as TLC INCOMPLETE.
set -euo pipefail

usage="usage: work_order_lifecycle_audit.sh <max-steps> [--part K/N] [--mutants] [extra tlc args...]"
max_steps="${1:?${usage}}"
shift
part=""
part_index=1
part_count=1
run_mutants=false
while [[ "${1:-}" == "--part" || "${1:-}" == "--mutants" ]]; do
  if [[ "$1" == "--part" ]]; then
    if [[ -z "${2:-}" ]]; then
      echo "error: --part needs a value K/N (part K of N)" >&2
      echo "${usage}" >&2
      exit 2
    fi
    part="$2"
    shift 2
  else
    run_mutants=true
    shift
  fi
done
if [[ -n "${part}" ]]; then
  if ! [[ "${part}" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] \
    || (( BASH_REMATCH[1] > BASH_REMATCH[2] )); then
    echo "error: unknown part '${part}': expected K/N with 1 <= K <= N" >&2
    echo "${usage}" >&2
    exit 2
  fi
  part_index="${BASH_REMATCH[1]}"
  part_count="${BASH_REMATCH[2]}"
fi
if [[ "${run_mutants}" == "true" && -n "${part}" ]]; then
  echo "error: --mutants runs with the whole audit, not with --part ${part}" >&2
  exit 2
fi
if ! [[ "${max_steps}" =~ ^[0-9]+$ ]] || (( max_steps < 4 )); then
  echo "error: max-steps must be an integer >= 4 (the deepest witness takes 4 machine steps)" >&2
  exit 2
fi

spec_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ci_cfg="${spec_dir}/ci.cfg"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/work-order-lifecycle-audit.XXXXXX")"
# An interrupted or killed run ends its TLC child too (tlc_run_cap.sh).
trap 'if declare -F tlc_run_cap_reap >/dev/null; then tlc_run_cap_reap; fi; rm -rf "${work_dir}"' EXIT

# The audit composes every arm that moves the order, and the answering arms
# its witnesses reach. Each must be defined exactly once in the generated
# model and named by the audit, and the model must have no moving arm the
# audit does not compose.
MODEL="${spec_dir}/model.tla" AUDIT="${spec_dir}/work_order_lifecycle_audit.tla" python3 - <<'PY'
import os
import re

model = open(os.environ["MODEL"]).read()
audit = open(os.environ["AUDIT"]).read()
moving = [
    "OfferToPrincipal", "OfferToAppliedMember", "OfferToUndeclaredMember", "OfferToCounterpart",
    "AcceptOfferExpired", "AcceptMirrored", "AcceptAssignHeld", "AcceptTransferHeld",
    "AcceptAssignUnheld", "AcceptTransferUnheld",
    "DeclineOfferExpired", "Decline",
    "WithdrawOfferExpired", "Withdraw",
    "Supersede",
    "CloseMirrored", "CloseLapsedItemEnded", "CloseLapsedClaimEnded",
    "CloseUnheldCompleted", "CloseUnheldFailed", "CloseUnheldCancelled",
    "CloseHeldCompleted", "CloseHeldFailed", "CloseHeldCancelled",
    "HandOver",
    "HostSeverOffered", "HostSeverAccepted", "SeverMirrored",
    "ExpireDue",
    "LapseItemEnded", "LapseClaimEnded",
    "SeverLapsedItemEnded", "SeverLapsedClaimEnded", "SeverSeatEnded",
    "SeverSeatEndedAcross",
    "WithdrawRequestedAcross", "WithdrawHonoured",
]
answering = [
    "OfferUnbound", "OfferTimeAlreadyOut", "OfferNoPartyOfThisGraph", "OfferToItself",
    "OfferNeedsOffererStanding",
    "OfferNeedsMemberAnswers", "OfferNeedsExchangeAnswer", "OfferOffererFenceUnsupported",
    "OfferAcceptorFenceUnsupported", "OfferOffererNoHost", "OfferOffererNotLive",
    "OfferAcceptorNoHost", "OfferMemberNotSeated", "OfferMemberNotApplied",
    "OfferMemberAppliedElsewhere", "OfferMemberUndeclaredFromExchange",
    "OfferExchangeNotDeclared", "OfferOnExistingOrderOffered",
    "OfferNeedsItemPreconditions", "AcceptNeedsItemPreconditions",
    "CloseNeedsItemPreconditions",
    "AcceptUnboundOffered", "AcceptUnboundAbsent", "AcceptNoPartyOffered", "AcceptNoOrder",
    "AcceptNotAcceptorOffered", "AcceptStaleOffered", "AcceptWrongStateAccepted",
    "AcceptWrongStateDeclined", "AcceptWrongStateClosed", "AcceptWrongStateSevered",
    "AcceptFenceUnsupported", "AcceptNoHost", "AcceptAcceptorNotLive", "AcceptOffererNotLive",
    "AcceptNeedsAcceptorStanding", "AcceptNeedsOffererStanding",
    "AcceptTransferAcrossExchange",
    "WithdrawNotOffererOffered", "WithdrawCounterpartDecides",
    "ExpireNotDue",
    "CloseNeedsSubject",
    "HandOverNotFromHolder",
    "LapseHolderStillHolds",
    "SeverUnboundAccepted", "SeverNoPartyAccepted", "SeverNotOffererAccepted",
    "SeverStaleAccepted", "SeverCounterpartDecides", "SeverNeedsSubject",
    "SeverLiveHolderWithoutSeat", "SeverSeatStands", "SeverCannotTell",
    "SeverFenceUnsupported", "SeverNoHost", "SeverAskerNotLive", "SeverNeedsSeatEnd",
    "SeverNeedsAskerStanding", "SeverWrongStateDeclined", "SeverWrongStateClosed",
    "SeverWrongStateLapsed", "SeverWrongStateSevered",
    "ClassifyStandingOfferRanOut", "ClassifyStandingItemEnded", "ClassifyStandingHolderLapsed",
    "ClassifyStandingOffered", "ClassifyStandingHeld",
    "HostSeverNoOrder",
    "HostSeverOfAnotherExchangeOffered", "HostSeverOfAnotherExchangeAccepted",
    "HostSeverOfNoHalfOffered", "HostSeverOfNoHalfAccepted",
    "HostSeverEndedDeclined", "HostSeverEndedClosed", "HostSeverEndedSevered",
    "HostSeverWithoutTheHostsOriginOffered", "HostSeverWithoutTheHostsOriginAccepted",
    "HostSeverWithAPartyBoundOffered", "HostSeverWithAPartyBoundAccepted",
    "HostSeverForAnotherCauseOffered", "HostSeverForAnotherCauseAccepted",
    "SeverMirroredNeedsAskerStanding", "SeverMirroredNoHost", "SeverMirroredAskerNotLive",
    "SeverMirroredFenceUnsupported",
    "SeverMirroredStaleOffered", "SeverMirroredStaleAccepted", "SeverMirroredStaleSevered",
    "SeverMirroredWrongStateOffered", "SeverMirroredWrongStateDeclined",
    "SeverMirroredWrongStateClosed", "SeverMirroredWrongStateSevered",
    "WithdrawHonouredStaleOffered", "WithdrawHonouredWrongStateAccepted",
    "WithdrawHonouredWrongStateWithdrawn",
]
for arm in moving + answering:
    count = model.count("\n" + arm + "(")
    assert count == 1, f"expected one {arm} definition in model.tla, found {count}"
    assert re.search(r"[ (/]" + arm + r"\(", audit), f"the audit does not compose {arm}"

# Every generated arm that changes the version moves the order.
moves_in_model = set()
for match in re.finditer(r"\n([A-Z][A-Za-z]*)\(([^\n]*)\) ==\n((?:    [^\n]*\n)+)", model):
    if "version' = " in match.group(3):
        moves_in_model.add(match.group(1))
assert moves_in_model == set(moving), (
    f"the audit composes the moving arms {sorted(moving)}, "
    f"model.tla has {sorted(moves_in_model)}"
)

declared = [line for line in model.split("\n") if line.startswith("VARIABLES ")]
assert len(declared) == 1, "VARIABLES line not found in model.tla"
variables = sorted(name.strip() for name in declared[0][len("VARIABLES "):].split(","))
expected = sorted(["phase", "model_step_count", "version", "offer_expires_at_utc_ms",
                   "offerer_kind", "acceptor_kind", "take_back_requested"])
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
  AuditAcceptedOnlyByTheAcceptor
  AuditMovedOnlyByItsParty
  AuditEndedOnlyByTheOffererOrAMarkedPrincipal
  AuditMovedOnlyAtTheVersionRead
  AuditEndedOrdersNeverMove
  AuditSeveredOnlyOnAKnownSeatEnd
  AuditTheOtherSideSeversTheOrderAlone
  AuditSeveredOnlyAMemberThatStillHolds
  AuditLapsedOnlyWhereTheHolderLostTheSubject
  AuditClosedOnlyByAHolderThatHolds
  AuditHandedOverOnlyToTheHoldersSuccessor
  AuditExpiredOnlyAtOrAfterTheStatedTime
  AuditNoDecisionAtOrAfterTheStatedTime
  AuditMovedOnlyOnThePinnedAnswer
  AuditOfferedOnlyByABoundOffererThatStands
  AuditOfferedOnlyOnTheAcceptorsAnswers
  AuditMovedOnlyOnFactsThatWereAsked
  AuditTransferAcceptedOnlyInThisGraph
  AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf
  AuditARequestIsTheOfferersOnceAtTheVersionRead
  AuditAnOfferToTheOtherSideEndsOnlyThere
  AuditARequestIsNeverTakenAway
)

# usage: write_cfg <file> <only property, "" for all, "-" for none> <extra invariant lines>
# With an only property, the run checks that audit invariant alone, listed
# first, beside every generated invariant; with "-" it checks the generated
# invariants and no audit one; without one, it checks every audit invariant.
write_cfg() {
  local cfg="$1" only="$2" extra="$3"
  cp "${ci_cfg}" "${cfg}"
  replace_exact_line "SPECIFICATION Spec" "SPECIFICATION AuditSpec" "${cfg}"
  replace_exact_line "CONSTANTS" "CONSTANTS
  AuditMaxSteps = ${max_steps}" "${cfg}"
  local listed="" name
  if [[ -z "${only}" ]]; then
    for name in "${audit_invariants[@]}"; do
      listed+="${listed:+
}  ${name}"
    done
  elif [[ "${only}" == "-" ]]; then
    listed=""
  elif [[ " ${audit_invariants[*]} " == *" ${only} "* ]]; then
    listed="  ${only}"
  else
    echo "error: unknown audit property ${only}" >&2
    exit 1
  fi
  local invariants_line="INVARIANTS"
  if [[ -n "${listed}${extra}" ]]; then
    invariants_line+="
${listed}${extra}"
  fi
  replace_exact_line "INVARIANTS" "${invariants_line}" "${cfg}"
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
workers="${TLC_WORKERS:-auto}"
# shellcheck source=../meerkat_machine/tlc_run_cap.sh
source "${spec_dir}/../meerkat_machine/tlc_run_cap.sh"

# The scratch spec directory: the generated model and this audit.
model_dir="${work_dir}/specs"
mkdir -p "${model_dir}"
cp "${spec_dir}/model.tla" "${spec_dir}/work_order_lifecycle_audit.tla" "${model_dir}/"

# usage: run_tlc <name> <cfg> <dir> [extra tlc args...]; leaves the log at
# ${work_dir}/<name>.log
run_tlc() {
  local name="$1" cfg="$2" dir="$3"
  shift 3
  tlc_status=0
  # Witness and mutant runs end in a violation by design: -noGenerateSpecTE
  # keeps TLC from writing trace-exploration files next to the specs.
  tlc_run_capped work_order_lifecycle_audit "${name}" "${work_dir}/${name}.log" \
    -workers "${workers}" -metadir "${work_dir}/${name}-states" -noGenerateSpecTE \
    -config "${cfg}" "$@" "${dir}/work_order_lifecycle_audit.tla" || tlc_status=$?
}

extra_tlc_args=("$@")

# The one list of witnesses. --part K/N cuts it into N parts by position, so
# a witness is in exactly one part, and runs part K; part 1 also runs the
# whole-space run before its witnesses. Without --part every run.
witnesses=(Offered Accepted Declined Withdrawn Superseded ExpiredAtAnAccept \
  ExpiredAtADecline ExpiredAtAWithdrawal ExpiredByReport ClosedByItsHolder \
  ClosedByTheOtherSide HandedOver LapsedAtAClosure LapsedAtASever LapsedByReport \
  SeveredByTheOfferer SeveredByAnOperator SeveredAcrossAPair \
  SeveredByTheHostFromOffered SeveredByTheHostFromAccepted SeveredByTheOtherSide \
  AskedToTakeBack AskedToTakeBackPastTheStatedTime WithdrawnByTheOtherSide \
  WithdrawnByTheOtherSidePastTheStatedTime AcceptedAfterARequest DeclinedAfterARequest \
  SeveredByTheHostAfterARequest RefusedASecondRequest \
  RefusedTheOtherSidesWithdrawOfADecidedHalf RefusedAnUnaskedWithdrawOfTheOtherSide \
  RefusedNoHalfOfTheExchange RefusedTheHostsSeverOfAnEndedOrder \
  RefusedTheOtherSidesSeverOfAHalfNotAccepted \
  InvalidNotTheHostsWithdrawal \
  RefusedActorRequired RefusedOrderNotFound RefusedNotIntendedAcceptor RefusedNotOfferer \
  RefusedStaleOrderVersion RefusedOrderStateMismatch RefusedByAnEndedOrder \
  RefusedALiveHolder RefusedWhereTheHostCannotTell RefusedAuthorityNotLive \
  RefusedAuthorityFenceUnsupported RefusedCounterpartDecides RefusedCustodyStaysLocal \
  InvalidOffererIsAcceptor InvalidOfferTimeAlreadyOut InvalidOrderAlreadyOffered \
  InvalidOfferStillStands InvalidHolderStillHolds InvalidSuccessorNotOfferedByHolder \
  InvalidNoPartyOfThisGraph \
  NeedsOffererStanding NeedsAcceptorAnswers NeedsAcceptorStanding \
  NeedsOffererStandingAtAccept NeedsSubjectHold NeedsHolderSeatEnd NeedsAskerStanding \
  NeedsItemPreconditions \
  StandsOfferExpiredUnobserved StandsHolderLapsedUnobserved StandsItemEndedUnobserved)
witness_count="${#witnesses[@]}"
if (( part_count > witness_count )); then
  echo "error: --part ${part} cuts ${witness_count} witnesses into ${part_count} parts, and a part would run none" >&2
  exit 2
fi
part_from=$(( (part_index - 1) * witness_count / part_count ))
part_to=$(( part_index * witness_count / part_count ))

if (( part_index == 1 )); then
  safety_cfg="${work_dir}/safety.cfg"
  write_cfg "${safety_cfg}" "" ""
  run_tlc safety "${safety_cfg}" "${model_dir}" "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  cat "${work_dir}/safety.log"
  if [[ "${tlc_status}" != "0" ]] \
    || ! grep -q "Model checking completed. No error has been found." "${work_dir}/safety.log"; then
    echo "error: work order lifecycle audit failed (tlc exit ${tlc_status}, bound ${max_steps})" >&2
    exit 1
  fi
  echo "work order lifecycle audit whole-space run passed"
fi

for witness in "${witnesses[@]:part_from:part_to - part_from}"; do
  cfg="${work_dir}/witness-${witness}.cfg"
  write_cfg "${cfg}" "" "
  NotAuditWitness${witness}"
  run_tlc "witness-${witness}" "${cfg}" "${model_dir}" "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
  log="${work_dir}/witness-${witness}.log"
  if ! grep -q "Error: Invariant NotAuditWitness${witness} is violated" "${log}"; then
    cat "${log}"
    echo "error: witness ${witness} is not reachable at bound ${max_steps} (tlc exit ${tlc_status})" >&2
    exit 1
  fi
  depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
  echo "witness ${witness} reached in ${depth} states"
done

if [[ "${run_mutants}" == "true" ]]; then
  # usage: mutate <name> <expected violation> <property or "-"> <edit>
  # Copies the specs; the edit "definition|old|new" replaces exactly one
  # <old> line of the named generated arm or helper with <new> in the copy
  # of the generated model. Then it checks the one property and requires TLC
  # to report the expected violation.
  mutate() {
    local name="$1" violation="$2" property="$3" edit="$4"
    local dir="${work_dir}/mutant-${name}"
    mkdir -p "${dir}"
    cp "${model_dir}"/*.tla "${dir}/"
    MODEL="${dir}/model.tla" EDIT="${edit}" python3 - <<'PY'
import os
path = os.environ["MODEL"]
definition, old, new = os.environ["EDIT"].split("|")
text = open(path).read()
heads = text.count("\n" + definition + "(")
assert heads == 1, f"expected one {definition} definition, found {heads}"
start = text.index("\n" + definition + "(") + 1
end = text.index("\n\n", start)
lines = text[start:end].split("\n")
hits = [i for i, line in enumerate(lines) if line == old]
assert len(hits) == 1, f"expected one line {old!r} in {definition}, found {len(hits)}"
lines[hits[0]] = new
text = text[:start] + "\n".join(lines) + text[end:]
open(path, "w").write(text)
PY
    local cfg="${work_dir}/mutant-${name}.cfg"
    write_cfg "${cfg}" "${property}" ""
    run_tlc "mutant-${name}" "${cfg}" "${dir}" "${extra_tlc_args[@]+"${extra_tlc_args[@]}"}"
    local log="${work_dir}/mutant-${name}.log"
    if ! grep -q "Error: ${violation} is violated" "${log}"; then
      cat "${log}"
      echo "error: mutant ${name} was not refused by ${violation} (tlc exit ${tlc_status})" >&2
      exit 1
    fi
    local depth
    depth="$(grep -cE '^State [0-9]+:' "${log}" || true)"
    echo "mutant ${name} refused by ${violation} in ${depth} states"
  }

  mutate accept_by_another_party "Invariant AuditAcceptedOnlyByTheAcceptor" \
    AuditAcceptedOnlyByTheAcceptor \
    'AcceptAssignHeld|    /\ (actor = "Acceptor")|    /\ (actor # "Unbound")'
  mutate sever_while_the_seat_stands "Invariant AuditSeveredOnlyOnAKnownSeatEnd" \
    AuditSeveredOnlyOnAKnownSeatEnd \
    'SeverSeatEnded|    /\ (holder_seat_end = "Ended")|    /\ (holder_seat_end = "Stands")'
  mutate sever_where_the_host_cannot_tell "Invariant AuditSeveredOnlyOnAKnownSeatEnd" \
    AuditSeveredOnlyOnAKnownSeatEnd \
    'SeverSeatEnded|    /\ (holder_seat_end = "Ended")|    /\ (holder_seat_end = "CannotTell")'
  mutate write_at_a_stale_version "Invariant AuditMovedOnlyAtTheVersionRead" \
    AuditMovedOnlyAtTheVersionRead \
    'Withdraw|    /\ (expected_version = version)|    /\ TRUE'
  mutate act_on_an_ended_order "Invariant AuditEndedOrdersNeverMove" \
    AuditEndedOrdersNeverMove \
    'Decline|    /\ phase = "Offered"|    /\ phase \in {"Offered", "Declined"}'
  mutate operator_act_without_the_mark "Invariant AuditEndedOnlyByTheOffererOrAMarkedPrincipal" \
    AuditEndedOnlyByTheOffererOrAMarkedPrincipal \
    'SeverSeatEnded|    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))|    /\ TRUE'
  mutate mark_counts_on_any_actor "Invariant AuditEndedOnlyByTheOffererOrAMarkedPrincipal" \
    AuditEndedOnlyByTheOffererOrAMarkedPrincipal \
    'is_operator|is_operator(actor, operator_mark, actor_kind) == ((actor = "Neither") /\ operator_mark /\ (actor_kind = "Principal"))|is_operator(actor, operator_mark, actor_kind) == ((actor = "Neither") /\ operator_mark)'
  mutate mark_counts_for_a_party "Invariant AuditEndedOnlyByTheOffererOrAMarkedPrincipal" \
    AuditEndedOnlyByTheOffererOrAMarkedPrincipal \
    'is_operator|is_operator(actor, operator_mark, actor_kind) == ((actor = "Neither") /\ operator_mark /\ (actor_kind = "Principal"))|is_operator(actor, operator_mark, actor_kind) == (operator_mark /\ (actor_kind = "Principal"))'
  mutate lapse_of_a_holder_that_holds "Invariant AuditLapsedOnlyWhereTheHolderLostTheSubject" \
    AuditLapsedOnlyWhereTheHolderLostTheSubject \
    'SeverLapsedClaimEnded|    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)|    /\ TRUE'
  mutate close_by_a_holder_that_lost_the_subject "Invariant AuditClosedOnlyByAHolderThatHolds" \
    AuditClosedOnlyByAHolderThatHolds \
    'CloseHeldCompleted|    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)|    /\ TRUE'
  mutate hand_over_to_another_successor "Invariant AuditHandedOverOnlyToTheHoldersSuccessor" \
    AuditHandedOverOnlyToTheHoldersSuccessor \
    'HandOver|    /\ successor_offered_by_holder|    /\ TRUE'
  mutate decision_at_the_stated_instant "Invariant AuditNoDecisionAtOrAfterTheStatedTime" \
    AuditNoDecisionAtOrAfterTheStatedTime \
    'offer_stands|offer_stands(expires_at_utc_ms, now_utc_ms) == (IF (expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))|offer_stands(expires_at_utc_ms, now_utc_ms) == (IF (expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms <= (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))'
  mutate expiry_before_the_stated_time "Invariant AuditExpiredOnlyAtOrAfterTheStatedTime" \
    AuditExpiredOnlyAtOrAfterTheStatedTime \
    'ExpireDue|    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)|    /\ (offer_expires_at_utc_ms # None)'
  mutate accept_without_the_acceptors_standing "Invariant AuditMovedOnlyOnThePinnedAnswer" \
    AuditMovedOnlyOnThePinnedAnswer \
    'AcceptAssignHeld|    /\ (IF (acceptor_kind = "Principal") THEN TRUE ELSE (acceptor_standing = "Pinned"))|    /\ TRUE'
  mutate offer_by_an_offerer_that_lost_its_seat "Invariant AuditOfferedOnlyByABoundOffererThatStands" \
    AuditOfferedOnlyByABoundOffererThatStands \
    'OfferToPrincipal|    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))|    /\ TRUE'
  mutate offer_to_a_member_without_its_apply "Invariant AuditOfferedOnlyOnTheAcceptorsAnswers" \
    AuditOfferedOnlyOnTheAcceptorsAnswers \
    'OfferToAppliedMember|    /\ (acceptor_apply = "AppliedToAnsweredSeat")|    /\ (acceptor_apply # "NotAsked")'
  mutate close_on_a_standing_that_was_not_asked "Invariant AuditMovedOnlyOnFactsThatWereAsked" \
    AuditMovedOnlyOnFactsThatWereAsked \
    'CloseHeldCompleted|    /\ (holder_standing = "Pinned")|    /\ (holder_standing \in {"Pinned", "NotAsked"})'
  # Each asking arm stays as it is: the defect lets the moving arm fire
  # beside it, before the shell has run its own checks of the item.
  mutate offer_before_the_offerers_own_checks "Invariant AuditMovedOnlyOnFactsThatWereAsked" \
    AuditMovedOnlyOnFactsThatWereAsked \
    'OfferToPrincipal|    /\ (item_preconditions # "NotAsked")|    /\ TRUE'
  mutate accept_before_the_items_own_preconditions \
    "Invariant AuditMovedOnlyOnFactsThatWereAsked" \
    AuditMovedOnlyOnFactsThatWereAsked \
    'AcceptAssignUnheld|    /\ (item_preconditions # "NotAsked")|    /\ TRUE'
  mutate close_before_the_items_own_preconditions \
    "Invariant AuditMovedOnlyOnFactsThatWereAsked" \
    AuditMovedOnlyOnFactsThatWereAsked \
    'CloseUnheldCompleted|    /\ (item_preconditions # "NotAsked")|    /\ TRUE'
  # The refusal arm stays as it is: the defect lets the moving arm fire
  # beside it, for an offerer on the other side of an exchange.
  mutate transfer_from_the_other_side_of_an_exchange \
    "Invariant AuditTransferAcceptedOnlyInThisGraph" \
    AuditTransferAcceptedOnlyInThisGraph \
    'AcceptTransferHeld|    /\ (offerer_kind # "Counterpart")|    /\ TRUE'

  # Two defects that a generated invariant refuses: the run checks no audit
  # property.
  mutate withdraw_of_an_offer_the_other_side_decides \
    "Invariant counterpart_offer_ends_only_by_its_decision" - \
    'Withdraw|    /\ (acceptor_kind # "Counterpart")|    /\ TRUE'
  mutate sever_of_a_holder_without_a_seat \
    "Invariant severed_holder_had_a_seat_or_the_order_is_a_half" - \
    'SeverSeatEnded|    /\ (acceptor_kind = "Member")|    /\ (acceptor_kind # "Counterpart")'
  # The arm that ends the order alone stays as it is: the first defect lets
  # the releasing arm fire beside it, the second lets the order-only arm
  # fire beside the releasing one.
  mutate release_asked_across_a_pair \
    "Invariant AuditTheOtherSideSeversTheOrderAlone" \
    AuditTheOtherSideSeversTheOrderAlone \
    'SeverSeatEnded|    /\ (IF (actor # "Offerer") THEN TRUE ELSE (offerer_kind # "Counterpart"))|    /\ TRUE'
  mutate order_only_sever_in_the_holders_graph \
    "Invariant AuditTheOtherSideSeversTheOrderAlone" \
    AuditTheOtherSideSeversTheOrderAlone \
    'SeverSeatEndedAcross|    /\ (offerer_kind = "Counterpart")|    /\ TRUE'
  # The arm that answers such an offer as no input stays as it is: the
  # defect lets the moving arm fire beside it.
  mutate offer_with_no_party_of_this_graph \
    "Invariant an_order_has_a_party_of_this_graph" - \
    'OfferToCounterpart|    /\ (arg_offerer_kind # "Counterpart")|    /\ TRUE'
  # The arms that answer the host's sever as no input, or as an order that
  # does not exist, stay as they are: each defect lets the moving arm fire
  # beside them.
  mutate host_sever_with_a_party_bound \
    "Invariant AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf" \
    AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf \
    'HostSeverOffered|    /\ (actor = "Unbound")|    /\ TRUE'
  mutate host_sever_for_another_cause \
    "Invariant AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf" \
    AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf \
    'HostSeverAccepted|    /\ (cause = "ExchangeWithdrawn")|    /\ TRUE'
  mutate host_sever_of_an_order_of_another_exchange \
    "Invariant AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf" \
    AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf \
    'HostSeverOffered|    /\ of_the_exchange|    /\ TRUE'
  mutate host_sever_of_an_order_of_this_graph_alone \
    "Invariant AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf" \
    AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf \
    'HostSeverAccepted|    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))|    /\ TRUE'
  mutate host_sever_of_an_ended_order "Invariant AuditEndedOrdersNeverMove" \
    AuditEndedOrdersNeverMove \
    'HostSeverOffered|    /\ phase = "Offered"|    /\ phase \in {"Offered", "Declined"}'
  # The arm that answers an acceptor of this graph stays as it is: the
  # defect lets the moving arm fire beside it.
  mutate sever_by_an_acceptor_of_this_graph \
    "Invariant AuditEndedOnlyByTheOffererOrAMarkedPrincipal" \
    AuditEndedOnlyByTheOffererOrAMarkedPrincipal \
    'SeverMirrored|    /\ (acceptor_kind = "Counterpart")|    /\ TRUE'
  # Taking an offer back from the other side. The arms that answer stay as
  # they are: each defect lets the request or the honour fire beside them.
  mutate take_back_of_an_order_decided_here \
    "Invariant AuditARequestIsTheOfferersOnceAtTheVersionRead" \
    AuditARequestIsTheOfferersOnceAtTheVersionRead \
    'WithdrawRequestedAcross|    /\ (acceptor_kind = "Counterpart")|    /\ TRUE'
  mutate a_second_request \
    "Invariant AuditARequestIsTheOfferersOnceAtTheVersionRead" \
    AuditARequestIsTheOfferersOnceAtTheVersionRead \
    'WithdrawRequestedAcross|    /\ (take_back_requested = FALSE)|    /\ TRUE'
  mutate a_request_at_a_stale_version "Invariant AuditMovedOnlyAtTheVersionRead" \
    AuditMovedOnlyAtTheVersionRead \
    'WithdrawRequestedAcross|    /\ (expected_version = version)|    /\ TRUE'
  mutate a_request_that_ends_the_offer \
    "Invariant AuditAnOfferToTheOtherSideEndsOnlyThere" \
    AuditAnOfferToTheOtherSideEndsOnlyThere \
    'WithdrawRequestedAcross|    /\ phase'"'"' = "Offered"|    /\ phase'"'"' = "Withdrawn"'
  mutate honour_without_a_request "Invariant AuditMovedOnlyByItsParty" \
    AuditMovedOnlyByItsParty \
    'WithdrawHonoured|    /\ take_back_requested|    /\ TRUE'
  mutate honour_forgets_the_request "Invariant AuditARequestIsNeverTakenAway" \
    AuditARequestIsNeverTakenAway \
    'WithdrawHonoured|    /\ UnchangedFrame_25ef3f980360fc6f|    /\ take_back_requested'"'"' = FALSE /\ UnchangedFrame_eac8170cf54fef01'
fi
if [[ -z "${part}" ]]; then
  echo "work order lifecycle audit passed at model_step_count <= ${max_steps}"
else
  # A part's last line says what it ran and what it left to the other parts
  # and to the run by hand.
  numbers() {
    if (( $1 == $2 )); then echo "$1"; else echo "$1 to $2"; fi
  }
  ran="witnesses $(numbers $(( part_from + 1 )) "${part_to}") of ${witness_count}"
  if (( part_to - part_from == 1 )); then
    ran="witness ${part_to} of ${witness_count}"
  fi
  not_run=()
  if (( part_index == 1 )); then
    ran="the whole-space run and ${ran}"
  else
    not_run+=("the whole-space run")
  fi
  others=""
  if (( part_from > 0 )); then
    others="$(numbers 1 "${part_from}")"
  fi
  if (( part_to < witness_count )); then
    others+="${others:+ and }$(numbers $(( part_to + 1 )) "${witness_count}")"
  fi
  if [[ -n "${others}" ]]; then
    not_run+=("witnesses ${others}")
  fi
  not_run+=("the seeded defects")
  left_out="${not_run[0]}"
  for (( index = 1; index < ${#not_run[@]}; index++ )); do
    if (( index == ${#not_run[@]} - 1 )); then
      left_out+=" and ${not_run[index]}"
    else
      left_out+=", ${not_run[index]}"
    fi
  done
  echo "work order lifecycle audit passed at model_step_count <= ${max_steps} (part ${part_index} of ${part_count}: ${ran}; ${left_out} not run)"
fi
