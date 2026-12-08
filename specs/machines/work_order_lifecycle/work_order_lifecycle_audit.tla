---- MODULE work_order_lifecycle_audit ----
\* Hand-written bounded audit of one work order's lifecycle over the generated
\* WorkOrderLifecycleMachine model.
\*
\* One order is offered, decided, closed, handed over, expires, lapses or is
\* severed. The generated machine variables are the order's record as the
\* machine holds it: its phase, its version, the offer's stated time, the
\* kind of each party and whether its offerer asked the other side of an
\* exchange to take the offer back. This module is a shell around the machine with every
\* fact free: at each step it picks one input and
\* ANY value of each raw fact the input carries (the actor's relation to the
\* order, its kind and the host's mark, the version it states, the clock, the
\* subject item as read, the host's answers), and applies one generated arm.
\* It is an audit of the machine alone: the rows in meerkat-workgraph
\* (order_lifecycle_kernel_rows) compare the order service with it. It is
\* an audit of the order's own moves: what a move does to the subject item
\* and its attention is an effect, which the generated model does not keep;
\* the kernel's tests check it for every input in every state, and the
\* composition work_order_item_bundle routes it and runs it in TLC.
\*
\* Every arm that moves the order is composed here with all of its facts
\* (work_order_lifecycle_audit.sh fails when the generated model has a moving
\* arm this module does not compose). Of the arms that answer without moving
\* (a refusal, an invalid input, a request for a fact, a read's standing) it
\* composes the ones the witnesses below reach; the generated model's own TLC
\* run requires each of the others to generate a state.
\*
\* Each property is judged by this module's OWN reading of the raw facts
\* (AuditRanOut, AuditHolds, AuditOperator below), never by the model's
\* helpers, and is recorded in a flag of `bad` that a step sets when it
\* breaks the property and nothing clears:
\*
\*   AuditAcceptedOnlyByTheAcceptor: an order becomes accepted only by an
\*     accept of its intended acceptor.
\*   AuditMovedOnlyByItsParty: an accept, a decline and a closure move the
\*     order only for its acceptor, a withdrawal and a replacement only for
\*     its offerer (the expiry and the lapse they record included); and a
\*     withdrawal also for the acceptor on the other side of an exchange,
\*     of a half whose offerer asked to take it back. A step that keeps the
\*     phase and takes a version (the request) is a move here.
\*   AuditEndedOnlyByTheOffererOrAMarkedPrincipal: a sever moves the order
\*     only for its offerer or for a bound principal of the host that the
\*     host marked as an operator and that is no party of the order (the
\*     mark adds nothing to the acceptor); and, for an accepted sending
\*     half, for its acceptor on the other side of the exchange, which
\*     reports its holder's ended seat. An acceptor of this graph never
\*     severs its own order.
\*   AuditMovedOnlyAtTheVersionRead: an input of a party that states a
\*     version moves the order only at the version the order stands at (a
\*     request to take an offer back included, which keeps the phase).
\*   AuditEndedOrdersNeverMove: a declined, withdrawn, superseded, expired,
\*     closed, lapsed or severed order never changes again.
\*   AuditTheOtherSideSeversTheOrderAlone: the arm of a seat-end sever that
\*     releases the holder's claim never serves the other side of an
\*     exchange asking as the order's offerer, and the arm that ends the
\*     order alone serves nobody else. It judges WHICH arm serves whom,
\*     and not what an arm emits: that the arm for the other side names no
\*     act on the item is held by the order service's kernel sweep and by
\*     its check of every commit against the acts the machine names.
\*   AuditSeveredOnlyOnAKnownSeatEnd: an order is severed only on the host's
\*     answer that the pinned seat has ended: never against a seat that
\*     stands, never where the host cannot tell or was not asked.
\*   AuditSeveredOnlyAMemberThatStillHolds: an order is severed only for a
\*     holder with a seat that still has the subject's claim, on a host that
\*     answers and a store that holds the answer.
\*   AuditLapsedOnlyWhereTheHolderLostTheSubject: an order lapses only where
\*     the subject was read and its holder holds it no longer.
\*   AuditClosedOnlyByAHolderThatHolds: a holder of this graph closes only
\*     while it holds the subject.
\*   AuditHandedOverOnlyToTheHoldersSuccessor: an order is handed over only
\*     to a successor its holder offered.
\*   AuditExpiredOnlyAtOrAfterTheStatedTime: an order expires only where its
\*     offer states a time and that time has run out.
\*   AuditNoDecisionAtOrAfterTheStatedTime: an offer decided on this side is
\*     accepted, declined or withdrawn only before its stated time. An
\*     offer the other side decides is not judged against this side's
\*     clock: its request and its honour read no clock (two witnesses reach
\*     them at the stated time).
\*   AuditMovedOnlyOnThePinnedAnswer: an accept, a closure and a sever move
\*     the order only where each party that stands on a host answer has the
\*     answer the order pinned, on a host that answers and a store that holds.
\*   AuditOfferedOnlyByABoundOffererThatStands: an order is offered only by
\*     a bound actor, to another party, before its stated time, on the
\*     offerer's own standing.
\*   AuditOfferedOnlyOnTheAcceptorsAnswers: an order is offered to a mob
\*     member only on a standing seat and an apply to exactly that seat (or
\*     on no declaration, for an offerer of this graph), and to an exchange
\*     only on its standing declaration.
\*   AuditTransferAcceptedOnlyInThisGraph: an order that offers an existing
\*     item is accepted only where neither party is the other side of an
\*     exchange: a transfer keeps its item in this graph.
\*   AuditMovedOnlyOnFactsThatWereAsked: the machine owns the order of
\*     asking, so no input moves the order while a fact its move stands on
\*     is still the member that says "not asked" or "not read": the standing
\*     of a party that stands on a host answer, the answers about a new
\*     offer's acceptor, the subject of a closure, a lapse and a sever, the
\*     seat end of a severed holder, and the order service's own checks of
\*     the item (the item's own preconditions) at an offer, an accept and a
\*     closure by a holder of this graph. Until then the answer is
\*     FactsRequired (or a refusal), and the order stays as it was.
\*   AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf: the host's own sever
\*     moves an order only where it was asked with the host's origin bound
\*     and no party bound, for the withdrawal of an exchange, of an offered
\*     or accepted order that the exchange carries and that has a party on
\*     the other side.
\*   AuditARequestIsTheOfferersOnceAtTheVersionRead: a step that keeps the
\*     phase and takes a version, or that changes whether a request stands,
\*     is the offerer's withdraw of an offered order whose acceptor is on
\*     the other side of an exchange, at the version the order stands at,
\*     where no request stands: the order stays offered, one version on,
\*     and holds the request.
\*   AuditAnOfferToTheOtherSideEndsOnlyThere: a withdraw ends an order whose
\*     acceptor is on the other side of an exchange only for that acceptor,
\*     honouring a request that stands, and it ends it withdrawn. The
\*     offerer's own withdraw never ends such an order.
\*   AuditARequestIsNeverTakenAway: whether a request stands changes in the
\*     request's own step and in no other, by any input: an accept, a
\*     decline, the honour and a sever leave it on the record.
\*
\* The seeded defects (work_order_lifecycle_audit.sh --mutants) are edits of
\* one line of one generated arm or helper in a copy of the generated model.

EXTENDS model

CONSTANTS AuditMaxSteps

VARIABLES
    \* What the last input was answered with: the name the witnesses use.
    label,
    \* One flag per property, set by the step that breaks it.
    bad

audit_vars == << phase, model_step_count, version, offer_expires_at_utc_ms, offerer_kind,
                 acceptor_kind, take_back_requested, label, bad >>

AuditFlags == {"accepted_by_another", "moved_by_the_wrong_party", "ended_by_an_unmarked_actor",
               "moved_at_another_version", "ended_order_moved",
               "severed_without_a_known_seat_end", "severed_without_the_hold",
               "lapsed_while_the_holder_holds", "closed_without_the_hold",
               "handed_over_to_another_successor", "expired_before_the_stated_time",
               "decided_at_or_after_the_stated_time", "moved_without_the_pinned_answer",
               "offered_by_no_standing_offerer", "offered_without_the_acceptors_answers",
               "moved_on_a_fact_not_asked", "transfer_accepted_across_an_exchange",
               "severed_by_the_host_wrongly", "asked_to_take_back_wrongly",
               "offer_to_the_other_side_ended_here", "request_changed_by_another_input"}

AuditEnded == {"Declined", "Withdrawn", "Superseded", "Expired", "Closed", "Lapsed", "Severed"}

\* The audit's own reading of the raw facts.
AuditRanOut(expires, now) == expires # None /\ expires["value"] <= now
AuditHolds(item, claim, lease, now) ==
    /\ item = "InProgress"
    /\ claim = "Holder"
    /\ (lease = None \/ now < lease["value"])
AuditOperator(actor, mark, kind) == actor = "Neither" /\ mark /\ kind = "Principal"

\* The fact domains the audit drives: a clock of 0 and 1 against the stated
\* instants none and 1 (before and at it), the version the order stands at
\* and the next one, and every value of every typed fact an arm reads, with
\* one exception: the asker of a sever is a principal or a member (a
\* counterpart asker stands on a host answer exactly as a member does, and
\* no guard tells the two apart). Each action states the phase its arms fire
\* in before it picks its facts, except the decline, the withdrawal, the
\* replacement, the expiry and the hand-over, which are tried in every phase.
AuditClock == 0..1
AuditVersions == {version, version + 1}
AuditAskerKinds == {"Principal", "Member"}
\* The subject item's revision an accept, a closure and a sever carry. No
\* guard reads it and the model keeps no effect: it passes into the item
\* acts the move names, which the kernel's tests and the composition
\* work_order_item_bundle check. One value.
AuditRevision == 1

\* A step that moves the order to `target` from another phase.
MovedTo(target) == phase' = target /\ phase # target

\* A step that moves an order which had ended.
EndedOrderMoved == phase \in AuditEnded /\ (phase' # phase \/ version' # version)

\* The labels of the request to take an offer back.
AuditRequestLabels == {"asked_to_take_back", "asked_to_take_back_past_the_stated_time"}

\* Every step that can move the order raises its own flags, and one more
\* that is judged for all of them alike: whether a request stands changes
\* in the request's own step only.
Raise(Breaks(_)) ==
    bad' = [flag \in AuditFlags |->
                \/ bad[flag]
                \/ Breaks(flag)
                \/ /\ flag = "request_changed_by_another_input"
                   /\ take_back_requested' # take_back_requested
                   /\ label' \notin AuditRequestLabels]

\* ---------------------------------------------------------------------------
\* Offer
\* ---------------------------------------------------------------------------

AuditOffer ==
    /\ phase = "Absent"
    /\ \E bound \in BOOLEAN, okind \in WorkOrderPartyKindValues, same \in BOOLEAN, now \in AuditClock,
       expires \in OptionU64Values, host \in BOOLEAN, store \in BOOLEAN,
       ostanding \in WorkOrderStandingAnswerValues, akind \in WorkOrderPartyKindValues,
       answer \in WorkOrderAcceptorAnswerValues, apply \in WorkOrderApplyAnswerValues,
       checks \in WorkOrderItemPreconditionsValues :
        LET Breaks(flag) ==
                CASE flag = "offered_by_no_standing_offerer" ->
                        /\ MovedTo("Offered")
                        /\ ~(/\ bound
                             /\ ~same
                             /\ ~AuditRanOut(expires, now)
                             /\ (okind = "Principal" \/ (host /\ store /\ ostanding = "Pinned")))
                  [] flag = "offered_without_the_acceptors_answers" ->
                        /\ MovedTo("Offered")
                        /\ ~(CASE akind = "Principal" -> TRUE
                               [] akind = "Member" ->
                                    /\ host
                                    /\ store
                                    /\ answer = "Present"
                                    /\ (\/ apply = "AppliedToAnsweredSeat"
                                        \/ (apply = "NotDeclared" /\ okind # "Counterpart"))
                               [] OTHER -> host /\ store /\ answer = "Present")
                  [] flag = "moved_on_a_fact_not_asked" ->
                        /\ MovedTo("Offered")
                        /\ \/ (okind # "Principal" /\ ostanding = "NotAsked")
                           \/ (akind = "Member" /\ (answer = "NotAsked" \/ apply = "NotAsked"))
                           \/ (akind = "Counterpart" /\ answer = "NotAsked")
                           \/ checks = "NotAsked"
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ \/ OfferToPrincipal(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferToAppliedMember(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferToUndeclaredMember(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferToCounterpart(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "offered"
           \/ /\ OfferUnbound(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "refused_actor_required"
           \/ /\ OfferTimeAlreadyOut(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "invalid_offer_time_already_out"
           \/ /\ OfferToItself(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "invalid_offerer_is_acceptor"
           \/ /\ OfferNoPartyOfThisGraph(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "invalid_no_party_of_this_graph"
           \/ /\ OfferNeedsOffererStanding(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "needs_offerer_standing"
           \/ /\ \/ OfferNeedsMemberAnswers(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferNeedsExchangeAnswer(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "needs_acceptor_answers"
           \/ /\ OfferNeedsItemPreconditions(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "needs_item_preconditions"
           \/ /\ \/ OfferOffererFenceUnsupported(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferAcceptorFenceUnsupported(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "refused_authority_fence_unsupported"
           \/ /\ \/ OfferOffererNoHost(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferOffererNotLive(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferAcceptorNoHost(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferMemberNotSeated(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferMemberNotApplied(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferMemberAppliedElsewhere(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferMemberUndeclaredFromExchange(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
                 \/ OfferExchangeNotDeclared(bound, okind, same, now, expires, host, store, ostanding, akind, answer, apply, checks)
              /\ label' = "refused_authority_not_live"
        /\ Raise(Breaks)

\* An offer on an order that exists is no input.
AuditOfferAgain ==
    /\ OfferOnExistingOrderOffered(TRUE, "Principal", FALSE, 0, None, TRUE, TRUE, "NotAsked", "Principal", "NotAsked", "NotAsked", "NotAsked")
    /\ label' = "invalid_order_already_offered"
    /\ UNCHANGED bad

\* ---------------------------------------------------------------------------
\* Accept, decline, withdraw, supersede, expire
\* ---------------------------------------------------------------------------

AuditAccept ==
    /\ phase = "Offered"
    /\ \E actor \in WorkOrderActorRelationValues, expected \in AuditVersions, now \in AuditClock,
       host \in BOOLEAN, store \in BOOLEAN, astanding \in WorkOrderStandingAnswerValues,
       ostanding \in WorkOrderStandingAnswerValues, subject \in WorkOrderOfferedSubjectValues,
       checks \in WorkOrderItemPreconditionsValues :
        LET Breaks(flag) ==
                CASE flag = "accepted_by_another" -> MovedTo("Accepted") /\ actor # "Acceptor"
                  [] flag = "moved_by_the_wrong_party" -> phase' # phase /\ actor # "Acceptor"
                  [] flag = "moved_at_another_version" -> phase' # phase /\ expected # version
                  [] flag = "decided_at_or_after_the_stated_time" ->
                        /\ MovedTo("Accepted")
                        /\ acceptor_kind # "Counterpart"
                        /\ AuditRanOut(offer_expires_at_utc_ms, now)
                  [] flag = "expired_before_the_stated_time" ->
                        MovedTo("Expired") /\ ~AuditRanOut(offer_expires_at_utc_ms, now)
                  [] flag = "moved_without_the_pinned_answer" ->
                        /\ MovedTo("Accepted")
                        /\ ~(/\ (acceptor_kind = "Principal" \/ (host /\ store /\ astanding = "Pinned"))
                             /\ (offerer_kind # "Counterpart" \/ (host /\ store /\ ostanding = "Pinned")))
                  [] flag = "transfer_accepted_across_an_exchange" ->
                        /\ MovedTo("Accepted")
                        /\ subject = "Existing"
                        /\ (offerer_kind = "Counterpart" \/ acceptor_kind = "Counterpart")
                  [] flag = "moved_on_a_fact_not_asked" ->
                        /\ MovedTo("Accepted")
                        /\ \/ (acceptor_kind # "Principal" /\ astanding = "NotAsked")
                           \/ (offerer_kind = "Counterpart" /\ ostanding = "NotAsked")
                           \/ checks = "NotAsked"
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ AcceptOfferExpired(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "expired_at_an_accept"
           \/ /\ \/ AcceptMirrored(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptAssignHeld(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptTransferHeld(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptAssignUnheld(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptTransferUnheld(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "accepted"
           \/ /\ AcceptUnboundOffered(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_actor_required"
           \/ /\ AcceptNoPartyOffered(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_order_not_found"
           \/ /\ AcceptNotAcceptorOffered(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_not_intended_acceptor"
           \/ /\ AcceptStaleOffered(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_stale_order_version"
           \/ /\ AcceptTransferAcrossExchange(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_custody_stays_local"
           \/ /\ AcceptFenceUnsupported(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_authority_fence_unsupported"
           \/ /\ \/ AcceptNoHost(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptAcceptorNotLive(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
                 \/ AcceptOffererNotLive(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "refused_authority_not_live"
           \/ /\ AcceptNeedsAcceptorStanding(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "needs_acceptor_standing"
           \/ /\ AcceptNeedsOffererStanding(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "needs_offerer_standing_at_accept"
           \/ /\ AcceptNeedsItemPreconditions(actor, expected, now, host, store, astanding, ostanding, subject, AuditRevision, checks)
              /\ label' = "needs_item_preconditions"
        /\ Raise(Breaks)

\* An accept of an order that is absent, accepted or ended: its answers read
\* the actor and the version only.
AuditAcceptElsewhere ==
    \E actor \in WorkOrderActorRelationValues, expected \in AuditVersions :
        /\ \/ /\ AcceptUnboundAbsent(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
              /\ label' = "refused_actor_required"
           \/ /\ AcceptNoOrder(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
              /\ label' = "refused_order_not_found"
           \/ /\ AcceptWrongStateAccepted(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
              /\ label' = "refused_order_state_mismatch"
           \/ /\ \/ AcceptWrongStateDeclined(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
                 \/ AcceptWrongStateClosed(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
                 \/ AcceptWrongStateSevered(actor, expected, 0, TRUE, TRUE, "NotAsked", "NotAsked", "Proposed", AuditRevision, "NotAsked")
              /\ label' = "refused_by_an_ended_order"
        /\ UNCHANGED bad

AuditDecline ==
    \E actor \in WorkOrderActorRelationValues, expected \in AuditVersions, now \in AuditClock :
        LET Breaks(flag) ==
                CASE flag = "moved_by_the_wrong_party" -> phase' # phase /\ actor # "Acceptor"
                  [] flag = "moved_at_another_version" -> phase' # phase /\ expected # version
                  [] flag = "decided_at_or_after_the_stated_time" ->
                        /\ MovedTo("Declined")
                        /\ acceptor_kind # "Counterpart"
                        /\ AuditRanOut(offer_expires_at_utc_ms, now)
                  [] flag = "expired_before_the_stated_time" ->
                        MovedTo("Expired") /\ ~AuditRanOut(offer_expires_at_utc_ms, now)
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ DeclineOfferExpired(actor, expected, now)
              /\ label' = "expired_at_a_decline"
           \/ /\ Decline(actor, expected, now)
              /\ label' = "declined"
        /\ Raise(Breaks)

\* A withdrawal, over every fact its arms read: who asks, at which version
\* and when. Between two parties of this graph it is the offerer's and ends
\* the offer. Of an offer to the other side of an exchange it is a REQUEST
\* (the order stays offered, one version on) and the other side's own
\* withdraw honours it; neither reads the clock.
AuditWithdraw ==
    \E actor \in WorkOrderActorRelationValues, expected \in AuditVersions, now \in AuditClock :
        LET \* The order moved: a request keeps the phase and takes a version.
            Stepped == phase' # phase \/ version' # version
            \* The acceptor on the other side, of a half that holds a request.
            Honours == actor = "Acceptor" /\ acceptor_kind = "Counterpart" /\ take_back_requested
            PastTheTime == AuditRanOut(offer_expires_at_utc_ms, now)
            Breaks(flag) ==
                CASE flag = "moved_by_the_wrong_party" -> Stepped /\ ~(actor = "Offerer" \/ Honours)
                  [] flag = "moved_at_another_version" -> Stepped /\ expected # version
                  [] flag = "decided_at_or_after_the_stated_time" ->
                        /\ MovedTo("Withdrawn")
                        /\ acceptor_kind # "Counterpart"
                        /\ PastTheTime
                  [] flag = "expired_before_the_stated_time" ->
                        MovedTo("Expired") /\ ~PastTheTime
                  [] flag = "asked_to_take_back_wrongly" ->
                        /\ \/ (phase' = phase /\ version' # version)
                           \/ take_back_requested' # take_back_requested
                        /\ ~(/\ actor = "Offerer"
                             /\ phase = "Offered"
                             /\ acceptor_kind = "Counterpart"
                             /\ ~take_back_requested
                             /\ expected = version
                             /\ phase' = "Offered"
                             /\ version' = version + 1
                             /\ take_back_requested')
                  [] flag = "offer_to_the_other_side_ended_here" ->
                        /\ phase' # phase
                        /\ acceptor_kind = "Counterpart"
                        /\ ~(Honours /\ phase' = "Withdrawn")
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ WithdrawOfferExpired(actor, expected, now)
              /\ label' = "expired_at_a_withdrawal"
           \/ /\ Withdraw(actor, expected, now)
              /\ label' = "withdrawn"
           \/ /\ WithdrawNotOffererOffered(actor, expected, now)
              /\ label' = "refused_not_offerer"
           \/ /\ WithdrawRequestedAcross(actor, expected, now)
              /\ label' = IF PastTheTime THEN "asked_to_take_back_past_the_stated_time"
                                         ELSE "asked_to_take_back"
           \* The offerer's withdraw where a request stands: a second request.
           \/ /\ WithdrawCounterpartDecides(actor, expected, now)
              /\ label' = "refused_a_second_request"
           \/ /\ WithdrawHonoured(actor, expected, now)
              /\ label' = IF PastTheTime THEN "withdrawn_by_the_other_side_past_the_stated_time"
                                         ELSE "withdrawn_by_the_other_side"
           \/ /\ WithdrawHonouredStaleOffered(actor, expected, now)
              /\ label' = "refused_stale_order_version"
           \/ /\ \/ WithdrawHonouredWrongStateAccepted(actor, expected, now)
                 \/ WithdrawHonouredWrongStateWithdrawn(actor, expected, now)
              /\ label' = "refused_the_other_sides_withdraw_of_a_decided_half"
        /\ Raise(Breaks)

AuditSupersede ==
    \E actor \in WorkOrderActorRelationValues :
        LET Breaks(flag) ==
                CASE flag = "moved_by_the_wrong_party" -> phase' # phase /\ actor # "Offerer"
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ Supersede(actor)
        /\ label' = "superseded"
        /\ Raise(Breaks)

AuditExpire ==
    \E now \in AuditClock :
        LET Breaks(flag) ==
                CASE flag = "expired_before_the_stated_time" ->
                        MovedTo("Expired") /\ ~AuditRanOut(offer_expires_at_utc_ms, now)
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ ExpireDue(now)
              /\ label' = "expired_by_report"
           \/ /\ ExpireNotDue(now)
              /\ label' = "invalid_offer_still_stands"
        /\ Raise(Breaks)

\* ---------------------------------------------------------------------------
\* Close, hand over, lapse
\* ---------------------------------------------------------------------------

AuditClose ==
    /\ phase = "Accepted"
    /\ \E actor \in WorkOrderActorRelationValues, expected \in AuditVersions, now \in AuditClock,
       item \in WorkOrderSubjectItemValues, claim \in WorkOrderSubjectClaimValues,
       lease \in OptionU64Values, host \in BOOLEAN, store \in BOOLEAN,
       standing \in WorkOrderStandingAnswerValues, outcome \in WorkOrderCloseKindValues,
       checks \in WorkOrderItemPreconditionsValues :
        LET Breaks(flag) ==
                CASE flag = "moved_by_the_wrong_party" -> phase' # phase /\ actor # "Acceptor"
                  [] flag = "moved_at_another_version" -> phase' # phase /\ expected # version
                  [] flag = "closed_without_the_hold" ->
                        /\ MovedTo("Closed")
                        /\ acceptor_kind # "Counterpart"
                        /\ ~AuditHolds(item, claim, lease, now)
                  [] flag = "lapsed_while_the_holder_holds" ->
                        /\ MovedTo("Lapsed")
                        /\ (\/ acceptor_kind = "Counterpart"
                            \/ item = "NotRead"
                            \/ AuditHolds(item, claim, lease, now))
                  [] flag = "moved_without_the_pinned_answer" ->
                        /\ MovedTo("Closed")
                        /\ acceptor_kind # "Principal"
                        /\ ~(host /\ store /\ standing = "Pinned")
                  [] flag = "moved_on_a_fact_not_asked" ->
                        /\ phase' # phase
                        /\ \/ (acceptor_kind # "Counterpart" /\ item = "NotRead")
                           \/ (MovedTo("Closed") /\ acceptor_kind # "Principal" /\ standing = "NotAsked")
                           \/ (MovedTo("Closed") /\ acceptor_kind # "Counterpart" /\ checks = "NotAsked")
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ CloseMirrored(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
              /\ label' = "closed_by_the_other_side"
           \/ /\ \/ CloseUnheldCompleted(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseUnheldFailed(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseUnheldCancelled(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseHeldCompleted(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseHeldFailed(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseHeldCancelled(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
              /\ label' = "closed_by_its_holder"
           \/ /\ \/ CloseLapsedItemEnded(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
                 \/ CloseLapsedClaimEnded(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
              /\ label' = "lapsed_at_a_closure"
           \/ /\ CloseNeedsSubject(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
              /\ label' = "needs_subject_hold"
           \/ /\ CloseNeedsItemPreconditions(actor, expected, now, item, claim, lease, host, store, standing, outcome, AuditRevision, checks)
              /\ label' = "needs_item_preconditions"
        /\ Raise(Breaks)

AuditHandOver ==
    \E successor \in BOOLEAN :
        LET Breaks(flag) ==
                CASE flag = "handed_over_to_another_successor" -> MovedTo("Closed") /\ ~successor
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ HandOver(successor)
              /\ label' = "handed_over"
           \/ /\ HandOverNotFromHolder(successor)
              /\ label' = "invalid_successor_not_offered_by_holder"
        /\ Raise(Breaks)

AuditLapse ==
    /\ phase = "Accepted"
    /\ \E now \in AuditClock, item \in WorkOrderSubjectItemValues,
       claim \in WorkOrderSubjectClaimValues, lease \in OptionU64Values :
        LET Breaks(flag) ==
                CASE flag = "lapsed_while_the_holder_holds" ->
                        /\ MovedTo("Lapsed")
                        /\ (\/ acceptor_kind = "Counterpart"
                            \/ item = "NotRead"
                            \/ AuditHolds(item, claim, lease, now))
                  [] flag = "moved_on_a_fact_not_asked" -> phase' # phase /\ item = "NotRead"
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ \/ LapseItemEnded(now, item, claim, lease)
                 \/ LapseClaimEnded(now, item, claim, lease)
              /\ label' = "lapsed_by_report"
           \/ /\ LapseHolderStillHolds(now, item, claim, lease)
              /\ label' = "invalid_holder_still_holds"
        /\ Raise(Breaks)

\* ---------------------------------------------------------------------------
\* Sever
\* ---------------------------------------------------------------------------

\* What a sever that moves the order breaks, by this module's reading of
\* every fact the input carries.
SeverBreaks(flag, actor, kind, mark, expected, now, item, claim, lease, host, store, seat_end, standing) ==
    CASE flag = "ended_by_an_unmarked_actor" ->
            /\ phase' # phase
            /\ ~(actor = "Offerer" \/ AuditOperator(actor, mark, kind))
      [] flag = "moved_at_another_version" -> phase' # phase /\ expected # version
      [] flag = "severed_without_a_known_seat_end" -> MovedTo("Severed") /\ seat_end # "Ended"
      [] flag = "severed_without_the_hold" ->
            /\ MovedTo("Severed")
            /\ ~(/\ acceptor_kind = "Member"
                 /\ AuditHolds(item, claim, lease, now)
                 /\ host
                 /\ store)
      [] flag = "lapsed_while_the_holder_holds" ->
            /\ MovedTo("Lapsed")
            /\ (\/ acceptor_kind = "Counterpart"
                \/ item = "NotRead"
                \/ AuditHolds(item, claim, lease, now))
      [] flag = "moved_without_the_pinned_answer" ->
            MovedTo("Severed") /\ kind # "Principal" /\ standing # "Pinned"
      [] flag = "moved_on_a_fact_not_asked" ->
            /\ phase' # phase
            /\ \/ item = "NotRead"
               \/ (MovedTo("Severed") /\ seat_end = "NotAsked")
               \/ (MovedTo("Severed") /\ kind # "Principal" /\ standing = "NotAsked")
      [] flag = "ended_order_moved" -> EndedOrderMoved
      [] OTHER -> FALSE

\* The two arms of a sever that record a lapse, over every fact they read:
\* who asks, at which version, and the subject. They read no answer of the
\* host, so the host is the one that answers nothing.
AuditSeverLapse ==
    /\ phase = "Accepted"
    /\ \E actor \in WorkOrderActorRelationValues, kind \in AuditAskerKinds, mark \in BOOLEAN,
          expected \in AuditVersions, now \in AuditClock, item \in WorkOrderSubjectItemValues,
          claim \in WorkOrderSubjectClaimValues, lease \in OptionU64Values :
           LET Breaks(flag) ==
                   SeverBreaks(flag, actor, kind, mark, expected, now, item, claim, lease,
                               FALSE, FALSE, "NotAsked", "NotAsked")
           IN
           /\ \/ SeverLapsedItemEnded(actor, kind, mark, expected, now, item, claim, lease, FALSE, FALSE, "NotAsked", "NotAsked", AuditRevision)
              \/ SeverLapsedClaimEnded(actor, kind, mark, expected, now, item, claim, lease, FALSE, FALSE, "NotAsked", "NotAsked", AuditRevision)
           /\ label' = "lapsed_at_a_sever"
           /\ Raise(Breaks)

\* The arm of a sever that severs, over every fact it reads. The subject is
\* in progress or not, under the holder's claim or another's, under a lease
\* or none (a subject that ended or was not read is the lapse arms').
AuditSeverSeatEnd ==
    /\ phase = "Accepted"
    /\ \E actor \in WorkOrderActorRelationValues, kind \in AuditAskerKinds, mark \in BOOLEAN,
          expected \in AuditVersions, now \in AuditClock,
          item \in {"InProgress", "NotInProgress"}, claim \in {"Holder", "Another"},
          lease \in OptionU64Values, host \in BOOLEAN, store \in BOOLEAN,
          seat_end \in WorkOrderSeatEndAnswerValues,
          standing \in WorkOrderStandingAnswerValues :
           LET Breaks(flag) ==
                   SeverBreaks(flag, actor, kind, mark, expected, now, item, claim, lease,
                               host, store, seat_end, standing)
           IN
           /\ \/ /\ SeverSeatEnded(actor, kind, mark, expected, now, item, claim, lease, host, store, seat_end, standing, AuditRevision)
                 /\ label' = IF actor = "Offerer" THEN "severed_by_the_offerer" ELSE "severed_by_an_operator"
              \* Asked across a pair by the order's offerer: the order alone
              \* ends. The same facts are read and the same properties hold.
              \/ /\ SeverSeatEndedAcross(actor, kind, mark, expected, now, item, claim, lease, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "severed_across_a_pair"
           /\ Raise(Breaks)

\* The arms of a sever that answer an accepted order without moving it, over
\* the facts they read: the subject not read or held, with no lease.
AuditSeverAnswered ==
    /\ phase = "Accepted"
    /\ \E actor \in WorkOrderActorRelationValues, kind \in AuditAskerKinds, mark \in BOOLEAN,
          expected \in AuditVersions, held \in BOOLEAN, host \in BOOLEAN, store \in BOOLEAN,
          seat_end \in WorkOrderSeatEndAnswerValues, standing \in {"NotAsked", "Other"} :
           LET item == IF held THEN "InProgress" ELSE "NotRead"
               claim == IF held THEN "Holder" ELSE "NoClaim"
           IN
           /\ \/ /\ SeverUnboundAccepted(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_actor_required"
              \/ /\ SeverNoPartyAccepted(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_order_not_found"
              \/ /\ SeverNotOffererAccepted(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_not_offerer"
              \/ /\ SeverStaleAccepted(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_stale_order_version"
              \/ /\ SeverCounterpartDecides(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_counterpart_decides"
              \/ /\ SeverNeedsSubject(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "needs_subject_hold"
              \/ /\ \/ SeverLiveHolderWithoutSeat(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                    \/ SeverSeatStands(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_a_live_holder"
              \/ /\ SeverCannotTell(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_where_the_host_cannot_tell"
              \/ /\ SeverFenceUnsupported(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_authority_fence_unsupported"
              \/ /\ \/ SeverNoHost(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                    \/ SeverAskerNotLive(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "refused_authority_not_live"
              \/ /\ SeverNeedsSeatEnd(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "needs_holder_seat_end"
              \/ /\ SeverNeedsAskerStanding(actor, kind, mark, expected, 0, item, claim, None, host, store, seat_end, standing, AuditRevision)
                 /\ label' = "needs_asker_standing"
           /\ UNCHANGED bad

\* A sever of an order that ended: its answer reads the actor and the
\* version only.
AuditSeverElsewhere ==
    \E expected \in AuditVersions :
        /\ \/ SeverWrongStateDeclined("Offerer", "Principal", FALSE, expected, 0, "NotRead", "NoClaim", None, TRUE, TRUE, "NotAsked", "NotAsked", AuditRevision)
           \/ SeverWrongStateClosed("Offerer", "Principal", FALSE, expected, 0, "NotRead", "NoClaim", None, TRUE, TRUE, "NotAsked", "NotAsked", AuditRevision)
           \/ SeverWrongStateLapsed("Offerer", "Principal", FALSE, expected, 0, "NotRead", "NoClaim", None, TRUE, TRUE, "NotAsked", "NotAsked", AuditRevision)
           \/ SeverWrongStateSevered("Offerer", "Principal", FALSE, expected, 0, "NotRead", "NoClaim", None, TRUE, TRUE, "NotAsked", "NotAsked", AuditRevision)
        /\ label' = "refused_by_an_ended_order"
        /\ UNCHANGED bad

\* The sever the other side makes as the ACCEPTOR of a sending half: it
\* reports that its holder's seat ended. Over every fact its arms read: who
\* asks, at which version, a host that answers or not, a store that holds or
\* not, and the asker's standing. The subject is not read and no seat end is
\* asked: a sending half has no item of this graph. Enabled in every phase;
\* each arm states its own.
AuditSeverMirrored ==
    \E actor \in WorkOrderActorRelationValues, kind \in AuditAskerKinds, mark \in BOOLEAN,
       expected \in AuditVersions, host \in BOOLEAN, store \in BOOLEAN,
       standing \in WorkOrderStandingAnswerValues :
        LET Breaks(flag) ==
                CASE flag = "ended_by_an_unmarked_actor" ->
                        /\ phase' # phase
                        /\ ~(/\ actor = "Acceptor"
                             /\ acceptor_kind = "Counterpart"
                             /\ phase = "Accepted")
                  [] flag = "moved_at_another_version" -> phase' # phase /\ expected # version
                  [] flag = "moved_without_the_pinned_answer" ->
                        MovedTo("Severed") /\ ~(host /\ store /\ standing = "Pinned")
                  [] flag = "moved_on_a_fact_not_asked" ->
                        phase' # phase /\ standing = "NotAsked"
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ SeverMirrored(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "severed_by_the_other_side"
           \/ /\ SeverMirroredNeedsAskerStanding(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "needs_asker_standing"
           \/ /\ \/ SeverMirroredNoHost(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredAskerNotLive(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "refused_authority_not_live"
           \/ /\ SeverMirroredFenceUnsupported(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "refused_authority_fence_unsupported"
           \/ /\ \/ SeverMirroredStaleOffered(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredStaleAccepted(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredStaleSevered(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "refused_stale_order_version"
           \/ /\ \/ SeverMirroredWrongStateOffered(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredWrongStateDeclined(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredWrongStateClosed(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
                 \/ SeverMirroredWrongStateSevered(actor, kind, mark, expected, 0, "NotRead", "NoClaim", None, host, store, "NotAsked", standing, AuditRevision)
              /\ label' = "refused_the_other_sides_sever_of_a_half_not_accepted"
        /\ Raise(Breaks)

\* The host's own sever, over every fact its input carries: whether the
\* host's origin is bound, how the bound actor relates to the order, whether
\* the withdrawn exchange carries the order, and the cause. It is enabled in
\* every phase; each arm states its own.
AuditSeverByHost ==
    \E origin \in BOOLEAN, actor \in WorkOrderActorRelationValues, carried \in BOOLEAN,
       cause \in WorkOrderSeverCauseKindValues :
        LET Breaks(flag) ==
                CASE flag = "severed_by_the_host_wrongly" ->
                        /\ phase' # phase
                        /\ ~(/\ origin
                             /\ actor = "Unbound"
                             /\ cause = "ExchangeWithdrawn"
                             /\ carried
                             /\ (offerer_kind = "Counterpart" \/ acceptor_kind = "Counterpart")
                             /\ phase \in {"Offered", "Accepted"}
                             /\ phase' = "Severed")
                  [] flag = "ended_order_moved" -> EndedOrderMoved
                  [] OTHER -> FALSE
        IN
        /\ \/ /\ HostSeverOffered(origin, actor, carried, cause)
              /\ label' = "severed_by_the_host_from_offered"
           \/ /\ HostSeverAccepted(origin, actor, carried, cause)
              /\ label' = "severed_by_the_host_from_accepted"
           \/ /\ \/ HostSeverNoOrder(origin, actor, carried, cause)
                 \/ HostSeverOfAnotherExchangeOffered(origin, actor, carried, cause)
                 \/ HostSeverOfAnotherExchangeAccepted(origin, actor, carried, cause)
                 \/ HostSeverOfNoHalfOffered(origin, actor, carried, cause)
                 \/ HostSeverOfNoHalfAccepted(origin, actor, carried, cause)
              /\ label' = "refused_no_half_of_the_exchange"
           \/ /\ \/ HostSeverEndedDeclined(origin, actor, carried, cause)
                 \/ HostSeverEndedClosed(origin, actor, carried, cause)
                 \/ HostSeverEndedSevered(origin, actor, carried, cause)
              /\ label' = "refused_the_hosts_sever_of_an_ended_order"
           \/ /\ \/ HostSeverWithoutTheHostsOriginOffered(origin, actor, carried, cause)
                 \/ HostSeverWithoutTheHostsOriginAccepted(origin, actor, carried, cause)
                 \/ HostSeverWithAPartyBoundOffered(origin, actor, carried, cause)
                 \/ HostSeverWithAPartyBoundAccepted(origin, actor, carried, cause)
                 \/ HostSeverForAnotherCauseOffered(origin, actor, carried, cause)
                 \/ HostSeverForAnotherCauseAccepted(origin, actor, carried, cause)
              /\ label' = "invalid_not_the_hosts_withdrawal"
        /\ Raise(Breaks)

\* ---------------------------------------------------------------------------
\* A read
\* ---------------------------------------------------------------------------

AuditRead ==
    \E now \in AuditClock, item \in WorkOrderSubjectItemValues,
       claim \in WorkOrderSubjectClaimValues, lease \in OptionU64Values :
        /\ \/ /\ ClassifyStandingOfferRanOut(now, item, claim, lease)
              /\ label' = "stands_offer_expired_unobserved"
           \/ /\ ClassifyStandingItemEnded(now, item, claim, lease)
              /\ label' = "stands_item_ended_unobserved"
           \/ /\ ClassifyStandingHolderLapsed(now, item, claim, lease)
              /\ label' = "stands_holder_lapsed_unobserved"
           \/ /\ \/ ClassifyStandingOffered(now, item, claim, lease)
                 \/ ClassifyStandingHeld(now, item, claim, lease)
              /\ label' = "stands_current"
        /\ UNCHANGED bad

AuditNext ==
    \/ AuditOffer
    \/ AuditOfferAgain
    \/ AuditAccept
    \/ AuditAcceptElsewhere
    \/ AuditDecline
    \/ AuditWithdraw
    \/ AuditSupersede
    \/ AuditExpire
    \/ AuditClose
    \/ AuditHandOver
    \/ AuditLapse
    \/ AuditSeverLapse
    \/ AuditSeverSeatEnd
    \/ AuditSeverAnswered
    \/ AuditSeverElsewhere
    \/ AuditSeverMirrored
    \/ AuditSeverByHost
    \/ AuditRead

AuditInit ==
    /\ Init
    /\ label = "none"
    /\ bad = [flag \in AuditFlags |-> FALSE]

AuditSpec == AuditInit /\ [][AuditNext]_audit_vars

\* The labels of the steps that move the order. A step that only answers
\* leaves the order as it was, so every order it leads to is reached without
\* it: its state is checked (TLC checks an invariant on a state before it
\* applies the constraint) and not expanded.
AuditMoveLabels == {"none", "offered", "accepted", "declined", "withdrawn", "superseded",
                    "expired_at_an_accept", "expired_at_a_decline", "expired_at_a_withdrawal",
                    "expired_by_report", "closed_by_its_holder", "closed_by_the_other_side",
                    "handed_over", "lapsed_at_a_closure", "lapsed_at_a_sever", "lapsed_by_report",
                    "severed_by_the_offerer", "severed_by_an_operator",
                    "severed_across_a_pair",
                    "severed_by_the_host_from_offered", "severed_by_the_host_from_accepted",
                    "severed_by_the_other_side",
                    "asked_to_take_back", "asked_to_take_back_past_the_stated_time",
                    "withdrawn_by_the_other_side",
                    "withdrawn_by_the_other_side_past_the_stated_time"}

AuditStateConstraint == model_step_count <= AuditMaxSteps /\ label \in AuditMoveLabels

\* ---------------------------------------------------------------------------
\* Properties
\* ---------------------------------------------------------------------------

AuditAcceptedOnlyByTheAcceptor == ~bad["accepted_by_another"]
AuditMovedOnlyByItsParty == ~bad["moved_by_the_wrong_party"]
AuditEndedOnlyByTheOffererOrAMarkedPrincipal == ~bad["ended_by_an_unmarked_actor"]
AuditMovedOnlyAtTheVersionRead == ~bad["moved_at_another_version"]
AuditEndedOrdersNeverMove == ~bad["ended_order_moved"]
AuditSeveredOnlyOnAKnownSeatEnd == ~bad["severed_without_a_known_seat_end"]
AuditTheOtherSideSeversTheOrderAlone ==
    /\ (label = "severed_by_the_offerer" => offerer_kind # "Counterpart")
    /\ (label = "severed_across_a_pair" => offerer_kind = "Counterpart")
AuditSeveredOnlyAMemberThatStillHolds == ~bad["severed_without_the_hold"]
AuditLapsedOnlyWhereTheHolderLostTheSubject == ~bad["lapsed_while_the_holder_holds"]
AuditClosedOnlyByAHolderThatHolds == ~bad["closed_without_the_hold"]
AuditHandedOverOnlyToTheHoldersSuccessor == ~bad["handed_over_to_another_successor"]
AuditExpiredOnlyAtOrAfterTheStatedTime == ~bad["expired_before_the_stated_time"]
AuditNoDecisionAtOrAfterTheStatedTime == ~bad["decided_at_or_after_the_stated_time"]
AuditMovedOnlyOnThePinnedAnswer == ~bad["moved_without_the_pinned_answer"]
AuditOfferedOnlyByABoundOffererThatStands == ~bad["offered_by_no_standing_offerer"]
AuditOfferedOnlyOnTheAcceptorsAnswers == ~bad["offered_without_the_acceptors_answers"]
AuditMovedOnlyOnFactsThatWereAsked == ~bad["moved_on_a_fact_not_asked"]
AuditTransferAcceptedOnlyInThisGraph == ~bad["transfer_accepted_across_an_exchange"]
AuditSeveredByTheHostOnlyForItsWithdrawalOfAHalf == ~bad["severed_by_the_host_wrongly"]
AuditARequestIsTheOfferersOnceAtTheVersionRead == ~bad["asked_to_take_back_wrongly"]
AuditAnOfferToTheOtherSideEndsOnlyThere == ~bad["offer_to_the_other_side_ended_here"]
AuditARequestIsNeverTakenAway == ~bad["request_changed_by_another_input"]

\* ---------------------------------------------------------------------------
\* Witnesses: the negation of each is checked as an invariant and must be
\* violated, so no property above holds because nothing happens.
\* ---------------------------------------------------------------------------

\* Each phase an order can end in, by each way it gets there.
NotAuditWitnessOffered == label # "offered"
NotAuditWitnessAccepted == label # "accepted"
NotAuditWitnessDeclined == label # "declined"
NotAuditWitnessWithdrawn == label # "withdrawn"
NotAuditWitnessSuperseded == label # "superseded"
NotAuditWitnessExpiredAtAnAccept == label # "expired_at_an_accept"
NotAuditWitnessExpiredAtADecline == label # "expired_at_a_decline"
NotAuditWitnessExpiredAtAWithdrawal == label # "expired_at_a_withdrawal"
NotAuditWitnessExpiredByReport == label # "expired_by_report"
NotAuditWitnessClosedByItsHolder == label # "closed_by_its_holder"
NotAuditWitnessClosedByTheOtherSide == label # "closed_by_the_other_side"
NotAuditWitnessHandedOver == label # "handed_over"
NotAuditWitnessLapsedAtAClosure == label # "lapsed_at_a_closure"
NotAuditWitnessLapsedAtASever == label # "lapsed_at_a_sever"
NotAuditWitnessLapsedByReport == label # "lapsed_by_report"
NotAuditWitnessSeveredByTheOfferer == label # "severed_by_the_offerer"
NotAuditWitnessSeveredByAnOperator == label # "severed_by_an_operator"
NotAuditWitnessSeveredAcrossAPair == label # "severed_across_a_pair"
NotAuditWitnessSeveredByTheHostFromOffered == label # "severed_by_the_host_from_offered"
NotAuditWitnessSeveredByTheHostFromAccepted == label # "severed_by_the_host_from_accepted"
NotAuditWitnessSeveredByTheOtherSide == label # "severed_by_the_other_side"

\* Taking an offer back from the other side of an exchange: the request and
\* its honour, each before and at the stated time, and what overtakes a
\* request that stands: an accept, a decline and the host's sever.
NotAuditWitnessAskedToTakeBack == label # "asked_to_take_back"
NotAuditWitnessAskedToTakeBackPastTheStatedTime ==
    label # "asked_to_take_back_past_the_stated_time"
NotAuditWitnessWithdrawnByTheOtherSide == label # "withdrawn_by_the_other_side"
NotAuditWitnessWithdrawnByTheOtherSidePastTheStatedTime ==
    label # "withdrawn_by_the_other_side_past_the_stated_time"
NotAuditWitnessAcceptedAfterARequest == ~(label = "accepted" /\ take_back_requested)
NotAuditWitnessDeclinedAfterARequest == ~(label = "declined" /\ take_back_requested)
NotAuditWitnessSeveredByTheHostAfterARequest ==
    ~(label = "severed_by_the_host_from_offered" /\ take_back_requested)

\* Each refusal code. (`offer_expired` and the `order_state_mismatch` of a
\* lapsed holder's closure are the refusals of ExpiredAtAnAccept and
\* LapsedAtAClosure above.)
NotAuditWitnessRefusedActorRequired == label # "refused_actor_required"
NotAuditWitnessRefusedOrderNotFound == label # "refused_order_not_found"
NotAuditWitnessRefusedNotIntendedAcceptor == label # "refused_not_intended_acceptor"
NotAuditWitnessRefusedNotOfferer == label # "refused_not_offerer"
NotAuditWitnessRefusedStaleOrderVersion == label # "refused_stale_order_version"
NotAuditWitnessRefusedOrderStateMismatch == label # "refused_order_state_mismatch"
NotAuditWitnessRefusedByAnEndedOrder == label # "refused_by_an_ended_order"
NotAuditWitnessRefusedALiveHolder == label # "refused_a_live_holder"
NotAuditWitnessRefusedWhereTheHostCannotTell == label # "refused_where_the_host_cannot_tell"
NotAuditWitnessRefusedAuthorityNotLive == label # "refused_authority_not_live"
NotAuditWitnessRefusedAuthorityFenceUnsupported == label # "refused_authority_fence_unsupported"
NotAuditWitnessRefusedCounterpartDecides == label # "refused_counterpart_decides"
NotAuditWitnessRefusedCustodyStaysLocal == label # "refused_custody_stays_local"
NotAuditWitnessRefusedNoHalfOfTheExchange == label # "refused_no_half_of_the_exchange"
NotAuditWitnessRefusedTheHostsSeverOfAnEndedOrder == label # "refused_the_hosts_sever_of_an_ended_order"
NotAuditWitnessRefusedTheOtherSidesSeverOfAHalfNotAccepted ==
    label # "refused_the_other_sides_sever_of_a_half_not_accepted"
\* A second request (counterpart_decides), the other side's withdraw of a
\* half that was decided first (order_state_mismatch) and its withdraw of a
\* half nobody asked to take back (not_offerer).
NotAuditWitnessRefusedASecondRequest == label # "refused_a_second_request"
NotAuditWitnessRefusedTheOtherSidesWithdrawOfADecidedHalf ==
    label # "refused_the_other_sides_withdraw_of_a_decided_half"
NotAuditWitnessRefusedAnUnaskedWithdrawOfTheOtherSide ==
    ~(/\ label = "refused_not_offerer"
      /\ phase = "Offered"
      /\ acceptor_kind = "Counterpart"
      /\ ~take_back_requested)

\* Each input that is no input of an order's lifecycle.
NotAuditWitnessInvalidOffererIsAcceptor == label # "invalid_offerer_is_acceptor"
NotAuditWitnessInvalidOfferTimeAlreadyOut == label # "invalid_offer_time_already_out"
NotAuditWitnessInvalidOrderAlreadyOffered == label # "invalid_order_already_offered"
NotAuditWitnessInvalidOfferStillStands == label # "invalid_offer_still_stands"
NotAuditWitnessInvalidHolderStillHolds == label # "invalid_holder_still_holds"
NotAuditWitnessInvalidSuccessorNotOfferedByHolder == label # "invalid_successor_not_offered_by_holder"
NotAuditWitnessInvalidNoPartyOfThisGraph == label # "invalid_no_party_of_this_graph"
NotAuditWitnessInvalidNotTheHostsWithdrawal == label # "invalid_not_the_hosts_withdrawal"

\* Each fact the machine asks for.
NotAuditWitnessNeedsOffererStanding == label # "needs_offerer_standing"
NotAuditWitnessNeedsAcceptorAnswers == label # "needs_acceptor_answers"
NotAuditWitnessNeedsAcceptorStanding == label # "needs_acceptor_standing"
NotAuditWitnessNeedsOffererStandingAtAccept == label # "needs_offerer_standing_at_accept"
NotAuditWitnessNeedsSubjectHold == label # "needs_subject_hold"
NotAuditWitnessNeedsHolderSeatEnd == label # "needs_holder_seat_end"
NotAuditWitnessNeedsAskerStanding == label # "needs_asker_standing"
NotAuditWitnessNeedsItemPreconditions == label # "needs_item_preconditions"

\* Each standing a read gives beside the current one.
NotAuditWitnessStandsOfferExpiredUnobserved == label # "stands_offer_expired_unobserved"
NotAuditWitnessStandsHolderLapsedUnobserved == label # "stands_holder_lapsed_unobserved"
NotAuditWitnessStandsItemEndedUnobserved == label # "stands_item_ended_unobserved"

=============================================================================
